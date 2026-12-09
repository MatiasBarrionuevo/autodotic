//! Single entry point for the UI and the MCP server: enforces permissions
//! and writes the activity log, all inside one transaction per call.

use crate::checks::{
    def_hash, next_run, validate, ApprovalState, Check, CheckDef, CheckRole, CheckRun, NotifyMode,
    RunOutput,
};
use crate::perms::{authorize, authorize_due_change, authorize_status, Action, EditField};
use crate::proposals::Proposal;
use crate::store::checks as cdb;
use crate::store::launchers as ldb;
use crate::store::proposals as pdb;
use crate::store::tasks as db;
use crate::store::workspaces as wdb;
use crate::{
    ActivityEntry, Actor, AgentPolicy, Claim, Clock, Comment, Error, Result, SourceContext, Status,
    Store, Task, TaskFilter,
};
use chrono::{DateTime, Duration, Utc};
use rusqlite::Transaction;
use std::sync::Arc;

/// How long a claim lasts without activity from the claiming agent.
pub const CLAIM_LEASE: Duration = Duration::hours(2);

/// `(max activity id, max check run id, finished launch runs, max
/// notification id, unseen notifications)`: see [`Service::data_fingerprint`].
pub type DataFingerprint = (i64, i64, i64, i64, usize);

/// Upper bound on runs returned by one `get_check_runs` call.
pub const MAX_CHECK_RUNS: usize = 200;

mod handoff;
pub(crate) use handoff::refusal_reason;
pub use handoff::{
    failure_reason, CheckHandoff, HandoffTicket, LaunchMcp, LaunchOutcome, LauncherInput,
    LauncherScope, WorkspacePlan,
};
mod projects;
pub use projects::ProjectInput;
#[allow(unused_imports)]
pub(crate) use projects::{canonical, project_for_task};
mod lifecycle;
mod notifications;
#[allow(unused_imports)]
pub(crate) use lifecycle::{is_blocked, on_status_change, settle_review};
pub use lifecycle::{BlockerView, CompleteOutcome, OriginResolver, TaskListEntry};
mod proposals;
pub use proposals::{ApproveAllResult, EditOutcome, ProposalView};
mod duplicates;
pub use duplicates::{CreateOutcome, DuplicateCandidate};
mod fields;
mod workspaces;
pub(crate) use fields::ensure_branch;
pub use fields::{BranchOwner, RefCheck};

#[derive(Debug, Clone)]
pub struct NewTask {
    pub title: String,
    pub notes: String,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_at: Option<DateTime<Utc>>,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub source: Option<SourceContext>,
    pub agent_policy: Option<AgentPolicy>,
    /// `None` means the project's `review_agent_work` (off with no project).
    /// Agents can only turn it on.
    pub review_required: Option<bool>,
    /// Trimmed and upper-cased (`pds-1` becomes `PDS-1`); empty means none.
    pub ticket: Option<String>,
    /// A written branch; `None` generates one when an owner is configured.
    pub branch: Option<String>,
    pub out_of_scope: String,
}

/// `Some` means "change this field"; the nested `Option` clears it with `Some(None)`.
#[derive(Debug, Clone, Default)]
pub struct TaskPatch {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub due_at: Option<Option<DateTime<Utc>>>,
    pub remind_at: Option<Option<DateTime<Utc>>>,
    pub project: Option<Option<String>>,
    pub tags: Option<Vec<String>>,
    pub agent_policy: Option<AgentPolicy>,
    pub source: Option<SourceContext>,
    pub status: Option<Status>,
    /// Any PR reference form; stored canonical. `Some(None)` unlinks it.
    pub pr_url: Option<Option<String>>,
    pub review_required: Option<bool>,
    pub ticket: Option<Option<String>>,
    /// A written branch; `Some(None)` clears it (a generated one replaces it
    /// when an owner is configured).
    pub branch: Option<Option<String>>,
    pub out_of_scope: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TaskDetail {
    pub task: Task,
    pub comments: Vec<Comment>,
    pub activity: Vec<ActivityEntry>,
    pub checks: TaskChecks,
    /// Open proposals: all of them for a human, only the caller's own for an agent.
    pub proposals: Vec<ProposalView>,
    /// Agents only: the caller's most recently approved or rejected proposal.
    pub last_decided_proposal: Option<Proposal>,
    pub blockers: Vec<BlockerView>,
    /// True while any blocker is uncleared.
    pub blocked: bool,
}

/// A task's checks, at most one per role.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskChecks {
    /// Guards when the task is ready to be worked on (and handed off).
    pub ready: Option<Check>,
    /// Guards when the task is done.
    pub done: Option<Check>,
}

#[derive(Clone)]
pub struct Service {
    store: Arc<Store>,
    clock: Arc<dyn Clock>,
    /// Folder for per-run MCP config files; `None` until configured.
    launch_mcp_dir: Option<std::path::PathBuf>,
    /// Reads a repo's `origin` URL, for bare `#n` PR references.
    origin_resolver: Option<OriginResolver>,
    /// Reads the branch owner from the settings; `None` until configured.
    branch_owner: Option<BranchOwner>,
    /// Runs `git check-ref-format --branch`; `None`: the pattern alone decides.
    ref_check: Option<RefCheck>,
}

fn json(t: &Task) -> Result<serde_json::Value> {
    serde_json::to_value(t).map_err(|e| Error::Invalid(format!("bad json: {e}")))
}

