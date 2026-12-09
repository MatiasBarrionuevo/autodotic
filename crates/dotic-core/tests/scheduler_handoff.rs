use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::launchers::{LaunchRun, LaunchTrigger};
use dotic_core::notify::RecordingNotifier;
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::store::{checks as cdb, launchers as ldb};
use dotic_core::*;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    runner: Arc<FakeRunner>,
    notes: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
    /// The enabled default launcher "L", command `run {id}`.
    l: i64,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 9, 0, 0).unwrap()
}

fn setup() -> Env {
    setup_with(FakeRunner::with_exit_codes(&[]))
}

fn setup_with(runner: FakeRunner) -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    let runner = Arc::new(runner);
    let notes = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(Scheduler::new(svc.clone(), runner.clone(), notes.clone()));
    let l = svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "L".into(),
                command: "run {id}".into(),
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
        clock,
        runner,
        notes,
        sched,
        l,
    }
}

fn task(env: &Env, due_at: Option<DateTime<Utc>>) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "Deploy".into(),
                notes: String::new(),
                due_at,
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

fn exit_zero() -> Vec<Condition> {
    vec![Condition::ExitCode {
        op: CmpOp::Eq,
        value: 0,
    }]
}

fn handoff_def(l: i64) -> CheckDef {
    CheckDef {
        command: Some("echo hi".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: exit_zero(),
        combinator: Combinator::All,
        notify_mode: NotifyMode::OnMatchHandoff,
        timeout_secs: 60,
        handoff_launcher_id: Some(l),
    }
}

/// Human-set (approved) hand-off check on a new task.
fn mk_check(env: &Env, due_at: Option<DateTime<Utc>>) -> (i64, i64) {
    let id = task(env, due_at);
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(env.l))
        .unwrap();
    (id, c.id)
}

fn get_task(env: &Env, id: i64) -> Task {
    env.svc.get_task(&Actor::Human, id).unwrap().task
}

fn get_check(env: &Env, id: i64) -> Check {
    env.store
        .tx(|tx| Ok(cdb::get_check(tx, id)?.unwrap()))
        .unwrap()
}

fn runs(env: &Env, id: i64) -> Vec<LaunchRun> {
    env.store
        .tx(|tx| ldb::list_launch_runs(tx, id, 100))
        .unwrap()
}

fn bodies(env: &Env) -> Vec<String> {
    env.notes.all().into_iter().map(|n| n.body).collect()
}

fn actions(env: &Env, id: i64) -> Vec<String> {
    env.svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .activity
        .into_iter()
        .map(|a| a.action)
        .collect()
}

async fn tick(env: &Env) -> dotic_core::scheduler::TickReport {
    env.sched.tick().unwrap().finish().await
}

async fn step(env: &Env) -> dotic_core::scheduler::TickReport {
    env.clock.advance(Duration::seconds(300));
    tick(env).await
}

/// Arms a time hand-off at `at`. A time that isn't in the future is armed
/// one second from now and the clock moved there, so it is due.
fn arm_time(env: &Env, id: i64, at: DateTime<Utc>) {
    let now = env.clock.now();
    if at <= now {
        let soon = now + Duration::seconds(1);
        env.svc.set_handoff(&Actor::Human, id, soon, None).unwrap();
        env.clock.set(soon);
    } else {
        env.svc.set_handoff(&Actor::Human, id, at, None).unwrap();
    }
}

fn out(code: Option<i32>, stderr: &str) -> RunOutput {
    RunOutput {
        exit_code: code,
        stdout: String::new(),
        stderr: stderr.into(),
        timed_out: false,
        truncated: false,
    }
}

/// Starts a manual launch in the background and waits until the runner
/// has been called.
async fn start_launch(env: &Env, id: i64) -> tokio::task::JoinHandle<LaunchOutcome> {
    let ticket = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    let sched = env.sched.clone();
    let h = tokio::spawn(async move { sched.launch(ticket).await });
    while env.runner.calls() == 0 {
        tokio::task::yield_now().await;
    }
    h
}

