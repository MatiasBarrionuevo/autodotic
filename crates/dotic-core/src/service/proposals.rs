//! Edit proposals: on a human-only task an agent's edits and completion are
//! queued for the human, who approves them (applied as the human) or rejects them.

use super::{lifecycle, load, update_in_tx, Service, TaskPatch};
use crate::error::error_text;
use crate::perms::{authorize, Action};
use crate::proposals::{
    blockers_removed, merge, requested_changes, same_values, stale_fields, to_patch,
    ProposableFields, Proposal, ProposalField, ProposalState,
};
use crate::store::checks as cdb;
use crate::store::proposals as pdb;
use crate::store::tasks as db;
use crate::{ActivityEntry, Actor, AgentPolicy, Error, Result, Status, Task};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;
use serde::Serialize;
use std::collections::BTreeMap;

/// A proposal with the task fields that changed under it (it can't be
/// approved while any did).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProposalView {
    #[serde(flatten)]
    pub proposal: Proposal,
    pub stale_fields: Vec<ProposalField>,
}

impl ProposalView {
    pub(super) fn new(proposal: Proposal, task: &Task) -> Self {
        let stale_fields = stale_fields(&proposal, &ProposableFields::of(task));
        ProposalView {
            proposal,
            stale_fields,
        }
    }
}

/// What an edit call did: changed the task, or queued a proposal.
#[derive(Debug, Clone)]
pub enum EditOutcome {
    Applied(Task),
    Proposed(ProposalView),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApproveAllResult {
    pub approved: Vec<i64>,
    /// Proposal id and why it wasn't approved.
    pub skipped: Vec<(i64, String)>,
}

fn log_proposal(
    tx: &Transaction,
    actor: &Actor,
    action: &str,
    before: Option<&Proposal>,
    after: &Proposal,
    at: DateTime<Utc>,
) -> Result<()> {
    let to_json = |p: &Proposal| {
        serde_json::to_value(p).map_err(|e| Error::Invalid(format!("bad json: {e}")))
    };
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(after.task_id),
            actor: actor.clone(),
            action: action.into(),
            before: before.map(to_json).transpose()?,
            after: Some(to_json(after)?),
            at,
        },
    )?;
    Ok(())
}

fn load_proposal(tx: &Transaction, id: i64) -> Result<Proposal> {
    pdb::get_proposal(tx, id)?.ok_or(Error::NotFound)
}

/// Moves an open proposal to a final state and logs `action`.
fn close(
    tx: &Transaction,
    actor: &Actor,
    mut p: Proposal,
    state: ProposalState,
    reason: Option<&str>,
    action: &str,
    now: DateTime<Utc>,
) -> Result<Proposal> {
    let before = p.clone();
    p.state = state;
    p.reason = reason.map(str::to_string);
    p.decided_at = Some(now);
    p.updated_at = now;
    pdb::update_proposal(tx, &p)?;
    log_proposal(tx, actor, action, Some(&before), &p, now)?;
    Ok(p)
}

/// Rejects every open proposal on the task with `reason` (the task left the
/// scope proposals live in: cancelled, or agent-ok).
pub(crate) fn close_open_proposals(
    tx: &Transaction,
    task_id: i64,
    reason: &str,
    actor: &Actor,
    now: DateTime<Utc>,
) -> Result<()> {
    for p in pdb::list_open_for_task(tx, task_id)? {
        close(
            tx,
            actor,
            p,
            ProposalState::Rejected,
            Some(reason),
            "proposal_rejected",
            now,
        )?;
    }
    Ok(())
}

/// After a reminder fired (remind_at cleared by the system, not the human),
/// moves the `remind_at` snapshot of open proposals that don't propose a
/// reminder along, so the firing alone doesn't make them stale. Proposals that
/// hold `remind_at` stay stale: the reminder they edit is gone. No version
/// bump: the proposed values are unchanged.
pub(crate) fn follow_fired_reminder(tx: &Transaction, before: &Task, after: &Task) -> Result<()> {
    for mut p in pdb::list_open_for_task(tx, after.id)? {
        if p.changes.contains_key(&ProposalField::RemindAt)
            || p.base_snapshot.remind_at != before.remind_at
        {
            continue;
        }
        p.base_snapshot.remind_at = after.remind_at;
        pdb::update_proposal(tx, &p)?;
    }
    Ok(())
}

