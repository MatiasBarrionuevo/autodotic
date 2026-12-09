//! Task lifecycle types: blockers, tracked pull requests, notices. Types only.

use crate::Actor;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    Task,
    Pr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocker {
    pub id: i64,
    pub task_id: i64,
    pub kind: BlockerKind,
    /// Set when `kind` is `Task`.
    pub blocker_task_id: Option<i64>,
    /// Canonical PR URL; set when `kind` is `Pr`.
    pub pr_url: Option<String>,
    pub added_by: Actor,
    pub added_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Unknown,
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub pr_url: String,
    pub state: PrState,
    pub is_draft: Option<bool>,
    pub merged_at: Option<DateTime<Utc>>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub error_notified: bool,
}

/// A one-shot message for the human, queued by a lifecycle transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleNotice {
    pub id: i64,
    pub task_id: i64,
    pub kind: crate::notify::NotifyKind,
    pub body: String,
    pub created_at: DateTime<Utc>,
}
