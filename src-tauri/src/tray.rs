//! Menu-bar tray: live counts plus quick add, open and quit.

use crate::commands::AppState;
use chrono::{DateTime, Local, Utc};
use dotic_core::service::Service;
use dotic_core::{Actor, Status, TaskFilter};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Wry};

pub const QUICK_ADD: &str = "quick-add";
pub const OPEN_ACTIVITY: &str = "open-activity";
const MAIN_WINDOW: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayCounts {
    /// Open or in-progress tasks due before `end_of_today` (overdue included).
    pub due_today: usize,
    pub to_approve: usize,
    /// Unseen Activity rows (Quiet notifications).
    pub new_updates: usize,
}

fn updates_text(n: usize) -> String {
    if n == 1 {
        "1 new update".into()
    } else {
        format!("{n} new updates")
    }
}

/// Distinct tasks with anything waiting: a pending check and/or open proposals.
fn to_approve(service: &Service) -> dotic_core::Result<usize> {
    let mut ids: std::collections::HashSet<i64> = service
        .list_pending_checks(&Actor::Human)?
        .into_iter()
        .map(|(t, _)| t.id)
        .collect();
    ids.extend(
        service
            .list_open_proposals(&Actor::Human)?
            .into_iter()
            .map(|(t, _, _)| t.id),
    );
    Ok(ids.len())
}

pub fn counts(service: &Service, end_of_today: DateTime<Utc>) -> dotic_core::Result<TrayCounts> {
    let filter = TaskFilter {
        status: Some(vec![
            Status::Open,
            Status::InProgress,
            Status::AwaitingReview,
        ]),
        due_before: Some(end_of_today),
        ..Default::default()
    };
    Ok(TrayCounts {
        due_today: service.list_tasks(&Actor::Human, filter)?.len(),
        to_approve: to_approve(service)?,
        new_updates: service.unseen_notification_count()?,
    })
}

/// Next local midnight, in UTC.
fn end_of_local_today() -> DateTime<Utc> {
    let tomorrow = Local::now().date_naive() + chrono::Days::new(1);
    tomorrow
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(Local).earliest())
        .map(|t| t.with_timezone(&Utc))
        // Midnight skipped by a DST jump: a day from now is close enough.
        .unwrap_or_else(|| Utc::now() + chrono::Duration::days(1))
}

/// The count items, kept to update their text.
struct TrayItems {
    due: MenuItem<Wry>,
    approve: MenuItem<Wry>,
    activity: MenuItem<Wry>,
}

/// macOS: while the window is open the app behaves like a normal app (Dock
/// icon, Cmd+Tab); when it is hidden it goes back to menu-bar only.
pub fn set_dock_visible(app: &AppHandle, visible: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if visible {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        let _ = app.set_activation_policy(policy);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, visible);
}

pub fn show_main_window(app: &AppHandle) {
    set_dock_visible(app, true);
    if let Some(w) = app.get_webview_window(MAIN_WINDOW) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let due = MenuItem::with_id(app, "due", "0 due today", false, None::<&str>)?;
    let approve = MenuItem::with_id(app, "approve", "0 to approve", false, None::<&str>)?;
    let activity = MenuItem::with_id(app, "activity", updates_text(0), true, None::<&str>)?;
    let quick = MenuItem::with_id(app, "quick_add", "Quick add…", true, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open AuTo-DoTic", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(
        app,
        &[
            &due,
            &approve,
            &activity,
            &sep()?,
            &quick,
            &open,
            &sep()?,
            &quit,
        ],
    )?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("AuTo-DoTic")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quick_add" => {
                show_main_window(app);
                let _ = app.emit(QUICK_ADD, ());
            }
            "activity" => {
                show_main_window(app);
                let _ = app.emit(OPEN_ACTIVITY, ());
            }
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(TrayItems {
        due,
        approve,
        activity,
    });
    Ok(())
}

