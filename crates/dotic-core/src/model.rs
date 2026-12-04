use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    Human,
    Agent(String),
    /// The app itself (e.g. the scheduler firing a reminder). Never authorized
    /// to perform actions; it only appears in history.
    System,
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Actor::Human => f.write_str("human"),
            Actor::Agent(name) => f.write_str(name),
            Actor::System => f.write_str("system"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    InProgress,
    /// Work finished, waiting for a human to review it. Non-terminal.
    AwaitingReview,
    Done,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentPolicy {
    HumanOnly,
    AgentOk,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceContext {
    pub repo_path: Option<String>,
    pub branch: Option<String>,
    pub session_url: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub agent: String,
    pub claimed_at: DateTime<Utc>,
    pub lease_expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffState {
    #[default]
    None,
    Scheduled,
    Fired,
    Failed,
    Incomplete,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffInfo {
    pub at: Option<DateTime<Utc>>,
    pub launcher_id: Option<i64>,
    pub state: HandoffState,
    pub handed_off_at: Option<DateTime<Utc>>,
    /// Name of the project pinned when the hand-off was armed.
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub id: i64,
    pub title: String,
    pub notes: String,
    pub status: Status,
    pub agent_policy: AgentPolicy,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_at: Option<DateTime<Utc>>,
    pub project: Option<String>,
    pub tags: Vec<String>,
    pub created_by: Actor,
    pub source: Option<SourceContext>,
    pub claim: Option<Claim>,
    #[serde(default)]
    pub handoff: HandoffInfo,
    /// Canonical `https://github.com/<owner>/<repo>/pull/<n>`, if any.
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default)]
    pub review_required: bool,
    /// When `pr_url` was last set to a new value (`None` without a link).
    #[serde(default)]
    pub pr_linked_at: Option<DateTime<Utc>>,
    /// Who last set `pr_url` (`None` without a link).
    #[serde(default)]
    pub pr_linked_by: Option<Actor>,
    /// Issue-tracker key such as `ABC-123`.
    #[serde(default)]
    pub ticket: Option<String>,
    /// Git branch the task's work happens on.
    #[serde(default)]
    pub branch: Option<String>,
    /// Whether `branch` was derived from the task rather than written.
    #[serde(default)]
    pub branch_generated: bool,
    /// What the agent must not touch.
    #[serde(default)]
    pub out_of_scope: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: i64,
    pub task_id: i64,
    pub author: Actor,
    pub text: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub id: i64,
    pub task_id: Option<i64>,
    pub actor: Actor,
    pub action: String,
    pub before: Option<serde_json::Value>,
    pub after: Option<serde_json::Value>,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct TaskFilter {
    pub status: Option<Vec<Status>>,
    pub policy: Option<AgentPolicy>,
    pub project: Option<String>,
    pub claimed_by: Option<String>,
    pub due_before: Option<DateTime<Utc>>,
}

/// One row of the Activity list: a notification that was delivered or
/// (Quiet) only recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotificationRecord {
    pub id: i64,
    pub task_id: Option<i64>,
    pub kind: crate::notify::NotifyKind,
    pub level: crate::notify::Level,
    pub title: String,
    pub body: String,
    pub created_at: DateTime<Utc>,
    pub seen: bool,
}