#[tokio::test]
async fn time_handoff_fires_once_on_tick() {
    let env = setup();
    let id = task(&env, None);
    arm_time(&env, id, t0() + Duration::minutes(1));
    tick(&env).await;
    assert!(env.runner.commands().is_empty(), "not due yet");
    env.clock.advance(Duration::minutes(2));
    let r = tick(&env).await;
    assert_eq!(r.launches, 1);
    assert_eq!(env.runner.commands(), vec![format!("run {id}")]);
    let r = tick(&env).await;
    assert_eq!(r.launches, 0);
    assert_eq!(env.runner.commands().len(), 1);
    assert!(bodies(&env).contains(&format!("🤖 Handed #{id} to an agent (L)")));
    let rs = runs(&env, id);
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].trigger, LaunchTrigger::Time);
    assert!(rs[0].ended_at.is_some());
    assert!(!rs[0].interrupted);
    assert_eq!(rs[0].output.as_ref().unwrap().exit_code, Some(0));
    assert!(actions(&env, id).contains(&"handoff_fired".to_string()));
}

#[tokio::test]
async fn time_handoff_fires_after_sleep_past_due() {
    let env = setup();
    let id = task(&env, Some(t0() + Duration::minutes(5)));
    arm_time(&env, id, t0() + Duration::minutes(3));
    env.clock.advance(Duration::hours(1));
    let r = tick(&env).await;
    assert_eq!(r.launches, 1);
    tick(&env).await;
    assert_eq!(env.runner.commands(), vec![format!("run {id}")]);
}

#[tokio::test]
async fn check_match_hands_off_and_stops_check() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0, 0]));
    let (id, cid) = mk_check(&env, None);
    step(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec!["echo hi".to_string(), format!("run {id}")]
    );
    let t = get_task(&env, id);
    assert_eq!(t.agent_policy, AgentPolicy::AgentOk);
    assert_eq!(t.handoff.state, HandoffState::Incomplete);
    let c = get_check(&env, cid);
    assert_eq!(c.stopped_reason, Some(StopReason::HandedOff));
    assert_eq!(c.last_match, Some(true), "the run was recorded first");
    let b = bodies(&env);
    assert_eq!(
        b,
        vec![
            format!("🤖 Handed #{id} to an agent (L)"),
            format!("🤖 Agent finished without completing #{id}"),
        ],
        "the hand-off notification replaces the run notification"
    );
    assert_eq!(runs(&env, id)[0].trigger, LaunchTrigger::CheckMatch);
    for _ in 0..3 {
        step(&env).await;
    }
    assert_eq!(env.runner.commands().len(), 2);
}

#[tokio::test]
async fn no_match_no_handoff() {
    let env = setup_with(FakeRunner::with_exit_codes(&[1]));
    let (id, cid) = mk_check(&env, None);
    step(&env).await;
    step(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec!["echo hi".to_string(), "echo hi".to_string()]
    );
    assert!(runs(&env, id).is_empty());
    assert_eq!(get_check(&env, cid).stopped_reason, None);
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::None);
    assert!(env.notes.all().is_empty());
}

#[tokio::test]
async fn past_due_check_never_hands_off() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0]));
    let (id, cid) = mk_check(&env, Some(t0() + Duration::minutes(10)));
    env.clock.advance(Duration::hours(1));
    tick(&env).await; // due notification; the check doesn't run past due
    assert!(env.runner.commands().is_empty());
    env.svc.run_now(&Actor::Human, cid).unwrap();
    let o = env.sched.run_check(cid).await.unwrap();
    assert_eq!(o.map(|o| o.notified), Some(true));
    assert_eq!(env.runner.commands(), vec!["echo hi".to_string()]);
    assert!(runs(&env, id).is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::None);
    assert_eq!(get_check(&env, cid).stopped_reason, None);
    let last = env.notes.all().pop().unwrap();
    assert!(
        last.body.starts_with("⚠ condition matched"),
        "{:?}",
        last.body
    );
}

#[tokio::test]
async fn exit0_but_not_done_is_incomplete() {
    let env = setup();
    let id = task(&env, None);
    arm_time(&env, id, t0());
    tick(&env).await;
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Incomplete);
    assert!(bodies(&env).contains(&format!("🤖 Agent finished without completing #{id}")));
    let a = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .activity
        .pop()
        .unwrap();
    assert_eq!(a.action, "handoff_incomplete");
    assert_eq!(a.actor, Actor::System);
}

