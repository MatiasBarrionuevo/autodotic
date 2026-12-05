//! Startup wiring, kept free of Tauri so it can be tested headless: opens the
//! store, starts the scheduler and the MCP server.

use crate::settings::Settings;
use dotic_core::launch_mcp::clear_dir;
use dotic_core::mcp::serve_mcp;
use dotic_core::notify::Notifier;
use dotic_core::prs::ShellGh;
use dotic_core::scheduler::{Scheduler, ShellRunner, TICK_INTERVAL};
use dotic_core::service::Service;
use dotic_core::workspace::{check_ref_format_blocking, origin_url_blocking, ShellGit};
use dotic_core::{Error, Store, SystemClock};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub const DB_FILE: &str = "auto-dotic.db";

/// The running MCP server, restartable on another port.
pub struct McpServer {
    service: Service,
    store: Arc<Store>,
    shutdown: Mutex<Option<CancellationToken>>,
    /// The port the server is listening on now (0 until it has started);
    /// updated on every successful start or restart.
    port: Arc<AtomicU16>,
}

impl McpServer {
    fn new(service: Service, store: Arc<Store>, port: Arc<AtomicU16>) -> McpServer {
        McpServer {
            service,
            store,
            shutdown: Mutex::new(None),
            port,
        }
    }

    /// The port currently being served.
    pub fn current_port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    /// Serves on `port`; only once the new listener is bound is the
    /// previous server (if any) stopped. On failure the previous server keeps
    /// running. The error is the user-facing message to show in a notification.
    pub async fn start(&self, port: u16) -> Result<SocketAddr, String> {
        let token = CancellationToken::new();
        let addr = serve_mcp(
            self.service.clone(),
            self.store.clone(),
            port,
            token.clone(),
        )
        .await
        .map_err(|e| match e {
            Error::Io(io) if io.kind() == std::io::ErrorKind::AddrInUse => {
                format!("MCP server couldn't start: port {port} is in use")
            }
            e => format!("MCP server couldn't start: {e}"),
        })?;
        let previous = self
            .shutdown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace(token);
        if let Some(t) = previous {
            t.cancel();
        }
        self.port.store(addr.port(), Ordering::SeqCst);
        Ok(addr)
    }

    /// Stops the running server (tests shut servers down with it).
    #[cfg(test)]
    pub fn stop(&self) {
        if let Some(t) = self
            .shutdown
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
        {
            t.cancel();
        }
    }
}

pub struct CoreHandles {
    pub service: Service,
    pub store: Arc<Store>,
    pub mcp: Arc<McpServer>,
    /// Outcome of the initial MCP start; the app keeps running without MCP on error.
    pub mcp_status: Result<SocketAddr, String>,
    #[allow(dead_code)] // Owned for the app's lifetime; never joined.
    pub scheduler: JoinHandle<()>,
    /// Shared with the tick loop; used to run a check on demand ("Run now").
    pub scheduler_ref: Arc<Scheduler>,
}

/// "Run now": marks the check due (human-only, must be runnable) so errors
/// surface to the caller, then returns the scheduler's run of it as a future
/// for the caller to drive (the command spawns it: a matching hand-off check
/// can run for the launcher's whole timeout). The scheduler re-checks
/// approval before executing.
pub fn run_check_now(
    service: &Service,
    scheduler: &Arc<Scheduler>,
    check_id: i64,
) -> dotic_core::Result<impl std::future::Future<Output = dotic_core::Result<()>> + Send + 'static>
{
    service.run_now(&dotic_core::Actor::Human, check_id)?;
    let scheduler = scheduler.clone();
    Ok(async move {
        scheduler.run_check(check_id).await?;
        Ok(())
    })
}

/// Reads the owner prefix live, so a Settings change applies without a
/// restart; `None` while it is empty.
pub(crate) fn branch_owner(settings: &Arc<Mutex<Settings>>) -> dotic_core::service::BranchOwner {
    let settings = settings.clone();
    Arc::new(move || {
        let owner = settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .branch_owner
            .clone();
        (!owner.is_empty()).then_some(owner)
    })
}

