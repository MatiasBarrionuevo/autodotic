//! User settings, persisted as `settings.json` in the app data dir.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const SETTINGS_FILE: &str = "settings.json";
pub const DEFAULT_MCP_PORT: u16 = 47821;
pub const DEFAULT_PR_POLL_MINUTES: u64 = 60;
pub const MIN_PR_POLL_MINUTES: u64 = 5;
pub const MAX_PR_POLL_MINUTES: u64 = 1440;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mcp_port: u16,
    pub launch_at_login: bool,
    /// Minutes between polls of linked pull requests.
    pub pr_poll_minutes: u64,
    /// Prefix of generated branch names (`<owner>/...`); empty until set.
    pub branch_owner: String,
    /// Notification kind key -> level name. A missing key means the default;
    /// unknown keys and values are ignored when the levels are read.
    #[serde(deserialize_with = "lenient_levels")]
    pub notification_levels: BTreeMap<String, String>,
}

/// A non-object value gives an empty map and non-string values are dropped,
/// so a bad hand edit never stops the other settings from loading.
fn lenient_levels<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    match value {
        serde_json::Value::Object(map) => Ok(map
            .into_iter()
            .filter_map(|(k, v)| match v {
                serde_json::Value::String(s) => Some((k, s)),
                _ => {
                    eprintln!("settings: ignoring non-text level for {k}");
                    None
                }
            })
            .collect()),
        _ => {
            eprintln!("settings: notification_levels is not an object; ignoring it");
            Ok(BTreeMap::new())
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mcp_port: DEFAULT_MCP_PORT,
            launch_at_login: true,
            pr_poll_minutes: DEFAULT_PR_POLL_MINUTES,
            branch_owner: String::new(),
            notification_levels: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.mcp_port == 0 {
            return Err("MCP port must be between 1 and 65535".into());
        }
        if !(MIN_PR_POLL_MINUTES..=MAX_PR_POLL_MINUTES).contains(&self.pr_poll_minutes) {
            return Err(format!(
                "PR poll interval must be between {MIN_PR_POLL_MINUTES} and {MAX_PR_POLL_MINUTES} minutes"
            ));
        }
        if !self.branch_owner.is_empty() && !dotic_core::branch::valid_owner(&self.branch_owner) {
            return Err(
                "Branch prefix may only use lowercase letters, digits, '.', '_' and '-', must start with a letter or digit, and can't contain '..' or end in '.' or '.lock'"
                    .into(),
            );
        }
        Ok(())
    }

    /// Whether saving `self` over `old` must regenerate generated branches.
    pub fn owner_changed_from(&self, old: &Settings) -> bool {
        self.branch_owner != old.branch_owner
    }

    /// The poll interval to use, never below the minimum even if the
    /// settings are corrupt, so a 0 cannot poll on every tick.
    pub fn effective_poll_minutes(&self) -> u64 {
        self.pr_poll_minutes.max(MIN_PR_POLL_MINUTES)
    }

    /// Reads `path`; a missing file gives the defaults, and so does an
    /// unreadable one (logged) so a bad edit never stops the app starting.
    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                eprintln!(
                    "settings: {} is invalid ({e}); using defaults",
                    path.display()
                );
                Settings::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(e) => {
                eprintln!(
                    "settings: cannot read {} ({e}); using defaults",
                    path.display()
                );
                Settings::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_port_is_47821_and_autostart_on() {
        let s = Settings::default();
        assert_eq!(s.mcp_port, 47821);
        assert!(s.launch_at_login);
    }
    #[test]
    fn load_falls_back_to_defaults_and_fills_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        assert_eq!(Settings::load(&path), Settings::default(), "missing file");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default(), "corrupt file");
        std::fs::write(&path, r#"{"mcp_port": 5000}"#).unwrap();
        assert_eq!(
            Settings::load(&path),
            Settings {
                mcp_port: 5000,
                launch_at_login: true,
                pr_poll_minutes: 60,
                branch_owner: String::new(),
                notification_levels: Default::default(),
            }
        );
    }

    #[test]
    fn save_then_load_round_trips_and_port_zero_is_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let s = Settings {
            mcp_port: 40000,
            launch_at_login: false,
            pr_poll_minutes: 15,
            branch_owner: "mx".into(),
            notification_levels: [("launch_failed".to_string(), "quiet".to_string())].into(),
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        assert!(s.validate().is_ok());
        let zero = Settings {
            mcp_port: 0,
            ..Settings::default()
        };
        assert!(zero.validate().is_err());
    }

    #[test]
    fn settings_pr_poll_default_60_and_bounds() {
        assert_eq!(Settings::default().pr_poll_minutes, 60);
        let with = |m| Settings {
            pr_poll_minutes: m,
            ..Settings::default()
        };
        assert!(with(5).validate().is_ok());
        assert!(with(1440).validate().is_ok());
        assert!(with(4).validate().is_err());
        assert!(with(0).validate().is_err());
        assert!(with(1441).validate().is_err());
        assert_eq!(with(0).effective_poll_minutes(), 5);
        assert_eq!(with(90).effective_poll_minutes(), 90);
    }

    #[test]
    fn old_settings_file_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"mcp_port": 5000, "launch_at_login": false}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.mcp_port, 5000);
        assert!(!s.launch_at_login);
        assert_eq!(s.pr_poll_minutes, 60);
    }

    #[test]
    fn branch_owner_defaults_empty() {
        assert_eq!(Settings::default().branch_owner, "");
        assert!(Settings::default().validate().is_ok());
    }

    #[test]
    fn invalid_branch_owner_rejected() {
        let with = |o: &str| Settings {
            branch_owner: o.into(),
            ..Settings::default()
        };
        assert!(with("M/x").validate().is_err());
        for bad in ["mb..x", "mb.lock", "mb."] {
            assert!(with(bad).validate().is_err(), "{bad}");
        }
        assert!(with("mx").validate().is_ok());
    }

    #[test]
    fn old_settings_json_without_owner_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"mcp_port": 5000, "pr_poll_minutes": 30}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.branch_owner, "");
        assert_eq!(s.pr_poll_minutes, 30);
    }

    #[test]
    fn owner_change_detected_only_on_actual_change() {
        let a = Settings::default();
        let b = Settings {
            mcp_port: 1234,
            ..Settings::default()
        };
        assert!(!b.owner_changed_from(&a));
        let c = Settings {
            branch_owner: "mx".into(),
            ..Settings::default()
        };
        assert!(c.owner_changed_from(&a) && a.owner_changed_from(&c));
    }

    #[test]
    fn settings_bad_levels_fall_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(
            &path,
            r#"{"pr_poll_minutes": 30, "notification_levels": "loud"}"#,
        )
        .unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.pr_poll_minutes, 30);
        assert!(s.notification_levels.is_empty());

        std::fs::write(
            &path,
            r#"{"notification_levels": {"launch_failed": "quiet", "x": 3}}"#,
        )
        .unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.notification_levels.len(), 1);
        assert_eq!(s.notification_levels["launch_failed"], "quiet");

        std::fs::write(&path, r#"{"mcp_port": 5000}"#).unwrap();
        assert!(Settings::load(&path).notification_levels.is_empty());
    }
}
