//! Desktop notifications through `tauri-plugin-notification`. Clicking a
//! task notification opens the window and emits `"open-task"` with its id.

use crate::tray::show_main_window;
use dotic_core::notify::{Level, Notification, Notifier};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::{ActionPerformed, NotificationExt};

pub const OPEN_TASK: &str = "open-task";
const TASK_ID_KEY: &str = "task_id";

/// Sound for Urgent pop-ups. mac-notification-sys only maps this literal to the
/// system default sound; elsewhere "default" is freedesktop's default name.
#[cfg(target_os = "macos")]
const URGENT_SOUND: &str = "NSUserNotificationDefaultSoundName";
#[cfg(not(target_os = "macos"))]
const URGENT_SOUND: &str = "default";

pub struct TauriNotifier(AppHandle);

impl TauriNotifier {
    pub fn new(app: AppHandle) -> Self {
        TauriNotifier(app)
    }
}

/// The pop-up title with its level marker: red for Urgent, blue otherwise.
pub fn popup_title(level: Level, title: &str) -> String {
    let marker = if level == Level::Urgent {
        "🔴"
    } else {
        "🔵"
    };
    format!("{marker} {title}")
}

impl Notifier for TauriNotifier {
    fn notify(&self, n: Notification) {
        let mut builder = self
            .0
            .notification()
            .builder()
            .title(popup_title(n.level, &n.title))
            .body(n.body)
            .extra(TASK_ID_KEY, n.task_id);
        if n.level == Level::Urgent {
            builder = builder.sound(URGENT_SOUND);
        }
        let shown = builder.show();
        if let Err(e) = shown {
            eprintln!("notification failed: {e}");
        }
    }
}

/// A notification not tied to a task (e.g. the MCP server failed to start).
pub fn notify_system(app: &AppHandle, body: &str) {
    let title = popup_title(Level::Normal, "AuTo-DoTic");
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("notification failed: {e}");
    }
}

/// Real task ids are positive; the test pop-up carries 0 and opens nothing.
fn valid_task_id(id: i64) -> Option<i64> {
    (id > 0).then_some(id)
}

fn task_id_of(action: &ActionPerformed) -> Option<i64> {
    valid_task_id(action.notification()?.extra().get(TASK_ID_KEY)?.as_i64()?)
}

/// Must be installed before the first notification: earlier ones report no clicks.
pub fn install_click_handler(app: &AppHandle) {
    let handle = app.clone();
    let installed = app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        show_main_window(&handle);
        if let Some(id) = task_id_of(action) {
            if let Err(e) = handle.emit(OPEN_TASK, id) {
                eprintln!("emit {OPEN_TASK} failed: {e}");
            }
        }
    });
    if let Err(e) = installed {
        eprintln!("notification click handler failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_task_id_ignores_test_popup_ids() {
        assert_eq!(valid_task_id(0), None);
        assert_eq!(valid_task_id(-3), None);
        assert_eq!(valid_task_id(5), Some(5));
    }

    #[test]
    fn urgent_sound_is_platform_default_name() {
        if cfg!(target_os = "macos") {
            assert_eq!(URGENT_SOUND, "NSUserNotificationDefaultSoundName");
        } else {
            assert_eq!(URGENT_SOUND, "default");
        }
    }

    #[test]
    fn popup_title_marks_level() {
        assert_eq!(popup_title(Level::Urgent, "Fix"), "🔴 Fix");
        assert_eq!(popup_title(Level::Normal, "Fix"), "🔵 Fix");
    }
}
