//! The scheduler routes every notification by its kind's level: Urgent and
//! Normal pop up, Quiet only lands in Activity, Off leaves no trace.

use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::notify::{Level, Levels, Notification, NotifyKind, RecordingNotifier};
use dotic_core::scheduler::{FakeRunner, LevelsFn, Scheduler};
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 4, 9, 0, 0).unwrap()
}

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    rec: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
}

fn levels(pairs: &[(&str, &str)]) -> Levels {
    let map: BTreeMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Levels::from_map(&map)
}

fn fixed(l: Levels) -> LevelsFn {
    Arc::new(move || l.clone())
}

fn setup(levels: LevelsFn, exit_codes: &[i32]) -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    let rec = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(
        Scheduler::new(
            svc.clone(),
            Arc::new(FakeRunner::with_exit_codes(exit_codes)),
            rec.clone(),
        )
        .with_levels(levels),
    );
    Env {
        svc,
        store,
        clock,
        rec,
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

fn task(env: &Env, title: &str) -> i64 {
    env.svc.create_task(&Actor::Human, nt(title)).unwrap().id
}

fn reminder(env: &Env, title: &str) -> i64 {
    let mut n = nt(title);
    n.remind_at = Some(env.clock.now() + Duration::minutes(1));
    env.svc.create_task(&Actor::Human, n).unwrap().id
}

fn push(env: &Env, id: i64, kind: NotifyKind, body: &str) {
    env.store
        .tx(|tx| ldb::push_notice(tx, id, kind, body, t0()))
        .unwrap();
}

async fn tick(env: &Env) -> usize {
    env.sched.tick().unwrap().finish().await.notifications
}

fn rows(env: &Env) -> usize {
    env.svc.list_notifications(100).unwrap().len()
}

fn unseen(env: &Env) -> usize {
    env.svc.unseen_notification_count().unwrap()
}

fn old_row(env: &Env, id: i64, title: &str) {
    let now = env.clock.now();
    env.clock.set(t0() - Duration::days(31));
    env.svc
        .record_notifications(&[Notification {
            title: title.into(),
            body: "old".into(),
            task_id: id,
            kind: NotifyKind::Reminder,
            level: Level::Normal,
        }])
        .unwrap();
    env.clock.set(now);
}

fn titles(env: &Env) -> Vec<String> {
    env.svc
        .list_notifications(100)
        .unwrap()
        .into_iter()
        .map(|r| r.title)
        .collect()
}

#[tokio::test]
async fn quiet_kind_records_without_popup() {
    let env = setup(fixed(levels(&[("reminder", "quiet")])), &[]);
    reminder(&env, "Call mum");
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await, 0);
    assert!(env.rec.all().is_empty());
    assert_eq!(rows(&env), 1);
    assert_eq!(unseen(&env), 1);
}

#[tokio::test]
async fn off_kind_leaves_no_trace() {
    let env = setup(fixed(levels(&[("reminder", "off")])), &[]);
    reminder(&env, "Call mum");
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await, 0);
    assert!(env.rec.all().is_empty());
    assert_eq!(rows(&env), 0);
}

#[tokio::test]
async fn popups_carry_level() {
    let env = setup(Arc::new(Levels::default), &[]);
    reminder(&env, "Call mum");
    let t = task(&env, "Disk");
    let d = CheckDef {
        command: Some("df -h /".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![],
        combinator: Combinator::All,
        notify_mode: NotifyMode::OnMatch,
        timeout_secs: 60,
        handoff_launcher_id: None,
    };
    env.svc
        .set_check(&Actor::Agent("claude-code".into()), t, CheckRole::Done, d)
        .unwrap();
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await, 2);
    let all = env.rec.all();
    let rem = all.iter().find(|n| n.body == "⏰ reminder").unwrap();
    assert_eq!(rem.level, Level::Urgent);
    assert_eq!(rem.kind, NotifyKind::Reminder);
    let appr = all
        .iter()
        .find(|n| n.title.starts_with("Approval needed"))
        .unwrap();
    assert_eq!(appr.level, Level::Normal);
    assert_eq!(appr.kind, NotifyKind::CheckApproval);
}

#[tokio::test]
async fn mixed_levels_never_fold_urgent_into_summary() {
    let env = setup(
        fixed(levels(&[
            ("unblocked", "urgent"),
            ("ready_for_review", "normal"),
        ])),
        &[],
    );
    for i in 0..2 {
        let id = task(&env, &format!("u{i}"));
        push(&env, id, NotifyKind::Unblocked, "unblocked");
    }
    for i in 0..5 {
        let id = task(&env, &format!("r{i}"));
        push(&env, id, NotifyKind::ReadyForReview, "ready");
    }
    assert_eq!(tick(&env).await, 3);
    let all = env.rec.all();
    assert_eq!(all.len(), 3);
    assert_eq!(
        all[..2]
            .iter()
            .map(|n| (n.title.as_str(), n.level))
            .collect::<Vec<_>>(),
        [("u0", Level::Urgent), ("u1", Level::Urgent)]
    );
    assert_eq!(all[2].level, Level::Normal);
    assert_eq!(all[2].title, "AuTo-DoTic");
    assert_eq!(all[2].body, "5 task updates");
    assert_eq!(all[2].kind, NotifyKind::ReadyForReview);
    assert_eq!(rows(&env), 7);
}