fn log(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    action: &str,
    before: Option<&Task>,
    after: Option<&Task>,
    at: DateTime<Utc>,
) -> Result<()> {
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(task_id),
            actor: actor.clone(),
            action: action.into(),
            before: before.map(json).transpose()?,
            after: after.map(json).transpose()?,
            at,
        },
    )?;
    Ok(())
}

fn log_check(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    action: &str,
    before: Option<&Check>,
    after: Option<&Check>,
    at: DateTime<Utc>,
) -> Result<()> {
    let to_json =
        |c: &Check| serde_json::to_value(c).map_err(|e| Error::Invalid(format!("bad json: {e}")));
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(task_id),
            actor: actor.clone(),
            action: action.into(),
            before: before.map(to_json).transpose()?,
            after: after.map(to_json).transpose()?,
            at,
        },
    )?;
    Ok(())
}

fn load_check(tx: &Transaction, id: i64) -> Result<Check> {
    cdb::get_check(tx, id)?.ok_or(Error::NotFound)
}

/// Pauses the task's check while the task is finished and resumes it when
/// the task is reopened, logging only actual changes.
fn sync_check_pause(
    tx: &Transaction,
    actor: &Actor,
    task: &Task,
    now: DateTime<Utc>,
) -> Result<()> {
    let paused = matches!(task.status, Status::Done | Status::Cancelled);
    for before in cdb::get_checks_for_task(tx, task.id)? {
        if before.paused == paused {
            continue;
        }
        let mut c = before.clone();
        c.paused = paused;
        cdb::update_check(tx, &c)?;
        let action = if paused {
            "check_paused"
        } else {
            "check_resumed"
        };
        log_check(tx, actor, task.id, action, Some(&before), Some(&c), now)?;
    }
    Ok(())
}

fn load(tx: &Transaction, id: i64) -> Result<Task> {
    db::get_task(tx, id)?.ok_or(Error::NotFound)
}

/// True when `actor` is an agent holding an unexpired claim on `t`.
fn holds_claim(actor: &Actor, t: &Task, now: DateTime<Utc>) -> bool {
    match (actor, &t.claim) {
        (Actor::Agent(n), Some(c)) => &c.agent == n && c.lease_expires_at > now,
        _ => false,
    }
}

fn renew(t: &mut Task, now: DateTime<Utc>) {
    if let Some(c) = t.claim.as_mut() {
        c.lease_expires_at = now + CLAIM_LEASE;
    }
}

impl Service {
    pub fn new(store: Arc<Store>, clock: Arc<dyn Clock>) -> Service {
        Service {
            store,
            clock,
            launch_mcp_dir: None,
            origin_resolver: None,
            branch_owner: None,
            ref_check: None,
        }
    }

    /// How to read a project repo's `origin` URL (for bare `#n` PRs).
    pub fn with_origin_resolver(mut self, resolver: OriginResolver) -> Service {
        self.origin_resolver = Some(resolver);
        self
    }

    /// Where launches write their per-run MCP config (`run-<id>.json`).
    pub fn with_launch_mcp_dir(mut self, dir: std::path::PathBuf) -> Service {
        self.launch_mcp_dir = Some(dir);
        self
    }

    pub fn create_task(&self, actor: &Actor, mut input: NewTask) -> Result<Task> {
        let owner = self.prepare_new(actor, &mut input)?;
        let now = self.clock.now();
        self.store
            .tx(|tx| insert_new_task(tx, actor, input, now, owner.as_deref()))
    }

    /// Creates a task and, when given, proposes its check in the same
    /// transaction: an invalid check leaves no task behind.
    pub fn create_task_with_check(
        &self,
        actor: &Actor,
        mut input: NewTask,
        check: Option<(CheckRole, CheckDef)>,
    ) -> Result<(Task, Option<Check>)> {
        if let Some((role, def)) = &check {
            validate(def, *role)?;
        }
        let owner = self.prepare_new(actor, &mut input)?;
        let now = self.clock.now();
        self.store.tx(|tx| {
            let t = insert_new_task(tx, actor, input, now, owner.as_deref())?;
            let c = match check {
                Some((role, def)) => Some(put_check(tx, actor, t.id, role, def, now)?),
                None => None,
            };
            Ok((t, c))
        })
    }

    pub fn update_task(&self, actor: &Actor, id: i64, patch: TaskPatch) -> Result<Task> {
        let mut patch = self.canonical_patch(id, patch)?;
        let owner = self.prepare_patch(actor, id, &mut patch)?;
        let now = self.clock.now();
        self.store
            .tx(|tx| update_in_tx(tx, actor, id, patch, now, owner.as_deref()))
    }

