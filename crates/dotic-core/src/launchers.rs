//! Launchers: human-configured commands that hand a task to an agent.
//! Only `{id}` is substituted; no task text ever reaches the shell.

use crate::checks::RunOutput;
use crate::error::{Error, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const DEFAULT_LAUNCH_TIMEOUT_SECS: u64 = 1800;

/// Placeholder in the `code + tests` starter's allowed tools; the human must
/// replace it with the project's real test command before enabling.
pub const TEST_MARKER: &str = "<your test command>";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    pub id: i64,
    pub name: String,
    pub command: String,
    pub working_dir: Option<String>,
    pub timeout_secs: u64,
    pub is_default: bool,
    pub enabled: bool,
    /// `None` = General (usable by every task).
    pub project_id: Option<i64>,
    /// Refuse to launch a task whose project has no repo.
    pub needs_repo: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchTrigger {
    Manual,
    Time,
    CheckMatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchRun {
    pub id: i64,
    pub task_id: i64,
    pub launcher_id: Option<i64>,
    pub launcher_name: String,
    pub command: String,
    pub trigger: LaunchTrigger,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub output: Option<RunOutput>,
    pub interrupted: bool,
    /// Claude session id, set only when the command contains `{session_id}`.
    pub session_id: Option<String>,
    pub workspace_id: Option<i64>,
}

/// A launcher command must be non-empty and contain the `{id}` token.
pub fn validate_command(cmd: &str) -> Result<()> {
    if cmd.trim().is_empty() {
        return Err(Error::Invalid("launcher command is empty".into()));
    }
    if !cmd.contains("{id}") {
        return Err(Error::Invalid(
            "launcher command must contain the {id} placeholder".into(),
        ));
    }
    Ok(())
}

/// Replaces every exact `{id}` token with the decimal task id; nothing else.
pub fn expand_command(cmd: &str, task_id: i64) -> String {
    cmd.replace("{id}", &task_id.to_string())
}