/// Must run inside a tokio runtime (the scheduler and server are spawned on it).
pub async fn start_core(
    data_dir: &Path,
    settings: &Arc<Mutex<Settings>>,
    notifier: Arc<dyn Notifier>,
) -> dotic_core::Result<CoreHandles> {
    std::fs::create_dir_all(data_dir)?;
    let store = Arc::new(Store::open(&data_dir.join(DB_FILE))?);
    let mcp_dir = data_dir.join("launch-mcp");
    let service = Service::new(store.clone(), Arc::new(SystemClock))
        .with_launch_mcp_dir(mcp_dir.clone())
        .with_origin_resolver(Arc::new(origin_url_blocking))
        .with_branch_owner(branch_owner(settings))
        .with_ref_check(Arc::new(check_ref_format_blocking));
    service.recover_interrupted_launches()?;
    // Generated branches follow the current rules (e.g. a lowercase ticket
    // since 2026-12-04); written ones and those in use stay. Never fatal.
    if let Err(e) = service.on_owner_changed() {
        eprintln!("regenerating branches at startup failed: {e}");
    }
    // Config files of runs that never finished hold dead tokens.
    clear_dir(&mcp_dir);
    // Read at each launch: Settings can restart the server on another port.
    let port = Arc::new(AtomicU16::new(0));
    let port_for_launches = port.clone();
    // Read at each poll: Settings changes apply without a restart.
    let poll_settings = settings.clone();
    let poll_minutes: dotic_core::scheduler::PollMinutes = Arc::new(move || {
        poll_settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .effective_poll_minutes()
    });
    // Read at each delivery: Settings changes apply without a restart.
    let level_settings = settings.clone();
    let levels: dotic_core::scheduler::LevelsFn = Arc::new(move || {
        dotic_core::notify::Levels::from_map(
            &level_settings
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .notification_levels,
        )
    });
    let scheduler_ref = Arc::new(
        Scheduler::new(service.clone(), Arc::new(ShellRunner), notifier)
            .with_workspaces(Arc::new(ShellGit::new()), data_dir.join("worktrees"))
            .with_mcp_port(Arc::new(move || port_for_launches.load(Ordering::SeqCst)))
            .with_gh(Arc::new(ShellGh::new()), poll_minutes)
            .with_levels(levels),
    );
    let scheduler = scheduler_ref.clone().spawn(TICK_INTERVAL);
    let mcp = Arc::new(McpServer::new(service.clone(), store.clone(), port));
    let mcp_port = settings.lock().unwrap_or_else(|p| p.into_inner()).mcp_port;
    let mcp_status = mcp.start(mcp_port).await;
    Ok(CoreHandles {
        service,
        store,
        mcp,
        mcp_status,
        scheduler,
        scheduler_ref,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dotic_core::notify::{Notification, Notifier};

    struct NoNotifier;
    impl Notifier for NoNotifier {
        fn notify(&self, _n: Notification) {}
    }

    fn settings(port: u16) -> Arc<Mutex<Settings>> {
        Arc::new(Mutex::new(Settings {
            mcp_port: port,
            launch_at_login: false,
            ..Settings::default()
        }))
    }

    #[test]
    fn branch_owner_closure_reads_settings_live() {
        let s = settings(0);
        let owner = branch_owner(&s);
        assert_eq!(owner(), None, "empty owner is none");
        s.lock().unwrap().branch_owner = "mx".into();
        assert_eq!(
            owner(),
            Some("mx".into()),
            "a change is seen without a restart"
        );
        s.lock().unwrap().branch_owner = String::new();
        assert_eq!(owner(), None);
    }

    #[tokio::test]
    async fn start_core_lowercases_old_generated_branches() {
        use dotic_core::service::NewTask;
        use dotic_core::Actor;
        let dir = tempfile::tempdir().unwrap();
        let s = settings(0);
        s.lock().unwrap().branch_owner = "mb".into();
        // A task whose generated branch an older version made upper-case.
        let id = {
            let store = Arc::new(Store::open(&dir.path().join(DB_FILE)).unwrap());
            let svc = Service::new(store.clone(), Arc::new(SystemClock))
                .with_branch_owner(branch_owner(&s));
            let t = svc
                .create_task(
                    &Actor::Human,
                    NewTask {
                        title: "Fix login".into(),
                        notes: String::new(),
                        due_at: None,
                        remind_at: None,
                        project: None,
                        tags: vec![],
                        source: None,
                        agent_policy: None,
                        review_required: None,
                        ticket: Some("PDS-1".into()),
                        branch: None,
                        out_of_scope: String::new(),
                    },
                )
                .unwrap();
            store
                .tx(|tx| {
                    tx.execute(
                        "UPDATE tasks SET branch = 'mb/PDS-1_fix-login' WHERE id = ?1",
                        [t.id],
                    )?;
                    Ok(())
                })
                .unwrap();
            t.id
        };
        let core = start_core(dir.path(), &s, Arc::new(NoNotifier)).await.unwrap();
        let t = core.service.get_task(&Actor::Human, id).unwrap().task;
        assert_eq!(t.branch.as_deref(), Some("mb/pds-1_fix-login"));
    }

    #[tokio::test]
    async fn start_core_opens_db_and_serves_mcp_requiring_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("nested");
        let core = start_core(&data_dir, &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        assert!(data_dir.join(DB_FILE).exists());
        let addr = core.mcp_status.clone().unwrap();
        let status = reqwest::Client::new()
            .post(format!("http://{addr}/mcp"))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), 401);
        core.mcp.stop();
    }

    #[tokio::test]
    async fn start_core_recovers_interrupted_launches() {
        use dotic_core::launchers::{LaunchRun, LaunchTrigger};
        use dotic_core::service::NewTask;
        use dotic_core::{Actor, HandoffState, Status};
        let dir = tempfile::tempdir().unwrap();
        let task_id;
        {
            let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
                .await
                .unwrap();
            let l = core
                .service
                .create_launcher(
                    &Actor::Human,
                    dotic_core::service::LauncherInput {
                        project_id: None,
                        needs_repo: false,
                        name: "l".into(),
                        command: "true {id}".into(),
                        working_dir: None,
                        timeout_secs: None,
                        enabled: true,
                    },
                )
                .unwrap();
            let task = core
                .service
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
            task_id = task.id;
            // Fire a hand-off but never run the launch: the app "quit" mid-launch.
            core.service
                .hand_off(&Actor::Human, task.id, Some(l.id), LaunchTrigger::Manual)
                .unwrap();
            core.scheduler_ref.shutdown();
            core.mcp.stop();
        }
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let runs: Vec<LaunchRun> = core
            .service
            .list_launch_runs(&Actor::Human, Some(task_id), None, 10)
            .unwrap();
        assert_eq!(runs.len(), 1);
        let by_launcher = core
            .service
            .list_launch_runs(&Actor::Human, None, runs[0].launcher_id, 10)
            .unwrap();
        assert_eq!(by_launcher, runs);
        assert!(core
            .service
            .list_launch_runs(&Actor::Human, None, None, 10)
            .is_err());
        assert!(runs[0].interrupted);
        assert!(runs[0].ended_at.is_some());
        let task = core.service.get_task(&Actor::Human, task_id).unwrap().task;
        assert_eq!(task.handoff.state, HandoffState::Failed);
        assert_ne!(task.status, Status::Done);
        core.mcp.stop();
    }

    #[tokio::test]
    async fn run_check_now_runs_immediately_and_records_a_run() {
        use dotic_core::checks::{CheckDef, CheckRole, Combinator, NotifyMode, Schedule};
        use dotic_core::service::NewTask;
        use dotic_core::Actor;
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let task = core
            .service
            .create_task(
                &Actor::Human,
                NewTask {
                    title: "probe".into(),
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
        let def = CheckDef {
            command: Some("echo hi".into()),
            working_dir: None,
            schedule: Some(Schedule::Interval { every_secs: 3600 }),
            conditions: vec![],
            combinator: Combinator::All,
            notify_mode: NotifyMode::Always,
            timeout_secs: 10,
            handoff_launcher_id: None,
        };
        let check = core
            .service
            .set_check(&Actor::Human, task.id, CheckRole::Done, def)
            .unwrap();
        let before = core.service.data_fingerprint().unwrap();

        run_check_now(&core.service, &core.scheduler_ref, check.id)
            .unwrap()
            .await
            .unwrap();

        let runs = core
            .service
            .get_check_runs(&Actor::Human, check.id, 10)
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].output.stdout.trim_end(), "hi");
        assert_ne!(core.service.data_fingerprint().unwrap(), before);
        core.mcp.stop();
    }

    #[tokio::test]
    async fn run_check_now_refuses_pending_check() {
        use dotic_core::checks::{CheckDef, CheckRole, Combinator, NotifyMode, Schedule};
        use dotic_core::service::NewTask;
        use dotic_core::Actor;
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let new = NewTask {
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
        };
        let task = core.service.create_task(&Actor::Human, new).unwrap();
        let def = CheckDef {
            command: Some("echo hi".into()),
            working_dir: None,
            schedule: Some(Schedule::Interval { every_secs: 3600 }),
            conditions: vec![],
            combinator: Combinator::All,
            notify_mode: NotifyMode::Always,
            timeout_secs: 10,
            handoff_launcher_id: None,
        };
        let agent = Actor::Agent("cc".into());
        let check = core
            .service
            .set_check(&agent, task.id, CheckRole::Done, def)
            .unwrap();
        assert!(run_check_now(&core.service, &core.scheduler_ref, check.id).is_err());
        let runs = core
            .service
            .get_check_runs(&Actor::Human, check.id, 10)
            .unwrap();
        assert!(runs.is_empty());
        core.mcp.stop();
    }

    #[tokio::test]
    async fn start_core_resolves_bare_pr_numbers_from_the_project_origin() {
        use dotic_core::service::{NewTask, ProjectInput, TaskPatch};
        use dotic_core::Actor;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["remote", "add", "origin", "https://github.com/o/r.git"],
        ] {
            let st = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap();
            assert!(st.success());
        }
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let p = core
            .service
            .create_project(
                &Actor::Human,
                ProjectInput {
                    name: "proj".into(),
                    repo_path: Some(repo.to_str().unwrap().into()),
                    base_branch: Some("main".into()),
                    extra_dirs: vec![],
                    setup_command: None,
                    setup_timeout_secs: None,
                    default_launcher_id: None,
                    review_agent_work: None,
                },
            )
            .unwrap();
        let task = core
            .service
            .create_task(
                &Actor::Human,
                NewTask {
                    title: "t".into(),
                    notes: String::new(),
                    due_at: None,
                    remind_at: None,
                    project: Some(p.name),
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
        let t = core
            .service
            .update_task(
                &Actor::Human,
                task.id,
                TaskPatch {
                    pr_url: Some(Some("12".into())),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(t.pr_url.as_deref(), Some("https://github.com/o/r/pull/12"));
        core.mcp.stop();
    }

    #[tokio::test]
    async fn start_core_keeps_running_when_port_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let core = start_core(dir.path(), &settings(port), Arc::new(NoNotifier))
            .await
            .unwrap();
        assert_eq!(
            core.mcp_status.unwrap_err(),
            format!("MCP server couldn't start: port {port} is in use")
        );
        // The core itself still works.
        assert_eq!(core.service.data_fingerprint().unwrap(), (0, 0, 0, 0, 0));
    }

    #[tokio::test]
    async fn mcp_restart_moves_the_server_to_the_new_port() {
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let old = core.mcp_status.unwrap();
        let new = core.mcp.start(0).await.unwrap();
        assert_ne!(old.port(), new.port());
        let http = reqwest::Client::new();
        let st = http.post(format!("http://{new}/mcp")).send().await.unwrap();
        assert_eq!(st.status().as_u16(), 401);
        // The old listener shuts down once cancelled.
        let mut closed = false;
        for _ in 0..50 {
            if http.post(format!("http://{old}/mcp")).send().await.is_err() {
                closed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(closed, "old MCP server still answering");
        core.mcp.stop();
    }

    #[tokio::test]
    async fn failed_port_change_keeps_the_old_server_running() {
        let dir = tempfile::tempdir().unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        let old = core.mcp_status.clone().unwrap();
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        assert_eq!(
            core.mcp.start(port).await.unwrap_err(),
            format!("MCP server couldn't start: port {port} is in use")
        );
        // Give a wrongly cancelled server time to shut down.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let st = reqwest::Client::new()
            .post(format!("http://{old}/mcp"))
            .send()
            .await
            .expect("old MCP server must keep answering");
        assert_eq!(st.status().as_u16(), 401);
        core.mcp.stop();
    }

    #[tokio::test]
    async fn current_port_follows_restarts_and_leftover_configs_are_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let leftover = dir.path().join("launch-mcp").join("run-9.json");
        std::fs::create_dir_all(leftover.parent().unwrap()).unwrap();
        std::fs::write(&leftover, "{}").unwrap();
        let core = start_core(dir.path(), &settings(0), Arc::new(NoNotifier))
            .await
            .unwrap();
        assert!(!leftover.exists());
        assert_eq!(
            core.mcp.current_port(),
            core.mcp_status.clone().unwrap().port()
        );
        let new = core.mcp.start(0).await.unwrap();
        assert_eq!(core.mcp.current_port(), new.port());
        core.mcp.stop();
    }
}
