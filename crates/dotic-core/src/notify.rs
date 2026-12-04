//! Desktop notification abstraction; the app supplies the real implementation.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// How a notification is delivered. Urgent and Normal pop up; Quiet only
/// lands in the Activity list; Off is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Urgent,
    Normal,
    Quiet,
    Off,
}

impl Level {
    pub fn key(self) -> &'static str {
        match self {
            Level::Urgent => "urgent",
            Level::Normal => "normal",
            Level::Quiet => "quiet",
            Level::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "urgent" => Some(Level::Urgent),
            "normal" => Some(Level::Normal),
            "quiet" => Some(Level::Quiet),
            "off" => Some(Level::Off),
            _ => None,
        }
    }
}

/// What a notification is about; each kind has its own configurable level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyKind {
    Reminder,
    DuePassed,
    CheckApproval,
    EditApproval,
    CheckAlert,
    CheckOk,
    DoneByCheck,
    HandedOff,
    AgentCompleted,
    AgentIncomplete,
    LaunchFailed,
    WorkspaceKept,
    Unblocked,
    BlockerAbandoned,
    ReadyForReview,
    PrMerged,
    PrClosed,
    PrNeedsLook,
    PrCheckFailed,
}

impl NotifyKind {
    pub const ALL: [NotifyKind; 19] = [
        NotifyKind::Reminder,
        NotifyKind::DuePassed,
        NotifyKind::CheckApproval,
        NotifyKind::EditApproval,
        NotifyKind::CheckAlert,
        NotifyKind::CheckOk,
        NotifyKind::DoneByCheck,
        NotifyKind::HandedOff,
        NotifyKind::AgentCompleted,
        NotifyKind::AgentIncomplete,
        NotifyKind::LaunchFailed,
        NotifyKind::WorkspaceKept,
        NotifyKind::Unblocked,
        NotifyKind::BlockerAbandoned,
        NotifyKind::ReadyForReview,
        NotifyKind::PrMerged,
        NotifyKind::PrClosed,
        NotifyKind::PrNeedsLook,
        NotifyKind::PrCheckFailed,
    ];

    pub fn key(self) -> &'static str {
        match self {
            NotifyKind::Reminder => "reminder",
            NotifyKind::DuePassed => "due_passed",
            NotifyKind::CheckApproval => "check_approval",
            NotifyKind::EditApproval => "edit_approval",
            NotifyKind::CheckAlert => "check_alert",
            NotifyKind::CheckOk => "check_ok",
            NotifyKind::DoneByCheck => "done_by_check",
            NotifyKind::HandedOff => "handed_off",
            NotifyKind::AgentCompleted => "agent_completed",
            NotifyKind::AgentIncomplete => "agent_incomplete",
            NotifyKind::LaunchFailed => "launch_failed",
            NotifyKind::WorkspaceKept => "workspace_kept",
            NotifyKind::Unblocked => "unblocked",
            NotifyKind::BlockerAbandoned => "blocker_abandoned",
            NotifyKind::ReadyForReview => "ready_for_review",
            NotifyKind::PrMerged => "pr_merged",
            NotifyKind::PrClosed => "pr_closed",
            NotifyKind::PrNeedsLook => "pr_needs_look",
            NotifyKind::PrCheckFailed => "pr_check_failed",
        }
    }

    pub fn parse(s: &str) -> Option<NotifyKind> {
        NotifyKind::ALL.into_iter().find(|k| k.key() == s)
    }

    pub fn default_level(self) -> Level {
        match self {
            NotifyKind::Reminder => Level::Urgent,
            NotifyKind::DuePassed => Level::Urgent,
            NotifyKind::CheckApproval => Level::Normal,
            NotifyKind::EditApproval => Level::Normal,
            NotifyKind::CheckAlert => Level::Normal,
            NotifyKind::CheckOk => Level::Quiet,
            NotifyKind::DoneByCheck => Level::Quiet,
            NotifyKind::HandedOff => Level::Quiet,
            NotifyKind::AgentCompleted => Level::Normal,
            NotifyKind::AgentIncomplete => Level::Normal,
            NotifyKind::LaunchFailed => Level::Urgent,
            NotifyKind::WorkspaceKept => Level::Normal,
            NotifyKind::Unblocked => Level::Normal,
            NotifyKind::BlockerAbandoned => Level::Normal,
            NotifyKind::ReadyForReview => Level::Normal,
            NotifyKind::PrMerged => Level::Quiet,
            NotifyKind::PrClosed => Level::Normal,
            NotifyKind::PrNeedsLook => Level::Normal,
            NotifyKind::PrCheckFailed => Level::Quiet,
        }
    }
}

/// Per-kind level overrides; a kind without an override uses its default.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Levels(HashMap<NotifyKind, Level>);

impl Levels {
    pub fn get(&self, k: NotifyKind) -> Level {
        self.0.get(&k).copied().unwrap_or_else(|| k.default_level())
    }

    /// Builds overrides from settings strings; unknown keys or values are
    /// skipped with a warning so a bad edit never stops the app.
    pub fn from_map(map: &BTreeMap<String, String>) -> Levels {
        let mut out = HashMap::new();
        for (key, value) in map {
            match (NotifyKind::parse(key), Level::parse(value)) {
                (Some(k), Some(l)) => {
                    out.insert(k, l);
                }
                (None, _) => eprintln!("notification_levels: ignoring unknown kind {key:?}"),
                (_, None) => {
                    eprintln!("notification_levels: ignoring unknown level {value:?} for {key:?}")
                }
            }
        }
        Levels(out)
    }

    /// Every kind at one level.
    pub fn all(level: Level) -> Levels {
        Levels(NotifyKind::ALL.into_iter().map(|k| (k, level)).collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    pub task_id: i64,
    pub kind: NotifyKind,
    pub level: Level,
}

pub trait Notifier: Send + Sync {
    fn notify(&self, n: Notification);
}

/// Collects notifications for assertions in tests.
#[cfg(feature = "testing")]
#[derive(Debug, Default)]
pub struct RecordingNotifier(std::sync::Mutex<Vec<Notification>>);

#[cfg(feature = "testing")]
impl RecordingNotifier {
    pub fn all(&self) -> Vec<Notification> {
        self.0.lock().unwrap().clone()
    }
}

#[cfg(feature = "testing")]
impl Notifier for RecordingNotifier {
    fn notify(&self, n: Notification) {
        self.0.lock().unwrap().push(n);
    }
}
