use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::launchers::LaunchTrigger;
use dotic_core::notify::RecordingNotifier;
use dotic_core::prs::BlockerRef;
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    /// The enabled default launcher.
    l: i64,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap()
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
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
        l,
    }
}

fn agent() -> Actor {
    Actor::Agent("cc".into())
}

fn task(env: &Env) -> i64 {
    env.svc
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
        .unwrap()
        .id
}

fn block(env: &Env, id: i64, by: i64) {
    env.svc
        .add_blockers(&Actor::Human, id, vec![BlockerRef::Task(by)])
        .unwrap();
}

fn def(command: Option<&str>, mode: NotifyMode) -> CheckDef {
    CheckDef {
        command: command.map(String::from),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![Condition::ExitCode {
            op: CmpOp::Eq,
            value: 0,
        }],
        combinator: Combinator::All,
        notify_mode: mode,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

fn handoff(command: Option<&str>, l: i64) -> CheckDef {
    CheckDef {
        handoff_launcher_id: Some(l),
        ..def(command, NotifyMode::OnMatchHandoff)
    }
}

fn err_text(e: Error) -> String {
    match e {
        Error::Forbidden(m) | Error::Invalid(m) => m,
        other => format!("{other:?}"),
    }
}

fn checks(env: &Env, id: i64) -> TaskChecks {
    env.svc.get_task(&Actor::Human, id).unwrap().checks
}

fn notices(env: &Env) -> Vec<String> {
    env.store
        .tx(|tx| Ok(ldb::take_notices(tx)?.into_iter().map(|n| n.body).collect()))
        .unwrap()
}

#[test]
fn on_match_complete_requires_done_role_and_command() {
    let env = setup();
    let id = task(&env);
    let complete = def(Some("true"), NotifyMode::OnMatchComplete);
    assert!(validate(&complete, CheckRole::Ready).is_err());
    assert!(validate(&def(None, NotifyMode::OnMatchComplete), CheckRole::Done).is_err());
    assert!(validate(&complete, CheckRole::Done).is_ok());
    assert!(env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Ready, complete.clone())
        .is_err());
    assert!(env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(None, NotifyMode::OnMatchComplete)
        )
        .is_err());
    let c = env
        .svc
        .set_check(&Actor::Human, id, CheckRole::Done, complete)
        .unwrap();
    assert_eq!(c.role, CheckRole::Done);
}

#[test]
fn handoff_mode_requires_ready_role() {
    let env = setup();
    let id = task(&env);
    assert!(validate(&handoff(Some("true"), env.l), CheckRole::Done).is_err());
    assert!(env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            handoff(Some("true"), env.l)
        )
        .is_err());
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Ready,
            handoff(Some("true"), env.l),
        )
        .unwrap();
    assert_eq!(c.role, CheckRole::Ready);
}

#[test]
fn commandless_ready_needs_blocker() {
    let env = setup();
    let id = task(&env);
    for actor in [Actor::Human, agent()] {
        let e = env
            .svc
            .set_check(&actor, id, CheckRole::Ready, handoff(None, env.l))
            .unwrap_err();
        assert_eq!(err_text(e), "nothing to wait for, use Hand off now");
    }
    // Created with the task: no blocker yet.
    let e = env
        .svc
        .create_task_with_check(
            &Actor::Human,
            NewTask {
                title: "x".into(),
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
            Some((CheckRole::Ready, handoff(None, env.l))),
        )
        .unwrap_err();
    assert_eq!(err_text(e), "nothing to wait for, use Hand off now");
    // Command-less outside a hand-off still needs a schedule.
    let mut reminder = def(None, NotifyMode::Always);
    reminder.schedule = None;
    assert!(validate(&reminder, CheckRole::Done).is_err());
    assert!(validate(&reminder, CheckRole::Ready).is_err());
    // The schedule of a command-less hand-off is ignored, so none is needed.
    let mut no_schedule = handoff(None, env.l);
    no_schedule.schedule = None;
    assert!(validate(&no_schedule, CheckRole::Ready).is_ok());

    let b = task(&env);
    block(&env, id, b);
    let p = env
        .svc
        .set_check(&agent(), id, CheckRole::Ready, handoff(None, env.l))
        .unwrap();
    assert_eq!(p.approval, ApprovalState::Pending);
    // Never scheduled: it doesn't go through the runner.
    assert_eq!(p.next_run_at, None);
    // Approving needs a blocker too.
    env.svc
        .remove_blockers(&Actor::Human, id, vec![BlockerRef::Task(b)])
        .unwrap();
    let e = env
        .svc
        .approve_check(&Actor::Human, p.id, &p.current_hash())
        .unwrap_err();
    assert_eq!(err_text(e), "nothing to wait for, use Hand off now");
    block(&env, id, b);
    let a = env
        .svc
        .approve_check(&Actor::Human, p.id, &p.current_hash())
        .unwrap();
    assert_eq!(a.approval, ApprovalState::Approved);
    assert_eq!(a.next_run_at, None);
}

#[test]
fn ready_and_done_coexist_and_replace_per_role() {
    let env = setup();
    let id = task(&env);
    let r = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Ready,
            handoff(Some("ready?"), env.l),
        )
        .unwrap();
    let d = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatch),
        )
        .unwrap();
    assert_ne!(r.id, d.id);
    let both = checks(&env, id);
    assert_eq!(both.ready.as_ref().unwrap().id, r.id);
    assert_eq!(both.done.as_ref().unwrap().id, d.id);
    // Replacing the done check keeps its row and leaves the ready one alone.
    let d2 = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done now?"), NotifyMode::OnMatchComplete),
        )
        .unwrap();
    assert_eq!(d2.id, d.id);
    let both = checks(&env, id);
    assert_eq!(both.ready.unwrap(), r);
    assert_eq!(both.done.unwrap().def.command.as_deref(), Some("done now?"));
}

