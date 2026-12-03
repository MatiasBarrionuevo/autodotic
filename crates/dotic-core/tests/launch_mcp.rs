#![cfg(unix)]
//! Per-run MCP config: the token minted for a launch, its private config
//! file, and their cleanup on every outcome.

use async_trait::async_trait;
use chrono::{TimeZone, Utc};
use dotic_core::checks::RunOutput;
use dotic_core::launch_mcp::{remove_config, write_config};
use dotic_core::launchers::{LaunchRun, LaunchTrigger};
use dotic_core::notify::RecordingNotifier;
use dotic_core::projects::TaskWorkspace;
use dotic_core::scheduler::{CommandRunner, FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::tokens;
use dotic_core::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn tmp(label: &str) -> PathBuf {
    use std::sync::atomic::AtomicU32;
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "dotic-lmcp-{label}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// Records the config file's content as seen while the launcher "runs".
#[derive(Default)]
struct Probe {
    seen: Mutex<Vec<Option<String>>>,
    path: Mutex<Option<PathBuf>>,
    hang: bool,
}

#[async_trait]
impl CommandRunner for Probe {
    async fn run(&self, _cmd: &str, _dir: Option<&Path>, _t: Duration) -> RunOutput {
        let p = self.path.lock().unwrap().clone().unwrap();
        self.seen
            .lock()
            .unwrap()
            .push(std::fs::read_to_string(p).ok());
        if self.hang {
            std::future::pending::<()>().await;
        }
        RunOutput {
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
            timed_out: false,
            truncated: false,
        }
    }
}

struct Env {
    svc: Service,
    store: Arc<Store>,
    dir: PathBuf,
    l: i64,
    now: chrono::DateTime<Utc>,
}

fn env() -> Env {
    let now = Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(now));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let dir = tmp("mcp").join("launch-mcp");
    let svc = Service::new(store.clone(), clock).with_launch_mcp_dir(dir.clone());
    let l = svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "Claude".into(),
                command: "agent --mcp-config {mcp_config} {id}".into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id;
    Env {
        svc,
        store,
        dir,
        l,
        now,
    }
}

fn task(svc: &Service) -> i64 {
    svc.create_task(
        &Actor::Human,
        NewTask {
            title: "Fix it".into(),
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
    .unwrap()
    .id
}

fn ticket(e: &Env, id: i64) -> HandoffTicket {
    e.svc
        .hand_off(&Actor::Human, id, Some(e.l), LaunchTrigger::Manual)
        .unwrap()
}

fn sched(e: &Env, runner: Arc<dyn CommandRunner>, port: Arc<AtomicU16>) -> Arc<Scheduler> {
    Arc::new(
        Scheduler::new(
            e.svc.clone(),
            runner,
            Arc::new(RecordingNotifier::default()),
        )
        .with_mcp_port(Arc::new(move || port.load(Ordering::SeqCst))),
    )
}

fn token_live(e: &Env, plaintext: &str) -> bool {
    tokens::verify_token(&e.store, plaintext, e.now)
        .unwrap()
        .is_some()
}

#[test]
fn config_file_has_exact_json_and_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("cfg").join("nested").join("launch-mcp");
    let path = dir.join("run-7.json");
    write_config(&path, 4817, "adt_abc").unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        r#"{"mcpServers":{"auto-dotic":{"type":"http","url":"http://127.0.0.1:4817/mcp","headers":{"Authorization":"Bearer adt_abc"}}}}"#
    );
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Rewriting a file that was loosened tightens it again.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    write_config(&path, 1, "adt_x").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    remove_config(&path);
    remove_config(&path); // already gone: fine
    assert!(!path.exists());
}

#[tokio::test]
async fn launch_writes_config_then_removes_it_and_token() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    assert_eq!(mcp.path, e.dir.join(format!("run-{}.json", t.run_id)));
    assert!(token_live(&e, &mcp.token));
    let probe = Arc::new(Probe::default());
    *probe.path.lock().unwrap() = Some(mcp.path.clone());
    let s = sched(&e, probe.clone(), Arc::new(AtomicU16::new(4817)));
    let run_id = t.run_id;
    let name = format!("launch #{run_id} (Claude)");
    let outcome = s.launch(t).await;
    assert!(matches!(outcome, LaunchOutcome::Incomplete));
    let seen = probe.seen.lock().unwrap().clone();
    let body = seen[0]
        .clone()
        .expect("file exists while the launcher runs");
    assert!(body.contains("http://127.0.0.1:4817/mcp"));
    assert!(body.contains(&format!("Bearer {}", mcp.token)));
    assert!(!mcp.path.exists());
    assert!(!token_live(&e, &mcp.token));
    // Not even a revoked row is left behind.
    assert!(tokens::list_tokens(&e.store).unwrap().is_empty());
    assert!(e
        .store
        .dump_table_text("agent_tokens")
        .unwrap()
        .iter()
        .all(|c| !c.contains(&name)));
}

