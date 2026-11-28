//! Desktop notifications through `tauri-plugin-notification`. Clicking a
//! task notification opens the window and emits `"open-task"` with its id.

use crate::tray::show_main_window;
use dotic_core::notify::{Notification, Notifier};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::{ActionPerformed, NotificationExt};

pub const OPEN_TASK: &str = "open-task";
const TASK_ID_KEY: &str = "task_id";

pub struct TauriNotifier(AppHandle);

impl TauriNotifier {
    pub fn new(app: AppHandle) -> Self {
        TauriNotifier(app)
    }
}

impl Notifier for TauriNotifier {
    fn notify(&self, n: Notification) {
        let shown = self
            .0
            .notification()
            .builder()
            .title(n.title)
            .body(n.body)
            .extra(TASK_ID_KEY, n.task_id)
            .show();
        if let Err(e) = shown {
            eprintln!("notification failed: {e}");
        }
    }
}

/// A notification not tied to a task (e.g. the MCP server failed to start).
pub fn notify_system(app: &AppHandle, body: &str) {
    if let Err(e) = app.notification().builder().body(body).show() {
        eprintln!("notification failed: {e}");
    }
}

fn task_id_of(action: &ActionPerformed) -> Option<i64> {
    action.notification()?.extra().get(TASK_ID_KEY)?.as_i64()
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
