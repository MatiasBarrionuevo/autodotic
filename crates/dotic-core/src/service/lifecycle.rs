//! Task and PR blockers: adding, removing, the blocked state, and the
//! re-evaluation that runs whenever a task's status changes.

use super::proposals::propose;
use super::{load, EditOutcome, Service};
use crate::checks::{ApprovalState, CheckRole, NotifyMode};
use crate::lifecycle::{Blocker, BlockerKind, PrState};
use crate::perms::{authorize, Action};
use crate::proposals::{blockers_removed, requested_changes_blockers};
use crate::prs::{parse_blocker_ref, short_pr, BlockerRef};
use crate::store::checks as cdb;
use crate::store::lifecycle as ldb;
use crate::store::proposals as pdb;
use crate::store::tasks as db;
use crate::{ActivityEntry, Actor, AgentPolicy, Error, HandoffState, Result, Status, Task};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::json;

/// A blocker with what the UI and agents need to show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlockerView {
    pub blocker: Blocker,
    /// `#30` or the short PR form `o/r#n`.
    pub label: String,
    /// The blocker task's status, or the PR's state.
    pub state: String,
    pub cleared: bool,
}

fn terminal(s: Status) -> bool {
    matches!(s, Status::Done | Status::Cancelled)
}

fn snake<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn view(tx: &Transaction, b: Blocker) -> Result<BlockerView> {
    Ok(match (b.kind, b.blocker_task_id, b.pr_url.clone()) {
        (BlockerKind::Task, Some(id), _) => {
            let status = db::get_task(tx, id)?.map(|t| t.status);
            BlockerView {
                label: format!("#{id}"),
                state: status
                    .map(|s| snake(&s))
                    .unwrap_or_else(|| "missing".into()),
                cleared: status == Some(Status::Done),
                blocker: b,
            }
        }
        (BlockerKind::Pr, _, Some(url)) => {
            let state = ldb::get_pr(tx, &url)?.map_or(PrState::Unknown, |p| p.state);
            BlockerView {
                label: short_pr(&url),
                state: snake(&state),
                cleared: state == PrState::Merged,
                blocker: b,
            }
        }
        _ => return Err(Error::Invalid(format!("malformed blocker {}", b.id))),
    })
}

pub(super) fn views(tx: &Transaction, task_id: i64) -> Result<Vec<BlockerView>> {
    ldb::list_blockers(tx, task_id)?
        .into_iter()
        .map(|b| view(tx, b))
        .collect()
}

/// True while any of the task's blockers is uncleared.
pub(crate) fn is_blocked(tx: &Transaction, task_id: i64) -> Result<bool> {
    Ok(views(tx, task_id)?.iter().any(|v| !v.cleared))
}

/// The claim refusal for a blocked task, `None` when it isn't blocked.
pub(super) fn blocked_reason(tx: &Transaction, task_id: i64) -> Result<Option<String>> {
    let open: Vec<String> = views(tx, task_id)?
        .into_iter()
        .filter(|v| !v.cleared)
        .map(|v| match v.blocker.kind {
            BlockerKind::Task => v.label,
            BlockerKind::Pr => format!("PR {}", v.label),
        })
        .collect();
    Ok((!open.is_empty()).then(|| format!("blocked by {}", open.join(", "))))
}

pub(crate) fn parse_refs(refs: &[String]) -> Result<Vec<BlockerRef>> {
    refs.iter().map(|r| parse_blocker_ref(r)).collect()
}

fn ref_str(r: &BlockerRef) -> String {
    match r {
        BlockerRef::Task(id) => format!("#{id}"),
        BlockerRef::Pr(url) => url.clone(),
    }
}

fn matches_ref(b: &Blocker, r: &BlockerRef) -> bool {
    match r {
        BlockerRef::Task(id) => b.blocker_task_id == Some(*id),
        BlockerRef::Pr(url) => b.pr_url.as_deref() == Some(url.as_str()),
    }
}

pub(crate) fn all_are_blockers(
    tx: &Transaction,
    task_id: i64,
    refs: &[BlockerRef],
) -> Result<bool> {
    let have = ldb::list_blockers(tx, task_id)?;
    Ok(refs.iter().all(|r| have.iter().any(|b| matches_ref(b, r))))
}