#[tokio::test(start_paused = true)]
async fn agent_completes_during_launch_is_completed() {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(60)));
    let id = task(&env, None);
    let h = start_launch(&env, id).await;
    let bot = Actor::Agent("bot".into());
    env.svc.claim_task(&bot, id).unwrap();
    env.svc.complete_task(&bot, id).unwrap();
    assert_eq!(h.await.unwrap(), LaunchOutcome::Completed);
    assert_eq!(
        bodies(&env).last().unwrap(),
        &format!("✅ #{id} completed by an agent")
    );
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Fired);
}

#[tokio::test]
async fn nonzero_exit_is_failed_with_stderr() {
    let env = setup_with(FakeRunner::with_outputs(vec![out(
        Some(127),
        "\nclaude: command not found\nsecond line\n",
    )]));
    let id = task(&env, None);
    arm_time(&env, id, t0());
    tick(&env).await;
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    assert_eq!(
        bodies(&env).last().unwrap(),
        &format!("⚠️ Launch failed for #{id}: claude: command not found")
    );
    let a = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .activity
        .pop()
        .unwrap();
    assert_eq!(
        (a.action.as_str(), a.actor),
        ("handoff_failed", Actor::System)
    );
    // The task stays agent-ok; no retry.
    assert_eq!(get_task(&env, id).agent_policy, AgentPolicy::AgentOk);
    tick(&env).await;
    assert_eq!(env.runner.commands().len(), 1);
}

#[tokio::test]
async fn timed_out_launch_reports_stderr_else_timed_out() {
    let mut with_err = out(None, "\nstill working: step 3\nmore\n");
    with_err.timed_out = true;
    let mut silent = out(None, "");
    silent.timed_out = true;
    let env = setup_with(FakeRunner::with_outputs(vec![with_err, silent]));
    let a = task(&env, None);
    let b = task(&env, None);
    arm_time(&env, a, t0());
    tick(&env).await;
    arm_time(&env, b, t0());
    tick(&env).await;
    for id in [a, b] {
        assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    }
    let b_ = bodies(&env);
    assert!(b_.contains(&format!("⚠️ Launch failed for #{a}: still working: step 3")));
    assert!(b_.contains(&format!("⚠️ Launch failed for #{b}: timed out")));
}

#[test]
fn failure_reason_order() {
    let mut o = out(Some(1), "  \n first line \nsecond");
    o.timed_out = true;
    assert_eq!(failure_reason(&o, true), "first line", "stderr wins");
    let mut o = out(None, "");
    o.timed_out = true;
    assert_eq!(failure_reason(&o, true), "timed out");
    assert_eq!(failure_reason(&out(None, " \n"), true), "interrupted");
    assert_eq!(failure_reason(&out(Some(2), ""), false), "exit code 2");
    assert_eq!(failure_reason(&out(None, ""), false), "failed to run");
}

/// The reason stored with the last `handoff_failed` entry.
fn failed_reason(env: &Env, id: i64) -> String {
    let a = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .activity
        .pop()
        .unwrap();
    assert_eq!(a.action, "handoff_failed");
    a.after.unwrap()["reason"].as_str().unwrap().to_string()
}