#[tokio::test]
async fn summary_records_each_item() {
    let env = setup(Arc::new(Levels::default), &[]);
    for i in 0..5 {
        let mut n = nt(&format!("Task {i}"));
        n.due_at = Some(env.clock.now() - Duration::hours(2));
        env.svc.create_task(&Actor::Human, n).unwrap();
    }
    assert_eq!(tick(&env).await, 1);
    let all = env.rec.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].body, "📅 5 tasks are due");
    assert_eq!(all[0].level, Level::Urgent);
    assert_eq!(all[0].kind, NotifyKind::DuePassed);
    let recs = env.svc.list_notifications(100).unwrap();
    assert_eq!(recs.len(), 5);
    assert!(recs
        .iter()
        .all(|r| r.kind == NotifyKind::DuePassed && r.seen));
}

#[tokio::test]
async fn quiet_items_do_not_count_toward_summary() {
    let env = setup(fixed(levels(&[("unblocked", "quiet")])), &[]);
    for i in 0..2 {
        let id = task(&env, &format!("r{i}"));
        push(&env, id, NotifyKind::ReadyForReview, "ready");
    }
    for i in 0..3 {
        let id = task(&env, &format!("u{i}"));
        push(&env, id, NotifyKind::Unblocked, "unblocked");
    }
    assert_eq!(tick(&env).await, 2);
    let all = env.rec.all();
    assert_eq!(
        all.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(),
        ["r0", "r1"]
    );
    assert_eq!(unseen(&env), 3);
    assert_eq!(rows(&env), 5);
}

#[tokio::test]
async fn levels_are_read_at_each_delivery() {
    let shared = Arc::new(Mutex::new(Levels::default()));
    let reader = shared.clone();
    let env = setup(Arc::new(move || reader.lock().unwrap().clone()), &[]);
    reminder(&env, "first");
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await, 1);
    *shared.lock().unwrap() = levels(&[("reminder", "quiet")]);
    reminder(&env, "second");
    env.clock.advance(Duration::minutes(2));
    assert_eq!(tick(&env).await, 0);
    let all = env.rec.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].title, "first");
    assert_eq!(unseen(&env), 1);
}

#[tokio::test]
async fn check_run_kinds() {
    // exit codes: pass, then match (exit != 0).
    let env = setup(Arc::new(Levels::default), &[0, 1]);
    let t = task(&env, "Deploy");
    env.svc
        .set_check(
            &Actor::Human,
            t,
            CheckRole::Done,
            CheckDef {
                command: Some("echo hi".into()),
                working_dir: None,
                schedule: Some(Schedule::Interval { every_secs: 300 }),
                conditions: vec![Condition::ExitCode {
                    op: CmpOp::Ne,
                    value: 0,
                }],
                combinator: Combinator::All,
                notify_mode: NotifyMode::Always,
                timeout_secs: 60,
                handoff_launcher_id: None,
            },
        )
        .unwrap();
    env.clock.advance(Duration::seconds(300));
    let r = env.sched.tick().unwrap().finish().await;
    assert_eq!((r.runs, r.notifications), (1, 0));
    assert!(env.rec.all().is_empty());
    env.clock.advance(Duration::seconds(300));
    let r = env.sched.tick().unwrap().finish().await;
    assert_eq!((r.runs, r.notifications), (1, 1));
    let all = env.rec.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].kind, NotifyKind::CheckAlert);
    assert_eq!(all[0].level, Level::Normal);
    let kinds: Vec<_> = env
        .svc
        .list_notifications(10)
        .unwrap()
        .into_iter()
        .map(|r| r.kind)
        .collect();
    assert_eq!(kinds, [NotifyKind::CheckAlert, NotifyKind::CheckOk]);
}

#[tokio::test]
async fn prunes_once_a_day() {
    let env = setup(Arc::new(Levels::default), &[]);
    let id = task(&env, "t");
    old_row(&env, id, "first");
    tick(&env).await;
    assert!(titles(&env).is_empty());
    old_row(&env, id, "second");
    env.clock.set(t0() + Duration::hours(1));
    tick(&env).await;
    assert_eq!(titles(&env), ["second"]);
    env.clock.set(t0() + Duration::hours(25));
    tick(&env).await;
    assert!(titles(&env).is_empty());
}
