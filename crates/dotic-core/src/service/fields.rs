//! Ticket, branch and out_of_scope: the checks and generation that need the
//! store or the settings. The pure naming rules live in [`crate::branch`].
//!
//! A written branch is checked twice: before the transaction (pattern, holder,
//! then `git check-ref-format`, which shells out) and again inside it (pattern
//! and holder, which is what counts if another call raced this one).

use super::{load, log, workspaces::branch_locked, NewTask, Service, TaskPatch};
use crate::branch;
use crate::perms::{authorize, Action, EditField};
use crate::store::tasks as db;
use crate::store::workspaces as wdb;
use crate::{Actor, AgentPolicy, Error, Result, Status, Task, TaskFilter};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;
use std::sync::Arc;

/// Reads the configured branch owner (the prefix before `/`); `None` or an
/// invalid value means none is set.
pub type BranchOwner = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// `git check-ref-format --branch <name>`: `Some(ok)`, or `None` when git
/// couldn't run (the pattern alone decides then).
pub type RefCheck = Arc<dyn Fn(&str) -> Option<bool> + Send + Sync>;

pub(super) const LOCKED: &str =
    "the branch is in use by the task's workspace; remove the workspace first";
const NO_OWNER: &str = "Set your branch prefix in Settings first.";
/// Agents can't change Settings: they should leave the branch to the app.
const NO_OWNER_AGENT: &str = "omit branch; the human hasn't set a branch prefix yet";

/// A ticket as given: trimmed and upper-cased; empty means none.
pub(super) fn ticket_input(v: Option<&str>) -> Result<Option<String>> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => branch::normalize_ticket(s)
            .map(Some)
            .map_err(Error::Invalid),
    }
}

