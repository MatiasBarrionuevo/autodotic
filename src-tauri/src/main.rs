// Hides the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod notifier;
mod settings;
mod startup;
mod tray;

use commands::AppState;
use settings::{Settings, SETTINGS_FILE};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;

/// How often changes made by MCP agents or the scheduler are picked up.
const CHANGE_POLL_INTERVAL: Duration = Duration::from_secs(2);

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    let handle = app.handle().clone();
    let data_dir = app.path().app_data_dir()?;
    std::fs::create_dir_all(&data_dir)?;
    let settings_path = data_dir.join(SETTINGS_FILE);
    let settings = Settings::load(&settings_path);
    if !settings_path.exists() {
        settings.save(&settings_path)?;
    }
    if let Err(e) = commands::apply_autostart(&handle, settings.launch_at_login) {
        eprintln!("{e}");
    }

    notifier::install_click_handler(&handle);
    let notifier = Arc::new(notifier::TauriNotifier::new(handle.clone()));
    let settings = Arc::new(Mutex::new(settings));
    let core = tauri::async_runtime::block_on(startup::start_core(&data_dir, &settings, notifier))?;
    if let Err(msg) = &core.mcp_status {
        notifier::notify_system(&handle, msg);
    }

    app.manage(AppState {
        service: core.service,
        store: core.store,
        mcp: core.mcp,
        scheduler: core.scheduler_ref,
        settings,
        settings_path,
        fingerprint: Mutex::new(None),
    });
    tray::build(&handle)?;
    commands::publish_change(&handle);

    tauri::async_runtime::spawn(async move {
        let mut timer = tokio::time::interval(CHANGE_POLL_INTERVAL);
        loop {
            timer.tick().await;
            commands::publish_if_changed(&handle);
        }
    });
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // First, so a second launch exits before anything else starts (MCP
        // port, database) and the running app shows its window instead.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tray::show_main_window(app);
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(setup)
        .on_window_event(|window, event| {
            // Closing hides the window; quitting is only from the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                tray::set_dock_visible(window.app_handle(), false);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_tasks,
            commands::get_task,
            commands::create_task,
            commands::update_task,
            commands::similar_tasks,
            commands::add_comment,
            commands::delete_task,
            commands::set_check,
            commands::add_blockers,
            commands::remove_blockers,
            commands::check_pr_now,
            commands::approve_check,
            commands::reject_check,
            commands::delete_check,
            commands::run_now,
            commands::test_check,
            commands::list_projects,
            commands::create_project,
            commands::update_project,
            commands::delete_project,
            commands::unconfigured_projects,
            commands::copy_launcher,
            commands::task_workspaces,
            commands::remove_workspace,
            commands::open_workspace,
            commands::read_transcript,
            commands::continue_session,
            commands::list_launchers,
            commands::create_launcher,
            commands::update_launcher,
            commands::delete_launcher,
            commands::set_default_launcher,
            commands::set_handoff,
            commands::cancel_handoff,
            commands::hand_off_now,
            commands::list_launch_runs,
            commands::list_pending_checks,
            commands::list_open_proposals,
            commands::approve_proposal,
            commands::reject_proposal,
            commands::approve_all_proposals,
            commands::get_check_runs,
            commands::list_tokens,
            commands::create_token,
            commands::revoke_token,
            commands::delete_token,
            commands::test_notification,
            commands::list_notifications,
            commands::unseen_notification_count,
            commands::mark_notifications_seen,
            commands::get_settings,
            commands::set_settings,
        ])
        .build(tauri::generate_context!())
        .expect("error while building AuTo-DoTic")
        .run(|app, event| match event {
            // Every exit path (tray Quit calls `app.exit`) ends here.
            tauri::RunEvent::Exit => {
                if let Some(state) = app.try_state::<AppState>() {
                    state.scheduler.shutdown();
                }
            }
            // macOS opens the running app again (Finder, Spotlight) instead
            // of starting a second process: show the window.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => tray::show_main_window(app),
            _ => {}
        });
}