    pub fn add_comment(&self, actor: &Actor, id: i64, text: String) -> Result<Comment> {
        if text.trim().is_empty() {
            return Err(Error::Invalid("comment must not be empty".into()));
        }
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load(tx, id)?;
            authorize(actor, Some(&before), &Action::Comment, now)?;
            let mut c = Comment {
                id: 0,
                task_id: id,
                author: actor.clone(),
                text,
                created_at: now,
            };
            c.id = db::insert_comment(tx, &c)?;
            let mut after = before.clone();
            if holds_claim(actor, &before, now) {
                renew(&mut after, now);
                after.updated_at = now;
                db::update_task(tx, &after)?;
            }
            log(tx, actor, id, "commented", Some(&before), Some(&after), now)?;
            Ok(c)
        })
    }

    pub fn claim_task(&self, actor: &Actor, id: i64) -> Result<Task> {
        let Actor::Agent(name) = actor else {
            return Err(Error::Invalid("only agents can claim tasks".into()));
        };
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load(tx, id)?;
            authorize(actor, Some(&before), &Action::Claim, now)?;
            if let Some(why) = lifecycle::blocked_reason(tx, id)? {
                return Err(Error::Forbidden(why));
            }
            let mut t = before.clone();
            let claimed_at = match &before.claim {
                Some(c) if holds_claim(actor, &before, now) => c.claimed_at,
                _ => now,
            };
            t.status = Status::InProgress;
            t.claim = Some(Claim {
                agent: name.clone(),
                claimed_at,
                lease_expires_at: now + CLAIM_LEASE,
            });
            t.updated_at = now;
            db::update_task(tx, &t)?;
            log(tx, actor, id, "claimed", Some(&before), Some(&t), now)?;
            Ok(t)
        })
    }

    pub fn release_task(&self, actor: &Actor, id: i64) -> Result<Task> {
        self.finish(actor, id, Action::Release, Status::Open, "released", false)
    }

    /// Marks the task done. An agent's completion of a task that wants
    /// review goes to `AwaitingReview` instead, as in `complete_or_review`.
    pub fn complete_task(&self, actor: &Actor, id: i64) -> Result<Task> {
        self.finish(actor, id, Action::Complete, Status::Done, "completed", true)
    }

    /// With `review`, an agent's completion of a task that wants review (the
    /// toggle is on or a PR is linked) moves it to `AwaitingReview` instead.
    fn finish(
        &self,
        actor: &Actor,
        id: i64,
        action: Action,
        status: Status,
        label: &str,
        review: bool,
    ) -> Result<Task> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load(tx, id)?;
            authorize(actor, Some(&before), &action, now)?;
            let to_review = review
                && matches!(actor, Actor::Agent(_))
                && (before.review_required || before.pr_url.is_some());
            let mut t = before.clone();
            t.status = if to_review {
                Status::AwaitingReview
            } else {
                status
            };
            t.claim = None;
            t.updated_at = now;
            fields::reclaim_on_reopen(tx, &before, &mut t, now)?;
            db::update_task(tx, &t)?;
            if to_review {
                lifecycle::enter_review(tx, actor, &before, &mut t, now)?;
            } else {
                log(tx, actor, id, label, Some(&before), Some(&t), now)?;
                lifecycle::on_status_change(tx, &before, &t, now)?;
            }
            sync_check_pause(tx, actor, &t, now)?;
            handoff::disarm_time_on_finish(tx, actor, t, now)
        })
    }

    pub fn delete_task(&self, actor: &Actor, id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load(tx, id)?;
            authorize(actor, Some(&before), &Action::Delete, now)?;
            if !wdb::live_workspaces_for_task(tx, id)?.is_empty() {
                return Err(Error::Invalid(format!(
                    "#{id} has a workspace on disk; remove its workspace first"
                )));
            }
            lifecycle::before_delete(tx, id)?;
            db::delete_task(tx, id)?;
            log(tx, actor, id, "deleted", Some(&before), None, now)
        })
    }

    pub fn get_task(&self, actor: &Actor, id: i64) -> Result<TaskDetail> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, id)?;
            authorize(actor, Some(&task), &Action::Read, now)?;
            let (open, last_decided_proposal) = match actor {
                Actor::Agent(name) => (
                    pdb::get_open(tx, id, name)?.into_iter().collect(),
                    pdb::last_decided(tx, id, name)?,
                ),
                _ => (pdb::list_open_for_task(tx, id)?, None),
            };
            Ok(TaskDetail {
                proposals: open
                    .into_iter()
                    .map(|p| ProposalView::new(p, &task))
                    .collect(),
                last_decided_proposal,
                blockers: lifecycle::views(tx, id)?,
                blocked: lifecycle::is_blocked(tx, id)?,
                comments: db::list_comments(tx, id)?,
                activity: db::list_activity(tx, id)?,
                checks: TaskChecks {
                    ready: cdb::get_check_for_task(tx, id, CheckRole::Ready)?,
                    done: cdb::get_check_for_task(tx, id, CheckRole::Done)?,
                },
                task,
            })
        })
    }

    pub fn list_tasks(&self, actor: &Actor, filter: TaskFilter) -> Result<Vec<Task>> {
        authorize(actor, None, &Action::Read, self.clock.now())?;
        self.store.tx(|tx| db::list_tasks(tx, &filter))
    }

    /// Like `list_tasks`, with whether each task has a check (any state).
    pub fn list_tasks_with_checks(
        &self,
        actor: &Actor,
        filter: TaskFilter,
    ) -> Result<Vec<(Task, bool)>> {
        authorize(actor, None, &Action::Read, self.clock.now())?;
        self.store.tx(|tx| {
            let with = cdb::task_ids_with_checks(tx)?;
            Ok(db::list_tasks(tx, &filter)?
                .into_iter()
                .map(|t| {
                    let has = with.contains(&t.id);
                    (t, has)
                })
                .collect())
        })
    }

    /// Creates or replaces the task's check of this role; the other role's
    /// check is left alone. Agents may propose on any task but every proposal
    /// (with or without a command) stays `Pending` until a human approves;
    /// human edits are approved as set.
    pub fn set_check(
        &self,
        actor: &Actor,
        task_id: i64,
        role: CheckRole,
        def: CheckDef,
    ) -> Result<Check> {
        validate(&def, role)?;
        let now = self.clock.now();
        self.store
            .tx(|tx| put_check(tx, actor, task_id, role, def, now))
    }

    /// Human only: approves the definition whose hash the human reviewed.
    pub fn approve_check(
        &self,
        actor: &Actor,
        check_id: i64,
        expected_hash: &str,
    ) -> Result<Check> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load_check(tx, check_id)?;
            let task = load(tx, before.task_id)?;
            authorize(actor, Some(&task), &Action::ApproveCheck, now)?;
            if before.current_hash() != expected_hash {
                return Err(Error::Invalid("check changed since you reviewed it".into()));
            }
            // Approving (e.g. a rejected check) arms its hand-off: same rules
            // as a human setting it (launcher usable, no scheduled time
            // hand-off, no launch running).
            ensure_something_to_wait_for(tx, task.id, &before.def)?;
            handoff::check_handoff_arm(tx, &task, &before.def)?;
            let mut c = before.clone();
            c.approval = ApprovalState::Approved;
            // Re-approving re-arms a check stopped by a hand-off or a cancel.
            c.stopped_reason = None;
            c.approved_hash = Some(def_hash(&c.def));
            c.approved_at = Some(now);
            if c.next_run_at.is_none() {
                c.next_run_at = c.def.first_run(now);
            }
            cdb::update_check(tx, &c)?;
            log_check(
                tx,
                actor,
                task.id,
                "check_approved",
                Some(&before),
                Some(&c),
                now,
            )?;
            Ok(c)
        })
    }

    /// Human only: the definition is kept for audit but can never run.
    pub fn reject_check(&self, actor: &Actor, check_id: i64) -> Result<Check> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load_check(tx, check_id)?;
            let task = load(tx, before.task_id)?;
            authorize(actor, Some(&task), &Action::ApproveCheck, now)?;
            let mut c = before.clone();
            c.approval = ApprovalState::Rejected;
            c.approved_hash = None;
            c.approved_at = None;
            cdb::update_check(tx, &c)?;
            log_check(
                tx,
                actor,
                task.id,
                "check_rejected",
                Some(&before),
                Some(&c),
                now,
            )?;
            Ok(c)
        })
    }

    /// Human only: removes the check and its run history.
    pub fn delete_check(&self, actor: &Actor, check_id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load_check(tx, check_id)?;
            let task = load(tx, before.task_id)?;
            authorize(actor, Some(&task), &Action::DeleteCheck, now)?;
            cdb::delete_check(tx, check_id)?;
            log_check(
                tx,
                actor,
                task.id,
                "check_deleted",
                Some(&before),
                None,
                now,
            )
        })
    }

    /// Human only: schedules an immediate run; errors if the check is not runnable.
    pub fn run_now(&self, actor: &Actor, check_id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load_check(tx, check_id)?;
            let task = load(tx, before.task_id)?;
            authorize(actor, Some(&task), &Action::ApproveCheck, now)?;
            if before.stopped_reason.is_some() {
                return Err(Error::Invalid(
                    "check is stopped (it handed off or its hand-off was cancelled); edit or re-approve it to run it again"
                        .into(),
                ));
            }
            if !before.is_runnable() {
                return Err(Error::Invalid(
                    "check is not runnable (pending, rejected, changed since approval, or paused)"
                        .into(),
                ));
            }
            if before.def.hands_off_when_unblocked() {
                return Err(Error::Invalid(
                    "this check has nothing to run; it hands off when the task is unblocked"
                        .into(),
                ));
            }
            if let Some(why) = checks_held(tx, &task)? {
                return Err(Error::Invalid(why));
            }
            let mut c = before.clone();
            c.next_run_at = Some(now);
            c.run_requested = true;
            cdb::update_check(tx, &c)?;
            log_check(
                tx,
                actor,
                task.id,
                "check_run_requested",
                Some(&before),
                Some(&c),
                now,
            )
        })
    }

    /// Human only: checks awaiting approval, with their tasks.
    pub fn list_pending_checks(&self, actor: &Actor) -> Result<Vec<(Task, Check)>> {
        if let Actor::Agent(_) = actor {
            return Err(Error::Forbidden("agents cannot approve checks".into()));
        }
        self.store.tx(|tx| {
            cdb::list_pending(tx)?
                .into_iter()
                .map(|c| Ok((load(tx, c.task_id)?, c)))
                .collect()
        })
    }

    /// Newest runs first, at most `MAX_CHECK_RUNS`. Agents get empty
    /// stdout/stderr unless the task is `AgentOk`.
    pub fn get_check_runs(
        &self,
        actor: &Actor,
        check_id: i64,
        limit: usize,
    ) -> Result<Vec<CheckRun>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let check = load_check(tx, check_id)?;
            let task = load(tx, check.task_id)?;
            authorize(actor, Some(&task), &Action::Read, now)?;
            let mut runs = cdb::list_runs(tx, check_id, limit.min(MAX_CHECK_RUNS))?;
            if matches!(actor, Actor::Agent(_)) && task.agent_policy == AgentPolicy::HumanOnly {
                for r in &mut runs {
                    r.output.stdout.clear();
                    r.output.stderr.clear();
                }
            }
            Ok(runs)
        })
    }

    /// Cheap change detector for UI refresh: changes whenever a mutation is
    /// logged, a check run is recorded or a launch run ends (by anyone: UI,
    /// MCP or scheduler; a launch can end without logging anything).
    pub fn data_fingerprint(&self) -> Result<DataFingerprint> {
        self.store.tx(|tx| {
            Ok((
                db::max_activity_id(tx)?,
                cdb::max_run_id(tx)?,
                ldb::finished_run_count(tx)?,
                crate::store::notifications::max_id(tx)?,
                crate::store::notifications::unseen_count(tx)?,
            ))
        })
    }

    /// The service clock's current time (the scheduler schedules from this).
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Ids of runnable checks whose `next_run_at` has passed. Both checks of
    /// a held task (blocked or awaiting review) are skipped; they run on the
    /// first tick after the hold lifts. This is only a selection: callers
    /// must go through `begin_check_run` before executing.
    pub fn due_checks(&self) -> Result<Vec<i64>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let mut ids = Vec::new();
            for c in cdb::list_scheduled(tx)? {
                if !c.next_run_at.is_some_and(|t| t <= now) || !c.is_runnable() {
                    continue;
                }
                let task = load(tx, c.task_id)?;
                if c.is_runnable_at(&task, now) && checks_held(tx, &task)?.is_none() {
                    ids.push(c.id);
                }
            }
            Ok(ids)
        })
    }

    /// Re-reads the check in a fresh transaction, advances its `next_run_at`
    /// from now (claiming the run), and returns the check as read with its task
    /// only if it is still due and runnable (approved, hash matches, not
    /// paused, its task not held). A definition edited after selection
    /// therefore never runs. A held task's check isn't claimed, so its
    /// `next_run_at` stays put.
    pub fn begin_check_run(&self, check_id: i64) -> Result<Option<(Check, Task)>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let Some(c) = cdb::get_check(tx, check_id)? else {
                return Ok(None);
            };
            let task = load(tx, c.task_id)?;
            if !c.is_runnable_at(&task, now)
                || !c.next_run_at.is_some_and(|t| t <= now)
                || checks_held(tx, &task)?.is_some()
            {
                return Ok(None);
            }
            // Claim the run: reschedule from now before executing, so a later
            // bookkeeping failure can never cause a re-run on every tick.
            let mut claimed = c.clone();
            claimed.next_run_at = c.def.schedule.as_ref().and_then(|s| next_run(s, now));
            claimed.run_requested = false;
            cdb::update_check(tx, &claimed)?;
            Ok(Some((c, task)))
        })
    }

    /// Scheduler bookkeeping after a run: stores the `CheckRun` (the
    /// scheduler's own log, so no activity entry) and sets `last_match` when
    /// given, but only if the check still has the definition that ran
    /// (`ran_hash`): a result of a replaced definition must not seed the new
    /// one's alert edge. Rescheduling already happened in `begin_check_run`.
    ///
    /// Returns false when the task became held (blocked or awaiting review)
    /// while the command ran: the run is stored, not notified, `last_match`
    /// is left alone, and the caller must not notify, hand off or complete.
    /// The next run after the hold lifts decides from the old `last_match`.
    #[allow(clippy::too_many_arguments)]
    pub fn record_run(
        &self,
        check_id: i64,
        ran_hash: &str,
        started_at: DateTime<Utc>,
        output: RunOutput,
        matched: bool,
        notified: bool,
        last_match: Option<bool>,
    ) -> Result<bool> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let mut c = load_check(tx, check_id)?;
            let counts = checks_held(tx, &load(tx, c.task_id)?)?.is_none();
            cdb::insert_run(
                tx,
                &CheckRun {
                    id: 0,
                    check_id,
                    started_at,
                    ended_at: now,
                    output,
                    matched,
                    notified: notified && counts,
                },
            )?;
            if counts && last_match.is_some() && c.current_hash() == ran_hash {
                c.last_match = last_match;
                cdb::update_check(tx, &c)?;
            }
            Ok(counts)
        })
    }

    /// The app's `on_match_complete` after done check `check_id` ran
    /// definition `ran_hash` and matched: the task becomes done (by the app,
    /// logged as `check_completed` naming the check), its blockers are
    /// re-evaluated and a notice is queued. `None` when the check was edited
    /// or replaced since it ran, isn't a runnable completing done check, the
    /// task is already finished, or it is held (blocked or awaiting review).
    pub fn complete_on_match(&self, check_id: i64, ran_hash: &str) -> Result<Option<Task>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let Some(c) = cdb::get_check(tx, check_id)? else {
                return Ok(None);
            };
            let completes = c.role == CheckRole::Done
                && c.def.notify_mode == NotifyMode::OnMatchComplete
                && c.current_hash() == ran_hash
                && c.is_runnable()
                && c.stopped_reason.is_none();
            if !completes {
                return Ok(None);
            }
            let before = load(tx, c.task_id)?;
            if matches!(before.status, Status::Done | Status::Cancelled)
                || checks_held(tx, &before)?.is_some()
            {
                return Ok(None);
            }
            let mut t = before.clone();
            t.status = Status::Done;
            t.claim = None;
            t.updated_at = now;
            db::update_task(tx, &t)?;
            let mut after = json(&t)?;
            if let Some(obj) = after.as_object_mut() {
                obj.insert("check_id".into(), c.id.into());
            }
            db::insert_activity(
                tx,
                &ActivityEntry {
                    id: 0,
                    task_id: Some(t.id),
                    actor: Actor::System,
                    action: "check_completed".into(),
                    before: Some(json(&before)?),
                    after: Some(after),
                    at: now,
                },
            )?;
            lifecycle::on_status_change(tx, &before, &t, now)?;
            sync_check_pause(tx, &Actor::System, &t, now)?;
            let t = handoff::disarm_time_on_finish(tx, &Actor::System, t, now)?;
            crate::store::lifecycle::push_notice(
                tx,
                t.id,
                crate::notify::NotifyKind::DoneByCheck,
                &format!("#{} done (check matched)", t.id),
                now,
            )?;
            Ok(Some(t))
        })
    }

    /// Ids of open or in-progress tasks whose one-shot reminder is due.
    pub fn due_reminders(&self) -> Result<Vec<i64>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let filter = TaskFilter {
                status: Some(vec![
                    Status::Open,
                    Status::InProgress,
                    Status::AwaitingReview,
                ]),
                ..Default::default()
            };
            Ok(db::list_tasks(tx, &filter)?
                .into_iter()
                .filter(|t| t.remind_at.is_some_and(|r| r <= now))
                .map(|t| t.id)
                .collect())
        })
    }

    /// Tasks that just became due (each due date is returned once, so a task
    /// with both a ready and a done check still gives one). Every approved,
    /// unstopped check of the task stops here; the bool is true when any of
    /// those with a command never matched (a plain reminder check, or a
    /// hand-off waiting on blockers, has nothing to match).
    pub fn take_due_notifications(&self) -> Result<Vec<(Task, bool)>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let tasks = db::take_due_unnotified(tx, &now)?;
            let mut out = Vec::with_capacity(tasks.len());
            // Like reminders, the alert goes in the task's history, by the app.
            for t in tasks {
                log(tx, &Actor::System, t.id, "due_notified", None, None, now)?;
                let mut never_matched = false;
                for c in cdb::get_checks_for_task(tx, t.id)? {
                    if c.approval != ApprovalState::Approved || c.stopped_reason.is_some() {
                        continue;
                    }
                    log_check(
                        tx,
                        &Actor::System,
                        t.id,
                        "check_stopped_due",
                        Some(&c),
                        None,
                        now,
                    )?;
                    never_matched |= c.def.command.is_some() && c.last_match != Some(true);
                }
                out.push((t, never_matched));
            }
            Ok(out)
        })
    }

    /// Agent proposals waiting for approval that haven't been announced yet,
    /// with their task (each pending definition is returned once).
    pub fn take_approval_notifications(&self) -> Result<Vec<(Task, Check)>> {
        self.store.tx(|tx| {
            cdb::take_pending_unnotified(tx)?
                .into_iter()
                .map(|c| Ok((load(tx, c.task_id)?, c)))
                .collect()
        })
    }

    /// Clears a due reminder and returns the task, or `None` if it is no
    /// longer due. The activity entry is logged
    /// as `Actor::System` (the app itself, not the user). Open proposals that
    /// don't propose a reminder follow the cleared value, so they don't go stale.
    pub fn fire_reminder(&self, task_id: i64) -> Result<Option<Task>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let Some(before) = db::get_task(tx, task_id)? else {
                return Ok(None);
            };
            let live = matches!(
                before.status,
                Status::Open | Status::InProgress | Status::AwaitingReview
            );
            if !live || !before.remind_at.is_some_and(|r| r <= now) {
                return Ok(None);
            }
            let mut t = before.clone();
            t.remind_at = None;
            t.updated_at = now;
            db::update_task(tx, &t)?;
            proposals::follow_fired_reminder(tx, &before, &t)?;
            log(
                tx,
                &Actor::System,
                task_id,
                "reminder_fired",
                Some(&before),
                Some(&t),
                now,
            )?;
            Ok(Some(t))
        })
    }

    /// Returns tasks whose claim lease has lapsed to `Open`; returns how many.
    pub fn expire_claims(&self) -> Result<usize> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let mut n = 0;
            for before in db::list_tasks(tx, &TaskFilter::default())? {
                let Some(c) = &before.claim else { continue };
                if c.lease_expires_at > now {
                    continue;
                }
                let holder = Actor::Agent(c.agent.clone());
                let mut t = before.clone();
                t.claim = None;
                if t.status == Status::InProgress {
                    t.status = Status::Open;
                }
                t.updated_at = now;
                db::update_task(tx, &t)?;
                log(
                    tx,
                    &holder,
                    t.id,
                    "claim_expired",
                    Some(&before),
                    Some(&t),
                    now,
                )?;
                n += 1;
            }
            Ok(n)
        })
    }
}

