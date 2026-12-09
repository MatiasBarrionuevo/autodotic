//! Pure permission rules: what an actor may do to a task.

use crate::{Actor, AgentPolicy, Error, Status, Task};
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditField {
    Title,
    Notes,
    DueAt,
    RemindAt,
    Project,
    Tags,
    Status,
    PrUrl,
    /// Turning review on. Turning it off is a loosening: the service makes
    /// it a proposal (human-only) or refuses it (agent-ok).
    ReviewRequired,
    Ticket,
    Branch,
    OutOfScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Read,
    Comment,
    AddSource,
    Claim,
    Release,
    Complete,
    Edit(EditField),
    SetPolicy(AgentPolicy),
    Cancel,
    Delete,
    ProposeCheck,
    ApproveCheck,
    DeleteCheck,
    ManageTokens,
    ManageLaunchers,
    ManageProjects,
    CancelHandoff,
    AddBlocker,
    RemoveBlocker,
    /// Queue an edit on a human-only task for human approval.
    ProposeEdit,
    ApproveProposal,
    RejectProposal,
    WithdrawProposal,
}

fn forbidden(msg: impl Into<String>) -> Result<(), Error> {
    Err(Error::Forbidden(msg.into()))
}

/// Decide whether `actor` may perform `action`, optionally on `task`.
///
/// `task` may be `None` only for actions that do not target a task
/// (`ManageTokens`, `ManageLaunchers`, and `Read` for listing); other actions return
/// `Error::Invalid`. A claim is active while `lease_expires_at > now`.
pub fn authorize(
    actor: &Actor,
    task: Option<&Task>,
    action: &Action,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    let task = match (action, task) {
        (
            Action::ManageTokens | Action::ManageLaunchers | Action::ManageProjects | Action::Read,
            t,
        ) => t,
        (_, Some(t)) => Some(t),
        (a, None) => {
            return Err(Error::Invalid(format!("{a:?} requires a task")));
        }
    };

    let name = match actor {
        Actor::Human => return Ok(()),
        Actor::Agent(name) => name,
        Actor::System => return forbidden("the system actor cannot perform actions"),
    };

    match action {
        Action::Read
        | Action::Comment
        | Action::AddSource
        | Action::ProposeCheck
        | Action::CancelHandoff
        | Action::AddBlocker
        | Action::Edit(EditField::ReviewRequired)
        | Action::WithdrawProposal => Ok(()),
        // On a human-only task the service turns the removal into a proposal.
        Action::RemoveBlocker => {
            let t = task.expect("task presence checked above");
            if t.agent_policy == AgentPolicy::AgentOk {
                forbidden("ask the human in a comment")
            } else {
                Ok(())
            }
        }
        Action::SetPolicy(AgentPolicy::HumanOnly) => Ok(()),
        Action::SetPolicy(AgentPolicy::AgentOk) => {
            forbidden("agents cannot loosen a task's policy to agent-ok")
        }
        Action::Delete => forbidden("agents cannot delete tasks"),
        Action::Cancel => forbidden("agents cannot cancel tasks"),
        Action::ApproveCheck => forbidden("agents cannot approve checks"),
        Action::ApproveProposal | Action::RejectProposal => {
            forbidden("agents cannot approve proposals")
        }
        Action::ProposeEdit => {
            let t = task.expect("task presence checked above");
            if t.agent_policy == AgentPolicy::AgentOk {
                forbidden("task is agent-ok: claim it and edit directly")
            } else if t.status == Status::Cancelled {
                forbidden("task is cancelled")
            } else {
                Ok(())
            }
        }
        Action::DeleteCheck => forbidden("agents cannot delete checks"),
        Action::ManageTokens => forbidden("agents cannot manage tokens"),
        Action::ManageLaunchers => forbidden("agents cannot manage launchers"),
        Action::ManageProjects => forbidden("agents cannot manage projects"),
        Action::Claim => {
            let t = task.expect("task presence checked above");
            require_agent_ok(t)?;
            if t.status == Status::AwaitingReview {
                return forbidden("task is awaiting review; only the human can close or reopen it");
            }
            if !matches!(t.status, Status::Open | Status::InProgress) {
                return forbidden("task is already finished; only open tasks can be claimed");
            }
            match &t.claim {
                Some(c) if c.lease_expires_at > now && &c.agent != name => forbidden(format!(
                    "task is claimed by {} until {}",
                    c.agent,
                    c.lease_expires_at.to_rfc3339()
                )),
                _ => Ok(()),
            }
        }
        Action::Edit(EditField::Status) => {
            forbidden("agents change status only via claim, release or complete")
        }
        Action::Release | Action::Complete | Action::Edit(_) => {
            let t = task.expect("task presence checked above");
            require_agent_ok(t)?;
            match &t.claim {
                Some(c) if c.lease_expires_at > now && &c.agent == name => Ok(()),
                Some(c) if c.lease_expires_at > now => forbidden(format!(
                    "task is claimed by {} until {}",
                    c.agent,
                    c.lease_expires_at.to_rfc3339()
                )),
                _ => forbidden("you must hold an active claim on this task"),
            }
        }
    }
}

/// Whether `actor` may set `task`'s status to `to` with an edit. Agents may
/// move a claimed agent-ok task into review (like completing it), and send
/// an agent-ok task in review back to open; nothing else.
pub fn authorize_status(
    actor: &Actor,
    task: &Task,
    to: Status,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    if !matches!(actor, Actor::Agent(_)) || task.status == to {
        let action = match to {
            Status::Cancelled => Action::Cancel,
            _ => Action::Edit(EditField::Status),
        };
        return authorize(actor, Some(task), &action, now);
    }
    if task.status == Status::AwaitingReview {
        return match to {
            Status::Open => require_agent_ok(task),
            _ => forbidden("agents can only send a task in review back to open"),
        };
    }
    match to {
        Status::AwaitingReview => authorize(actor, Some(task), &Action::Complete, now),
        Status::Cancelled => authorize(actor, Some(task), &Action::Cancel, now),
        _ => authorize(actor, Some(task), &Action::Edit(EditField::Status), now),
    }
}

/// Agents may only move the due date earlier (never later, never clear it)
/// on a task that has a check, since the check stops at the due time.
pub fn authorize_due_change(
    actor: &Actor,
    has_check: bool,
    before: Option<DateTime<Utc>>,
    after: Option<DateTime<Utc>>,
) -> Result<(), Error> {
    if !matches!(actor, Actor::Agent(_)) || !has_check {
        return Ok(());
    }
    match after {
        Some(a) if before.is_none_or(|b| a <= b) => Ok(()),
        _ => forbidden("agents can only move the due date earlier on a task with a check"),
    }
}

fn require_agent_ok(t: &Task) -> Result<(), Error> {
    match t.agent_policy {
        AgentPolicy::AgentOk => Ok(()),
        AgentPolicy::HumanOnly => forbidden("task is human-only"),
    }
}
