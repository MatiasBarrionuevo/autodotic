#![cfg(target_os = "linux")]

use dotic_core::launchers::LaunchTrigger;
use dotic_core::notify::RecordingNotifier;
use dotic_core::scheduler::{Scheduler, ShellRunner};
use dotic_core::service::*;
use dotic_core::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A process counts as dead when gone or a zombie awaiting reaping.
fn dead(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s
            .rsplit(')')
            .next()
            .is_some_and(|rest| rest.trim_start().starts_with('Z')),
    }
}

#[tokio::test]
async fn shutdown_kills_the_launch_process_group_before_returning() {
    let pidfile = std::env::temp_dir().join(format!("dotic-shutdown-{}", std::process::id()));
    let _ = std::fs::remove_file(&pidfile);
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store, Arc::new(SystemClock));
    let sched = Arc::new(Scheduler::new(
        svc.clone(),
        Arc::new(ShellRunner),
        Arc::new(RecordingNotifier::default()),
    ));
    let launcher = svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "L".into(),
                command: format!("sleep 30 & echo $! > {}; wait # {{id}}", pidfile.display()),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap();
    let task = svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "t".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: None,
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap();
    let ticket = svc
        .hand_off(
            &Actor::Human,
            task.id,
            Some(launcher.id),
            LaunchTrigger::Manual,
        )
        .unwrap();
    let s = sched.clone();
    let launch = tokio::spawn(async move { s.launch(ticket).await });

    let start = Instant::now();
    let pid: u32 = loop {
        if let Ok(s) = std::fs::read_to_string(&pidfile) {
            if let Ok(p) = s.trim().parse() {
                break p;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "launch never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(!dead(pid));

    // Synchronous: no await between shutdown and the check, so the launch
    // task cannot have done the killing itself.
    sched.shutdown();
    let start = Instant::now();
    while !dead(pid) {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "process survived shutdown"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = launch.await;
    let _ = std::fs::remove_file(&pidfile);
}