#[test]
fn agent_propose_replaces_only_its_role() {
    let env = setup();
    let id = task(&env);
    let d = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatch),
        )
        .unwrap();
    env.svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Ready,
            def(Some("ready?"), NotifyMode::OnMatch),
        )
        .unwrap();
    let p = env
        .svc
        .set_check(
            &agent(),
            id,
            CheckRole::Ready,
            def(Some("ready now?"), NotifyMode::Always),
        )
        .unwrap();
    assert_eq!(p.approval, ApprovalState::Pending);
    let both = checks(&env, id);
    assert_eq!(both.ready.unwrap().approval, ApprovalState::Pending);
    let done = both.done.unwrap();
    assert_eq!(done, d);
    assert_eq!(done.approval, ApprovalState::Approved);
}

#[test]
fn blocked_task_ready_check_not_due() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    block(&env, id, b);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Ready,
            def(Some("ready?"), NotifyMode::OnMatch),
        )
        .unwrap();
    env.clock.advance(Duration::seconds(301));
    assert!(!env.svc.due_checks().unwrap().contains(&c.id));
    assert!(env.svc.begin_check_run(c.id).unwrap().is_none());
    // Held, not skipped: it runs on the first tick after unblocking.
    env.clock.advance(Duration::seconds(3000));
    env.svc.complete_task(&Actor::Human, b).unwrap();
    assert!(env.svc.due_checks().unwrap().contains(&c.id));
}

#[test]
fn done_check_paused_while_blocked() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    block(&env, id, b);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatchComplete),
        )
        .unwrap();
    env.clock.advance(Duration::seconds(301));
    assert!(!env.svc.due_checks().unwrap().contains(&c.id));
    assert!(env.svc.begin_check_run(c.id).unwrap().is_none());
    // Refusing the run doesn't claim it: it stays due for after the hold.
    assert_eq!(checks(&env, id).done.unwrap().next_run_at, c.next_run_at);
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

#[test]
fn done_check_not_due_while_blocked() {
    let env = setup();
    for mode in [
        NotifyMode::Always,
        NotifyMode::OnMatch,
        NotifyMode::OnMatchComplete,
    ] {
        let id = task(&env);
        let b = task(&env);
        let c = env
            .svc
            .set_check(&Actor::Human, id, CheckRole::Done, def(Some("done?"), mode))
            .unwrap();
        // A plain reminder (no command) pauses too.
        let r = task(&env);
        let rc = env
            .svc
            .set_check(
                &Actor::Human,
                r,
                CheckRole::Done,
                def(None, NotifyMode::Always),
            )
            .unwrap();
        block(&env, id, b);
        block(&env, r, b);
        env.clock.advance(Duration::seconds(301));
        let due = env.svc.due_checks().unwrap();
        assert!(!due.contains(&c.id), "{mode:?}");
        assert!(!due.contains(&rc.id), "reminder");
        env.svc.complete_task(&Actor::Human, b).unwrap();
        let due = env.svc.due_checks().unwrap();
        assert!(due.contains(&c.id), "{mode:?} due once unblocked");
        assert!(due.contains(&rc.id), "reminder due once unblocked");
        env.svc.delete_check(&Actor::Human, c.id).unwrap();
        env.svc.delete_check(&Actor::Human, rc.id).unwrap();
    }
}

#[test]
fn done_check_not_due_while_awaiting_review() {
    let env = setup();
    let id = task(&env);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatchComplete),
        )
        .unwrap();
    set_status(&env, id, Status::AwaitingReview);
    env.clock.advance(Duration::seconds(301));
    assert!(!env.svc.due_checks().unwrap().contains(&c.id));
    assert!(env.svc.begin_check_run(c.id).unwrap().is_none());
    // Pausing for review changes nothing about approval.
    let held = checks(&env, id).done.unwrap();
    assert!(held.is_runnable());
    assert!(!held.paused);
    set_status(&env, id, Status::Open);
    assert!(env.svc.due_checks().unwrap().contains(&c.id));
}

#[test]
fn ready_check_not_due_while_awaiting_review() {
    let env = setup();
    let id = task(&env);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Ready,
            handoff(Some("ready?"), env.l),
        )
        .unwrap();
    set_status(&env, id, Status::AwaitingReview);
    env.clock.advance(Duration::seconds(301));
    assert!(!env.svc.due_checks().unwrap().contains(&c.id));
    assert!(env.svc.begin_check_run(c.id).unwrap().is_none());
    set_status(&env, id, Status::Open);
    assert!(env.svc.due_checks().unwrap().contains(&c.id));
}