/// `Service::update_task` inside the caller's transaction.
fn update_in_tx(
    tx: &Transaction,
    actor: &Actor,
    id: i64,
    patch: TaskPatch,
    now: DateTime<Utc>,
    owner: Option<&str>,
) -> Result<Task> {
    if matches!(&patch.title, Some(t) if t.trim().is_empty()) {
        return Err(Error::Invalid("title must not be empty".into()));
    }
    let TaskPatch {
        title,
        notes,
        due_at,
        remind_at,
        project,
        tags,
        agent_policy,
        source,
        status,
        pr_url,
        review_required,
        ticket,
        branch,
        out_of_scope,
    } = &patch;
    if title.is_none()
        && notes.is_none()
        && due_at.is_none()
        && remind_at.is_none()
        && project.is_none()
        && tags.is_none()
        && agent_policy.is_none()
        && source.is_none()
        && status.is_none()
        && pr_url.is_none()
        && review_required.is_none()
        && ticket.is_none()
        && branch.is_none()
        && out_of_scope.is_none()
    {
        return Err(Error::Invalid("empty patch".into()));
    }
    let before = load(tx, id)?;
    if matches!(actor, Actor::Agent(_)) && lifecycle::loosens(&before, &patch) {
        return Err(Error::Forbidden("ask the human in a comment".into()));
    }
    let mut actions = Vec::new();
    if patch.title.is_some() {
        actions.push(Action::Edit(EditField::Title));
    }
    if patch.notes.is_some() {
        actions.push(Action::Edit(EditField::Notes));
    }
    if patch.due_at.is_some() {
        actions.push(Action::Edit(EditField::DueAt));
    }
    if patch.remind_at.is_some() {
        actions.push(Action::Edit(EditField::RemindAt));
    }
    if patch.project.is_some() {
        actions.push(Action::Edit(EditField::Project));
    }
    if patch.tags.is_some() {
        actions.push(Action::Edit(EditField::Tags));
    }
    if let Some(p) = patch.agent_policy {
        actions.push(Action::SetPolicy(p));
    }
    if patch.source.is_some() {
        actions.push(Action::AddSource);
    }
    if patch.pr_url.is_some() {
        actions.push(Action::Edit(EditField::PrUrl));
    }
    if patch.review_required.is_some() {
        actions.push(Action::Edit(EditField::ReviewRequired));
    }
    if patch.ticket.is_some() {
        actions.push(Action::Edit(EditField::Ticket));
    }
    if patch.branch.is_some() {
        actions.push(Action::Edit(EditField::Branch));
    }
    if patch.out_of_scope.is_some() {
        actions.push(Action::Edit(EditField::OutOfScope));
    }
    // Authorize everything before writing anything.
    for a in &actions {
        authorize(actor, Some(&before), a, now)?;
    }
    if let Some(to) = patch.status {
        authorize_status(actor, &before, to, now)?;
    }
    if let Some(after) = patch.due_at {
        let has_check = !cdb::get_checks_for_task(tx, id)?.is_empty();
        authorize_due_change(actor, has_check, before.due_at, after)?;
    }
    let holds = holds_claim(actor, &before, now);
    let patch_status_set = patch.status.is_some();
    let mut t = before.clone();
    let follow = fields::apply_patch(tx, actor, &before, &mut t, &patch, owner)?;
    if let Some(v) = patch.title {
        t.title = v.trim().to_string();
    }
    if let Some(v) = patch.notes {
        t.notes = v;
    }
    if let Some(v) = patch.due_at {
        t.due_at = v;
    }
    if let Some(v) = patch.remind_at {
        t.remind_at = v;
    }
    if let Some(v) = patch.project {
        t.project = v;
    }
    if let Some(v) = patch.tags {
        t.tags = v;
    }
    if let Some(v) = patch.agent_policy {
        t.agent_policy = v;
    }
    if let Some(v) = patch.source {
        t.source = Some(v);
        projects::autofill_project(tx, &mut t)?;
    }
    if let Some(v) = patch.pr_url {
        if v != before.pr_url {
            t.pr_url = v;
            lifecycle::on_link_change(tx, actor, &mut t, now)?;
        }
    }
    if let Some(v) = patch.review_required {
        t.review_required = v;
    }
    if let Some(v) = patch.status {
        t.status = v;
        if matches!(
            v,
            Status::Open | Status::Done | Status::Cancelled | Status::AwaitingReview
        ) {
            t.claim = None;
        }
    }
    // A human-only task can't stay claimed by an agent: no agent could
    // release or complete it, so it would be stuck until the lease ran out.
    if t.agent_policy == AgentPolicy::HumanOnly && t.claim.is_some() {
        t.claim = None;
        if t.status == Status::InProgress {
            t.status = Status::Open;
        }
    } else if holds {
        renew(&mut t, now);
    }
    t.updated_at = now;
    log(tx, actor, id, "updated", Some(&before), Some(&t), now)?;
    if follow {
        fields::follow_rules(tx, &mut t, owner, now)?;
    }
    fields::reclaim_on_reopen(tx, &before, &mut t, now)?;
    db::update_task(tx, &t)?;
    lifecycle::on_status_change(tx, &before, &t, now)?;
    if t.status == Status::AwaitingReview && before.status != Status::AwaitingReview {
        lifecycle::enter_review(tx, actor, &before, &mut t, now)?;
    } else if t.status == Status::AwaitingReview && t.pr_url != before.pr_url {
        // A PR linked while in review may already be known merged; the
        // poller never re-checks that, so settle from the cache now. A
        // cached closed state waits for the re-poll the new link asked for.
        lifecycle::settle_review(tx, &mut t, false, now)?;
    }
    // Proposals only live on human-only tasks that aren't cancelled.
    if t.status == Status::Cancelled && before.status != Status::Cancelled {
        proposals::close_open_proposals(tx, id, "task_cancelled", actor, now)?;
    } else if t.agent_policy == AgentPolicy::AgentOk
        && before.agent_policy == AgentPolicy::HumanOnly
    {
        proposals::close_open_proposals(tx, id, "task_agent_ok", actor, now)?;
    }
    if patch_status_set {
        sync_check_pause(tx, actor, &t, now)?;
        return handoff::disarm_time_on_finish(tx, actor, t, now);
    }
    Ok(t)
}