fn log(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    action: &str,
    r: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(task_id),
            actor: actor.clone(),
            action: action.into(),
            before: None,
            after: Some(json!({ "blocker": r })),
            at: now,
        },
    )?;
    Ok(())
}

/// A path of blocked-by edges from `from` to `to`, both ends included.
fn path_to(tx: &Transaction, from: i64, to: i64) -> Result<Option<Vec<i64>>> {
    fn dfs(
        tx: &Transaction,
        at: i64,
        to: i64,
        seen: &mut Vec<i64>,
        path: &mut Vec<i64>,
    ) -> Result<bool> {
        path.push(at);
        if at == to {
            return Ok(true);
        }
        if !seen.contains(&at) {
            seen.push(at);
            for b in ldb::list_blockers(tx, at)? {
                if let Some(next) = b.blocker_task_id {
                    if dfs(tx, next, to, seen, path)? {
                        return Ok(true);
                    }
                }
            }
        }
        path.pop();
        Ok(false)
    }
    let mut path = Vec::new();
    Ok(dfs(tx, from, to, &mut Vec::new(), &mut path)?.then_some(path))
}

fn add_in_tx(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    refs: &[BlockerRef],
    now: DateTime<Utc>,
) -> Result<()> {
    for r in refs {
        let have = ldb::list_blockers(tx, task_id)?;
        if have.iter().any(|b| matches_ref(b, r)) {
            continue;
        }
        let blocker = match r {
            BlockerRef::Task(b) => {
                if *b == task_id {
                    return Err(Error::Invalid("a task can't block itself".into()));
                }
                load(tx, *b).map_err(|e| match e {
                    Error::NotFound => Error::Invalid(format!("task #{b} does not exist")),
                    e => e,
                })?;
                if let Some(path) = path_to(tx, *b, task_id)? {
                    let shown: Vec<String> = std::iter::once(task_id)
                        .chain(path)
                        .map(|id| format!("#{id}"))
                        .collect();
                    return Err(Error::Invalid(format!(
                        "that would make a cycle: {}",
                        shown.join(" → ")
                    )));
                }
                (BlockerKind::Task, Some(*b), None)
            }
            BlockerRef::Pr(url) => {
                ldb::ensure_pr(tx, url)?;
                (BlockerKind::Pr, None, Some(url.clone()))
            }
        };
        ldb::insert_blocker(
            tx,
            &Blocker {
                id: 0,
                task_id,
                kind: blocker.0,
                blocker_task_id: blocker.1,
                pr_url: blocker.2,
                added_by: actor.clone(),
                added_at: now,
            },
        )?;
        log(tx, actor, task_id, "blocker_added", &ref_str(r), now)?;
    }
    Ok(())
}

/// Removes the blockers matching `refs`; a ref that isn't a blocker is an error.
pub(crate) fn remove_in_tx(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    refs: &[BlockerRef],
    now: DateTime<Utc>,
) -> Result<()> {
    for r in refs {
        let b = ldb::list_blockers(tx, task_id)?
            .into_iter()
            .find(|b| matches_ref(b, r))
            .ok_or_else(|| {
                Error::Invalid(format!("{} is not a blocker of #{task_id}", ref_str(r)))
            })?;
        ldb::delete_blocker(tx, b.id)?;
        log(tx, actor, task_id, "blocker_removed", &ref_str(r), now)?;
    }
    Ok(())
}

/// Refuses deleting a task that blocks a task which isn't finished, and
/// drops the blocker rows finished tasks keep on it (the foreign key would
/// otherwise stop the delete).
pub(super) fn before_delete(tx: &Transaction, id: i64) -> Result<()> {
    let mut live = Vec::new();
    let mut finished = Vec::new();
    for dep in ldb::tasks_blocked_by_task(tx, id)? {
        match db::get_task(tx, dep)? {
            Some(t) if !terminal(t.status) => live.push(dep),
            _ => finished.push(dep),
        }
    }
    if !live.is_empty() {
        let names: Vec<String> = live.iter().map(|d| format!("#{d}")).collect();
        return Err(Error::Forbidden(format!(
            "#{id} blocks {}; remove it from their blockers or cancel it instead",
            names.join(", ")
        )));
    }
    for dep in finished {
        for b in ldb::list_blockers(tx, dep)? {
            if b.blocker_task_id == Some(id) {
                ldb::delete_blocker(tx, b.id)?;
            }
        }
    }
    Ok(())
}

