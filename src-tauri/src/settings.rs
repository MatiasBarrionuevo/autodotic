//! User settings, persisted as `settings.json` in the app data dir.

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const SETTINGS_FILE: &str = "settings.json";
pub const DEFAULT_MCP_PORT: u16 = 47821;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mcp_port: u16,
    pub launch_at_login: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mcp_port: DEFAULT_MCP_PORT,
            launch_at_login: true,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.mcp_port == 0 {
            return Err("MCP port must be between 1 and 65535".into());
        }
        Ok(())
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
                launch_at_login: true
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
}