/// Inserts a new task and logs `created`; agents always get `HumanOnly`.
fn insert_new_task(
    tx: &Transaction,
    actor: &Actor,
    input: NewTask,
    now: DateTime<Utc>,
    owner: Option<&str>,
) -> Result<Task> {
    let t = build_new_task(tx, actor, input, now, owner)?;
    write_new_task(tx, actor, t, now, owner)
}

/// The task row `insert_new_task` would write (validated, project
/// autofilled, review defaulted), without writing anything.
fn build_new_task(
    tx: &Transaction,
    actor: &Actor,
    input: NewTask,
    now: DateTime<Utc>,
    owner: Option<&str>,
) -> Result<Task> {
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(Error::Invalid("title must not be empty".into()));
    }
    // Checked again here: the holder can have changed since `prepare_new`.
    let ticket = fields::ticket_input(input.ticket.as_deref())?;
    let branch = fields::branch_input(input.branch.as_deref());
    if let Some(b) = &branch {
        fields::check_written(actor, b, owner, ticket.as_deref())?;
        fields::check_holder(tx, b, 0)?;
    }
    let policy = match actor {
        Actor::Human => input.agent_policy.unwrap_or(AgentPolicy::HumanOnly),
        Actor::Agent(_) | Actor::System => AgentPolicy::HumanOnly,
    };
    let mut t = Task {
        id: 0,
        title,
        notes: input.notes,
        status: Status::Open,
        agent_policy: policy,
        due_at: input.due_at,
        remind_at: input.remind_at,
        project: input.project,
        tags: input.tags,
        created_by: actor.clone(),
        source: input.source,
        claim: None,
        handoff: crate::model::HandoffInfo::default(),
        pr_url: None,
        review_required: false,
        pr_linked_at: None,
        pr_linked_by: None,
        ticket,
        branch,
        branch_generated: false,
        out_of_scope: input.out_of_scope,
        created_at: now,
        updated_at: now,
    };
    projects::autofill_project(tx, &mut t)?;
    let project_default = projects::project_for_task(tx, &t)?.is_some_and(|p| p.review_agent_work);
    t.review_required = match (actor, input.review_required) {
        (Actor::Human, Some(v)) => v,
        // Agents can only turn review on.
        (_, Some(v)) => v || project_default,
        (_, None) => project_default,
    };
    Ok(t)
}

