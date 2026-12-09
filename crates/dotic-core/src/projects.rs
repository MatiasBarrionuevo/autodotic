//! Projects and per-task git workspaces (worktrees). Types only.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const DEFAULT_SETUP_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub repo_path: Option<String>,
    pub base_branch: Option<String>,
    pub extra_dirs: Vec<String>,
    pub setup_command: Option<String>,
    pub setup_timeout_secs: u64,
    pub default_launcher_id: Option<i64>,
    #[serde(default)]
    pub review_agent_work: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorkspace {
    pub id: i64,
    pub task_id: i64,
    pub project_id: Option<i64>,
    pub repo_path: String,
    pub path: String,
    pub base_ref: String,
    pub setup_ok: bool,
    pub created_at: DateTime<Utc>,
    pub removed_at: Option<DateTime<Utc>>,
    pub keep_reason: Option<String>,
    /// The branch the worktree was made on, if it was created for one.
    #[serde(default)]
    pub branch: Option<String>,
}