#[test]
fn interrupted_launch_reports_stderr_else_interrupted() {
    let env = setup();
    for (stderr, want) in [
        ("killed mid-edit\n", "killed mid-edit"),
        ("", "interrupted"),
    ] {
        let id = task(&env, None);
        let tk = env
            .svc
            .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
            .unwrap();
        let o = env
            .svc
            .finish_launch(tk.run_id, out(None, stderr), true)
            .unwrap();
        assert_eq!(o, LaunchOutcome::Interrupted);
        assert_eq!(failed_reason(&env, id), want);
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_interrupts_running_launch() {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(600)));
    let id = task(&env, None);
    let h = start_launch(&env, id).await;
    env.sched.shutdown();
    assert_eq!(h.await.unwrap(), LaunchOutcome::Interrupted);
    let rs = runs(&env, id);
    assert!(rs[0].interrupted);
    assert!(rs[0].ended_at.is_some());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    assert_eq!(
        bodies(&env).last().unwrap(),
        &format!("⚠️ Launch failed for #{id}: interrupted")
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_stops_new_time_handoffs() {
    let env = setup();
    let id = task(&env, None);
    arm_time(&env, id, t0());
    env.sched.shutdown();
    tick(&env).await;
    assert!(env.runner.commands().is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Scheduled);
}

#[tokio::test(start_paused = true)]
async fn task_deleted_during_launch_is_gone() {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(60)));
    let id = task(&env, None);
    let h = start_launch(&env, id).await;
    env.svc.delete_task(&Actor::Human, id).unwrap();
    assert_eq!(h.await.unwrap(), LaunchOutcome::Gone);
    assert_eq!(
        bodies(&env),
        vec![format!("🤖 Handed #{id} to an agent (L)")]
    );
}

#[tokio::test(start_paused = true)]
async fn launcher_deleted_during_launch_keeps_snapshot() {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(60)));
    let id = task(&env, None);
    let h = start_launch(&env, id).await;
    env.store.tx(|tx| ldb::delete_launcher(tx, env.l)).unwrap();
    assert_eq!(h.await.unwrap(), LaunchOutcome::Incomplete);
    let r = &runs(&env, id)[0];
    assert_eq!(r.launcher_id, None);
    assert_eq!(r.launcher_name, "L");
    assert_eq!(r.command, format!("run {id}"));
    assert!(r.ended_at.is_some());
}

#[test]
fn recover_marks_unfinished_runs_interrupted() {
    let env = setup();
    let a = task(&env, None);
    let b = task(&env, None);
    let c = task(&env, None);
    for id in [a, b] {
        env.svc
            .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
            .unwrap();
    }
    assert_eq!(env.svc.recover_interrupted_launches().unwrap(), vec![a, b]);
    for id in [a, b] {
        assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
        let r = &runs(&env, id)[0];
        assert!(r.interrupted);
        assert!(r.ended_at.is_some());
        assert_eq!(actions(&env, id).last().unwrap(), "handoff_failed");
    }
    assert_eq!(get_task(&env, c).handoff.state, HandoffState::None);
    assert!(env.svc.recover_interrupted_launches().unwrap().is_empty());
}

/// Disables the launcher behind the service's back (the service refuses
/// while a hand-off is armed), so the hand-off itself is refused.
fn disable_launcher(env: &Env) {
    env.store
        .tx(|tx| {
            let mut l = ldb::get_launcher(tx, env.l)?.unwrap();
            l.enabled = false;
            ldb::update_launcher(tx, &l)
        })
        .unwrap();
}

#[tokio::test]
async fn refused_time_handoff_fails_once_without_substitute() {
    let env = setup();
    // Another usable launcher exists; it must never be used instead.
    env.svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: "M".into(),
                command: "other {id}".into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap();
    let id = task(&env, None);
    arm_time(&env, id, t0());
    disable_launcher(&env);
    let r = tick(&env).await;
    assert_eq!(r.launches, 0);
    assert!(env.runner.commands().is_empty());
    let t = get_task(&env, id);
    assert_eq!(t.handoff.state, HandoffState::Failed);
    assert_eq!(t.handoff.at, None);
    assert_eq!(
        bodies(&env),
        vec![format!(
            "⚠️ Launch failed for #{id}: launcher \"L\" is disabled"
        )]
    );
    assert_eq!(actions(&env, id).last().unwrap(), "handoff_failed");
    tick(&env).await;
    assert_eq!(env.notes.all().len(), 1, "fails once, not every tick");
}

#[tokio::test]
async fn refused_check_handoff_notifies_run_and_failure_then_stops() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0]));
    let (id, cid) = mk_check(&env, None);
    disable_launcher(&env);
    step(&env).await;
    assert_eq!(env.runner.commands(), vec!["echo hi".to_string()]);
    let b = bodies(&env);
    assert_eq!(b.len(), 2, "{b:?}");
    assert!(b[0].starts_with("⚠ condition matched"));
    assert_eq!(
        b[1],
        format!("⚠️ Launch failed for #{id}: launcher \"L\" is disabled")
    );
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    assert_eq!(
        get_check(&env, cid).stopped_reason,
        Some(StopReason::HandedOff)
    );
    step(&env).await;
    assert_eq!(
        env.runner.commands().len(),
        1,
        "a stopped check never retries"
    );
}

