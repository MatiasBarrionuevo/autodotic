//! Launchers: human-configured commands that hand a task to an agent.
//! Only fixed placeholders are substituted; no task text ever reaches the shell.

use crate::checks::RunOutput;
use crate::error::{Error, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;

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

/// POSIX single quotes; an embedded `'` becomes `'\''`.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Replaces the exact tokens `{id}`, `{session_id}`, `{add_dirs}` and
/// `{mcp_config}`; nothing else, and no task text. Paths are shell-quoted.
pub fn expand_command(
    cmd: &str,
    task_id: i64,
    session_id: Option<&str>,
    add_dirs: &[String],
    mcp_config: Option<&Path>,
) -> String {
    let dirs = add_dirs
        .iter()
        .map(|d| format!("--add-dir {}", shell_quote(d)))
        .collect::<Vec<_>>()
        .join(" ");
    let mcp = mcp_config
        .map(|p| format!("--mcp-config {}", shell_quote(&p.to_string_lossy())))
        .unwrap_or_default();
    let id = task_id.to_string();
    let tokens: [(&str, &str); 4] = [
        ("{id}", &id),
        ("{session_id}", session_id.unwrap_or("")),
        ("{add_dirs}", &dirs),
        ("{mcp_config}", &mcp),
    ];
    // One pass over the template: substituted text is never re-scanned.
    let mut out = String::with_capacity(cmd.len());
    let mut rest = cmd;
    'scan: while !rest.is_empty() {
        for (token, value) in tokens {
            if let Some(after) = rest.strip_prefix(token) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        let n = rest.chars().next().map_or(1, char::len_utf8);
        out.push_str(&rest[..n]);
        rest = &rest[n..];
    }
    out
}