#[test]
fn run_now_refused_while_held() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatch),
        )
        .unwrap();
    block(&env, id, b);
    let e = env.svc.run_now(&Actor::Human, c.id).unwrap_err();
    assert_eq!(
        err_text(e),
        format!("#{id} is blocked; its checks are paused")
    );
    env.svc.complete_task(&Actor::Human, b).unwrap();
    set_status(&env, id, Status::AwaitingReview);
    let e = env.svc.run_now(&Actor::Human, c.id).unwrap_err();
    assert_eq!(
        err_text(e),
        format!("#{id} is awaiting review; its checks are paused")
    );
    // A run requested before the hold waits for it to lift.
    set_status(&env, id, Status::Open);
    env.svc.run_now(&Actor::Human, c.id).unwrap();
    set_status(&env, id, Status::AwaitingReview);
    assert!(!env.svc.due_checks().unwrap().contains(&c.id));
    assert!(env.svc.begin_check_run(c.id).unwrap().is_none());
    set_status(&env, id, Status::Open);
    assert!(env.svc.begin_check_run(c.id).unwrap().is_some());
}

#[test]
fn held_check_runs_once_after_hold_lifts() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatch),
        )
        .unwrap();
    block(&env, id, b);
    // Held across several intervals: next_run_at doesn't move.
    env.clock.advance(Duration::seconds(1000));
    assert!(env.svc.due_checks().unwrap().is_empty());
    assert_eq!(checks(&env, id).done.unwrap().next_run_at, c.next_run_at);
    env.svc.complete_task(&Actor::Human, b).unwrap();
    // One catch-up run, then back on schedule.
    assert_eq!(env.svc.due_checks().unwrap(), vec![c.id]);
    assert!(env.svc.begin_check_run(c.id).unwrap().is_some());
    assert!(env.svc.due_checks().unwrap().is_empty());
    assert_eq!(
        checks(&env, id).done.unwrap().next_run_at,
        Some(env.clock.now() + Duration::seconds(300))
    );
    env.clock.advance(Duration::seconds(300));
    assert_eq!(env.svc.due_checks().unwrap(), vec![c.id]);
}

#[tokio::test]
async fn done_check_completes_task_with_notice() {
    let env = setup();
    let runner = Arc::new(FakeRunner::with_exit_codes(&[1, 0]));
    let notes = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(Scheduler::new(env.svc.clone(), runner.clone(), notes));
    let id = task(&env);
    let dep = task(&env);
    block(&env, dep, id);
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            id,
            CheckRole::Done,
            def(Some("done?"), NotifyMode::OnMatchComplete),
        )
        .unwrap();
    // A stale definition never completes the task.
    assert!(env.svc.complete_on_match(c.id, "stale").unwrap().is_none());

    env.clock.advance(Duration::seconds(301));
    sched.tick().unwrap().finish().await;
    assert_eq!(runner.calls(), 1);
    let t = env.svc.get_task(&Actor::Human, id).unwrap();
    assert_eq!(t.task.status, Status::Open, "exit 1 doesn't match");

    env.clock.advance(Duration::seconds(301));
    sched.tick().unwrap().finish().await;
    assert_eq!(runner.calls(), 2);
    let d = env.svc.get_task(&Actor::Human, id).unwrap();
    assert_eq!(d.task.status, Status::Done);
    let entry = d
        .activity
        .iter()
        .find(|a| a.action == "check_completed")
        .expect("check_completed logged");
    assert_eq!(entry.actor, Actor::System);
    assert_eq!(
        entry.after.as_ref().unwrap()["check_id"],
        serde_json::json!(c.id)
    );
    // The finished task's check is paused.
    assert!(d.checks.done.unwrap().paused);
    let got = notices(&env);
    assert!(
        got.contains(&format!("#{id} done (check matched)")),
        "{got:?}"
    );
    // Blockers re-evaluated in the same transaction.
    assert!(got.contains(&format!("#{dep} is unblocked")), "{got:?}");
    // Already done: a second match does nothing.
    assert!(env
        .svc
        .complete_on_match(c.id, &c.current_hash())
        .unwrap()
        .is_none());
}

#[test]
fn human_hand_off_now_ignores_blockers() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    block(&env, id, b);
    let t = env
        .svc
        .hand_off(&Actor::Human, id, None, LaunchTrigger::Manual)
        .unwrap();
    assert_eq!(t.task.handoff.state, HandoffState::Fired);
}

#[test]
fn approved_commandless_ready_check_suppresses_unblocked_notice() {
    let env = setup();
    let id = task(&env);
    let b = task(&env);
    block(&env, id, b);
    env.svc
        .set_check(&Actor::Human, id, CheckRole::Ready, handoff(None, env.l))
        .unwrap();
    env.svc.complete_task(&Actor::Human, b).unwrap();
    assert!(notices(&env).is_empty());
}