#[test]
fn mark_handoff_failed_is_noop_unless_still_armed() {
    let env = setup();
    // Time: nothing armed (cancelled meanwhile).
    let id = task(&env, None);
    arm_time(&env, id, t0());
    env.svc.cancel_handoff(&Actor::Human, id).unwrap();
    assert!(env
        .svc
        .mark_handoff_failed(id, LaunchTrigger::Time, "x")
        .unwrap()
        .is_none());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::None);
    // Time: armed but not due yet.
    arm_time(&env, id, t0() + Duration::hours(1));
    assert!(env
        .svc
        .mark_handoff_failed(id, LaunchTrigger::Time, "x")
        .unwrap()
        .is_none());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Scheduled);
    // Time: completed meanwhile (completion disarms).
    env.svc.complete_task(&Actor::Human, id).unwrap();
    assert!(env
        .svc
        .mark_handoff_failed(id, LaunchTrigger::Time, "x")
        .unwrap()
        .is_none());
    // CheckMatch: cancelled meanwhile.
    let (cid_task, cid) = mk_check(&env, None);
    env.svc.cancel_handoff(&Actor::Human, cid_task).unwrap();
    assert!(env
        .svc
        .mark_handoff_failed(cid_task, LaunchTrigger::CheckMatch, "x")
        .unwrap()
        .is_none());
    assert_eq!(get_task(&env, cid_task).handoff.state, HandoffState::None);
    assert_eq!(
        get_check(&env, cid).stopped_reason,
        Some(StopReason::Cancelled)
    );
    // CheckMatch: task completed meanwhile (check paused).
    let (done_task, _) = mk_check(&env, None);
    env.svc.complete_task(&Actor::Human, done_task).unwrap();
    assert!(env
        .svc
        .mark_handoff_failed(done_task, LaunchTrigger::CheckMatch, "x")
        .unwrap()
        .is_none());
    // CheckMatch: the task became due while the check ran.
    let (late_task, late_check) = mk_check(&env, Some(t0() + Duration::minutes(1)));
    env.clock.advance(Duration::minutes(2));
    assert!(env
        .svc
        .mark_handoff_failed(late_task, LaunchTrigger::CheckMatch, "x")
        .unwrap()
        .is_none());
    assert_eq!(get_check(&env, late_check).stopped_reason, None);
    // Deleted task: no-op too.
    let gone = task(&env, None);
    env.svc.delete_task(&Actor::Human, gone).unwrap();
    assert!(env
        .svc
        .mark_handoff_failed(gone, LaunchTrigger::Time, "x")
        .unwrap()
        .is_none());
    // Still armed: marks failed and logs.
    let armed = task(&env, None);
    arm_time(&env, armed, t0());
    let t = env
        .svc
        .mark_handoff_failed(armed, LaunchTrigger::Time, "x")
        .unwrap()
        .unwrap();
    assert_eq!(t.handoff.state, HandoffState::Failed);
    assert_eq!(t.handoff.at, None);
    let a = env
        .svc
        .get_task(&Actor::Human, armed)
        .unwrap()
        .activity
        .pop()
        .unwrap();
    assert_eq!(
        (a.action.as_str(), a.actor),
        ("handoff_failed", Actor::System)
    );
}