/// Writes a task from `build_new_task`, generates its branch and logs `created`.
fn write_new_task(
    tx: &Transaction,
    actor: &Actor,
    mut t: Task,
    now: DateTime<Utc>,
    owner: Option<&str>,
) -> Result<Task> {
    t.id = db::insert_task(tx, &t)?;
    // The id-dependent fallbacks (`task-<id>`, `-<id>`) need the id.
    if let (None, Some(owner)) = (&t.branch, owner) {
        ensure_branch(tx, &mut t, owner)?;
        db::update_task(tx, &t)?;
    }
    log(tx, actor, t.id, "created", None, Some(&t), now)?;
    Ok(t)
}

/// Why the task's checks are paused, `None` when they aren't: while the
/// task is held (blocked or awaiting review) both its ready and done checks
/// are not due and don't run, and `next_run_at` stays put, so the first
/// tick after the hold lifts runs them once to catch up. A paused check is
/// still approved: this changes nothing about approval.
fn checks_held(tx: &Transaction, t: &Task) -> Result<Option<String>> {
    Ok(lifecycle::hold(tx, t)?.map(|h| {
        let why = match h {
            lifecycle::Hold::Blocked => "blocked",
            lifecycle::Hold::AwaitingReview => "awaiting review",
        };
        format!("#{} is {why}; its checks are paused", t.id)
    }))
}

