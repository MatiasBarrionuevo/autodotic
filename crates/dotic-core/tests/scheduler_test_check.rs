//! "Test" a check definition: runs it like the scheduler would, but changes
//! nothing (no run recorded, no notification, no completion or hand-off).

use chrono::{TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::notify::RecordingNotifier;
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::store::checks as cdb;
use dotic_core::*;
use std::path::PathBuf;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    runner: Arc<FakeRunner>,
    notes: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
}

fn setup(runner: FakeRunner) -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 4, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock);
    let runner = Arc::new(runner);
    let notes = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(Scheduler::new(svc.clone(), runner.clone(), notes.clone()));
    Env {
        svc,
        store,
        runner,
        notes,
        sched,
    }
}

fn out(code: Option<i32>, stdout: &str, timed_out: bool) -> RunOutput {
    RunOutput {
        exit_code: code,
        stdout: stdout.into(),
        stderr: String::new(),
        timed_out,
        truncated: false,
    }
}

fn def(command: Option<&str>, conds: Vec<Condition>, comb: Combinator) -> CheckDef {
    CheckDef {
        command: command.map(str::to_string),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: conds,
        combinator: comb,
        notify_mode: NotifyMode::Always,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

fn exit_eq_0() -> Condition {
    Condition::ExitCode {
        op: CmpOp::Eq,
        value: 0,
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

#[tokio::test]
async fn test_def_runs_form_command_and_reports_conditions() {
    let env = setup(FakeRunner::with_outputs(vec![out(
        Some(0),
        "build ok\n",
        false,
    )]));
    let conds = vec![
        exit_eq_0(),
        Condition::Contains {
            text: "failed".into(),
        },
    ];
    let mut d = def(Some("make check"), conds, Combinator::Any);
    d.working_dir = Some("/tmp/x".into());

    let r = env.sched.test_def(CheckRole::Done, &d).await.unwrap();
    assert_eq!(r.conditions, vec![true, false]);
    assert!(r.matched);
    assert_eq!(r.output.stdout, "build ok\n");
    assert_eq!(env.runner.commands(), vec!["make check".to_string()]);
    assert_eq!(env.runner.dirs(), vec![Some(PathBuf::from("/tmp/x"))]);

    d.combinator = Combinator::All;
    let r = env.sched.test_def(CheckRole::Done, &d).await.unwrap();
    assert_eq!(r.conditions, vec![true, false]);
    assert!(!r.matched);
}

#[tokio::test]
async fn test_def_with_no_conditions_matches() {
    let env = setup(FakeRunner::with_outputs(vec![out(Some(3), "", false)]));
    let r = env
        .sched
        .test_def(CheckRole::Done, &def(Some("x"), vec![], Combinator::All))
        .await
        .unwrap();
    assert!(r.conditions.is_empty());
    assert!(r.matched);
}

#[tokio::test]
async fn test_def_has_no_side_effects() {
    let env = setup(FakeRunner::with_outputs(vec![out(Some(0), "ok", false)]));
    let t = env.svc.create_task(&Actor::Human, nt("Deploy")).unwrap();
    let mut d = def(Some("deploy-status"), vec![exit_eq_0()], Combinator::All);
    d.notify_mode = NotifyMode::OnMatchComplete;
    let c = env
        .svc
        .set_check(&Actor::Human, t.id, CheckRole::Done, d.clone())
        .unwrap();
    let before = env
        .store
        .tx(|tx| Ok(cdb::get_check(tx, c.id)?.unwrap()))
        .unwrap();

    let r = env.sched.test_def(CheckRole::Done, &d).await.unwrap();
    assert!(r.matched);

    let after = env
        .store
        .tx(|tx| Ok(cdb::get_check(tx, c.id)?.unwrap()))
        .unwrap();
    assert_eq!(after, before);
    let runs = env.store.tx(|tx| cdb::list_runs(tx, c.id, 10)).unwrap();
    assert!(runs.is_empty());
    assert!(env.notes.all().is_empty());
    let task = env.svc.get_task(&Actor::Human, t.id).unwrap().task;
    assert_eq!(task.status, Status::Open);
}

#[tokio::test]
async fn test_def_rejects_commandless() {
    let env = setup(FakeRunner::with_exit_codes(&[0]));
    let e = env
        .sched
        .test_def(CheckRole::Done, &def(None, vec![], Combinator::All))
        .await
        .unwrap_err();
    match e {
        Error::Invalid(m) => assert_eq!(m, "this check has no command to test"),
        other => panic!("{other:?}"),
    }
    assert_eq!(env.runner.calls(), 0);
}

#[tokio::test]
async fn test_def_validates_like_save() {
    let env = setup(FakeRunner::with_exit_codes(&[0]));
    let d = def(
        Some("x"),
        vec![Condition::Regex {
            pattern: "(".into(),
        }],
        Combinator::All,
    );
    let e = env.sched.test_def(CheckRole::Done, &d).await.unwrap_err();
    match e {
        Error::Invalid(m) => assert!(m.starts_with("bad regex"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(env.runner.calls(), 0);
}

#[tokio::test]
async fn test_def_reports_timeout() {
    let env = setup(FakeRunner::with_outputs(vec![out(None, "", true)]));
    let r = env
        .sched
        .test_def(
            CheckRole::Done,
            &def(Some("sleep 999"), vec![exit_eq_0()], Combinator::All),
        )
        .await
        .unwrap();
    assert_eq!(r.conditions, vec![false]);
    assert!(!r.matched);
    assert!(r.output.timed_out);
}
