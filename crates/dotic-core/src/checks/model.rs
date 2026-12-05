use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CmpOp {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Greater than.
    Gt,
    /// Greater than or equal.
    Ge,
    /// Less than.
    Lt,
    /// Less than or equal.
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
    /// Compares the command's exit status; a run that
    /// timed out or failed to start (e.g. missing working_dir)
    /// counts as "not equal" to every value.
    ExitCode { op: CmpOp, value: i32 },
    /// Output contains this exact substring.
    Contains { text: String },
    /// Output matches this (Rust syntax) regular expression.
    Regex { pattern: String },
    /// Parses the first capture group of `pattern` as a number and compares
    /// it with `value`, e.g. pattern `"coverage: ([0-9.]+)%"`, op `ge`, value 80.
    Number {
        pattern: String,
        op: CmpOp,
        value: f64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combinator {
    /// Every condition must hold.
    All,
    /// At least one condition must hold.
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotifyMode {
    /// Notify the human after every run.
    Always,
    /// Notify only when the result goes from not-matching to matching
    /// (e.g. CI turns green), and once when it stops matching; not on every
    /// matching run.
    OnMatch,
    /// Like `OnMatch`, and the first match also hands the task to an agent.
    OnMatchHandoff,
    /// Like `OnMatch`; reserved for checks that complete the task on match.
    OnMatchComplete,
}

/// Cron expressions are evaluated in the system local timezone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Schedule {
    /// Run once at this RFC 3339 time.
    Once { at: DateTime<Utc> },
    /// Run every `every_secs` seconds (at least 60).
    Interval { every_secs: u64 },
    /// Run on a cron expression, in the system's local time.
    Cron { expr: String },
}

/// `command: None` is a plain recurring reminder; like any check it runs only
/// once a human approved it (human-set checks are approved as set).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CheckDef {
    /// Shell command, run with `$SHELL -lc` on the human's machine; null makes
    /// the check a plain recurring reminder.
    pub command: Option<String>,
    /// Absolute directory to run the command in (`~` is not expanded); null
    /// runs it in the app's working directory.
    pub working_dir: Option<String>,
    /// When the check runs; null means it only runs on request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    /// Tests on the run's stdout followed by stderr; an empty list always
    /// matches.
    pub conditions: Vec<Condition>,
    /// `all`: every condition must hold; `any`: at least one.
    pub combinator: Combinator,
    /// `always`: notify after every run; `on_match`: notify only when the
    /// result goes from not-matching to matching,
    /// and once when it stops matching.
    pub notify_mode: NotifyMode,
    /// Kill the command after this many seconds (1 to 3600).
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

/// What a "Test" of a check definition found. Nothing is recorded.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TestOutcome {
    pub output: RunOutput,
    pub duration_ms: u64,
    /// One result per condition, in order.
    pub conditions: Vec<bool>,
    /// The conditions combined (true when there are none), as a real run.
    pub matched: bool,
}

/// Which gate of the task lifecycle a check guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckRole {
    /// The task is ready to be worked on.
    Ready,
    /// The task is done.
    Done,
}

impl CheckRole {
    /// The role for a definition given without one, as migration 008
    /// assigned them: a hand-off check is a ready check, any other a done check.
    pub fn default_for(mode: NotifyMode) -> CheckRole {
        match mode {
            NotifyMode::OnMatchHandoff => CheckRole::Ready,
            _ => CheckRole::Done,
        }
    }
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
    pub role: CheckRole,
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

impl CheckDef {
    /// A hand-off without a command: it fires as soon as the task is
    /// unblocked, never runs, and its schedule is ignored.
    pub fn hands_off_when_unblocked(&self) -> bool {
        self.command.is_none() && self.notify_mode == NotifyMode::OnMatchHandoff
    }

    /// When a newly set or approved definition first runs, from `now`.
    pub fn first_run(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if self.hands_off_when_unblocked() {
            return None;
        }
        self.schedule.as_ref().and_then(|s| super::next_run(s, now))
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
