//! Task and PR blockers: adding, removing, the blocked state, and the
//! re-evaluation that runs whenever a task's status changes. Also Awaiting
//! review: entering it, settling it from the linked PR's cached state, and
//! the PR link itself.

use super::proposals::{propose, ProposalView};
use super::{load, EditOutcome, Service, TaskPatch};
use crate::checks::{ApprovalState, CheckRole, NotifyMode};
use crate::lifecycle::{Blocker, BlockerKind, PrState, PullRequest};
use crate::notify::NotifyKind;
use crate::perms::{authorize, Action};
use crate::proposals::{blockers_removed, requested_changes_blockers};
use crate::prs::{canonical_pr, parse_blocker_ref, short_pr, BlockerRef, GhPr};
use crate::store::checks as cdb;
use crate::store::lifecycle as ldb;
use crate::store::proposals as pdb;
use crate::store::tasks as db;
use crate::{ActivityEntry, Actor, AgentPolicy, Error, HandoffState, Result, Status, Task};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

/// Reads a repo's `origin` remote URL (`None` when it has none or it can't
/// be read). Called outside any transaction.
pub type OriginResolver = Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

/// What [`Service::complete_or_review`] did.
#[derive(Debug, Clone)]
pub enum CompleteOutcome {
    Done(Task),
    /// The task went to review. It is returned as stored: a linked PR known
    /// closed is re-polled, and the task stays in review until that poll.
    AwaitingReview(Task),
    /// An agent on a human-only task: completion is proposed.
    Proposed(ProposalView),
}

/// A task in the list with its check flag and lifecycle summary.
#[derive(Debug, Clone)]
pub struct TaskListEntry {
    pub task: Task,
    pub has_check: bool,
    pub blockers: Vec<BlockerView>,
    pub blocked: bool,
    pub pr: Option<PullRequest>,
}

/// The task's linked PR as last polled (`Unknown` if never polled); `None` with no link.
fn pr_of(tx: &Transaction, task: &Task) -> Result<Option<PullRequest>> {
    match &task.pr_url {
        Some(url) => Ok(Some(ldb::get_pr(tx, url)?.unwrap_or(PullRequest {
            pr_url: url.clone(),
            state: PrState::Unknown,
            is_draft: None,
            merged_at: None,
            last_checked_at: None,
            last_error: None,
            error_notified: false,
        }))),
        None => Ok(None),
    }
}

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

/// Why a task is held. While held, automatic triggers (time, check match,
/// when-ready) wait instead of firing, and both of its checks pause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hold {
    AwaitingReview,
    Blocked,
}

/// The task's hold, `None` when it isn't held: it is awaiting review, or it
/// has an uncleared blocker.
pub(super) fn hold(tx: &Transaction, t: &Task) -> Result<Option<Hold>> {
    if t.status == Status::AwaitingReview {
        return Ok(Some(Hold::AwaitingReview));
    }
    Ok(is_blocked(tx, t.id)?.then_some(Hold::Blocked))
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

/// Validates a full create's check and canonicalizes its PR reference,
/// before the transaction.
pub(super) fn prepare_full(
    check: &Option<(CheckRole, crate::checks::CheckDef)>,
    pr_url: Option<String>,
) -> Result<Option<String>> {
    if let Some((role, def)) = check {
        crate::checks::validate(def, *role)?;
    }
    match pr_url
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
    {
        Some(u) => Ok(Some(canonical_pr(&u, None)?)),
        None => Ok(None),
    }
}

/// Writes a task built by `build_new_task` with its PR link, blockers and
/// check, as one full create; `acknowledged` duplicate candidates are logged
/// right after `created`.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_full(
    tx: &Transaction,
    actor: &Actor,
    t: Task,
    now: DateTime<Utc>,
    owner: Option<&str>,
    pr_url: Option<String>,
    blockers: &[BlockerRef],
    check: Option<(CheckRole, crate::checks::CheckDef)>,
    acknowledged: &[i64],
) -> Result<(Task, Option<crate::checks::Check>)> {
    let mut t = super::write_new_task(tx, actor, t, now, owner)?;
    super::duplicates::log_checked(tx, actor, t.id, acknowledged, now)?;
    if let Some(url) = pr_url {
        t.pr_url = Some(url);
        on_link_change(tx, actor, &mut t, now)?;
        db::update_task(tx, &t)?;
    }
    add_in_tx(tx, actor, t.id, blockers, now)?;
    let c = match check {
        Some((role, def)) => Some(super::put_check(tx, actor, t.id, role, def, now)?),
        None => None,
    };
    Ok((t, c))
}