fn add_launcher(env: &Env, name: &str, command: &str) -> i64 {
    env.svc
        .create_launcher(
            &Actor::Human,
            LauncherInput {
                project_id: None,
                needs_repo: false,
                name: name.into(),
                command: command.into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id
}

/// Runs one tick whose check run is slow; `edit` happens while the check
/// command is running. The match belongs to the old definition, so nothing
/// is handed off and nothing is reported as failed.
async fn edit_mid_run(edit: impl FnOnce(&Env, i64)) -> (Env, i64, i64) {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(10)));
    let (id, cid) = mk_check(&env, None);
    env.clock.advance(Duration::seconds(300));
    let t = env.sched.tick().unwrap();
    while env.runner.calls() == 0 {
        tokio::task::yield_now().await;
    }
    edit(&env, id);
    t.finish().await;
    assert_eq!(env.runner.commands(), vec!["echo hi".to_string()]);
    assert!(runs(&env, id).is_empty());
    let task_now = get_task(&env, id);
    assert_eq!(task_now.handoff.state, HandoffState::None);
    assert_eq!(task_now.agent_policy, AgentPolicy::HumanOnly);
    let c = get_check(&env, cid);
    assert_eq!(c.stopped_reason, None, "the new check keeps running");
    assert!(c.is_runnable());
    assert!(
        !bodies(&env)
            .iter()
            .any(|b| b.starts_with("⚠️") || b.starts_with("🤖")),
        "{:?}",
        bodies(&env)
    );
    assert!(!actions(&env, id).contains(&"handoff_failed".to_string()));
    (env, id, cid)
}

#[tokio::test(start_paused = true)]
async fn launcher_changed_mid_run_is_silent() {
    edit_mid_run(|env, id| {
        let m = add_launcher(env, "M", "other {id}");
        env.svc
            .set_check(&Actor::Human, id, CheckRole::Ready, handoff_def(m))
            .unwrap();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn command_changed_mid_run_is_silent_then_new_check_hands_off() {
    let (env, id, _) = edit_mid_run(|env, id| {
        let d = CheckDef {
            command: Some("echo changed".into()),
            ..handoff_def(env.l)
        };
        env.svc
            .set_check(&Actor::Human, id, CheckRole::Ready, d)
            .unwrap();
    })
    .await;
    // The edited definition still hands off on its own first match.
    step(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec![
            "echo hi".to_string(),
            "echo changed".to_string(),
            format!("run {id}")
        ]
    );
}

/// The agent completes the task while the launch runs, then the launch ends
/// badly: the task is done, so that's a completion, not a failure.
async fn complete_then_end(output: RunOutput) -> (Env, i64, LaunchOutcome) {
    let env = setup_with(
        FakeRunner::with_outputs(vec![output]).delayed(std::time::Duration::from_secs(60)),
    );
    let id = task(&env, None);
    let h = start_launch(&env, id).await;
    let bot = Actor::Agent("bot".into());
    env.svc.claim_task(&bot, id).unwrap();
    env.svc.complete_task(&bot, id).unwrap();
    let o = h.await.unwrap();
    (env, id, o)
}

#[tokio::test(start_paused = true)]
async fn completed_then_nonzero_exit_is_completed() {
    let (env, id, o) = complete_then_end(out(Some(1), "late warning")).await;
    assert_eq!(o, LaunchOutcome::Completed);
    assert_eq!(
        bodies(&env).last().unwrap(),
        &format!("✅ #{id} completed by an agent")
    );
    assert!(!bodies(&env).iter().any(|b| b.starts_with("⚠️")));
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Fired);
    assert!(!actions(&env, id).contains(&"handoff_failed".to_string()));
    let r = &runs(&env, id)[0];
    assert!(r.ended_at.is_some());
    assert_eq!(r.output.as_ref().unwrap().exit_code, Some(1));
}

#[tokio::test(start_paused = true)]
async fn completed_then_timeout_is_completed() {
    let mut o = out(None, "");
    o.timed_out = true;
    let (env, id, outcome) = complete_then_end(o).await;
    assert_eq!(outcome, LaunchOutcome::Completed);
    assert_eq!(
        bodies(&env).last().unwrap(),
        &format!("✅ #{id} completed by an agent")
    );
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Fired);
    assert!(runs(&env, id)[0].output.as_ref().unwrap().timed_out);
}

#[tokio::test]
async fn project_change_after_arming_fails_the_launch() {
    let env = setup();
    let id = env
        .svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: "Deploy".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: Some("London".into()),
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id;
    arm_time(&env, id, t0());
    let agent = Actor::Agent("bot".into());
    env.svc.claim_task(&agent, id).unwrap();
    env.svc
        .update_task(
            &agent,
            id,
            TaskPatch {
                project: Some(Some("auto-dotic".into())),
                ..Default::default()
            },
        )
        .unwrap();
    let r = tick(&env).await;
    assert_eq!(r.launches, 0);
    assert!(env.runner.commands().is_empty());
    assert!(runs(&env, id).is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    assert_eq!(
        bodies(&env),
        vec![format!(
            "⚠️ Launch failed for #{id}: project changed since the hand-off was armed — re-arm it"
        )]
    );
}

fn block(env: &Env, id: i64, by: i64) {
    env.svc
        .add_blockers(
            &Actor::Human,
            id,
            vec![dotic_core::prs::BlockerRef::Task(by)],
        )
        .unwrap();
}

#[tokio::test]
async fn commandless_ready_fires_when_last_blocker_done() {
    let env = setup();
    let id = task(&env, None);
    let b1 = task(&env, None);
    let b2 = task(&env, None);
    block(&env, id, b1);
    block(&env, id, b2);
    let d = CheckDef {
        command: None,
        ..handoff_def(env.l)
    };
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, d)
        .unwrap();
    step(&env).await;
    assert!(env.runner.commands().is_empty(), "still blocked");
    env.svc.complete_task(&Actor::Human, b1).unwrap();
    step(&env).await;
    assert!(env.runner.commands().is_empty(), "still blocked by #{b2}");
    env.svc.complete_task(&Actor::Human, b2).unwrap();
    tick(&env).await;
    // Only the launch ran: a command-less check never goes through the runner.
    assert_eq!(env.runner.commands(), vec![format!("run {id}")]);
    assert_eq!(runs(&env, id)[0].trigger, LaunchTrigger::CheckMatch);
    assert_eq!(
        get_check(&env, c.id).stopped_reason,
        Some(StopReason::HandedOff)
    );
    assert_eq!(get_task(&env, id).agent_policy, AgentPolicy::AgentOk);
    for _ in 0..3 {
        step(&env).await;
    }
    assert_eq!(env.runner.commands().len(), 1, "fires once");
}

#[tokio::test]
async fn commandless_ready_refused_is_marked_failed_and_announced() {
    let env = setup();
    let id = task(&env, None);
    let b = task(&env, None);
    block(&env, id, b);
    let d = CheckDef {
        command: None,
        ..handoff_def(env.l)
    };
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, d)
        .unwrap();
    // Moving the task to another project after arming refuses the hand-off.
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                project: Some(Some("elsewhere".into())),
                ..Default::default()
            },
        )
        .unwrap();
    env.svc.complete_task(&Actor::Human, b).unwrap();
    tick(&env).await;
    assert!(env.runner.commands().is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Failed);
    assert_eq!(
        get_check(&env, c.id).stopped_reason,
        Some(StopReason::HandedOff)
    );
    assert!(
        bodies(&env)
            .iter()
            .any(|x| x.starts_with(&format!("⚠️ Launch failed for #{id}"))),
        "{:?}",
        bodies(&env)
    );
    tick(&env).await;
    assert_eq!(
        bodies(&env).iter().filter(|x| x.starts_with("⚠️")).count(),
        1,
        "announced once"
    );
}