/// For calls that don't target one task (and so can't go through `authorize`).
fn require_human(actor: &Actor) -> Result<()> {
    match actor {
        Actor::Human => Ok(()),
        Actor::Agent(_) => Err(Error::Forbidden("agents cannot approve proposals".into())),
        Actor::System => Err(Error::Forbidden(
            "the system actor cannot perform actions".into(),
        )),
    }
}

fn ensure_open(p: &Proposal) -> Result<()> {
    if p.state != ProposalState::Open {
        return Err(Error::Invalid(format!("proposal #{} is not open", p.id)));
    }
    Ok(())
}

fn field_names(fields: &[ProposalField]) -> String {
    fields
        .iter()
        .map(|f| f.name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Opens `agent`'s proposal on `task` with `req`, or merges `req` into the open
/// one. A merge that leaves nothing to change withdraws the proposal; a new
/// request that changes nothing stores nothing and returns the task as is.
pub(super) fn propose(
    tx: &Transaction,
    agent: &str,
    task: &Task,
    req: BTreeMap<ProposalField, serde_json::Value>,
    now: DateTime<Utc>,
) -> Result<EditOutcome> {
    let current = ProposableFields::of(task);
    let actor = Actor::Agent(agent.to_string());
    if let Some(mut p) = pdb::get_open(tx, task.id, agent)? {
        let before = p.clone();
        merge(&mut p, &current, req);
        if p.version == before.version {
            // Nothing changed (e.g. an identical retry): keep the version the
            // human may be looking at, and log nothing.
            return Ok(EditOutcome::Proposed(ProposalView::new(p, task)));
        }
        p.updated_at = now;
        let action = if p.changes.is_empty() {
            p.state = ProposalState::Withdrawn;
            p.decided_at = Some(now);
            "proposal_withdrawn"
        } else {
            "proposal_updated"
        };
        pdb::update_proposal(tx, &p)?;
        log_proposal(tx, &actor, action, Some(&before), &p, now)?;
        return Ok(EditOutcome::Proposed(ProposalView::new(p, task)));
    }
    let mut p = Proposal {
        id: 0,
        task_id: task.id,
        agent: agent.to_string(),
        changes: BTreeMap::new(),
        base_snapshot: current.clone(),
        version: 0,
        state: ProposalState::Open,
        reason: None,
        created_at: now,
        updated_at: now,
        decided_at: None,
        notified: false,
    };
    merge(&mut p, &current, req);
    if p.changes.is_empty() {
        return Ok(EditOutcome::Applied(task.clone()));
    }
    if let Some(last) = pdb::last_decided(tx, task.id, agent)? {
        if last.state == ProposalState::Rejected && last.reason.is_none() && same_values(&p, &last)
        {
            let at = last.decided_at.unwrap_or(last.updated_at).to_rfc3339();
            return Err(Error::Invalid(format!(
                "You proposed exactly this and it was rejected at {at}; add a comment instead."
            )));
        }
    }
    p.id = pdb::insert_proposal(tx, &p)?;
    log_proposal(tx, &actor, "proposal_opened", None, &p, now)?;
    Ok(EditOutcome::Proposed(ProposalView::new(p, task)))
}

impl Service {
    /// `update_task` for every caller, except that an agent's edits to a
    /// human-only task become (or merge into) its proposal. `source` and
    /// `agent_policy: HumanOnly` in the same patch still apply directly.
    /// Turning review on applies directly too; turning it off, and any
    /// `pr_url` change, is proposed.
    pub fn edit_task(&self, actor: &Actor, id: i64, patch: TaskPatch) -> Result<EditOutcome> {
        let mut patch = self.canonical_patch(id, patch)?;
        let owner = self.prepare_patch(id, &mut patch)?;
        let owner = owner.as_deref();
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, id)?;
            // Not proposable yet: refused rather than dropped or applied.
            let new_fields = patch.ticket.is_some()
                || patch.branch.is_some()
                || patch.out_of_scope.is_some();
            if new_fields
                && matches!(actor, Actor::Agent(_))
                && task.agent_policy == AgentPolicy::HumanOnly
            {
                return Err(Error::Forbidden(
                    "ticket, branch and out_of_scope can't be proposed on a human-only task yet; ask the human in a comment".into(),
                ));
            }
            let req = requested_changes(&patch);
            let name = match actor {
                Actor::Agent(name)
                    if task.agent_policy == AgentPolicy::HumanOnly && !req.is_empty() =>
                {
                    name
                }
                _ => {
                    return update_in_tx(tx, actor, id, patch, now, owner)
                        .map(EditOutcome::Applied)
                }
            };
            authorize(actor, Some(&task), &Action::ProposeEdit, now)?;
            if let Some(s) = patch.status {
                let reopen = s == Status::Open && task.status == Status::Done;
                let review = s == Status::AwaitingReview
                    && matches!(task.status, Status::Open | Status::InProgress);
                if !reopen && !review {
                    return Err(Error::Invalid(
                        "status can only be proposed as open on a done task, or awaiting_review on an open one".into(),
                    ));
                }
            }
            let title = match &patch.title {
                Some(t) if t.trim().is_empty() => {
                    return Err(Error::Invalid("title must not be empty".into()))
                }
                Some(t) => Some(t.trim().to_string()),
                None => None,
            };
            let review_on = patch.review_required.filter(|on| *on);
            let task = if patch.source.is_some()
                || patch.agent_policy.is_some()
                || review_on.is_some()
            {
                let direct = TaskPatch {
                    source: patch.source.clone(),
                    agent_policy: patch.agent_policy,
                    review_required: review_on,
                    ..Default::default()
                };
                update_in_tx(tx, actor, id, direct, now, owner)?
            } else {
                task
            };
            let review_required = patch.review_required.filter(|on| !*on);
            let req = requested_changes(&TaskPatch {
                title,
                review_required,
                ..patch
            });
            if req.is_empty() {
                return Ok(EditOutcome::Applied(task));
            }
            propose(tx, name, &task, req, now)
        })
    }

    /// Completes the task for `actor` through the same routing as
    /// [`Service::complete_or_review`]: an agent completing a human-only task
    /// proposes `status: done`, and an agent completing an agent-ok task that
    /// wants review (toggle on or a PR linked) sends it to Awaiting review.
    /// The task comes back as stored, so its status says where it went.
    pub fn complete_or_propose(&self, actor: &Actor, id: i64) -> Result<EditOutcome> {
        Ok(match self.complete_or_review(actor, id)? {
            super::CompleteOutcome::Done(t) | super::CompleteOutcome::AwaitingReview(t) => {
                EditOutcome::Applied(t)
            }
            super::CompleteOutcome::Proposed(v) => EditOutcome::Proposed(v),
        })
    }

    /// An agent completing a human-only task proposes `status: done`;
    /// `None` for everyone else.
    pub(super) fn propose_completion(&self, actor: &Actor, id: i64) -> Result<Option<EditOutcome>> {
        if let Actor::Agent(name) = actor {
            let now = self.clock.now();
            return self.store.tx(|tx| {
                let task = load(tx, id)?;
                if task.agent_policy != AgentPolicy::HumanOnly {
                    return Ok(None);
                }
                authorize(actor, Some(&task), &Action::ProposeEdit, now)?;
                if task.status == Status::Done {
                    return Err(Error::Invalid("task is already done".into()));
                }
                let req = requested_changes(&TaskPatch {
                    status: Some(Status::Done),
                    ..Default::default()
                });
                propose(tx, name, &task, req, now).map(Some)
            });
        }
        Ok(None)
    }

    /// Human only: applies the proposal the human reviewed (at `version`) as
    /// the human, with the usual update side effects.
    pub fn approve_proposal(&self, actor: &Actor, id: i64, version: i64) -> Result<Task> {
        self.approve_checked(actor, id, version)?
            .map_err(Error::Invalid)
    }

    /// `approve_proposal`, with "changed since you looked" refusals (version
    /// mismatch or stale) kept apart from other errors as `Ok(Err(message))`.
    /// Nothing is written on a refusal.
    fn approve_checked(
        &self,
        actor: &Actor,
        id: i64,
        version: i64,
    ) -> Result<std::result::Result<Task, String>> {
        let now = self.clock.now();
        let owner = self.branch_owner();
        self.store.tx(|tx| {
            let p = load_proposal(tx, id)?;
            let task = load(tx, p.task_id)?;
            authorize(actor, Some(&task), &Action::ApproveProposal, now)?;
            ensure_open(&p)?;
            // The close hooks should have closed it already; never apply on
            // top of a task an agent may now edit directly.
            if task.agent_policy != AgentPolicy::HumanOnly || task.status == Status::Cancelled {
                return Err(Error::Invalid(
                    "task is no longer human-only and open; this proposal can't be approved".into(),
                ));
            }
            if p.version != version {
                return Ok(Err("proposal changed since you looked".into()));
            }
            let stale = stale_fields(&p, &ProposableFields::of(&task));
            if !stale.is_empty() {
                return Ok(Err(format!(
                    "task changed since proposed: {}",
                    field_names(&stale)
                )));
            }
            let removals = blockers_removed(&p)?;
            if !removals.is_empty() {
                let refs = lifecycle::parse_refs(&removals)?;
                if !lifecycle::all_are_blockers(tx, task.id, &refs)? {
                    return Ok(Err(format!(
                        "task changed since proposed: {}",
                        ProposalField::BlockersRemoved.name()
                    )));
                }
                lifecycle::remove_in_tx(tx, &Actor::Human, task.id, &refs, now)?;
            }
            let patch = to_patch(&p)?;
            let t = if p
                .changes
                .keys()
                .all(|f| *f == ProposalField::BlockersRemoved)
            {
                load(tx, task.id)?
            } else {
                update_in_tx(tx, &Actor::Human, task.id, patch, now, owner.as_deref())?
            };
            close(
                tx,
                &Actor::Human,
                p,
                ProposalState::Approved,
                None,
                "proposal_approved",
                now,
            )?;
            Ok(Ok(t))
        })
    }

    /// Human only.
    pub fn reject_proposal(&self, actor: &Actor, id: i64) -> Result<Proposal> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let p = load_proposal(tx, id)?;
            let task = load(tx, p.task_id)?;
            authorize(actor, Some(&task), &Action::RejectProposal, now)?;
            ensure_open(&p)?;
            close(
                tx,
                actor,
                p,
                ProposalState::Rejected,
                None,
                "proposal_rejected",
                now,
            )
        })
    }

    /// Human only: approves each `(id, version)` in its own transaction; the
    /// ones that fail are skipped with the reason.
    pub fn approve_all(&self, actor: &Actor, items: &[(i64, i64)]) -> Result<ApproveAllResult> {
        require_human(actor)?;
        let mut out = ApproveAllResult::default();
        for &(id, version) in items {
            match self.approve_checked(actor, id, version) {
                Ok(Ok(_)) => out.approved.push(id),
                Ok(Err(_)) => out.skipped.push((id, "changed since you looked".into())),
                Err(e) => out.skipped.push((id, error_text(&e))),
            }
        }
        Ok(out)
    }

    /// The calling agent withdraws its open proposal on the task.
    pub fn withdraw_proposal(&self, actor: &Actor, task_id: i64) -> Result<Proposal> {
        let Actor::Agent(name) = actor else {
            return Err(Error::Invalid("only agents withdraw proposals".into()));
        };
        let now = self.clock.now();
        self.store.tx(|tx| {
            let task = load(tx, task_id)?;
            authorize(actor, Some(&task), &Action::WithdrawProposal, now)?;
            let p = pdb::get_open(tx, task_id, name)?.ok_or(Error::NotFound)?;
            close(
                tx,
                actor,
                p,
                ProposalState::Withdrawn,
                None,
                "proposal_withdrawn",
                now,
            )
        })
    }

    /// Human only: every open proposal, oldest first, with its task and
    /// whether the task has a check.
    pub fn list_open_proposals(&self, actor: &Actor) -> Result<Vec<(Task, ProposalView, bool)>> {
        require_human(actor)?;
        self.store.tx(|tx| {
            let with_checks = cdb::task_ids_with_checks(tx)?;
            pdb::list_open(tx)?
                .into_iter()
                .map(|p| {
                    let task = load(tx, p.task_id)?;
                    let has_check = with_checks.contains(&task.id);
                    Ok((task.clone(), ProposalView::new(p, &task), has_check))
                })
                .collect()
        })
    }

    /// Proposals opened since the last call, with their task (each proposal
    /// is announced once, however often it is merged into).
    pub fn take_proposal_notifications(&self) -> Result<Vec<(Task, Proposal)>> {
        self.store.tx(|tx| {
            pdb::take_open_unnotified(tx)?
                .into_iter()
                .map(|p| Ok((load(tx, p.task_id)?, p)))
                .collect()
        })
    }
}
