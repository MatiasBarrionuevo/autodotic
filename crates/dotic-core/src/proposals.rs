//! Edit proposals: an agent's edits to a human-only task, held for human approval.
//! This module is the pure model and merge/staleness rules; it does no I/O.

use crate::model::{Status, Task};
use crate::service::TaskPatch;
use crate::{Error, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Open,
    Approved,
    Rejected,
    Withdrawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalField {
    Title,
    Notes,
    DueAt,
    RemindAt,
    Project,
    Tags,
    Status,
    PrUrl,
    /// Only ever proposed as `false` (turning review on applies directly).
    ReviewRequired,
    Ticket,
    Branch,
    OutOfScope,
    /// Blocker refs (`"#30"` or a canonical PR URL) to remove. Not part of
    /// the task snapshot: it has no base, and goes stale only when a ref is
    /// no longer a blocker (checked by the service, not by `stale_fields`).
    BlockersRemoved,
}

impl ProposalField {
    /// The fields snapshotted on the task; `BlockersRemoved` is not one.
    pub const ALL: [ProposalField; 12] = [
        ProposalField::Title,
        ProposalField::Notes,
        ProposalField::DueAt,
        ProposalField::RemindAt,
        ProposalField::Project,
        ProposalField::Tags,
        ProposalField::Status,
        ProposalField::PrUrl,
        ProposalField::ReviewRequired,
        ProposalField::Ticket,
        ProposalField::Branch,
        ProposalField::OutOfScope,
    ];

    /// The field's wire name (`due_at`, ...).
    pub fn name(self) -> &'static str {
        match self {
            ProposalField::Title => "title",
            ProposalField::Notes => "notes",
            ProposalField::DueAt => "due_at",
            ProposalField::RemindAt => "remind_at",
            ProposalField::Project => "project",
            ProposalField::Tags => "tags",
            ProposalField::Status => "status",
            ProposalField::PrUrl => "pr_url",
            ProposalField::ReviewRequired => "review_required",
            ProposalField::Ticket => "ticket",
            ProposalField::Branch => "branch",
            ProposalField::OutOfScope => "out_of_scope",
            ProposalField::BlockersRemoved => "blockers_removed",
        }
    }
}

/// The fields of a task an agent may propose changes to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposableFields {
    pub title: String,
    pub notes: String,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_at: Option<DateTime<Utc>>,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub status: Status,
    /// Absent in proposals stored before the field existed.
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub review_required: bool,
    /// Absent in proposals stored before the field existed.
    #[serde(default)]
    pub ticket: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub out_of_scope: String,
}

fn json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("proposable field serializes to JSON")
}

impl ProposableFields {
    pub fn of(t: &Task) -> Self {
        Self {
            title: t.title.clone(),
            notes: t.notes.clone(),
            due_at: t.due_at,
            remind_at: t.remind_at,
            project: t.project.clone(),
            tags: t.tags.clone(),
            status: t.status,
            pr_url: t.pr_url.clone(),
            review_required: t.review_required,
            ticket: t.ticket.clone(),
            branch: t.branch.clone(),
            out_of_scope: t.out_of_scope.clone(),
        }
    }

    /// Sets field `f` to `from`'s value.
    pub fn copy_field(&mut self, from: &Self, f: ProposalField) {
        match f {
            ProposalField::Title => self.title = from.title.clone(),
            ProposalField::Notes => self.notes = from.notes.clone(),
            ProposalField::DueAt => self.due_at = from.due_at,
            ProposalField::RemindAt => self.remind_at = from.remind_at,
            ProposalField::Project => self.project = from.project.clone(),
            ProposalField::Tags => self.tags = from.tags.clone(),
            ProposalField::Status => self.status = from.status,
            ProposalField::PrUrl => self.pr_url = from.pr_url.clone(),
            ProposalField::ReviewRequired => self.review_required = from.review_required,
            ProposalField::Ticket => self.ticket = from.ticket.clone(),
            ProposalField::Branch => self.branch = from.branch.clone(),
            ProposalField::OutOfScope => self.out_of_scope = from.out_of_scope.clone(),
            ProposalField::BlockersRemoved => {}
        }
    }