#[tokio::test]
async fn cancel_removes_config_and_token() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    let probe = Arc::new(Probe {
        hang: true,
        ..Default::default()
    });
    *probe.path.lock().unwrap() = Some(mcp.path.clone());
    let s = sched(&e, probe.clone(), Arc::new(AtomicU16::new(1)));
    let s2 = s.clone();
    let h = tokio::spawn(async move { s2.launch(t).await });
    for _ in 0..100 {
        if mcp.path.exists() && !probe.seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(mcp.path.exists());
    s.shutdown();
    let outcome = h.await.unwrap();
    assert!(matches!(outcome, LaunchOutcome::Interrupted));
    assert!(!mcp.path.exists());
    assert!(!token_live(&e, &mcp.token));
}

#[tokio::test]
async fn failed_launch_removes_config_and_token() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    let runner = Arc::new(FakeRunner::with_exit_codes(&[3]));
    let s = sched(&e, runner, Arc::new(AtomicU16::new(1)));
    let outcome = s.launch(t).await;
    assert!(matches!(outcome, LaunchOutcome::Failed(_)));
    assert!(!mcp.path.exists());
    assert!(!token_live(&e, &mcp.token));
}

#[tokio::test]
async fn unwritable_config_fails_the_run_without_starting_the_launcher() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    // A file where the folder should be: the write cannot succeed.
    std::fs::create_dir_all(e.dir.parent().unwrap()).unwrap();
    std::fs::write(&e.dir, "in the way").unwrap();
    let runner = Arc::new(FakeRunner::with_exit_codes(&[0]));
    let s = sched(&e, runner.clone(), Arc::new(AtomicU16::new(1)));
    let outcome = s.launch(t).await;
    assert!(matches!(outcome, LaunchOutcome::Failed(_)));
    assert_eq!(runner.calls(), 0);
    assert!(!token_live(&e, &mcp.token));
}

#[tokio::test]
async fn uses_current_port() {
    let e = env();
    let port = Arc::new(AtomicU16::new(4000));
    let mut urls = Vec::new();
    for p in [4000u16, 5000] {
        port.store(p, Ordering::SeqCst);
        let id = task(&e.svc);
        let t = ticket(&e, id);
        let probe = Arc::new(Probe::default());
        *probe.path.lock().unwrap() = Some(t.mcp.as_ref().unwrap().path.clone());
        sched(&e, probe.clone(), port.clone()).launch(t).await;
        let body = probe.seen.lock().unwrap()[0].clone().unwrap();
        urls.push(body);
    }
    assert!(urls[0].contains("127.0.0.1:4000/mcp"));
    assert!(urls[1].contains("127.0.0.1:5000/mcp"));
}

#[test]
fn interrupted_run_tokens_deleted_on_recover() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.unwrap();
    assert!(token_live(&e, &mcp.token));
    e.svc.recover_interrupted_launches().unwrap();
    assert!(!token_live(&e, &mcp.token));
}

#[test]
fn launch_tokens_hidden_from_list_tokens() {
    let e = env();
    let (_, plain) = tokens::create_token(&e.store, "claude-code", e.now).unwrap();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    assert!(token_live(&e, &t.mcp.as_ref().unwrap().token));
    let names: Vec<String> = tokens::list_tokens(&e.store)
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, vec!["claude-code".to_string()]);
    assert!(token_live(&e, &plain));
}

/// A finished-launch run attached to a live workspace of a done task.
fn run_with_workspace(e: &Env) -> (i64, i64, i64) {
    let (a, b, c, _) = run_with_workspace_plan(e);
    (a, b, c)
}

fn run_with_workspace_plan(e: &Env) -> (i64, i64, i64, WorkspacePlan) {
    let id = task(&e.svc);
    let t = ticket(e, id);
    let repo = e.dir.parent().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let project = e
        .svc
        .create_project(
            &Actor::Human,
            ProjectInput {
                name: "My App".into(),
                repo_path: Some(repo.to_str().unwrap().into()),
                base_branch: None,
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap();
    let plan = WorkspacePlan {
        project_id: project.id,
        repo_path: repo.to_str().unwrap().into(),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 60,
    };
    let ws: TaskWorkspace = e
        .svc
        .begin_workspace(id, &plan, &repo.join("wt"), "main", None)
        .unwrap();
    e.svc.attach_workspace(t.run_id, ws.id).unwrap();
    e.svc
        .finish_launch(
            t.run_id,
            RunOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            },
            false,
        )
        .unwrap();
    (id, t.run_id, ws.id, plan)
}

#[test]
fn continue_mcp_keeps_run_identity() {
    let e = env();
    let (_, run_id, ws) = run_with_workspace(&e);
    let m = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    assert_eq!(m.path, e.dir.join(format!("continue-ws-{ws}.json")));
    let name = tokens::verify_token(&e.store, &m.token, e.now).unwrap();
    assert_eq!(name.unwrap(), format!("launch #{run_id} (Claude)"));
    assert!(tokens::list_tokens(&e.store).unwrap().is_empty());
    // A second Continue replaces the token: the first plaintext is dead.
    let m2 = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    assert!(!token_live(&e, &m.token));
    assert!(token_live(&e, &m2.token));
}

#[test]
fn continue_token_removed_with_workspace() {
    let e = env();
    let (task_id, run_id, ws) = run_with_workspace(&e);
    let m = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    write_config(&m.path, 1, &m.token).unwrap();
    // The task is open: not a cleanup candidate, nothing is removed.
    assert!(!e.svc.workspace_removed(ws).unwrap());
    assert!(token_live(&e, &m.token));
    assert!(m.path.exists());
    e.svc.complete_task(&Actor::Human, task_id).unwrap();
    assert!(e.svc.workspace_removed(ws).unwrap());
    assert!(!token_live(&e, &m.token));
    assert!(!m.path.exists());
}

#[test]
fn debug_output_never_shows_the_plaintext_token() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    for shown in [format!("{mcp:?}"), format!("{t:?}")] {
        assert!(!shown.contains(&mcp.token), "token leaked: {shown}");
        assert!(shown.contains("<redacted>"));
    }
    let _: Option<LaunchRun> = None;
}