/// A hand-off is armed when it is scheduled or an approved ready check hands off on match.
fn handoff_armed(tx: &Transaction, t: &Task) -> Result<bool> {
    if t.handoff.state == HandoffState::Scheduled {
        return Ok(true);
    }
    Ok(
        cdb::get_check_for_task(tx, t.id, CheckRole::Ready)?.is_some_and(|c| {
            c.approval == ApprovalState::Approved && c.def.notify_mode == NotifyMode::OnMatchHandoff
        }),
    )
}

/// Re-evaluates the tasks blocked by `after` when its status changed. Runs
/// in the same transaction as the change.
pub(crate) fn on_status_change(
    tx: &Transaction,
    before: &Task,
    after: &Task,
    now: DateTime<Utc>,
) -> Result<()> {
    if before.status == after.status {
        return Ok(());
    }
    match after.status {
        Status::Done => {
            for dep_id in ldb::tasks_blocked_by_task(tx, after.id)? {
                log(
                    tx,
                    &Actor::System,
                    dep_id,
                    "blocker_cleared",
                    &format!("#{}", after.id),
                    now,
                )?;
                let dep = load(tx, dep_id)?;
                if !terminal(dep.status) && !is_blocked(tx, dep_id)? && !handoff_armed(tx, &dep)? {
                    ldb::push_notice(tx, dep_id, &format!("#{dep_id} is unblocked"), now)?;
                }
            }
        }
        Status::Cancelled => {
            for dep_id in ldb::tasks_blocked_by_task(tx, after.id)? {
                if !terminal(load(tx, dep_id)?.status) {
                    let body = format!("#{dep_id}'s blocker #{} was cancelled", after.id);
                    ldb::push_notice(tx, dep_id, &body, now)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

impl Service {
    /// Adds blockers; one already on the task is skipped. Agents may add on
    /// any task they can see.
    pub fn add_blockers(&self, actor: &Actor, task_id: i64, refs: Vec<BlockerRef>) -> Result<Task> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, task_id)?;
            authorize(actor, Some(&task), &Action::AddBlocker, now)?;
            add_in_tx(tx, actor, task_id, &refs, now)?;
            load(tx, task_id)
        })
    }

    /// The human removes directly. An agent's removal on a human-only task
    /// becomes (or merges into) its proposal; on an agent-ok task it is refused.
    pub fn remove_blockers(
        &self,
        actor: &Actor,
        task_id: i64,
        refs: Vec<BlockerRef>,
    ) -> Result<EditOutcome> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, task_id)?;
            authorize(actor, Some(&task), &Action::RemoveBlocker, now)?;
            let Actor::Agent(name) = actor else {
                remove_in_tx(tx, actor, task_id, &refs, now)?;
                return Ok(EditOutcome::Applied(load(tx, task_id)?));
            };
            debug_assert_eq!(task.agent_policy, AgentPolicy::HumanOnly);
            authorize(actor, Some(&task), &Action::ProposeEdit, now)?;
            if !all_are_blockers(tx, task_id, &refs)? {
                return Err(Error::Invalid(format!(
                    "not all of those are blockers of #{task_id}"
                )));
            }
            // Removals already proposed stay: this call adds to them.
            let mut all = match pdb::get_open(tx, task_id, name)? {
                Some(p) => blockers_removed(&p)?,
                None => Vec::new(),
            };
            for r in &refs {
                let s = ref_str(r);
                if !all.contains(&s) {
                    all.push(s);
                }
            }
            propose(tx, name, &task, requested_changes_blockers(all), now)
        })
    }

    pub fn blocker_views(&self, actor: &Actor, task_id: i64) -> Result<Vec<BlockerView>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, task_id)?;
            authorize(actor, Some(&task), &Action::Read, now)?;
            views(tx, task_id)
        })
    }
}
