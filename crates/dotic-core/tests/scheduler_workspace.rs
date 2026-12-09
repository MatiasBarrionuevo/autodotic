#![cfg(unix)]
//! Launches run in the task's worktree (real git in temp dirs, scripted
//! launcher runs), and the tick's cleanup sweep removes worktrees of closed
//! tasks unless they hold unsaved work.

use chrono::{TimeZone, Utc};
use dotic_core::checks::RunOutput;
use dotic_core::launchers::{LaunchRun, LaunchTrigger};
use dotic_core::notify::RecordingNotifier;
use dotic_core::projects::Project;
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::workspace::{worktree_dir, Git, ShellGit};
use dotic_core::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn tmp(label: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!(
        "dotic-schedws-{label}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p.canonicalize().unwrap()
}

fn config(dir: &Path) {
    sh(dir, &["config", "user.name", "T"]);
    sh(dir, &["config", "user.email", "t@example.com"]);
    sh(dir, &["config", "commit.gpgsign", "false"]);
}

/// Bare origin with `main`; returns (base dir, clone).
fn repo(label: &str) -> (PathBuf, PathBuf) {
    let base = tmp(label);
    let origin = base.join("origin.git");
    sh(&base, &["init", "--bare", "-b", "main", "origin.git"]);
    let seed = base.join("seed");
    sh(&base, &["clone", origin.to_str().unwrap(), "seed"]);
    config(&seed);
    sh(&seed, &["checkout", "-b", "main"]);
    std::fs::write(seed.join("a.txt"), "one\n").unwrap();
    sh(&seed, &["add", "."]);
    sh(&seed, &["commit", "-m", "init"]);
    sh(&seed, &["push", "origin", "main"]);
    let main = base.join("main");
    sh(&base, &["clone", origin.to_str().unwrap(), "main"]);
    config(&main);
    (base, main)
}

struct Env {
    svc: Service,
    runner: Arc<FakeRunner>,
    notes: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
    root: PathBuf,
    repo: PathBuf,
    project: Project,
    l: i64,
    owner: Arc<std::sync::Mutex<Option<String>>>,
}

fn setup(label: &str, setup_cmd: Option<&str>, runner: FakeRunner) -> Env {
    setup_git(
        label,
        setup_cmd,
        runner,
        Arc::new(ShellGit::with_shell("/bin/sh")),
    )
}

fn setup_git(label: &str, setup_cmd: Option<&str>, runner: FakeRunner, git: Arc<dyn Git>) -> Env {
    let (base, repo) = repo(label);
    let clock = Arc::new(FakeClock::new(
        Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap(),
    ));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let owner = Arc::new(std::sync::Mutex::new(Some("dev".to_string())));
    let o = owner.clone();
    let svc =
        Service::new(store, clock).with_branch_owner(Arc::new(move || o.lock().unwrap().clone()));
    let project = svc
        .create_project(
            &Actor::Human,
            ProjectInput {
                name: "My App".into(),
                repo_path: Some(repo.to_str().unwrap().into()),
                base_branch: None,
                extra_dirs: vec![],
                setup_command: setup_cmd.map(String::from),
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap();
    let l = svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "L".into(),
                command: "run {id}".into(),
                // Ignored: the task's project has a repo.
                working_dir: Some(base.to_str().unwrap().into()),
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id;
    let runner = Arc::new(runner);
    let notes = Arc::new(RecordingNotifier::default());
    let root = base.join("worktrees");
    let sched = Arc::new(
        Scheduler::new(svc.clone(), runner.clone(), notes.clone())
            .with_workspaces(git, root.clone()),
    );
    Env {
        svc,
        runner,
        notes,
        sched,
        root,
        repo,
        project,
        l,
        owner,
    }
}

fn scheduler(
    svc: &Service,
    runner: &Arc<FakeRunner>,
    notes: &Arc<RecordingNotifier>,
    root: &Path,
) -> Arc<Scheduler> {
    Arc::new(
        Scheduler::new(svc.clone(), runner.clone(), notes.clone()).with_workspaces(
            Arc::new(ShellGit::with_shell("/bin/sh")),
            root.to_path_buf(),
        ),
    )
}

fn task(env: &Env) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "Fix it".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: Some("My App".into()),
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

fn ticket(env: &Env, id: i64) -> HandoffTicket {
    env.svc
        .hand_off(&Actor::Human, id, Some(env.l), LaunchTrigger::Manual)
        .unwrap()
}

fn runs(env: &Env, id: i64) -> Vec<LaunchRun> {
    env.svc
        .list_launch_runs(&Actor::Human, Some(id), None, 50)
        .unwrap()
}

fn wt(env: &Env, id: i64) -> PathBuf {
    worktree_dir(&env.root, &env.project, id)
}

fn out(code: i32, stderr: &str) -> RunOutput {
    RunOutput {
        exit_code: Some(code),
        stdout: String::new(),
        stderr: stderr.into(),
        timed_out: false,
        truncated: false,
    }
}

/// Real git that pauses once, before the first call `matches` picks, until
/// the test resumes it.
struct GatedGit {
    inner: ShellGit,
    matches: fn(&[&str]) -> bool,
    armed: std::sync::atomic::AtomicBool,
    paused: tokio::sync::Notify,
    resume: tokio::sync::Notify,
}

impl GatedGit {
    fn new(matches: fn(&[&str]) -> bool) -> Arc<Self> {
        Arc::new(Self {
            inner: ShellGit::with_shell("/bin/sh"),
            matches,
            armed: false.into(),
            paused: Default::default(),
            resume: Default::default(),
        })
    }
}

#[async_trait::async_trait]
impl Git for GatedGit {
    async fn git(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> RunOutput {
        if (self.matches)(args) && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.paused.notify_one();
            self.resume.notified().await;
        }
        self.inner.git(args, cwd, timeout).await
    }
}

fn reopen(env: &Env, id: i64) {
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(Status::Open),
                ..Default::default()
            },
        )
        .unwrap();
}

fn agent() -> Actor {
    Actor::Agent("code".into())
}

async fn tick(env: &Env) {
    env.sched.tick().unwrap().finish().await;
}

fn activity(env: &Env, id: i64) -> Vec<(Actor, String)> {
    env.svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .activity
        .into_iter()
        .map(|a| (a.actor, a.action))
        .collect()
}

#[tokio::test]
async fn launch_runs_launcher_in_worktree() {
    let env = setup("inwt", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;

    let dir = wt(&env, id);
    assert_eq!(env.runner.dirs(), vec![Some(dir.clone())]);
    assert_ne!(dir, env.repo);
    assert!(dir.join("a.txt").exists());
    let run = &runs(&env, id)[0];
    let ws = run.workspace_id.expect("run has a workspace");
    let live = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(live.id, ws);
    assert_eq!(live.path, dir.to_str().unwrap());
    assert_eq!(live.base_ref, "origin/main");
}

#[tokio::test]
async fn relaunch_reuses_worktree_and_skips_setup() {
    let env = setup(
        "reuse",
        Some("make deps"),
        FakeRunner::with_exit_codes(&[0]),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    std::fs::write(wt(&env, id).join("marker"), "x").unwrap();
    env.sched.launch(ticket(&env, id)).await;

    assert_eq!(env.runner.commands(), vec!["make deps", "run 1", "run 1"]);
    assert!(wt(&env, id).join("marker").exists(), "reused as is");
    let r = runs(&env, id);
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].workspace_id, r[1].workspace_id);
    assert!(r[0].workspace_id.is_some());
}

#[tokio::test]
async fn setup_failure_fails_run_without_launcher() {
    let env = setup(
        "setupfail",
        Some("make deps"),
        FakeRunner::with_outputs(vec![out(2, "\nnpm ERR! missing lockfile\nmore")]),
    );
    let id = task(&env);
    let outcome = env.sched.launch(ticket(&env, id)).await;

    assert_eq!(
        outcome,
        LaunchOutcome::Failed("setup: npm ERR! missing lockfile".into())
    );
    assert_eq!(env.runner.commands(), vec!["make deps"]);
    assert_eq!(env.runner.dirs(), vec![Some(wt(&env, id))]);
    let run = &runs(&env, id)[0];
    assert!(run.ended_at.is_some());
    assert_eq!(
        run.output.as_ref().unwrap().stderr,
        "setup: npm ERR! missing lockfile\nsetup: more\n"
    );
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(!ws.setup_ok);
    assert!(
        env.notes
            .all()
            .iter()
            .any(|n| n.body
                == format!("⚠️ Launch failed for #{id}: setup: npm ERR! missing lockfile"))
    );
}

#[tokio::test]
async fn setup_reruns_after_interrupted_setup() {
    let env = setup(
        "interrupt",
        Some("make deps"),
        FakeRunner::with_exit_codes(&[0]).delayed(Duration::from_secs(60)),
    );
    let id = task(&env);
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let h = tokio::spawn(async move { sched.launch(t).await });
    while env.runner.calls() < 1 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    env.sched.shutdown();
    assert_eq!(h.await.unwrap(), LaunchOutcome::Interrupted);
    assert_eq!(env.runner.commands(), vec!["make deps"]);
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(!ws.setup_ok);

    // Next app start: setup runs again, then the launcher.
    let runner = Arc::new(FakeRunner::with_exit_codes(&[0]));
    let sched = scheduler(&env.svc, &runner, &env.notes, &env.root);
    sched.launch(ticket(&env, id)).await;
    assert_eq!(runner.commands(), vec!["make deps", "run 1"]);
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(ws.setup_ok);
}

#[tokio::test]
async fn git_failure_fails_run() {
    let env = setup("gitfail", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    std::fs::remove_dir_all(&env.repo).unwrap();
    let outcome = env.sched.launch(ticket(&env, id)).await;

    assert!(
        matches!(&outcome, LaunchOutcome::Failed(r) if r.contains(env.repo.to_str().unwrap())),
        "{outcome:?}"
    );
    assert!(env.runner.commands().is_empty(), "launcher never started");
    assert!(runs(&env, id)[0].ended_at.is_some());
}

#[tokio::test]
async fn launch_without_workspaces_configured_fails() {
    let env = setup("noconf", None, FakeRunner::with_exit_codes(&[0]));
    let sched = Arc::new(Scheduler::new(
        env.svc.clone(),
        env.runner.clone(),
        env.notes.clone(),
    ));
    let id = task(&env);
    let outcome = sched.launch(ticket(&env, id)).await;
    assert_eq!(
        outcome,
        LaunchOutcome::Failed("workspaces are not configured".into())
    );
    assert!(env.runner.commands().is_empty());
}

#[tokio::test]
async fn done_task_worktree_removed_on_tick() {
    let env = setup("done", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    tick(&env).await;
    assert!(dir.exists(), "open task keeps its worktree");

    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    assert!(!dir.exists());
    assert!(!sh(&env.repo, &["worktree", "list"]).contains(dir.to_str().unwrap()));
    assert!(env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn not_removed_while_launch_running_then_removed_after() {
    let env = setup(
        "running",
        None,
        FakeRunner::with_exit_codes(&[0]).delayed(Duration::from_millis(1500)),
    );
    let id = task(&env);
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let h = tokio::spawn(async move { sched.launch(t).await });
    while env.runner.calls() < 1 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The agent completes the task before its process exits (review off:
    // the repo project would otherwise send it to Awaiting review).
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                review_required: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    env.svc.claim_task(&agent(), id).unwrap();
    env.svc.complete_task(&agent(), id).unwrap();
    tick(&env).await;
    assert!(
        wt(&env, id).exists(),
        "never removed under a running launch"
    );

    assert_eq!(h.await.unwrap(), LaunchOutcome::Completed);
    tick(&env).await;
    assert!(!wt(&env, id).exists());
}

#[tokio::test]
async fn kept_with_unpushed_commit_notifies_once() {
    let env = setup("kept", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    config(&dir);
    std::fs::write(dir.join("b.txt"), "work\n").unwrap();
    sh(&dir, &["add", "."]);
    sh(&dir, &["commit", "-m", "agent work"]);
    env.svc.complete_task(&Actor::Human, id).unwrap();

    tick(&env).await;
    tick(&env).await;
    assert!(dir.exists());
    let kept: Vec<_> = env
        .notes
        .all()
        .into_iter()
        .filter(|n| n.body.starts_with("Kept workspace"))
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        kept[0].body,
        format!("Kept workspace for #{id}: 1 unpushed commit(s)")
    );
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(ws.keep_reason.as_deref(), Some("1 unpushed commit(s)"));
}

#[tokio::test]
async fn cancelled_task_also_cleaned() {
    let env = setup("cancel", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    tick(&env).await;
    assert!(!wt(&env, id).exists());
}

#[tokio::test]
async fn missing_folder_is_just_marked_removed() {
    let env = setup("gone", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    std::fs::remove_dir_all(wt(&env, id)).unwrap();
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    assert!(env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .is_none());
    assert!(!sh(&env.repo, &["worktree", "list"]).contains("task-"));
}

#[tokio::test]
async fn workspace_activity_logged() {
    let env = setup("activity", None, FakeRunner::with_exit_codes(&[0]));
    // One task kept, then removed after its work is pushed.
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    config(&dir);
    std::fs::write(dir.join("b.txt"), "work\n").unwrap();
    sh(&dir, &["add", "."]);
    sh(&dir, &["commit", "-m", "agent work"]);
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    tick(&env).await;

    let sys: Vec<String> = activity(&env, id)
        .into_iter()
        .filter(|(a, act)| *a == Actor::System && act.starts_with("workspace_"))
        .map(|(_, act)| act)
        .collect();
    assert_eq!(sys, vec!["workspace_created", "workspace_kept"]);

    // Another task whose worktree is clean: created then removed.
    let id2 = task(&env);
    env.sched.launch(ticket(&env, id2)).await;
    env.svc.complete_task(&Actor::Human, id2).unwrap();
    tick(&env).await;
    let sys: Vec<String> = activity(&env, id2)
        .into_iter()
        .filter(|(a, act)| *a == Actor::System && act.starts_with("workspace_"))
        .map(|(_, act)| act)
        .collect();
    assert_eq!(sys, vec!["workspace_created", "workspace_removed"]);
}

#[tokio::test]
async fn setup_output_stored_on_run_prefixed() {
    let setup_out = RunOutput {
        exit_code: Some(0),
        stdout: "installed\n\n".into(),
        stderr: "warn deprecated\n".into(),
        timed_out: false,
        truncated: false,
    };
    let launcher_out = RunOutput {
        exit_code: Some(1),
        stdout: "agent log\n".into(),
        stderr: "boom\n".into(),
        timed_out: false,
        truncated: false,
    };
    let env = setup(
        "setupout",
        Some("make deps"),
        FakeRunner::with_outputs(vec![setup_out, launcher_out]),
    );
    let id = task(&env);
    let outcome = env.sched.launch(ticket(&env, id)).await;

    // The launcher's own error names the failure, not the setup's warnings.
    assert_eq!(outcome, LaunchOutcome::Failed("boom".into()));
    let stored = runs(&env, id)[0].output.clone().unwrap();
    assert_eq!(
        stored.stdout,
        "setup: installed\nsetup: warn deprecated\nagent log\n"
    );
    assert_eq!(stored.stderr, "boom\n");
}

fn is_rev_list(args: &[&str]) -> bool {
    args.first() == Some(&"rev-list")
}

fn is_worktree_remove(args: &[&str]) -> bool {
    args.starts_with(&["worktree", "remove"])
}

/// Closes the task, starts a tick and waits until its cleanup pauses at the gate.
async fn close_and_pause_cleanup(
    env: &Env,
    gate: &GatedGit,
    id: i64,
) -> dotic_core::scheduler::Tick {
    env.svc.complete_task(&Actor::Human, id).unwrap();
    gate.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let tick = env.sched.tick().unwrap();
    assert_eq!(tick.cleanups.len(), 1);
    gate.paused.notified().await;
    tick
}

#[tokio::test]
async fn cleanup_rechecks_before_removing_when_task_relaunched() {
    let gate = GatedGit::new(is_rev_list);
    let env = setup_git(
        "race-a",
        None,
        FakeRunner::with_exit_codes(&[0]),
        gate.clone(),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();

    // Paused between `git status` and `rev-list` (unsaved_work).
    let tick = close_and_pause_cleanup(&env, &gate, id).await;
    reopen(&env, id);
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let launch = tokio::spawn(async move { sched.launch(t).await });
    gate.resume.notify_one();
    tick.finish().await;
    launch.await.unwrap();

    let dir = wt(&env, id);
    assert!(dir.exists(), "relaunched worktree is not removed");
    let live = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(live.id, ws.id);
    assert!(live.keep_reason.is_none());
    assert_eq!(runs(&env, id)[0].workspace_id, Some(ws.id));
    assert_eq!(env.runner.dirs().last().unwrap(), &Some(dir));
}

#[tokio::test]
async fn launch_waits_for_cleanup_removing_its_worktree() {
    let gate = GatedGit::new(is_worktree_remove);
    let env = setup_git(
        "race-b",
        None,
        FakeRunner::with_exit_codes(&[0]),
        gate.clone(),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();

    // Paused after the re-check passed, just before `git worktree remove`.
    let tick = close_and_pause_cleanup(&env, &gate, id).await;
    reopen(&env, id);
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let launch = tokio::spawn(async move { sched.launch(t).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.runner.calls(), 1, "the launch waits for the cleanup");

    gate.resume.notify_one();
    tick.finish().await;
    launch.await.unwrap();

    let dir = wt(&env, id);
    assert!(dir.join("a.txt").exists(), "re-created for the new launch");
    assert!(sh(&env.repo, &["worktree", "list"]).contains(dir.to_str().unwrap()));
    let live = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(live.id, ws.id, "the row stayed live");
    assert_eq!(runs(&env, id)[0].workspace_id, Some(ws.id));
    assert_eq!(env.runner.calls(), 2);
    assert_eq!(env.runner.dirs().last().unwrap(), &Some(dir));
    assert!(!activity(&env, id)
        .iter()
        .any(|(_, a)| a == "workspace_removed"));
}

#[tokio::test]
async fn manual_remove_makes_a_racing_launch_wait_and_recreate() {
    let gate = GatedGit::new(is_worktree_remove);
    let env = setup_git(
        "race-manual",
        None,
        FakeRunner::with_exit_codes(&[0, 0]),
        gate.clone(),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    let dir = wt(&env, id);
    assert!(dir.exists());

    // The (open) task's manual Remove pauses just before `git worktree remove`.
    gate.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let sched = env.sched.clone();
    let remove = tokio::spawn(async move {
        sched
            .remove_workspace_manually(&Actor::Human, ws.id, false)
            .await
    });
    gate.paused.notified().await;
    // A second Remove is refused while the first holds the slot.
    let e = env
        .sched
        .remove_workspace_manually(&Actor::Human, ws.id, false)
        .await
        .unwrap_err();
    assert!(e.contains("being cleaned up"), "{e}");
    // A hand-off fires meanwhile; its launch must wait for the removal.
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let launch = tokio::spawn(async move { sched.launch(t).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(env.runner.calls(), 1, "the launch waits for the removal");

    gate.resume.notify_one();
    // The launch started meanwhile, so the service refuses to mark it removed.
    let e = remove.await.unwrap().unwrap_err();
    assert!(e.contains("a launch is still running"), "{e}");
    launch.await.unwrap();

    assert_eq!(env.runner.calls(), 2);
    assert!(dir.exists(), "re-created for the new launch");
    assert!(sh(&env.repo, &["worktree", "list"]).contains(dir.to_str().unwrap()));
    assert_eq!(env.runner.dirs().last().unwrap(), &Some(dir.clone()));
    let live = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(runs(&env, id)[0].workspace_id, Some(live.id));
    assert!(!activity(&env, id)
        .iter()
        .any(|(_, a)| a == "workspace_removed"));
}

#[tokio::test]
async fn manual_remove_without_race_removes_folder_and_row() {
    let gate = GatedGit::new(is_worktree_remove);
    let env = setup_git("manual-ok", None, FakeRunner::with_exit_codes(&[0]), gate);
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let ws = env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .unwrap();
    env.sched
        .remove_workspace_manually(&Actor::Human, ws.id, false)
        .await
        .unwrap();
    assert!(!wt(&env, id).exists());
    assert!(env
        .svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
        .is_none());
    assert!(activity(&env, id)
        .iter()
        .any(|(a, n)| *a == Actor::Human && n == "workspace_removed"));
}

fn live(env: &Env, id: i64) -> Option<dotic_core::projects::TaskWorkspace> {
    env.svc
        .live_workspace(id, env.repo.to_str().unwrap())
        .unwrap()
}

/// Moves the project's repo away (its worktrees' git links break).
fn move_repo(env: &Env) -> PathBuf {
    let moved = env.repo.with_file_name("main-moved");
    std::fs::rename(&env.repo, &moved).unwrap();
    moved
}

fn kept_notes(env: &Env) -> Vec<String> {
    env.notes
        .all()
        .into_iter()
        .map(|n| n.body)
        .filter(|b| b.starts_with("Kept workspace"))
        .collect()
}

#[tokio::test]
async fn sweep_marks_removed_when_repo_and_folder_are_gone() {
    let env = setup("sweep-repo-gone", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    move_repo(&env);
    std::fs::remove_dir_all(wt(&env, id)).unwrap();
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    assert!(live(&env, id).is_none());
    env.svc.delete_task(&Actor::Human, id).unwrap();
}

#[tokio::test]
async fn sweep_keeps_and_notifies_once_when_repo_is_missing() {
    let env = setup("sweep-repo-moved", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    move_repo(&env);
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    tick(&env).await;
    assert!(wt(&env, id).exists());
    let reason = format!(
        "couldn't check for unsaved work: the project's repo folder is missing: {}",
        env.repo.display()
    );
    assert_eq!(
        live(&env, id).unwrap().keep_reason.as_deref(),
        Some(&*reason)
    );
    assert_eq!(
        kept_notes(&env),
        vec![format!("Kept workspace for #{id}: {reason}")]
    );
}

#[tokio::test]
async fn sweep_keeps_and_notifies_once_when_git_check_fails() {
    let env = setup("sweep-git-fails", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    // The worktree's git link is broken: `git status` fails there.
    std::fs::write(wt(&env, id).join(".git"), "gitdir: /nonexistent/dotic\n").unwrap();
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    tick(&env).await;
    assert!(wt(&env, id).exists());
    let reason = live(&env, id).unwrap().keep_reason.unwrap();
    assert!(
        reason.starts_with("couldn't check for unsaved work: "),
        "{reason}"
    );
    assert!(!reason.contains('\n'));
    assert_eq!(
        kept_notes(&env),
        vec![format!("Kept workspace for #{id}: {reason}")]
    );
}

#[tokio::test]
async fn manual_remove_with_repo_missing_needs_force_then_deletes_folder() {
    let env = setup("manual-repo-moved", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let moved = move_repo(&env);
    let ws = live(&env, id).unwrap();
    let e = env
        .sched
        .remove_workspace_manually(&Actor::Human, ws.id, false)
        .await
        .unwrap_err();
    assert_eq!(
        e,
        format!(
            "the project's repo folder is missing: {}",
            env.repo.display()
        )
    );
    assert!(wt(&env, id).exists());
    assert!(live(&env, id).is_some());
    env.sched
        .remove_workspace_manually(&Actor::Human, ws.id, true)
        .await
        .unwrap();
    assert!(!wt(&env, id).exists());
    assert!(live(&env, id).is_none());
    assert!(
        moved.join("a.txt").exists(),
        "the user's checkout is untouched"
    );
    env.svc.delete_task(&Actor::Human, id).unwrap();
}

#[tokio::test]
async fn manual_remove_with_repo_and_folder_gone_just_marks_removed() {
    let env = setup("manual-all-gone", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    move_repo(&env);
    std::fs::remove_dir_all(wt(&env, id)).unwrap();
    let ws = live(&env, id).unwrap();
    env.sched
        .remove_workspace_manually(&Actor::Human, ws.id, false)
        .await
        .unwrap();
    assert!(live(&env, id).is_none());
}

#[tokio::test]
async fn forced_remove_with_repo_missing_never_deletes_outside_the_root() {
    let env = setup("manual-outside", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    move_repo(&env);
    let ws = live(&env, id).unwrap();
    // A scheduler whose worktrees root does not contain this workspace.
    let other_root = tmp("other-root");
    let other = scheduler(&env.svc, &env.runner, &env.notes, &other_root);
    let e = other
        .remove_workspace_manually(&Actor::Human, ws.id, true)
        .await
        .unwrap_err();
    assert!(e.starts_with("refusing to delete"), "{e}");
    assert!(wt(&env, id).exists());
    assert!(live(&env, id).is_some());
}

#[tokio::test]
async fn relaunch_clears_keep_reason_so_the_next_close_reevaluates() {
    let env = setup("rekeep", None, FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    config(&dir);
    std::fs::write(dir.join("b.txt"), "work\n").unwrap();
    sh(&dir, &["add", "."]);
    sh(&dir, &["commit", "-m", "agent work"]);
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    assert!(live(&env, id).unwrap().keep_reason.is_some());

    reopen(&env, id);
    env.sched.launch(ticket(&env, id)).await;
    assert_eq!(live(&env, id).unwrap().keep_reason, None);
    // The agent pushed its work this time; closing removes the worktree.
    sh(&dir, &["push", "origin", "HEAD:refs/heads/agent"]);
    env.svc.complete_task(&Actor::Human, id).unwrap();
    tick(&env).await;
    assert!(live(&env, id).is_none());
    assert!(!dir.exists());
}

fn session_launcher(env: &Env) -> i64 {
    env.svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "S".into(),
                command: "run {id} --session-id {session_id}".into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id
}

#[tokio::test]
async fn session_cleared_when_git_fails_before_the_launcher() {
    let env = setup("sess-gitfail", None, FakeRunner::with_exit_codes(&[0]));
    let l = session_launcher(&env);
    let id = task(&env);
    std::fs::remove_dir_all(&env.repo).unwrap();
    let t = env
        .svc
        .hand_off(&Actor::Human, id, Some(l), LaunchTrigger::Manual)
        .unwrap();
    assert!(t.session_id.is_some());
    let outcome = env.sched.launch(t).await;
    assert!(matches!(outcome, LaunchOutcome::Failed(_)), "{outcome:?}");
    assert!(env.runner.commands().is_empty());
    assert_eq!(
        runs(&env, id)[0].session_id,
        None,
        "no session ever existed"
    );
}

#[tokio::test]
async fn session_cleared_when_setup_fails_but_kept_when_the_launcher_ran() {
    let env = setup(
        "sess-setup",
        Some("make deps"),
        FakeRunner::with_exit_codes(&[1, 0, 0]),
    );
    let l = session_launcher(&env);
    let id = task(&env);
    let hand_off = || {
        env.svc
            .hand_off(&Actor::Human, id, Some(l), LaunchTrigger::Manual)
            .unwrap()
    };
    env.sched.launch(hand_off()).await;
    assert_eq!(runs(&env, id)[0].session_id, None);
    // Setup passes this time and the launcher runs: its session stays.
    let t = hand_off();
    let sid = t.session_id.clone().unwrap();
    env.sched.launch(t).await;
    assert_eq!(runs(&env, id)[0].session_id, Some(sid));
}

#[tokio::test]
async fn relaunch_recreates_a_worktree_whose_folder_went_missing() {
    let env = setup(
        "recreate-missing",
        None,
        FakeRunner::with_exit_codes(&[0, 0]),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    std::fs::remove_dir_all(&dir).unwrap();
    env.sched.launch(ticket(&env, id)).await;
    assert!(
        dir.join("a.txt").exists(),
        "the launcher never runs in a missing folder"
    );
    assert_eq!(env.runner.dirs(), vec![Some(dir.clone()), Some(dir)]);
}

// ---- Hand-off on the task's branch (§6.4, §6.4a) ----

fn set_owner(env: &Env, owner: Option<&str>) {
    *env.owner.lock().unwrap() = owner.map(String::from);
}

fn get(env: &Env, id: i64) -> Task {
    env.svc.get_task(&Actor::Human, id).unwrap().task
}

fn failed_note(env: &Env, id: i64, copy: &str) {
    let want = format!("⚠️ Launch failed for #{id}: {copy}");
    let bodies: Vec<String> = env.notes.all().into_iter().map(|n| n.body).collect();
    assert!(bodies.contains(&want), "{bodies:?}");
    assert!(want.contains(&format!("#{id}: {copy}")));
}

fn git_ok(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}

#[tokio::test]
async fn handoff_without_owner_fails() {
    let env = setup("br-noowner", None, FakeRunner::with_exit_codes(&[0]));
    set_owner(&env, None);
    let id = task(&env);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    let copy = "set your branch prefix in Settings before handing off repo tasks";
    assert_eq!(outcome, LaunchOutcome::Failed(copy.into()));
    failed_note(&env, id, copy);
    assert!(env.runner.commands().is_empty(), "launcher never started");
    assert!(!wt(&env, id).exists());
    assert!(live(&env, id).is_none());
}

#[tokio::test]
async fn handoff_generates_missing_branch() {
    let env = setup("br-gen", None, FakeRunner::with_exit_codes(&[0]));
    // An old task: made before any owner was set, so it has no branch.
    set_owner(&env, None);
    let id = task(&env);
    assert_eq!(get(&env, id).branch, None);
    set_owner(&env, Some("dev"));
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    let t = get(&env, id);
    assert_eq!(t.branch.as_deref(), Some("dev/fix-it"));
    assert!(t.branch_generated);
    assert!(activity(&env, id).contains(&(Actor::System, "branch_set".to_string())));
    assert_eq!(
        sh(&wt(&env, id), &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/fix-it"
    );
}

#[tokio::test]
async fn stale_generated_branch_is_regenerated_at_handoff() {
    let env = setup("br-regen", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    assert_eq!(get(&env, id).branch.as_deref(), Some("dev/fix-it"));
    // The owner changed without the regeneration pass running.
    set_owner(&env, Some("max"));
    env.sched.launch(ticket(&env, id)).await;
    assert_eq!(get(&env, id).branch.as_deref(), Some("max/fix-it"));
    assert_eq!(
        sh(&wt(&env, id), &["symbolic-ref", "HEAD"]),
        "refs/heads/max/fix-it"
    );
}

#[tokio::test]
async fn stale_written_branch_fails() {
    let env = setup("br-stale", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                branch: Some(Some("dev/my-thing".into())),
                ..Default::default()
            },
        )
        .unwrap();
    set_owner(&env, Some("max"));
    let outcome = env.sched.launch(ticket(&env, id)).await;
    let copy = "branch dev/my-thing doesn't match your branch convention; edit it";
    assert_eq!(outcome, LaunchOutcome::Failed(copy.into()));
    failed_note(&env, id, copy);
    assert_eq!(get(&env, id).branch.as_deref(), Some("dev/my-thing"));
    assert!(env.runner.commands().is_empty());
    assert!(!wt(&env, id).exists());
}

#[tokio::test]
async fn reused_detached_worktree_untouched() {
    let env = setup("br-predetached", None, FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env);
    // A worktree made before branches: detached, its row has no branch.
    let dir = wt(&env, id);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    sh(
        &env.repo,
        &[
            "worktree",
            "add",
            "--detach",
            dir.to_str().unwrap(),
            "origin/main",
        ],
    );
    let plan = WorkspacePlan {
        project_id: env.project.id,
        repo_path: env.repo.to_str().unwrap().into(),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 600,
    };
    let row = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", None)
        .unwrap();
    // Even without an owner: reuse skips all branch work.
    set_owner(&env, None);
    env.sched.launch(ticket(&env, id)).await;
    assert_eq!(env.runner.dirs(), vec![Some(dir.clone())]);
    assert_eq!(sh(&dir, &["rev-parse", "--abbrev-ref", "HEAD"]), "HEAD");
    assert!(!git_ok(
        &env.repo,
        &["rev-parse", "--verify", "--quiet", "refs/heads/dev/fix-it"]
    ));
    let w = live(&env, id).unwrap();
    assert_eq!(w.id, row.id);
    assert_eq!(w.branch, None);
    assert!(!activity(&env, id).contains(&(Actor::System, "branch_set".to_string())));
}

#[tokio::test]
async fn workspace_row_records_branch() {
    let env = setup("br-row", None, FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let w = live(&env, id).unwrap();
    assert_eq!(w.branch.as_deref(), Some("dev/fix-it"));
    assert_eq!(w.base_ref, "origin/main");
    assert!(env.svc.branch_made_for_task(id, "dev/fix-it").unwrap());
    assert!(!env.svc.branch_made_for_task(id, "dev/other").unwrap());
    assert!(!env.svc.branch_made_for_task(id + 1, "dev/fix-it").unwrap());
    // The main checkout stays where it was.
    assert_eq!(
        sh(&env.repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "main"
    );
}

#[tokio::test]
async fn relaunch_after_cleanup_reuses_own_branch() {
    let env = setup("br-again", None, FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(Status::Done),
                ..Default::default()
            },
        )
        .unwrap();
    tick(&env).await;
    assert!(live(&env, id).is_none(), "cleaned up");
    assert!(git_ok(
        &env.repo,
        &["rev-parse", "--verify", "--quiet", "refs/heads/dev/fix-it"]
    ));
    reopen(&env, id);
    // Removed rows still count: the branch was made for this task.
    assert!(env.svc.branch_made_for_task(id, "dev/fix-it").unwrap());
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    assert_eq!(
        sh(&wt(&env, id), &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/fix-it"
    );
}

#[tokio::test]
async fn existing_branch_not_made_for_the_task_fails() {
    let env = setup("br-notours", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    sh(&env.repo, &["branch", "dev/fix-it", "main"]);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    let copy =
        "branch dev/fix-it already exists and wasn't made for this task; rename the task's branch";
    assert_eq!(outcome, LaunchOutcome::Failed(copy.into()));
    failed_note(&env, id, copy);
    assert!(live(&env, id).is_none());
    assert!(env.runner.commands().is_empty());
}

#[tokio::test]
async fn branch_checked_out_in_main_checkout_fails() {
    let env = setup("br-inmain", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    sh(&env.repo, &["checkout", "-b", "dev/fix-it"]);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    let copy = format!("branch dev/fix-it is checked out at {}", env.repo.display());
    assert_eq!(outcome, LaunchOutcome::Failed(copy.clone()));
    failed_note(&env, id, &copy);
    assert_eq!(
        sh(&env.repo, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "dev/fix-it"
    );
}

// ---- Failed adds leave nothing half-made (fix round 1) ----

/// Real git, except that the first `worktree add` fails after the branch
/// was created (what git 2.43's `add -b` does when the folder isn't empty).
struct BranchThenFail {
    inner: ShellGit,
    armed: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl Git for BranchThenFail {
    async fn git(&self, args: &[&str], cwd: Option<&Path>, timeout: Duration) -> RunOutput {
        if args.starts_with(&["worktree", "add"])
            && self.armed.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            // The app creates the branch with `update-ref` before the add;
            // an add with `-b` would create it itself.
            if let Some(i) = args.iter().position(|a| *a == "-b") {
                sh(
                    cwd.unwrap(),
                    &["branch", "--no-track", args[i + 1], args.last().unwrap()],
                );
            }
            return out(128, "fatal: simulated failure after creating the branch");
        }
        self.inner.git(args, cwd, timeout).await
    }
}

#[tokio::test]
async fn non_empty_folder_at_worktree_path_then_second_launch() {
    let env = setup("br-nonempty", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    let dir = wt(&env, id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("stray.txt"), "x").unwrap();
    let outcome = env.sched.launch(ticket(&env, id)).await;
    let copy = format!(
        "{} already exists and isn't a worktree of the repo; move it away",
        dir.display()
    );
    assert_eq!(outcome, LaunchOutcome::Failed(copy));
    assert!(!git_ok(
        &env.repo,
        &["rev-parse", "--verify", "--quiet", "refs/heads/dev/fix-it"]
    ));
    assert!(live(&env, id).is_none());
    assert!(
        dir.join("stray.txt").exists(),
        "the folder is left as it was"
    );

    std::fs::remove_dir_all(&dir).unwrap();
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    assert_eq!(sh(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/dev/fix-it");
}

#[tokio::test]
async fn branch_created_but_add_failed_then_retry_succeeds() {
    let env = setup_git(
        "br-retry",
        None,
        FakeRunner::with_exit_codes(&[0]),
        Arc::new(BranchThenFail {
            inner: ShellGit::with_shell("/bin/sh"),
            armed: true.into(),
        }),
    );
    let id = task(&env);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(
        outcome,
        LaunchOutcome::Failed("fatal: simulated failure after creating the branch".into())
    );
    assert!(!git_ok(
        &env.repo,
        &["rev-parse", "--verify", "--quiet", "refs/heads/dev/fix-it"]
    ));
    assert!(!wt(&env, id).exists());
    assert!(live(&env, id).is_none());

    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    assert_eq!(
        sh(&wt(&env, id), &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/fix-it"
    );
    assert_eq!(
        live(&env, id).unwrap().branch.as_deref(),
        Some("dev/fix-it")
    );
}

#[tokio::test]
async fn re_made_worktree_on_another_branch_keeps_the_old_rows_branch() {
    let env = setup("br-provenance", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    let plan = WorkspacePlan {
        project_id: env.project.id,
        repo_path: env.repo.to_str().unwrap().into(),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 600,
    };
    let dir = wt(&env, id);
    // An old detached worktree's row, re-made on the task's branch.
    let old = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", None)
        .unwrap();
    let a = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", Some("dev/fix-it"))
        .unwrap();
    assert_ne!(a.id, old.id);
    let same = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", Some("dev/fix-it"))
        .unwrap();
    assert_eq!(same.id, a.id, "same path and branch: same row");
    // Removed, renamed, made again on the new branch.
    env.svc
        .remove_workspace_manually(&Actor::Human, a.id)
        .unwrap();
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                branch: Some(Some("dev/b".into())),
                ..Default::default()
            },
        )
        .unwrap();
    let b = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", Some("dev/b"))
        .unwrap();
    assert_ne!(b.id, a.id);
    assert_eq!(live(&env, id).unwrap().id, b.id);
    assert!(env.svc.branch_made_for_task(id, "dev/fix-it").unwrap());
    assert!(env.svc.branch_made_for_task(id, "dev/b").unwrap());
    // A branch that isn't the task's is refused (edited meanwhile).
    let r = env
        .svc
        .begin_workspace(id, &plan, &dir, "origin/main", Some("dev/c"));
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert_eq!(live(&env, id).unwrap().id, b.id);
}

// ---- Killed adds: worktrees left locked "initializing" (fix round 2) ----

fn lock_initializing(repo: &Path, wt: &Path) {
    sh(
        repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "initializing",
            wt.to_str().unwrap(),
        ],
    );
    std::fs::remove_file(wt.join("a.txt")).unwrap();
}

#[tokio::test]
async fn half_made_worktree_from_a_crash_is_rebuilt() {
    let env = setup("br-crash", None, FakeRunner::with_exit_codes(&[0]));
    let id = task(&env);
    let dir = wt(&env, id);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    sh(
        &env.repo,
        &[
            "worktree",
            "add",
            "-b",
            "dev/fix-it",
            dir.to_str().unwrap(),
            "main",
        ],
    );
    lock_initializing(&env.repo, &dir);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    assert!(dir.join("a.txt").exists());
    assert_eq!(sh(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/dev/fix-it");
    assert!(!sh(&env.repo, &["worktree", "list", "--porcelain"]).contains("locked"));
}

#[tokio::test]
async fn half_made_recreate_of_a_live_workspace_is_not_reused() {
    let env = setup("br-crash-live", None, FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    // The folder was re-made by an add that got killed.
    lock_initializing(&env.repo, &dir);
    let outcome = env.sched.launch(ticket(&env, id)).await;
    assert_eq!(outcome, LaunchOutcome::Incomplete);
    assert!(dir.join("a.txt").exists(), "rebuilt, not run half made");
    assert_eq!(
        live(&env, id).unwrap().branch.as_deref(),
        Some("dev/fix-it")
    );
    assert!(!sh(&env.repo, &["worktree", "list", "--porcelain"]).contains("locked"));
}

#[tokio::test]
async fn rebuilt_worktree_of_a_live_row_runs_setup_again() {
    let env = setup(
        "br-setup-again",
        Some("make deps"),
        FakeRunner::with_exit_codes(&[0]),
    );
    let id = task(&env);
    env.sched.launch(ticket(&env, id)).await;
    let dir = wt(&env, id);
    assert!(live(&env, id).unwrap().setup_ok);
    // A killed add left the folder half made: rebuilt, so setup runs again.
    lock_initializing(&env.repo, &dir);
    env.sched.launch(ticket(&env, id)).await;
    // The folder was deleted by hand: re-made, so setup runs again.
    std::fs::remove_dir_all(&dir).unwrap();
    env.sched.launch(ticket(&env, id)).await;
    assert_eq!(
        env.runner.commands(),
        vec![
            "make deps",
            "run 1",
            "make deps",
            "run 1",
            "make deps",
            "run 1"
        ]
    );
    assert!(live(&env, id).unwrap().setup_ok);
}

// ---- Final review fixes ----

fn set_status(env: &Env, id: i64, status: Status) {
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(status),
                ..Default::default()
            },
        )
        .unwrap();
}

#[tokio::test]
async fn redo_after_cancel_keeps_each_task_on_its_own_branch() {
    let env = setup("br-redo", None, FakeRunner::with_exit_codes(&[0, 0, 0]));
    let a = task(&env);
    assert_eq!(
        env.sched.launch(ticket(&env, a)).await,
        LaunchOutcome::Incomplete
    );
    // A's agent pushed its work.
    let dir_a = wt(&env, a);
    config(&dir_a);
    sh(&dir_a, &["commit", "--allow-empty", "-m", "A's work"]);
    sh(&dir_a, &["push", "origin", "dev/fix-it"]);
    let work = sh(&dir_a, &["rev-parse", "HEAD"]);
    set_status(&env, a, Status::Cancelled);
    tick(&env).await;
    assert!(live(&env, a).is_none(), "cleaned up");

    // The same work filed again: it doesn't take A's branch.
    let b = task(&env);
    let b_branch = format!("dev/fix-it-{b}");
    assert_eq!(get(&env, b).branch.as_deref(), Some(b_branch.as_str()));
    assert_eq!(
        env.sched.launch(ticket(&env, b)).await,
        LaunchOutcome::Incomplete
    );
    assert_eq!(
        sh(&wt(&env, b), &["symbolic-ref", "HEAD"]),
        format!("refs/heads/{b_branch}")
    );

    // A reopened keeps its branch and its pushed work.
    set_status(&env, a, Status::Open);
    assert_eq!(get(&env, a).branch.as_deref(), Some("dev/fix-it"));
    assert_eq!(
        env.sched.launch(ticket(&env, a)).await,
        LaunchOutcome::Incomplete
    );
    assert_eq!(
        sh(&dir_a, &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/fix-it"
    );
    assert_eq!(sh(&dir_a, &["rev-parse", "HEAD"]), work);
}

fn is_worktree_add(args: &[&str]) -> bool {
    args.starts_with(&["worktree", "add"])
}

#[tokio::test]
async fn branch_edited_while_the_worktree_is_made_fails_the_launch_cleanly() {
    let gate = GatedGit::new(is_worktree_add);
    let env = setup_git(
        "br-edit-window",
        None,
        FakeRunner::with_exit_codes(&[0, 0]),
        gate.clone(),
    );
    let id = task(&env);
    gate.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let sched = env.sched.clone();
    let t = ticket(&env, id);
    let launch = tokio::spawn(async move { sched.launch(t).await });
    gate.paused.notified().await;
    // The branch was stored for the hand-off, but no workspace row locks it yet.
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                branch: Some(Some("dev/other".into())),
                ..Default::default()
            },
        )
        .unwrap();
    gate.resume.notify_one();
    let copy = "the task's branch changed while its worktree was being made; hand it off again";
    assert_eq!(launch.await.unwrap(), LaunchOutcome::Failed(copy.into()));
    failed_note(&env, id, copy);
    assert!(live(&env, id).is_none());
    assert!(!wt(&env, id).exists(), "our worktree was undone");
    assert!(!sh(&env.repo, &["worktree", "list"]).contains(wt(&env, id).to_str().unwrap()));
    assert!(
        !git_ok(
            &env.repo,
            &["rev-parse", "--verify", "--quiet", "refs/heads/dev/fix-it"]
        ),
        "the branch this launch made is gone"
    );
    assert!(env.runner.commands().is_empty());
    assert_eq!(get(&env, id).branch.as_deref(), Some("dev/other"));

    // The next hand-off uses the edited branch.
    assert_eq!(
        env.sched.launch(ticket(&env, id)).await,
        LaunchOutcome::Incomplete
    );
    assert_eq!(
        sh(&wt(&env, id), &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/other"
    );
    assert_eq!(live(&env, id).unwrap().branch.as_deref(), Some("dev/other"));
}