#[tokio::test]
async fn time_handoff_waits_while_blocked() {
    let env = setup();
    let id = task(&env, None);
    let b = task(&env, None);
    arm_time(&env, id, t0() + Duration::minutes(1));
    block(&env, id, b);
    env.clock.advance(Duration::minutes(5));
    let r = tick(&env).await;
    assert_eq!(r.launches, 0);
    assert!(env.runner.commands().is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::Scheduled);
    env.svc.complete_task(&Actor::Human, b).unwrap();
    let r = tick(&env).await;
    assert_eq!(r.launches, 1);
    assert_eq!(env.runner.commands(), vec![format!("run {id}")]);
}

#[tokio::test]
async fn migrated_ready_check_still_hands_off() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0, 0]));
    let id = task(&env, None);
    // A pre-008 hand-off check as migration 008 leaves it: role ready, its
    // approval and hash untouched.
    let d = handoff_def(env.l);
    let cid = env
        .store
        .tx(|tx| {
            cdb::insert_check(
                tx,
                &Check {
                    id: 0,
                    task_id: id,
                    role: CheckRole::Ready,
                    approval: ApprovalState::Approved,
                    approved_hash: Some(def_hash(&d)),
                    approved_at: Some(t0()),
                    proposed_by: Actor::Human,
                    paused: false,
                    last_match: None,
                    next_run_at: Some(t0() + Duration::seconds(300)),
                    stopped_reason: None,
                    run_requested: false,
                    def: d,
                },
            )
        })
        .unwrap();
    step(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec!["echo hi".to_string(), format!("run {id}")]
    );
    assert_eq!(
        get_check(&env, cid).stopped_reason,
        Some(StopReason::HandedOff)
    );
}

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

