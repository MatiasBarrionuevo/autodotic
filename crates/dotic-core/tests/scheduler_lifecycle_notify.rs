use chrono::{DateTime, TimeZone, Utc};
use dotic_core::notify::{NotifyKind, RecordingNotifier};
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::sync::Arc;

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap()
}

struct Env {
    svc: Service,
    store: Arc<Store>,
    rec: Arc<RecordingNotifier>,
    sched: Arc<Scheduler>,
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock);
    let rec = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(Scheduler::new(
        svc.clone(),
        Arc::new(FakeRunner::with_exit_codes(&[])),
        rec.clone(),
    ));
    Env {
        svc,
        store,
        rec,
        sched,
    }
}

fn task(env: &Env, title: &str) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: title.into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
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
        .id
}

fn push(env: &Env, id: i64, body: &str) {
    env.store
        .tx(|tx| ldb::push_notice(tx, id, NotifyKind::PrNeedsLook, body, t0()))
        .unwrap();
}

#[tokio::test]
async fn three_notices_sent_individually() {
    let env = setup();
    for i in 0..3 {
        let id = task(&env, &format!("task {i}"));
        push(&env, id, &format!("update {i}"));
    }
    env.sched.tick().unwrap().finish().await;
    let all = env.rec.all();
    assert_eq!(all.len(), 3);
    for (i, n) in all.iter().enumerate() {
        assert_eq!(n.title, format!("task {i}"));
        assert_eq!(n.body, format!("update {i}"));
    }
    assert!(env.store.tx(ldb::take_notices).unwrap().is_empty());
}

#[tokio::test]
async fn four_notices_become_summary() {
    let env = setup();
    let mut first = 0;
    for i in 0..4 {
        let id = task(&env, &format!("task {i}"));
        if i == 0 {
            first = id;
        }
        push(&env, id, &format!("update {i}"));
    }
    let report = env.sched.tick().unwrap().finish().await;
    let all = env.rec.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].title, "AuTo-DoTic");
    assert_eq!(all[0].body, "4 task updates");
    assert_eq!(all[0].task_id, first);
    assert_eq!(report.notifications, 1);
    assert!(env.store.tx(ldb::take_notices).unwrap().is_empty());
}

#[tokio::test]
async fn notice_for_deleted_task_is_dropped() {
    let env = setup();
    let keep = task(&env, "keep");
    let gone = task(&env, "gone");
    push(&env, gone, "lost");
    push(&env, keep, "stays");
    env.svc.delete_task(&Actor::Human, gone).unwrap();
    env.sched.tick().unwrap().finish().await;
    let all = env.rec.all();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].body, "stays");
}
