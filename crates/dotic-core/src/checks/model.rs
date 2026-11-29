use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CmpOp {
    pub fn apply<T: PartialOrd>(self, lhs: T, rhs: T) -> bool {
        match self {
            CmpOp::Eq => lhs == rhs,
            CmpOp::Ne => lhs != rhs,
            CmpOp::Gt => lhs > rhs,
            CmpOp::Ge => lhs >= rhs,
            CmpOp::Lt => lhs < rhs,
            CmpOp::Le => lhs <= rhs,
        }
    }
}

/// `Contains`/`Regex`/`Number` search stdout then stderr concatenated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Condition {
    ExitCode {
        op: CmpOp,
        value: i32,
    },
    Contains {
        text: String,
    },
    Regex {
        pattern: String,
    },
    Number {
        pattern: String,
        op: CmpOp,
        value: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combinator {
    All,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    Always,
    OnMatch,
    /// Like `OnMatch`, and the first match also hands the task to an agent.
    OnMatchHandoff,
}

/// Cron expressions are evaluated in the system local timezone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Schedule {
    Once { at: DateTime<Utc> },
    Interval { every_secs: u64 },
    Cron { expr: String },
}

/// `command: None` is a plain recurring reminder; like any check it runs only
/// once a human approved it (human-set checks are approved as set).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CheckDef {
    pub command: Option<String>,
    pub working_dir: Option<String>,
    pub schedule: Schedule,
    pub conditions: Vec<Condition>,
    pub combinator: Combinator,
    pub notify_mode: NotifyMode,
    pub timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_launcher_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    HandedOff,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub id: i64,
    pub task_id: i64,
    pub def: CheckDef,
    pub approval: ApprovalState,
    pub approved_hash: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
    pub proposed_by: crate::Actor,
    pub paused: bool,
    pub last_match: Option<bool>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub stopped_reason: Option<StopReason>,
    pub run_requested: bool,
}

impl Check {
    /// Hash of the current definition; pass it to `approve_check` as proof of what was reviewed.
    pub fn current_hash(&self) -> String {
        super::def_hash(&self.def)
    }

    /// A check (with or without a command) only runs when a human approved
    /// exactly this definition.
    pub fn is_runnable(&self) -> bool {
        !self.paused
            && self.approval == ApprovalState::Approved
            && self.approved_hash.as_deref() == Some(super::def_hash(&self.def).as_str())
    }

    /// Runnable and allowed to run at `now`: never once stopped, and not at
    /// or past the task's due time unless a human asked for this run.
    pub fn is_runnable_at(&self, task: &crate::Task, now: DateTime<Utc>) -> bool {
        self.is_runnable()
            && self.stopped_reason.is_none()
            && (self.run_requested || task.due_at.is_none_or(|d| now < d))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRun {
    pub id: i64,
    pub check_id: i64,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub output: RunOutput,
    pub matched: bool,
    pub notified: bool,
}
