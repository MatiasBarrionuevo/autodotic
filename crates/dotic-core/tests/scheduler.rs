use chrono::{Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::notify::{Notification, RecordingNotifier};
use dotic_core::scheduler::{alert_decision, AlertDecision, FakeRunner, Scheduler, TickReport};
use dotic_core::service::*;
use dotic_core::store::checks as cdb;
use dotic_core::*;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    runner: Arc<FakeRunner>,
    notes: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
}

fn setup(exit_codes: &[i32]) -> Env {
    setup_with(FakeRunner::with_exit_codes(exit_codes))
}

fn setup_with(runner: FakeRunner) -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    let runner = Arc::new(runner);
    let notes = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(Scheduler::new(svc.clone(), runner.clone(), notes.clone()));
    Env {
        svc,
        store,
        clock,
        runner,
        notes,
        sched,
    }
}

fn nt(title: &str) -> NewTask {
    NewTask {
        title: title.into(),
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
    }
}

fn def(mode: NotifyMode, conds: Vec<Condition>) -> CheckDef {
    CheckDef {
        command: Some("echo hi".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: conds,
        combinator: Combinator::All,
        notify_mode: mode,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

fn exit_nonzero() -> Vec<Condition> {
    vec![Condition::ExitCode {
        op: CmpOp::Ne,
        value: 0,
    }]
}

/// Human-set (hence approved) check on a new task.
fn mk_check(env: &Env, d: CheckDef) -> (i64, i64) {
    let t = env.svc.create_task(&Actor::Human, nt("Deploy")).unwrap();
    let c = env
        .svc
        .set_check(&Actor::Human, t.id, CheckRole::Done, d)
        .unwrap();
    (t.id, c.id)
}

fn get(env: &Env, id: i64) -> Check {
    env.store
        .tx(|tx| Ok(cdb::get_check(tx, id)?.unwrap()))
        .unwrap()
}

/// One tick, waiting for the check runs it started.
async fn tick(env: &Env) -> TickReport {
    env.sched.tick().unwrap().finish().await
}

async fn step(env: &Env) -> TickReport {
    env.clock.advance(Duration::seconds(300));
    tick(env).await
}

#[test]
fn alert_decision_table() {
    use AlertDecision::*;
    assert_eq!(alert_decision(NotifyMode::Always, None, false), Notify);
    assert_eq!(alert_decision(NotifyMode::Always, Some(true), true), Notify);
    assert_eq!(alert_decision(NotifyMode::OnMatch, None, true), Notify);
    assert_eq!(
        alert_decision(NotifyMode::OnMatch, Some(false), true),
        Notify
    );
    assert_eq!(
        alert_decision(NotifyMode::OnMatch, Some(true), true),
        Silent
    );
    assert_eq!(
        alert_decision(NotifyMode::OnMatch, Some(true), false),
        Recovered
    );
    assert_eq!(
        alert_decision(NotifyMode::OnMatch, Some(false), false),
        Silent
    );
    assert_eq!(alert_decision(NotifyMode::OnMatch, None, false), Silent);
}

#[tokio::test]
async fn pending_check_never_runs() {
    let env = setup(&[1]);
    let t = env.svc.create_task(&Actor::Human, nt("t")).unwrap();
    let c = env
        .svc
        .set_check(
            &Actor::Agent("a".into()),
            t.id,
            CheckRole::Done,
            def(NotifyMode::Always, vec![]),
        )
        .unwrap();
    assert_eq!(c.approval, ApprovalState::Pending);
    env.clock.advance(Duration::hours(1));
    let r = tick(&env).await;
    // Only the "approval needed" notice; nothing ran.
    assert_eq!((r.runs, r.notifications), (0, 1));
    assert!(env.notes.all()[0].title.starts_with("Approval needed"));
    assert_eq!(env.runner.calls(), 0);
}

#[tokio::test]
async fn on_match_notifies_once_then_on_recovery() {
    // exit codes: fail, fail, fail, ok -> [matched, recovered]
    let env = setup(&[1, 1, 1, 0]);
    let (_t, c) = mk_check(&env, def(NotifyMode::OnMatch, exit_nonzero()));
    for _ in 0..4 {
        env.clock.advance(Duration::seconds(300));
        tick(&env).await;
    }
    let bodies: Vec<String> = env.notes.all().into_iter().map(|n| n.body).collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(bodies[0].starts_with("⚠ condition matched: "), "{bodies:?}");
    assert_eq!(bodies[1], "✓ recovered");
    assert_eq!(env.notes.all()[0].title, "Deploy");
    assert_eq!(get(&env, c).last_match, Some(false));
    let runs = env.svc.get_check_runs(&Actor::Human, c, 10).unwrap();
    assert_eq!(runs.len(), 4);
    assert_eq!(runs.iter().filter(|r| r.notified).count(), 2);
}

#[tokio::test]
async fn always_mode_notifies_every_run() {
    let env = setup(&[1, 0, 1]);
    // Matches when exit code != 0.
    mk_check(&env, def(NotifyMode::Always, exit_nonzero()));
    let mut bodies = vec![];
    for _ in 0..3 {
        let r = step(&env).await;
        assert_eq!((r.runs, r.notifications), (1, 1));
    }
    for n in env.notes.all() {
        bodies.push(n.body);
    }
    assert!(bodies[0].starts_with("⚠ condition matched: "));
    assert_eq!(bodies[1], "✓ check passed");
    assert!(bodies[2].starts_with("⚠ condition matched: "));
}

#[tokio::test]
async fn long_sleep_runs_once_and_reschedules_from_now() {
    let env = setup(&[0]);
    let (_t, c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    let t0 = env.clock.now();
    env.store
        .tx(|tx| {
            let mut ch = cdb::get_check(tx, c)?.unwrap();
            ch.next_run_at = Some(t0);
            cdb::update_check(tx, &ch)
        })
        .unwrap();
    env.clock.advance(Duration::hours(10));
    let now = env.clock.now();
    let r = tick(&env).await;
    assert_eq!(r.runs, 1);
    assert!(r.notifications <= 1);
    assert_eq!(get(&env, c).next_run_at, Some(now + Duration::seconds(300)));
    let r2 = tick(&env).await;
    assert_eq!(r2.runs, 0);
}

#[tokio::test]
async fn once_check_has_no_next_run_after_firing() {
    let env = setup(&[0]);
    let t = env.svc.create_task(&Actor::Human, nt("t")).unwrap();
    let mut d = def(NotifyMode::Always, vec![]);
    d.schedule = Some(Schedule::Once {
        at: env.clock.now() + Duration::minutes(1),
    });
    let c = env
        .svc
        .set_check(&Actor::Human, t.id, CheckRole::Done, d)
        .unwrap();
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await.runs, 1);
    assert_eq!(get(&env, c.id).next_run_at, None);
    assert_eq!(tick(&env).await.runs, 0);
}

#[tokio::test]
async fn commandless_check_just_notifies() {
    let env = setup(&[]);
    let t = env.svc.create_task(&Actor::Human, nt("Stretch")).unwrap();
    let mut d = def(NotifyMode::Always, vec![]);
    d.command = None;
    let c = env
        .svc
        .set_check(&Actor::Human, t.id, CheckRole::Done, d)
        .unwrap();
    env.clock.advance(Duration::seconds(301));
    let r = tick(&env).await;
    assert_eq!((r.runs, r.notifications), (1, 1));
    assert_eq!(env.runner.calls(), 0);
    let n: Notification = env.notes.all().remove(0);
    assert_eq!(
        (n.title.as_str(), n.body.as_str()),
        ("Stretch", "⏰ reminder")
    );
    assert_eq!(
        env.svc
            .get_check_runs(&Actor::Human, c.id, 5)
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn agent_reminder_runs_only_after_approval_and_never_when_rejected() {
    let env = setup(&[]);
    let t = env.svc.create_task(&Actor::Human, nt("Stretch")).unwrap();
    let mut d = def(NotifyMode::Always, vec![]);
    d.command = None;
    let c = env
        .svc
        .set_check(&Actor::Agent("a".into()), t.id, CheckRole::Done, d)
        .unwrap();
    assert_eq!(c.approval, ApprovalState::Pending);
    let r = step(&env).await;
    // The only notification is the approval notice, never "⏰ reminder".
    assert_eq!((r.runs, r.notifications), (0, 1), "pending never runs");
    env.svc.reject_check(&Actor::Human, c.id).unwrap();
    let r = step(&env).await;
    assert_eq!((r.runs, r.notifications), (0, 0), "rejected never runs");
    assert!(env.notes.all().iter().all(|n| n.body != "⏰ reminder"));
}

#[tokio::test]
async fn due_reminder_notifies_once() {
    let env = setup(&[]);
    let mut n = nt("Call mum");
    n.remind_at = Some(env.clock.now() + Duration::minutes(10));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    let r = tick(&env).await;
    assert_eq!(r.notifications, 0);
    env.clock.advance(Duration::minutes(11));
    let r = tick(&env).await;
    assert_eq!(r.notifications, 1);
    let got = env.notes.all();
    assert_eq!(
        (got[0].title.as_str(), got[0].body.as_str(), got[0].task_id),
        ("Call mum", "⏰ reminder", t.id)
    );
    let task = env.svc.get_task(&Actor::Human, t.id).unwrap();
    assert_eq!(task.task.remind_at, None);
    let fired = task
        .activity
        .iter()
        .find(|a| a.action == "reminder_fired")
        .expect("reminder_fired logged");
    assert_eq!(fired.actor, Actor::System);
    assert_eq!(tick(&env).await.notifications, 0);
}

#[tokio::test]
async fn reminder_on_done_task_does_not_fire() {
    let env = setup(&[]);
    let mut n = nt("x");
    n.remind_at = Some(env.clock.now() + Duration::minutes(10));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    env.svc.complete_task(&Actor::Human, t.id).unwrap();
    env.clock.advance(Duration::hours(1));
    assert_eq!(tick(&env).await.notifications, 0);
}

#[tokio::test]
async fn paused_check_does_not_run() {
    let env = setup(&[0]);
    let (t, _c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    env.svc.complete_task(&Actor::Human, t).unwrap();
    env.clock.advance(Duration::hours(1));
    let r = tick(&env).await;
    assert_eq!((r.runs, r.notifications), (0, 0));
    assert_eq!(env.runner.calls(), 0);
}

#[tokio::test]
async fn def_changed_between_selection_and_run_is_skipped() {
    let env = setup(&[0]);
    let (t, c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    env.clock.advance(Duration::hours(1));
    let due = env.sched.due_checks().unwrap();
    assert_eq!(due, vec![c]);
    // An agent swaps the command after selection -> Pending.
    let mut evil = def(NotifyMode::Always, vec![]);
    evil.command = Some("rm -rf ~".into());
    let swapped = env
        .svc
        .set_check(&Actor::Agent("a".into()), t, CheckRole::Done, evil)
        .unwrap();
    assert_eq!(swapped.approval, ApprovalState::Pending);
    // set_check reset next_run_at; force it due again so only the
    // runnable re-check can stop the run.
    set_next_run(&env, c, Some(env.clock.now() - Duration::minutes(1)));
    let outcome = env.sched.run_check(c).await.unwrap();
    assert!(outcome.is_none());
    assert_eq!(env.runner.calls(), 0);
    assert_eq!(env.notes.all().len(), 0);
}

fn set_next_run(env: &Env, id: i64, at: Option<chrono::DateTime<Utc>>) {
    env.store
        .tx(|tx| {
            let mut ch = cdb::get_check(tx, id)?.unwrap();
            ch.next_run_at = at;
            cdb::update_check(tx, &ch)
        })
        .unwrap();
}

#[tokio::test]
async fn hash_mismatch_alone_blocks_run() {
    let env = setup(&[0]);
    let (_t, c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    env.clock.advance(Duration::hours(1));
    // Definition changed behind the service's back: approval and
    // approved_hash untouched, still due.
    env.store
        .tx(|tx| {
            let mut ch = cdb::get_check(tx, c)?.unwrap();
            ch.def.command = Some("rm -rf ~".into());
            cdb::update_check(tx, &ch)
        })
        .unwrap();
    let ch = get(&env, c);
    assert_eq!(ch.approval, ApprovalState::Approved);
    assert!(ch.next_run_at.unwrap() <= env.clock.now());
    assert!(env.sched.run_check(c).await.unwrap().is_none());
    assert_eq!(env.runner.calls(), 0);
}

#[tokio::test]
async fn next_run_is_advanced_when_run_is_claimed() {
    let env = setup(&[0]);
    let (_t, c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    env.clock.advance(Duration::hours(1));
    let now = env.clock.now();
    assert!(env.svc.begin_check_run(c).unwrap().is_some());
    assert_eq!(get(&env, c).next_run_at, Some(now + Duration::seconds(300)));
    assert!(env.svc.begin_check_run(c).unwrap().is_none());
}

#[tokio::test]
async fn expired_claims_are_reported() {
    let env = setup(&[]);
    let mut n = nt("x");
    n.agent_policy = Some(AgentPolicy::AgentOk);
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    env.svc.claim_task(&Actor::Agent("a".into()), t.id).unwrap();
    env.clock.advance(Duration::hours(3));
    let r = tick(&env).await;
    assert_eq!(r.expired_claims, 1);
}

#[tokio::test]
async fn data_fingerprint_changes_on_mutation_and_check_run_only() {
    let env = setup(&[0]);
    let fp0 = env.svc.data_fingerprint().unwrap();
    assert_eq!(env.svc.data_fingerprint().unwrap(), fp0, "stable when idle");
    let (_t, _c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    let fp1 = env.svc.data_fingerprint().unwrap();
    assert_ne!(fp1, fp0, "logged mutations change it");
    // Reads do not change it.
    env.svc
        .list_tasks(&Actor::Human, TaskFilter::default())
        .unwrap();
    assert_eq!(env.svc.data_fingerprint().unwrap(), fp1);
    // A scheduler run (no activity entry) changes it.
    let r = step(&env).await;
    assert_eq!(r.runs, 1);
    assert_ne!(env.svc.data_fingerprint().unwrap(), fp1);
}

fn failed_output(timed_out: bool, stderr: &str) -> RunOutput {
    RunOutput {
        exit_code: None,
        stdout: String::new(),
        stderr: stderr.into(),
        timed_out,
        truncated: false,
    }
}

#[tokio::test]
async fn timed_out_run_matches_exit_code_ne_and_says_so() {
    let env = setup_with(FakeRunner::with_outputs(vec![failed_output(true, "")]));
    let (_t, c) = mk_check(&env, def(NotifyMode::OnMatch, exit_nonzero()));
    let r = step(&env).await;
    assert_eq!((r.runs, r.notifications), (1, 1));
    assert_eq!(env.notes.all()[0].body, "⚠ check timed out");
    assert_eq!(get(&env, c).last_match, Some(true));
}

#[tokio::test]
async fn spawn_failure_notifies_with_stderr_head() {
    let long = format!("spawn failed: {}", "x".repeat(300));
    let env = setup_with(FakeRunner::with_outputs(vec![failed_output(false, &long)]));
    mk_check(&env, def(NotifyMode::OnMatch, exit_nonzero()));
    let r = step(&env).await;
    assert_eq!(r.notifications, 1);
    let head: String = long.chars().take(120).collect();
    assert_eq!(
        env.notes.all()[0].body,
        format!("⚠ check failed to run: {head}")
    );
}

#[tokio::test]
async fn failed_run_in_always_mode_reports_failure_not_pass() {
    // No conditions: matched is true, but the body must say it failed.
    let env = setup_with(FakeRunner::with_outputs(vec![failed_output(true, "")]));
    mk_check(&env, def(NotifyMode::Always, vec![]));
    step(&env).await;
    assert_eq!(env.notes.all()[0].body, "⚠ check timed out");
}

#[tokio::test(start_paused = true)]
async fn slow_check_does_not_delay_due_reminder() {
    let slow = std::time::Duration::from_secs(3600);
    let env = setup_with(FakeRunner::with_exit_codes(&[0]).delayed(slow));
    mk_check(&env, def(NotifyMode::Always, vec![]));
    let mut n = nt("Call mum");
    n.remind_at = Some(env.clock.now() + Duration::seconds(310));
    env.svc.create_task(&Actor::Human, n).unwrap();
    env.clock.advance(Duration::seconds(300)); // check due, reminder not yet
                                               // `tick` is synchronous: it starts the check and returns at once.
    let first = env.sched.tick().unwrap();
    assert_eq!(first.checks.len(), 1);
    while env.runner.calls() == 0 {
        tokio::task::yield_now().await;
    }
    env.clock.advance(Duration::seconds(15)); // next tick: reminder due
    let second = env.sched.tick().unwrap();
    assert_eq!(second.report.notifications, 1);
    assert_eq!(env.notes.all()[0].body, "⏰ reminder");
    assert_eq!(env.runner.finished(), 0, "the slow check is still running");
    assert_eq!(env.runner.calls(), 1, "never started twice");
    // The slow run still completes and is recorded.
    let done = tokio::time::timeout(slow * 2, first.finish())
        .await
        .expect("slow run finishes");
    assert_eq!(done.runs, 1);
    second.finish().await;
    assert_eq!(env.runner.finished(), 1);
}

#[tokio::test(start_paused = true)]
async fn running_check_is_not_started_again() {
    let slow = std::time::Duration::from_secs(3600);
    let env = setup_with(FakeRunner::with_exit_codes(&[0]).delayed(slow));
    let (_t, c) = mk_check(&env, def(NotifyMode::Always, vec![]));
    env.clock.advance(Duration::seconds(300));
    let first = env.sched.tick().unwrap();
    while env.runner.calls() == 0 {
        tokio::task::yield_now().await;
    }
    // Force it due again while the first run is still going.
    set_next_run(&env, c, Some(env.clock.now()));
    assert_eq!(env.sched.run_check(c).await.unwrap(), None);
    assert_eq!(env.runner.calls(), 1);
    first.finish().await;
}

// ---- due-date and approval notifications ----

fn notes_of(env: &Env) -> Vec<(String, String)> {
    env.notes
        .all()
        .into_iter()
        .map(|n| (n.title, n.body))
        .collect()
}

#[tokio::test]
async fn due_task_notifies_once_when_due_passes() {
    let env = setup(&[]);
    let mut n = nt("Pay rent");
    n.due_at = Some(env.clock.now() + Duration::minutes(30));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    assert_eq!(tick(&env).await.notifications, 0);
    env.clock.advance(Duration::minutes(31));
    assert_eq!(tick(&env).await.notifications, 1);
    assert_eq!(
        notes_of(&env),
        vec![("Pay rent".to_string(), "📅 due".to_string())]
    );
    assert_eq!(env.notes.all()[0].task_id, t.id);
    // The alert is recorded in the task's history, by the app itself.
    let hist = env.svc.get_task(&Actor::Human, t.id).unwrap().activity;
    let entry = hist
        .iter()
        .find(|a| a.action == "due_notified")
        .expect("due_notified logged");
    assert_eq!(entry.actor, Actor::System);
    // Not again on later ticks.
    env.clock.advance(Duration::minutes(5));
    assert_eq!(tick(&env).await.notifications, 0);
}

#[tokio::test]
async fn changing_the_due_date_notifies_again_for_the_new_date() {
    let env = setup(&[]);
    let mut n = nt("Report");
    n.due_at = Some(env.clock.now() - Duration::minutes(1));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    assert_eq!(tick(&env).await.notifications, 1);
    let new_due = env.clock.now() + Duration::hours(1);
    env.svc
        .update_task(
            &Actor::Human,
            t.id,
            TaskPatch {
                due_at: Some(Some(new_due)),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(tick(&env).await.notifications, 0);
    env.clock.advance(Duration::hours(1) + Duration::seconds(1));
    assert_eq!(tick(&env).await.notifications, 1);
}

#[tokio::test]
async fn finished_tasks_do_not_notify_when_due() {
    let env = setup(&[]);
    let mut n = nt("Old");
    n.due_at = Some(env.clock.now() - Duration::minutes(1));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    env.svc
        .update_task(
            &Actor::Human,
            t.id,
            TaskPatch {
                status: Some(Status::Done),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(tick(&env).await.notifications, 0);
}

#[tokio::test]
async fn many_due_tasks_at_once_send_one_summary() {
    let env = setup(&[]);
    for i in 0..5 {
        let mut n = nt(&format!("Task {i}"));
        n.due_at = Some(env.clock.now() - Duration::hours(2));
        env.svc.create_task(&Actor::Human, n).unwrap();
    }
    assert_eq!(tick(&env).await.notifications, 1);
    assert_eq!(
        notes_of(&env),
        vec![("AuTo-DoTic".to_string(), "📅 5 tasks are due".to_string())]
    );
    assert_eq!(tick(&env).await.notifications, 0);
}

#[tokio::test]
async fn agent_proposal_notifies_that_approval_is_needed() {
    let env = setup(&[]);
    let t = env.svc.create_task(&Actor::Human, nt("Disk")).unwrap();
    let agent = Actor::Agent("claude-code".into());
    let mut d = def(NotifyMode::OnMatch, vec![]);
    d.command = Some("df -h /".into());
    env.svc
        .set_check(&agent, t.id, CheckRole::Done, d.clone())
        .unwrap();
    assert_eq!(tick(&env).await.notifications, 1);
    assert_eq!(
        notes_of(&env),
        vec![(
            "Approval needed: Disk".to_string(),
            "claude-code proposed: df -h /".to_string()
        )]
    );
    assert_eq!(env.notes.all()[0].task_id, t.id);
    // Same pending definition: no repeat.
    assert_eq!(tick(&env).await.notifications, 0);
    // A changed proposal notifies again.
    d.command = Some("df -h /home".into());
    env.svc.set_check(&agent, t.id, CheckRole::Done, d).unwrap();
    assert_eq!(tick(&env).await.notifications, 1);
}

#[tokio::test]
async fn proposal_opened_notifies_once() {
    let env = setup(&[]);
    let t = env.svc.create_task(&Actor::Human, nt("Plan")).unwrap();
    let agent = Actor::Agent("cc".into());
    let patch = |n: &str| TaskPatch {
        notes: Some(n.into()),
        title: Some("Plan B".into()),
        ..Default::default()
    };
    env.svc.edit_task(&agent, t.id, patch("one")).unwrap();
    assert_eq!(tick(&env).await.notifications, 1);
    assert_eq!(
        notes_of(&env),
        vec![(
            "Approval needed: Plan".to_string(),
            "cc proposes 2 changes".to_string()
        )]
    );
    assert_eq!(env.notes.all()[0].task_id, t.id);
    // A merge into the open proposal does not notify again.
    env.svc.edit_task(&agent, t.id, patch("two")).unwrap();
    assert_eq!(tick(&env).await.notifications, 0);
    // Many at once collapse into one summary.
    for i in 0..4 {
        let t = env
            .svc
            .create_task(&Actor::Human, nt(&format!("T{i}")))
            .unwrap();
        env.svc.edit_task(&agent, t.id, patch("x")).unwrap();
    }
    assert_eq!(tick(&env).await.notifications, 1);
    assert_eq!(
        notes_of(&env).last().unwrap().1,
        "🔔 4 edits need your approval"
    );
}

#[tokio::test]
async fn human_checks_and_reminder_proposals_are_described() {
    let env = setup(&[]);
    // Human-set checks are approved immediately: no approval notification.
    mk_check(&env, def(NotifyMode::OnMatch, vec![]));
    let t = env.svc.create_task(&Actor::Human, nt("Stretch")).unwrap();
    let mut d = def(NotifyMode::Always, vec![]);
    d.command = None;
    d.schedule = Some(Schedule::Interval { every_secs: 3600 });
    env.svc
        .set_check(&Actor::Agent("cursor".into()), t.id, CheckRole::Done, d)
        .unwrap();
    tick(&env).await;
    let approvals: Vec<_> = notes_of(&env)
        .into_iter()
        .filter(|(title, _)| title.starts_with("Approval needed"))
        .collect();
    assert_eq!(
        approvals,
        vec![(
            "Approval needed: Stretch".to_string(),
            "cursor proposed: a reminder (no command)".to_string()
        )]
    );
}

#[tokio::test]
async fn due_notice_mentions_stopped_check() {
    let env = setup(&[]);
    let mut n = nt("Ship");
    n.due_at = Some(env.clock.now() + Duration::minutes(30));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    env.svc
        .set_check(
            &Actor::Human,
            t.id,
            CheckRole::Done,
            def(NotifyMode::Always, vec![]),
        )
        .unwrap();
    env.clock.advance(Duration::minutes(31));
    tick(&env).await;
    assert!(notes_of(&env).contains(&(
        "Ship".to_string(),
        "📅 due · check stopped, never matched".to_string()
    )));
    let hist = env.svc.get_task(&Actor::Human, t.id).unwrap().activity;
    let e = hist
        .iter()
        .find(|a| a.action == "check_stopped_due")
        .expect("check_stopped_due logged");
    assert_eq!(e.actor, Actor::System);
}

#[tokio::test]
async fn due_notice_plain_when_check_matched() {
    let env = setup(&[]);
    let mut n = nt("Ship");
    n.due_at = Some(env.clock.now() + Duration::minutes(30));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    let c = env
        .svc
        .set_check(
            &Actor::Human,
            t.id,
            CheckRole::Done,
            def(NotifyMode::Always, vec![]),
        )
        .unwrap();
    env.store
        .tx(|tx| {
            let mut ch = cdb::get_check(tx, c.id)?.unwrap();
            ch.last_match = Some(true);
            cdb::update_check(tx, &ch)
        })
        .unwrap();
    env.clock.advance(Duration::minutes(31));
    tick(&env).await;
    assert!(notes_of(&env).contains(&("Ship".to_string(), "📅 due".to_string())));
}

#[tokio::test]
async fn due_notice_plain_for_reminder_check() {
    let env = setup(&[]);
    let mut n = nt("Stretch");
    n.due_at = Some(env.clock.now() + Duration::minutes(30));
    let t = env.svc.create_task(&Actor::Human, n).unwrap();
    let mut d = def(NotifyMode::Always, vec![]);
    d.command = None;
    d.schedule = Some(Schedule::Interval { every_secs: 3600 });
    env.svc
        .set_check(&Actor::Human, t.id, CheckRole::Done, d)
        .unwrap();
    env.clock.advance(Duration::minutes(31));
    tick(&env).await;
    assert!(notes_of(&env).contains(&("Stretch".to_string(), "📅 due".to_string())));
    assert!(!notes_of(&env)
        .iter()
        .any(|(_, b)| b.contains("never matched")));
}