    pub fn get(&self, f: ProposalField) -> Value {
        match f {
            ProposalField::Title => json(&self.title),
            ProposalField::Notes => json(&self.notes),
            ProposalField::DueAt => json(&self.due_at),
            ProposalField::RemindAt => json(&self.remind_at),
            ProposalField::Project => json(&self.project),
            ProposalField::Tags => json(&self.tags),
            ProposalField::Status => json(&self.status),
            ProposalField::PrUrl => json(&self.pr_url),
            ProposalField::ReviewRequired => json(&self.review_required),
            ProposalField::Ticket => json(&self.ticket),
            ProposalField::Branch => json(&self.branch),
            ProposalField::OutOfScope => json(&self.out_of_scope),
            ProposalField::BlockersRemoved => Value::Null,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    pub base: Value,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: i64,
    pub task_id: i64,
    pub agent: String,
    pub changes: BTreeMap<ProposalField, FieldChange>,
    pub base_snapshot: ProposableFields,
    pub version: i64,
    pub state: ProposalState,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub decided_at: Option<DateTime<Utc>>,
    pub notified: bool,
}

/// The proposable fields set in `patch`; `source` and `agent_policy` are ignored.
pub fn requested_changes(patch: &TaskPatch) -> BTreeMap<ProposalField, Value> {
    let mut m = BTreeMap::new();
    if let Some(v) = &patch.title {
        m.insert(ProposalField::Title, json(v));
    }
    if let Some(v) = &patch.notes {
        m.insert(ProposalField::Notes, json(v));
    }
    if let Some(v) = &patch.due_at {
        m.insert(ProposalField::DueAt, json(v));
    }
    if let Some(v) = &patch.remind_at {
        m.insert(ProposalField::RemindAt, json(v));
    }
    if let Some(v) = &patch.project {
        m.insert(ProposalField::Project, json(v));
    }
    if let Some(v) = &patch.tags {
        m.insert(ProposalField::Tags, json(v));
    }
    if let Some(v) = &patch.status {
        m.insert(ProposalField::Status, json(v));
    }
    if let Some(v) = &patch.pr_url {
        m.insert(ProposalField::PrUrl, json(v));
    }
    if let Some(v) = &patch.review_required {
        m.insert(ProposalField::ReviewRequired, json(v));
    }
    if let Some(v) = &patch.ticket {
        m.insert(ProposalField::Ticket, json(v));
    }
    if let Some(v) = &patch.branch {
        m.insert(ProposalField::Branch, json(v));
    }
    if let Some(v) = &patch.out_of_scope {
        m.insert(ProposalField::OutOfScope, json(v));
    }
    m
}

/// A request that sets only `blockers_removed` to `refs`.
pub fn requested_changes_blockers(refs: Vec<String>) -> BTreeMap<ProposalField, Value> {
    BTreeMap::from([(ProposalField::BlockersRemoved, json(&refs))])
}

/// Fields whose current value differs from the proposal's base snapshot.
pub fn stale_fields(p: &Proposal, current: &ProposableFields) -> Vec<ProposalField> {
    ProposalField::ALL
        .into_iter()
        .filter(|&f| current.get(f) != p.base_snapshot.get(f))
        .collect()
}

/// Fold `req` into `p`. The caller sets timestamps. `version` is bumped only
/// when `changes` or `base_snapshot` actually changed.
///
/// On a stale proposal every field rebases to `current` (snapshot, and `base`
/// if held), except a stale field the proposal holds that `req` doesn't touch:
/// it keeps its old base and snapshot value, so it stays stale.
pub fn merge(p: &mut Proposal, current: &ProposableFields, req: BTreeMap<ProposalField, Value>) {
    let before = (p.changes.clone(), p.base_snapshot.clone());
    let stale = stale_fields(p, current);
    for f in stale {
        if p.changes.contains_key(&f) && !req.contains_key(&f) {
            continue;
        }
        p.base_snapshot.copy_field(current, f);
        if let Some(c) = p.changes.get_mut(&f) {
            c.base = current.get(f);
        }
    }
    for (f, value) in req {
        match p.changes.get_mut(&f) {
            Some(c) => c.value = value,
            None => {
                p.changes.insert(
                    f,
                    FieldChange {
                        base: current.get(f),
                        value,
                    },
                );
            }
        }
    }
    p.changes.retain(|_, c| c.value != c.base);
    if (&p.changes, &p.base_snapshot) != (&before.0, &before.1) {
        p.version += 1;
    }
}

/// The proposal's values as a patch. Fails closed: a value that no longer
/// deserializes into its field's type (corrupted data) is an error, never
/// silently skipped.
pub fn to_patch(p: &Proposal) -> Result<TaskPatch> {
    fn val<T: serde::de::DeserializeOwned>(p: &Proposal, f: ProposalField) -> Result<Option<T>> {
        p.changes
            .get(&f)
            .map(|c| {
                serde_json::from_value(c.value.clone()).map_err(|e| {
                    Error::Invalid(format!(
                        "proposal #{} has an invalid value for {}: {e}",
                        p.id,
                        f.name()
                    ))
                })
            })
            .transpose()
    }
    Ok(TaskPatch {
        title: val(p, ProposalField::Title)?,
        notes: val(p, ProposalField::Notes)?,
        due_at: val(p, ProposalField::DueAt)?,
        remind_at: val(p, ProposalField::RemindAt)?,
        project: val(p, ProposalField::Project)?,
        tags: val(p, ProposalField::Tags)?,
        status: val(p, ProposalField::Status)?,
        pr_url: val(p, ProposalField::PrUrl)?,
        review_required: val(p, ProposalField::ReviewRequired)?,
        ticket: val(p, ProposalField::Ticket)?,
        branch: val(p, ProposalField::Branch)?,
        out_of_scope: val(p, ProposalField::OutOfScope)?,
        ..Default::default()
    })
}

/// The refs the proposal removes from the task's blockers (empty if none).
pub fn blockers_removed(p: &Proposal) -> Result<Vec<String>> {
    p.changes
        .get(&ProposalField::BlockersRemoved)
        .map(|c| {
            serde_json::from_value(c.value.clone()).map_err(|e| {
                Error::Invalid(format!(
                    "proposal #{} has an invalid value for blockers_removed: {e}",
                    p.id
                ))
            })
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

/// True when both proposals propose the same values per field (bases ignored).
pub fn same_values(a: &Proposal, b: &Proposal) -> bool {
    a.changes.len() == b.changes.len()
        && a.changes
            .iter()
            .all(|(f, c)| b.changes.get(f).is_some_and(|d| d.value == c.value))
}