/// A written branch as given: trimmed; empty means none.
pub(super) fn branch_input(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The owner and pattern checks of a written branch, for `actor`.
pub(super) fn check_written(
    actor: &Actor,
    name: &str,
    owner: Option<&str>,
    ticket: Option<&str>,
) -> Result<()> {
    let Some(owner) = owner else {
        let msg = match actor {
            Actor::Agent(_) => NO_OWNER_AGENT,
            Actor::Human | Actor::System => NO_OWNER,
        };
        return Err(Error::Invalid(msg.into()));
    };
    branch::check_pattern(name, owner, ticket).map_err(Error::Invalid)
}

/// One task per branch (cancelled tasks don't count).
pub(super) fn check_holder(tx: &Transaction, name: &str, task_id: i64) -> Result<()> {
    match db::branch_holder(tx, name, task_id)? {
        Some(other) => Err(Error::Invalid(format!("#{other} already uses this branch"))),
        None => Ok(()),
    }
}

/// The ticket of a branch, upper-cased: `owner/PDS-1_slug` and
/// `owner/pds-1_slug` both give `PDS-1` (mixed case like `Pds-1` gives none).
fn ticket_part(name: &str) -> Option<String> {
    let (t, _) = name.split_once('/')?.1.split_once('_')?;
    branch::normalize_ticket(t)
        .ok()
        .filter(|n| n == t || n.to_ascii_lowercase() == t)
}

/// A generated branch no longer reflects the owner or the task's ticket, or
/// carries an upper-case ticket from before tickets were lowercased (unless
/// a workspace was made on it: the ref exists, and on macOS a lowercase name
/// would collide with it). The slug isn't compared: title edits never move a
/// branch.
fn stale_generated(
    tx: &Transaction,
    name: &str,
    owner: &str,
    ticket: Option<&str>,
    task_id: i64,
) -> Result<bool> {
    if !name.starts_with(&format!("{owner}/")) || ticket_part(name).as_deref() != ticket {
        return Ok(true);
    }
    let upper_ticket = ticket.is_some_and(|_| {
        name.split_once('/')
            .and_then(|(_, rest)| rest.split_once('_'))
            .is_some_and(|(t, _)| t != t.to_ascii_lowercase())
    });
    Ok(upper_ticket && !wdb::branch_recorded_for_task(tx, name, task_id)?)
}

/// Generates the branch when the task has none, and regenerates a generated
/// one whose owner or ticket part is stale. A written branch, and any branch
/// while the task has a live workspace, is left alone. A generated name
/// another task holds gets `-<id>`. Doesn't write the task.
pub(crate) fn ensure_branch(tx: &Transaction, t: &mut Task, owner: &str) -> Result<()> {
    match &t.branch {
        None => {}
        Some(b)
            if t.branch_generated && stale_generated(tx, b, owner, t.ticket.as_deref(), t.id)? => {}
        Some(_) => return Ok(()),
    }
    if branch_locked(tx, t.id)? {
        return Ok(());
    }
    generate_branch(tx, t, owner)
}

/// Sets a freshly generated branch (`-<id>` when another task holds it).
/// Doesn't check the lock or write the task.
pub(crate) fn generate_branch(tx: &Transaction, t: &mut Task, owner: &str) -> Result<()> {
    let name = branch::generate(owner, t.ticket.as_deref(), &t.title, t.id);
    t.branch = Some(free_generated(tx, name, t.id)?);
    t.branch_generated = true;
    Ok(())
}

/// A name for a generated branch that is free for task `id`: no other live
/// task holds it, and no workspace of another task (removed ones included)
/// was made on it, so a cancelled task that is reopened finds its branch
/// still its own (§6.4a). `name`, else `name-<id>`, else `name-<id>-2`,
/// `-3` and so on. All still match the pattern.
fn free_generated(tx: &Transaction, name: String, id: i64) -> Result<String> {
    let taken = |n: &str| -> Result<bool> {
        Ok(db::branch_holder(tx, n, id)?.is_some() || wdb::branch_recorded_for_other(tx, n, id)?)
    };
    if !taken(&name)? {
        return Ok(name);
    }
    let base = branch::with_suffix(&name, id);
    let mut candidate = base.clone();
    let mut n = 2;
    while taken(&candidate)? {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    Ok(candidate)
}

/// The task leaves Cancelled, so its branch counts again. If another task
/// took the branch meanwhile (or, for a generated one, another task's
/// workspace was made on it), a generated one moves to a free name
/// (`branch_set` by the app); a written one, or any branch while a live
/// workspace locks it, is refused. Doesn't write the task.
pub(super) fn reclaim_on_reopen(
    tx: &Transaction,
    before: &Task,
    t: &mut Task,
    now: DateTime<Utc>,
) -> Result<()> {
    if before.status != Status::Cancelled || t.status == Status::Cancelled {
        return Ok(());
    }
    let Some(b) = t.branch.clone() else {
        return Ok(());
    };
    let holder = db::branch_holder(tx, &b, t.id)?;
    if let Some(other) = holder {
        if !t.branch_generated || branch_locked(tx, t.id)? {
            return Err(Error::Invalid(format!(
                "#{other} already uses this branch; rename this task's branch before reopening it"
            )));
        }
    } else if !(t.branch_generated
        && !branch_locked(tx, t.id)?
        && wdb::branch_recorded_for_other(tx, &b, t.id)?)
    {
        // Free, or made only for this task: it keeps it. A generated one
        // that another task's workspace was made on moves, like the names
        // `free_generated` hands out.
        return Ok(());
    }
    let prev = t.clone();
    t.branch = Some(free_generated(tx, b, t.id)?);
    log(
        tx,
        &Actor::System,
        t.id,
        "branch_set",
        Some(&prev),
        Some(t),
        now,
    )
}

/// Applies a patch's ticket, branch and out_of_scope to `t`, a copy of
/// `before` (the caller applies the patch's other fields afterwards). A
/// branch change is refused while a live workspace locks it. Returns whether
/// the branch must follow the rules once every field is applied (a generated
/// branch whose ticket changed, or a cleared branch).
pub(super) fn apply_patch(
    tx: &Transaction,
    actor: &Actor,
    before: &Task,
    t: &mut Task,
    patch: &TaskPatch,
    owner: Option<&str>,
) -> Result<bool> {
    if let Some(v) = &patch.ticket {
        t.ticket = ticket_input(v.as_deref())?;
    }
    if let Some(v) = &patch.out_of_scope {
        t.out_of_scope = v.clone();
    }
    let mut cleared = false;
    if let Some(v) = &patch.branch {
        let b = branch_input(v.as_deref());
        if b != before.branch {
            if branch_locked(tx, t.id)? {
                return Err(Error::Invalid(LOCKED.into()));
            }
            if let Some(name) = &b {
                check_written(actor, name, owner, t.ticket.as_deref())?;
                check_holder(tx, name, t.id)?;
            }
            cleared = b.is_none();
            t.branch = b;
            t.branch_generated = false;
        }
    }
    Ok(cleared || (t.branch_generated && t.ticket != before.ticket))
}

/// Runs [`ensure_branch`] when an owner is set and logs `branch_set` by the
/// app when the branch changed. Doesn't write the task.
pub(super) fn follow_rules(
    tx: &Transaction,
    t: &mut Task,
    owner: Option<&str>,
    now: DateTime<Utc>,
) -> Result<()> {
    let Some(owner) = owner else { return Ok(()) };
    let before = t.clone();
    ensure_branch(tx, t, owner)?;
    if t.branch != before.branch {
        log(
            tx,
            &Actor::System,
            t.id,
            "branch_set",
            Some(&before),
            Some(t),
            now,
        )?;
    }
    Ok(())
}

impl Service {
    /// Where the branch owner comes from (the app's settings).
    pub fn with_branch_owner(mut self, owner: BranchOwner) -> Service {
        self.branch_owner = Some(owner);
        self
    }

    /// How to ask git whether a written branch name is valid.
    pub fn with_ref_check(mut self, check: RefCheck) -> Service {
        self.ref_check = Some(check);
        self
    }

    /// The configured branch owner, when it is set and valid.
    pub fn branch_owner(&self) -> Option<String> {
        self.branch_owner
            .as_ref()
            .and_then(|f| f())
            .filter(|o| branch::valid_owner(o))
    }

    /// git's verdict on a written branch; runs outside any transaction.
    fn ref_ok(&self, name: &str) -> Result<()> {
        match self.ref_check.as_ref().and_then(|f| f(name)) {
            Some(false) => Err(Error::Invalid(format!(
                "{name} is not a valid git branch name"
            ))),
            _ => Ok(()),
        }
    }

    /// Before the create transaction: normalizes the ticket and branch and
    /// checks a written branch (pattern, holder, then git). Returns the owner
    /// to create with.
    pub(super) fn prepare_new(&self, actor: &Actor, input: &mut NewTask) -> Result<Option<String>> {
        let owner = self.branch_owner();
        input.ticket = ticket_input(input.ticket.as_deref())?;
        input.branch = branch_input(input.branch.as_deref());
        if let Some(b) = &input.branch {
            check_written(actor, b, owner.as_deref(), input.ticket.as_deref())?;
            self.store.tx(|tx| check_holder(tx, b, 0))?;
            self.ref_ok(b)?;
        }
        Ok(owner)
    }

    /// Before the update transaction: authorizes the new fields for `actor`
    /// (so an unauthorized caller learns nothing and runs no git), then
    /// normalizes the ticket and branch and checks a newly written branch
    /// (pattern, holder, then git). Returns the owner to update with.
    pub(super) fn prepare_patch(
        &self,
        actor: &Actor,
        id: i64,
        patch: &mut TaskPatch,
    ) -> Result<Option<String>> {
        let owner = self.branch_owner();
        let mut actions = Vec::new();
        if patch.ticket.is_some() {
            actions.push(Action::Edit(EditField::Ticket));
        }
        if patch.branch.is_some() {
            actions.push(Action::Edit(EditField::Branch));
        }
        if patch.out_of_scope.is_some() {
            actions.push(Action::Edit(EditField::OutOfScope));
        }
        if actions.is_empty() {
            return Ok(owner);
        }
        let now = self.clock.now();
        let current = self.store.tx(|tx| load(tx, id))?;
        if matches!(actor, Actor::Agent(_)) && current.agent_policy == AgentPolicy::HumanOnly {
            // Proposed like notes; the human's approval re-runs the lock and
            // staleness checks and applies it as the human.
            authorize(actor, Some(&current), &Action::ProposeEdit, now)?;
        } else {
            for a in &actions {
                authorize(actor, Some(&current), a, now)?;
            }
        }
        if let Some(v) = &patch.ticket {
            patch.ticket = Some(ticket_input(v.as_deref())?);
        }
        if let Some(v) = &patch.branch {
            patch.branch = Some(branch_input(v.as_deref()));
        }
        if let Some(Some(b)) = &patch.branch {
            if current.branch.as_deref() != Some(b.as_str()) {
                let ticket = match &patch.ticket {
                    Some(t) => t.clone(),
                    None => current.ticket.clone(),
                };
                check_written(actor, b, owner.as_deref(), ticket.as_deref())?;
                self.store.tx(|tx| check_holder(tx, b, id))?;
                self.ref_ok(b)?;
            }
        }
        Ok(owner)
    }

    /// The owner setting changed: regenerates the generated branch of every
    /// open, in-progress or in-review task without a live workspace, logging
    /// `branch_set` by the app. Written branches stay. Returns how many changed.
    pub fn on_owner_changed(&self) -> Result<usize> {
        let Some(owner) = self.branch_owner() else {
            return Ok(0);
        };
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
            let mut n = 0;
            for before in db::list_tasks(tx, &filter)? {
                if !before.branch_generated || before.branch.is_none() {
                    continue;
                }
                let mut t = before.clone();
                ensure_branch(tx, &mut t, &owner)?;
                if t.branch == before.branch {
                    continue;
                }
                t.updated_at = now;
                db::update_task(tx, &t)?;
                log(
                    tx,
                    &Actor::System,
                    t.id,
                    "branch_set",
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