#[test]
fn reserved_names_are_refused_even_for_app_tokens() {
    // `create_token` is the public way in and refuses "human".
    let e = env();
    assert!(tokens::create_token(&e.store, "human", e.now).is_err());
}

fn continue_file(e: &Env, ws: i64) -> PathBuf {
    let m = e.dir.join(format!("continue-ws-{ws}.json"));
    write_config(&m, 1, "x").unwrap();
    m
}

#[test]
fn replaced_workspace_row_loses_its_continue_token_and_file() {
    let e = env();
    let (task_id, run_id, ws, plan) = run_with_workspace_plan(&e);
    let m = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    write_config(&m.path, 1, &m.token).unwrap();
    let other = e.dir.parent().unwrap().join("renamed-wt");
    let new = e
        .svc
        .begin_workspace(task_id, &plan, &other, "main", None)
        .unwrap();
    assert_ne!(new.id, ws);
    assert!(!token_live(&e, &m.token));
    assert!(!m.path.exists());
    // The run's workspace is removed now: Continue is refused.
    assert!(e.svc.continue_mcp(run_id, &e.dir).is_err());
}

#[test]
fn kept_workspace_of_closed_task_loses_continue_token_on_sweep() {
    let e = env();
    let (task_id, run_id, ws) = run_with_workspace(&e);
    let m = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    write_config(&m.path, 1, &m.token).unwrap();
    e.svc.sweep_continue_tokens().unwrap();
    assert!(token_live(&e, &m.token), "open task keeps its token");
    e.svc.complete_task(&Actor::Human, task_id).unwrap();
    assert!(e.svc.keep_workspace(ws, "unsaved work").unwrap());
    assert!(!e.svc.workspace_removed(ws).unwrap());
    e.svc.sweep_continue_tokens().unwrap();
    assert!(!token_live(&e, &m.token));
    assert!(!m.path.exists());
    assert!(e.svc.continue_mcp(run_id, &e.dir).is_err());
}

#[test]
fn deleted_task_loses_continue_token_on_sweep() {
    let e = env();
    let (task_id, run_id, ws) = run_with_workspace(&e);
    let m = e.svc.continue_mcp(run_id, &e.dir).unwrap();
    let file = continue_file(&e, ws);
    // `delete_task` refuses while a workspace is live, so the rows go directly.
    e.store
        .tx(|tx| {
            tx.execute("DELETE FROM task_workspaces WHERE task_id = ?1", [task_id])?;
            tx.execute("DELETE FROM tasks WHERE id = ?1", [task_id])?;
            Ok(())
        })
        .unwrap();
    e.svc.sweep_continue_tokens().unwrap();
    assert!(!token_live(&e, &m.token));
    assert!(!file.exists());
}

#[tokio::test]
async fn port_zero_fails_the_run_before_the_launcher() {
    let e = env();
    let id = task(&e.svc);
    let t = ticket(&e, id);
    let mcp = t.mcp.clone().unwrap();
    let runner = Arc::new(FakeRunner::with_exit_codes(&[0]));
    let s = sched(&e, runner.clone(), Arc::new(AtomicU16::new(0)));
    match s.launch(t).await {
        LaunchOutcome::Failed(r) => assert!(r.contains("MCP server isn't running"), "{r}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(runner.calls(), 0);
    assert!(!mcp.path.exists());
    assert!(!token_live(&e, &mcp.token));
}

#[tokio::test]
async fn session_cleared_when_the_mcp_config_cannot_be_written() {
    let e = env();
    let l = e
        .svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "S".into(),
                command: "agent {mcp_config} --session-id {session_id} {id}".into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id;
    let id = task(&e.svc);
    let t = e
        .svc
        .hand_off(&Actor::Human, id, Some(l), LaunchTrigger::Manual)
        .unwrap();
    let run_id = t.run_id;
    assert!(t.session_id.is_some());
    let runner = Arc::new(FakeRunner::with_exit_codes(&[0]));
    let s = sched(&e, runner.clone(), Arc::new(AtomicU16::new(0)));
    assert!(matches!(s.launch(t).await, LaunchOutcome::Failed(_)));
    assert_eq!(runner.calls(), 0);
    let run = e.svc.launch_run(&Actor::Human, run_id).unwrap();
    assert_eq!(run.session_id, None);
}