/// Recomputes the counts shown in the tray menu.
pub fn refresh(app: &AppHandle) {
    let (Some(state), Some(items)) = (app.try_state::<AppState>(), app.try_state::<TrayItems>())
    else {
        return;
    };
    match counts(&state.service, end_of_local_today()) {
        Ok(c) => {
            let _ = items.due.set_text(format!("{} due today", c.due_today));
            let _ = items
                .approve
                .set_text(format!("{} to approve", c.to_approve));
            let _ = items.activity.set_text(updates_text(c.new_updates));
        }
        Err(e) => eprintln!("tray counts failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use dotic_core::checks::{CheckDef, CheckRole, Combinator, NotifyMode, Schedule};
    use dotic_core::service::{NewTask, TaskPatch};
    use dotic_core::{Store, SystemClock};
    use std::sync::Arc;

    fn task(svc: &Service, title: &str, due: Option<DateTime<Utc>>) -> i64 {
        let n = NewTask {
            title: title.into(),
            notes: String::new(),
            due_at: due,
            remind_at: None,
            project: None,
            tags: vec![],
            source: None,
            agent_policy: None,
            review_required: None,
            ticket: None,
            branch: None,
            out_of_scope: String::new(),
        };
        svc.create_task(&Actor::Human, n).unwrap().id
    }

    #[test]
    fn counts_due_by_end_of_today_and_pending_checks() {
        let svc = Service::new(
            Arc::new(Store::open_in_memory().unwrap()),
            Arc::new(SystemClock),
        );
        let eod = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        task(&svc, "overdue", Some(eod - Duration::days(2)));
        task(&svc, "today", Some(eod - Duration::hours(3)));
        task(&svc, "tomorrow", Some(eod + Duration::hours(1)));
        task(&svc, "undated", None);
        let done = task(&svc, "done today", Some(eod - Duration::hours(1)));
        let patch = TaskPatch {
            status: Some(Status::Done),
            ..Default::default()
        };
        svc.update_task(&Actor::Human, done, patch).unwrap();

        let def = CheckDef {
            command: Some("true".into()),
            working_dir: None,
            schedule: Some(Schedule::Interval { every_secs: 600 }),
            conditions: vec![],
            combinator: Combinator::All,
            notify_mode: NotifyMode::Always,
            timeout_secs: 60,
            handoff_launcher_id: None,
        };
        let t = task(&svc, "proposed", None);
        svc.set_check(&Actor::Agent("cc".into()), t, CheckRole::Done, def)
            .unwrap();

        assert_eq!(
            counts(&svc, eod).unwrap(),
            TrayCounts {
                due_today: 2,
                to_approve: 1,
                new_updates: 0
            }
        );
    }

    #[test]
    fn counts_tasks_with_check_and_proposal_once() {
        let svc = Service::new(
            Arc::new(Store::open_in_memory().unwrap()),
            Arc::new(SystemClock),
        );
        let eod = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        let agent = Actor::Agent("cc".into());
        let def = CheckDef {
            command: Some("true".into()),
            working_dir: None,
            schedule: Some(Schedule::Interval { every_secs: 600 }),
            conditions: vec![],
            combinator: Combinator::All,
            notify_mode: NotifyMode::Always,
            timeout_secs: 60,
            handoff_launcher_id: None,
        };
        let edit = |n: &str| TaskPatch {
            notes: Some(n.into()),
            ..Default::default()
        };
        // One task with a pending check and two proposals counts once.
        let both = task(&svc, "both", None);
        svc.set_check(&agent, both, CheckRole::Done, def).unwrap();
        svc.edit_task(&agent, both, edit("a")).unwrap();
        svc.edit_task(
            &agent,
            both,
            TaskPatch {
                title: Some("b".into()),
                ..Default::default()
            },
        )
        .unwrap();
        // A task with only a proposal counts too.
        let only = task(&svc, "only", None);
        svc.edit_task(&agent, only, edit("a")).unwrap();
        assert_eq!(counts(&svc, eod).unwrap().to_approve, 2);
    }

    #[test]
    fn counts_new_updates_from_unseen_quiet() {
        use dotic_core::notify::{Level, Notification, NotifyKind};
        let svc = Service::new(
            Arc::new(Store::open_in_memory().unwrap()),
            Arc::new(SystemClock),
        );
        let id = task(&svc, "t", None);
        let n = |level| Notification {
            title: "t".into(),
            body: "b".into(),
            task_id: id,
            kind: NotifyKind::CheckOk,
            level,
        };
        svc.record_notifications(&[n(Level::Quiet), n(Level::Normal)])
            .unwrap();
        let eod = Utc.with_ymd_and_hms(2026, 11, 29, 0, 0, 0).unwrap();
        assert_eq!(counts(&svc, eod).unwrap().new_updates, 1);
    }
}