/// Checks a new task's blocker references without writing: each task
/// must exist (a new task can't be in a cycle or block itself).
pub(super) fn check_new_blockers(tx: &Transaction, refs: &[BlockerRef]) -> Result<()> {
    for r in refs {
        if let BlockerRef::Task(b) = r {
            load(tx, *b).map_err(|e| match e {
                Error::NotFound => Error::Invalid(format!("task #{b} does not exist")),
                e => e,
            })?;
        }
    }
    Ok(())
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
                    ldb::push_notice(
                        tx,
                        dep_id,
                        NotifyKind::Unblocked,
                        &format!("#{dep_id} is unblocked"),
                        now,
                    )?;
                }
            }
        }
        Status::Cancelled => {
            for dep_id in ldb::tasks_blocked_by_task(tx, after.id)? {
                if !terminal(load(tx, dep_id)?.status) {
                    let body = format!("#{dep_id}'s blocker #{} was cancelled", after.id);
                    ldb::push_notice(tx, dep_id, NotifyKind::BlockerAbandoned, &body, now)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// True when the patch loosens the task: replacing or clearing a set
/// `pr_url`, or turning review off. Agents can't do that directly.
pub(super) fn loosens(before: &Task, patch: &TaskPatch) -> bool {
    let pr = matches!(&patch.pr_url, Some(v) if before.pr_url.is_some() && *v != before.pr_url);
    let review = patch.review_required == Some(false) && before.review_required;
    pr || review
}

/// The task (already stored in `AwaitingReview`) just entered review from
/// `before`: logs `review_requested`, then either settles it from the
/// linked PR's cached state or, with no PR, tells the human it is ready
/// (unless the human moved it there).
pub(super) fn enter_review(
    tx: &Transaction,
    actor: &Actor,
    before: &Task,
    t: &mut Task,
    now: DateTime<Utc>,
) -> Result<()> {
    debug_assert_eq!(t.status, Status::AwaitingReview);
    super::log(
        tx,
        actor,
        t.id,
        "review_requested",
        Some(before),
        Some(t),
        now,
    )?;
    match t.pr_url.clone() {
        Some(url) => {
            repoll(tx, &url)?;
            settle_review(tx, t, false, now)
        }
        // The human who moved it there needs no telling.
        None if *actor == Actor::Human => Ok(()),
        None => ldb::push_notice(
            tx,
            t.id,
            NotifyKind::ReadyForReview,
            &format!("#{} is ready for your review", t.id),
            now,
        ),
    }
}

/// A merge closes the task only if the human linked the PR, or the PR
/// merged after it was linked: an agent can't link an already-merged PR to
/// finish its own task (R11).
fn merge_counts(task: &Task, merged_at: Option<DateTime<Utc>>) -> bool {
    task.pr_linked_by == Some(Actor::Human)
        || matches!((merged_at, task.pr_linked_at), (Some(m), Some(l)) if m > l)
}

/// Has the PR polled on the next tick unless it is known merged: a cached
/// closed or open state may be stale (a closed PR can be reopened).
fn repoll(tx: &Transaction, url: &str) -> Result<()> {
    ldb::ensure_pr(tx, url)?;
    if let Some(mut pr) = ldb::get_pr(tx, url)? {
        if pr.state != PrState::Merged && pr.last_checked_at.is_some() {
            pr.last_checked_at = None;
            ldb::upsert_pr(tx, &pr)?;
        }
    }
    Ok(())
}

/// `pr_url` just changed: records who linked it and when (both cleared
/// with the link), and has the new PR re-polled.
pub(super) fn on_link_change(
    tx: &Transaction,
    actor: &Actor,
    t: &mut Task,
    now: DateTime<Utc>,
) -> Result<()> {
    match &t.pr_url {
        Some(url) => {
            repoll(tx, url)?;
            t.pr_linked_at = Some(now);
            t.pr_linked_by = Some(actor.clone());
        }
        None => {
            t.pr_linked_at = None;
            t.pr_linked_by = None;
        }
    }
    Ok(())
}

/// A task in review whose linked PR is known merged goes `Done`
/// (`pr_merged`) when the merge counts (see [`merge_counts`]); otherwise it
/// stays in review and the human is told to check it. Known closed, back to
/// `Open` (`pr_closed`), but only on a poll (`polled`): a cached closed
/// state may be stale, and the PR is re-polled on entry (see [`repoll`]).
/// Both by the app, with a notice. Anything else leaves the task alone.
pub(crate) fn settle_review(
    tx: &Transaction,
    task: &mut Task,
    polled: bool,
    now: DateTime<Utc>,
) -> Result<()> {
    let Some(url) = task.pr_url.as_deref() else {
        return Ok(());
    };
    if task.status != Status::AwaitingReview {
        return Ok(());
    }
    let pr = ldb::get_pr(tx, url)?;
    let state = pr.as_ref().map_or(PrState::Unknown, |p| p.state);
    let id = task.id;
    let (status, action, kind, notice) = match state {
        PrState::Merged if !merge_counts(task, pr.as_ref().and_then(|p| p.merged_at)) => {
            let body =
                format!("#{id}'s PR was merged before it was linked; check it and mark done");
            return ldb::push_notice(tx, id, NotifyKind::PrNeedsLook, &body, now);
        }
        PrState::Merged => (
            Status::Done,
            "pr_merged",
            NotifyKind::PrMerged,
            format!("#{id} done (PR merged)"),
        ),
        PrState::Closed if !polled => return Ok(()),
        PrState::Closed => (
            Status::Open,
            "pr_closed",
            NotifyKind::PrClosed,
            format!("#{id}'s PR was closed without merging; back to Open"),
        ),
        PrState::Unknown | PrState::Open => return Ok(()),
    };
    let before = task.clone();
    task.status = status;
    task.claim = None;
    task.updated_at = now;
    db::update_task(tx, task)?;
    super::log(
        tx,
        &Actor::System,
        id,
        action,
        Some(&before),
        Some(task),
        now,
    )?;
    on_status_change(tx, &before, task, now)?;
    super::sync_check_pause(tx, &Actor::System, task, now)?;
    *task = super::handoff::disarm_time_on_finish(tx, &Actor::System, task.clone(), now)?;
    ldb::push_notice(tx, id, kind, &notice, now)
}

/// The UI's status label, lower-cased, for notices.
fn status_label(s: Status) -> &'static str {
    match s {
        Status::Open => "open",
        Status::InProgress => "in progress",
        Status::AwaitingReview => "awaiting review",
        Status::Done => "done",
        Status::Cancelled => "cancelled",
    }
}

/// The PR's new state is stored: moves the tasks linking it and re-evaluates
/// the tasks it blocks. Runs only when the state changed.
fn on_pr_state_change(
    tx: &Transaction,
    url: &str,
    state: PrState,
    now: DateTime<Utc>,
) -> Result<()> {
    let s = short_pr(url);
    // Blocked tasks first: a dependent also blocked by a review task that
    // links this PR is then still blocked here, and that task going done
    // below sends its one "unblocked" notice.
    for dep_id in ldb::tasks_blocked_by_pr(tx, url)? {
        match state {
            PrState::Merged => {
                log(tx, &Actor::System, dep_id, "blocker_cleared", url, now)?;
                let dep = load(tx, dep_id)?;
                if !terminal(dep.status) && !is_blocked(tx, dep_id)? && !handoff_armed(tx, &dep)? {
                    ldb::push_notice(
                        tx,
                        dep_id,
                        NotifyKind::Unblocked,
                        &format!("#{dep_id} is unblocked"),
                        now,
                    )?;
                }
            }
            PrState::Closed => {
                if !terminal(load(tx, dep_id)?.status) {
                    let body = format!("#{dep_id}'s blocker PR {s} was closed without merging");
                    ldb::push_notice(tx, dep_id, NotifyKind::BlockerAbandoned, &body, now)?;
                }
            }
            PrState::Unknown | PrState::Open => {}
        }
    }
    for id in ldb::tasks_linking_pr(tx, url)? {
        let mut t = load(tx, id)?;
        match (t.status, state) {
            (Status::Done | Status::Cancelled, _) => {}
            (Status::AwaitingReview, _) => settle_review(tx, &mut t, true, now)?,
            (status, PrState::Merged) => {
                let body = format!(
                    "#{id}'s PR merged but the task is still {}",
                    status_label(status)
                );
                ldb::push_notice(tx, id, NotifyKind::PrNeedsLook, &body, now)?;
            }
            (_, PrState::Closed) => {
                let body = format!("#{id}'s PR was closed without merging");
                ldb::push_notice(tx, id, NotifyKind::PrNeedsLook, &body, now)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// The first non-terminal task referencing the PR (linking it, then
/// blocked by it), for the one "can't check" notice.
fn first_referencing_task(tx: &Transaction, url: &str) -> Result<Option<i64>> {
    let ids = ldb::tasks_linking_pr(tx, url)?
        .into_iter()
        .chain(ldb::tasks_blocked_by_pr(tx, url)?);
    for id in ids {
        if !terminal(load(tx, id)?.status) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// `#12` or `12`: a PR number that needs the repo's origin.
fn is_bare_number(s: &str) -> bool {
    let n = s.strip_prefix('#').unwrap_or(s);
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
}

impl Service {
    /// Queued lifecycle notices (oldest first) with their task, each
    /// returned once. A notice whose task no longer exists is dropped.
    pub fn take_lifecycle_notices(&self) -> Result<Vec<(Task, NotifyKind, String)>> {
        self.store.tx(|tx| {
            let mut out = Vec::new();
            for n in ldb::take_notices(tx)? {
                if let Some(task) = db::get_task(tx, n.task_id)? {
                    out.push((task, n.kind, n.body));
                }
            }
            Ok(out)
        })
    }

    /// The patch with `pr_url` canonical (an empty reference unlinks).
    /// Runs before the edit's transaction: a bare number reads the task's
    /// project repo and asks the origin resolver.
    pub(super) fn canonical_patch(&self, task_id: i64, mut patch: TaskPatch) -> Result<TaskPatch> {
        if let Some(Some(input)) = &patch.pr_url {
            let input = input.trim().to_string();
            patch.pr_url = Some(if input.is_empty() {
                None
            } else {
                Some(self.canonical_pr_for(task_id, &input)?)
            });
        }
        Ok(patch)
    }

    fn canonical_pr_for(&self, task_id: i64, input: &str) -> Result<String> {
        let err = match canonical_pr(input, None) {
            Ok(url) => return Ok(url),
            Err(e) => e,
        };
        let Some(resolve) = self
            .origin_resolver
            .as_ref()
            .filter(|_| is_bare_number(input))
        else {
            return Err(err);
        };
        let repo = self.store.tx(|tx| {
            let t = load(tx, task_id)?;
            Ok(super::project_for_task(tx, &t)?.and_then(|p| p.repo_path))
        })?;
        match repo.and_then(|r| resolve(Path::new(&r))) {
            Some(origin) => canonical_pr(input, Some(&origin)),
            None => Err(err),
        }
    }

    /// `complete_or_propose`, except that an agent completing an agent-ok
    /// task that wants review (toggle on or a PR linked) moves it to
    /// Awaiting review instead of done.
    pub fn complete_or_review(&self, actor: &Actor, id: i64) -> Result<CompleteOutcome> {
        let t = match self.propose_completion(actor, id)? {
            Some(EditOutcome::Proposed(v)) => return Ok(CompleteOutcome::Proposed(v)),
            Some(EditOutcome::Applied(t)) => t,
            None => self.finish(actor, id, Action::Complete, Status::Done, "completed", true)?,
        };
        Ok(match t.status {
            Status::Done => CompleteOutcome::Done(t),
            _ => CompleteOutcome::AwaitingReview(t),
        })
    }

    /// `create_task_with_check`, plus blockers and a PR link set in the same
    /// transaction: a bad ref or check leaves no task behind. A new task has
    /// no PR yet, so linking one here only tightens, whoever creates it.
    pub fn create_task_full(
        &self,
        actor: &Actor,
        mut input: super::NewTask,
        check: Option<(CheckRole, crate::checks::CheckDef)>,
        blockers: Vec<BlockerRef>,
        pr_url: Option<String>,
    ) -> Result<(Task, Option<crate::checks::Check>)> {
        let pr_url = prepare_full(&check, pr_url)?;
        let owner = self.prepare_new(actor, &mut input)?;
        let now = self.clock.now();
        self.store.tx(|tx| {
            let t = super::build_new_task(tx, actor, input, now, owner.as_deref())?;
            write_full(
                tx,
                actor,
                t,
                now,
                owner.as_deref(),
                pr_url,
                &blockers,
                check,
                &[],
            )
        })
    }

    /// The task's linked PR as last polled; `None` with no link.
    pub fn pr_status(&self, actor: &Actor, task_id: i64) -> Result<Option<PullRequest>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, task_id)?;
            authorize(actor, Some(&task), &Action::Read, now)?;
            pr_of(tx, &task)
        })
    }

    /// The task list with each task's lifecycle summary, read in one transaction.
    pub fn list_tasks_with_lifecycle(
        &self,
        actor: &Actor,
        filter: crate::TaskFilter,
    ) -> Result<Vec<TaskListEntry>> {
        authorize(actor, None, &Action::Read, self.clock.now())?;
        self.store.tx(|tx| {
            let with = cdb::task_ids_with_checks(tx)?;
            db::list_tasks(tx, &filter)?
                .into_iter()
                .map(|task| {
                    Ok(TaskListEntry {
                        has_check: with.contains(&task.id),
                        blockers: views(tx, task.id)?,
                        blocked: is_blocked(tx, task.id)?,
                        pr: pr_of(tx, &task)?,
                        task,
                    })
                })
                .collect()
        })
    }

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

    /// Canonical URLs of PRs to poll now, oldest check first: referenced by
    /// a non-terminal task, not merged or closed (a closed one only after
    /// Check now), and never checked or checked at least `interval` ago.
    pub fn prs_due(&self, interval: std::time::Duration) -> Result<Vec<String>> {
        let now = self.clock.now();
        let interval = chrono::Duration::from_std(interval)
            .map_err(|e| Error::Invalid(format!("bad PR poll interval: {e}")))?;
        let mut due: Vec<PullRequest> = self
            .store
            .tx(ldb::referenced_prs)?
            .into_iter()
            .filter(|p| match (p.state, p.last_checked_at) {
                (PrState::Merged, _) => false,
                (_, None) => true,
                (PrState::Closed, Some(_)) => false,
                (_, Some(at)) => now - at >= interval,
            })
            .collect();
        due.sort_by_key(|p| p.last_checked_at);
        Ok(due.into_iter().map(|p| p.pr_url).collect())
    }

    /// Stores a poll's result. A success records the state and ends any
    /// error streak; a new state moves the tasks linking the PR and
    /// re-evaluates those it blocks. An error is kept on the PR and
    /// announced once per streak; it never changes a task.
    pub fn apply_pr_result(
        &self,
        url: &str,
        result: std::result::Result<GhPr, String>,
    ) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            ldb::ensure_pr(tx, url)?;
            let mut pr = ldb::get_pr(tx, url)?.ok_or(Error::NotFound)?;
            let before = pr.state;
            pr.last_checked_at = Some(now);
            match result {
                Ok(g) => {
                    pr.state = g.state;
                    pr.is_draft = Some(g.is_draft);
                    pr.merged_at = g.merged_at;
                    pr.last_error = None;
                    pr.error_notified = false;
                    ldb::upsert_pr(tx, &pr)?;
                    if pr.state != before {
                        on_pr_state_change(tx, url, pr.state, now)?;
                    } else if pr.state == PrState::Closed {
                        // Re-polled after entering review: still closed.
                        for id in ldb::tasks_linking_pr(tx, url)? {
                            let mut t = load(tx, id)?;
                            settle_review(tx, &mut t, true, now)?;
                        }
                    }
                }
                Err(e) => {
                    if !pr.error_notified {
                        if let Some(id) = first_referencing_task(tx, url)? {
                            let line = e.lines().next().unwrap_or_default();
                            let body = format!("Can't check PR {}: {line}", short_pr(url));
                            ldb::push_notice(tx, id, NotifyKind::PrCheckFailed, &body, now)?;
                            pr.error_notified = true;
                        }
                    }
                    pr.last_error = Some(e);
                    ldb::upsert_pr(tx, &pr)?;
                }
            }
            Ok(())
        })
    }

    /// The human's Check now: the PR is polled on the next tick, outside
    /// the interval. A closed PR gets this one check (it may be reopened).
    pub fn check_pr_now(&self, actor: &Actor, url: &str) -> Result<()> {
        if *actor != Actor::Human {
            return Err(Error::Forbidden("only the human can check a PR now".into()));
        }
        let url = canonical_pr(url, None)?;
        self.store.tx(|tx| {
            let mut pr = ldb::get_pr(tx, &url)?.ok_or(Error::NotFound)?;
            pr.last_checked_at = None;
            ldb::upsert_pr(tx, &pr)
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