fn check_runs(env: &Env, cid: i64) -> Vec<CheckRun> {
    env.store.tx(|tx| cdb::list_runs(tx, cid, 100)).unwrap()
}

#[tokio::test]
async fn ready_check_hands_off_after_review_returns_to_open() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0, 0]));
    let (id, cid) = mk_check(&env, None);
    set_status(&env, id, Status::AwaitingReview);
    step(&env).await;
    step(&env).await;
    assert!(env.runner.commands().is_empty(), "paused while in review");
    assert!(check_runs(&env, cid).is_empty());
    assert_eq!(get_check(&env, cid).last_match, None);
    set_status(&env, id, Status::Open);
    // The next tick catches up, matches, and hands off.
    tick(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec!["echo hi".to_string(), format!("run {id}")]
    );
    assert_eq!(
        get_check(&env, cid).stopped_reason,
        Some(StopReason::HandedOff)
    );
    assert_eq!(runs(&env, id)[0].trigger, LaunchTrigger::CheckMatch);
}

#[tokio::test(start_paused = true)]
async fn blocker_added_mid_run_discards_match() {
    let env =
        setup_with(FakeRunner::with_exit_codes(&[0]).delayed(std::time::Duration::from_secs(10)));
    let (id, cid) = mk_check(&env, None);
    let b = task(&env, None);
    env.clock.advance(Duration::seconds(300));
    let t = env.sched.tick().unwrap();
    while env.runner.calls() == 0 {
        tokio::task::yield_now().await;
    }
    block(&env, id, b);
    t.finish().await;
    assert_eq!(env.runner.commands(), vec!["echo hi".to_string()]);
    let stored = check_runs(&env, cid);
    assert_eq!(stored.len(), 1, "the run is in history");
    assert!(stored[0].matched);
    assert!(!stored[0].notified);
    let c = get_check(&env, cid);
    assert_eq!(c.last_match, None, "the held match isn't kept");
    assert_eq!(c.stopped_reason, None);
    assert!(runs(&env, id).is_empty());
    assert_eq!(get_task(&env, id).handoff.state, HandoffState::None);
    assert!(bodies(&env).is_empty(), "{:?}", bodies(&env));
    // Unblocked: the next run decides from the old last_match and hands off.
    env.svc.complete_task(&Actor::Human, b).unwrap();
    step(&env).await;
    assert_eq!(
        env.runner.commands(),
        vec![
            "echo hi".to_string(),
            "echo hi".to_string(),
            format!("run {id}")
        ]
    );
    assert_eq!(
        get_check(&env, cid).stopped_reason,
        Some(StopReason::HandedOff)
    );
}

#[tokio::test]
async fn done_check_completes_after_unblock() {
    let env = setup_with(FakeRunner::with_exit_codes(&[0]));
    let id = task(&env, None);
    let b = task(&env, None);
    block(&env, id, b);
    let d = CheckDef {
        command: Some("done?".into()),
        notify_mode: NotifyMode::OnMatchComplete,
        handoff_launcher_id: None,
        ..handoff_def(env.l)
    };
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Done, d)
        .unwrap();
    step(&env).await;
    step(&env).await;
    assert!(env.runner.commands().is_empty(), "paused while blocked");
    assert_eq!(get_task(&env, id).status, Status::Open);
    env.svc.complete_task(&Actor::Human, b).unwrap();
    tick(&env).await;
    assert_eq!(env.runner.commands(), vec!["done?".to_string()]);
    assert_eq!(get_task(&env, id).status, Status::Done);
}