/// A command-less hand-off waits for blockers, so the task must have one
/// when it is set or approved.
fn ensure_something_to_wait_for(tx: &Transaction, task_id: i64, def: &CheckDef) -> Result<()> {
    if def.hands_off_when_unblocked()
        && crate::store::lifecycle::list_blockers(tx, task_id)?.is_empty()
    {
        return Err(Error::Invalid(
            "nothing to wait for, use Hand off now".into(),
        ));
    }
    Ok(())
}

/// Creates or replaces the task's check of `role` inside `tx`; the caller
/// validated `def` for `role`.
fn put_check(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    role: CheckRole,
    def: CheckDef,
    now: DateTime<Utc>,
) -> Result<Check> {
    let task = load(tx, task_id)?;
    authorize(actor, Some(&task), &Action::ProposeCheck, now)?;
    ensure_something_to_wait_for(tx, task_id, &def)?;
    let trusted = matches!(actor, Actor::Human);
    if trusted {
        handoff::check_handoff_arm(tx, &task, &def)?;
    } else {
        handoff::check_handoff_def(tx, &task, &def)?;
    }
    let existing = cdb::get_check_for_task(tx, task_id, role)?;
    let (approval, approved_hash, approved_at) = if trusted {
        (ApprovalState::Approved, Some(def_hash(&def)), Some(now))
    } else {
        (ApprovalState::Pending, None, None)
    };
    let mut c = Check {
        id: existing.as_ref().map_or(0, |e| e.id),
        task_id,
        role,
        next_run_at: def.first_run(now),
        def,
        approval,
        approved_hash,
        approved_at,
        // A human edit approves the check but keeps who proposed it.
        proposed_by: match (&existing, trusted) {
            (Some(e), true) => e.proposed_by.clone(),
            _ => actor.clone(),
        },
        paused: matches!(task.status, Status::Done | Status::Cancelled),
        last_match: None,
        // A human edit re-arms a stopped check; an agent's proposal
        // (pending anyway) leaves the stop in place. A new check starts clear.
        stopped_reason: match (&existing, trusted) {
            (Some(e), false) => e.stopped_reason,
            _ => None,
        },
        run_requested: false,
    };
    if existing.is_some() {
        cdb::update_check(tx, &c)?;
    } else {
        c.id = cdb::insert_check(tx, &c)?;
    }
    let action = if trusted {
        "check_set"
    } else {
        "check_proposed"
    };
    log_check(tx, actor, task_id, action, existing.as_ref(), Some(&c), now)?;
    if holds_claim(actor, &task, now) {
        let mut t = task.clone();
        renew(&mut t, now);
        t.updated_at = now;
        db::update_task(tx, &t)?;
    }
    Ok(c)
}
