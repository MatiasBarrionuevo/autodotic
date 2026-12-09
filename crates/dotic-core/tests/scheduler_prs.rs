use async_trait::async_trait;
use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::lifecycle::PrState;
use dotic_core::notify::{Notification, RecordingNotifier};
use dotic_core::prs::{BlockerRef, FakeGh, Gh, GhPr};
use dotic_core::scheduler::{FakeRunner, Scheduler};
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::sync::Semaphore;

const PR: &str = "https://github.com/o/r/pull/7";
const PR2: &str = "https://github.com/o/r/pull/8";
const PR3: &str = "https://github.com/o/r/pull/9";

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
    gh: Arc<FakeGh>,
    sched: Arc<Scheduler>,
    minutes: Arc<AtomicU64>,
    rec: Arc<RecordingNotifier>,
    /// How many recorded notifications `notices` has already returned.
    seen: AtomicUsize,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap()
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    let gh = Arc::new(FakeGh::default());
    let minutes = Arc::new(AtomicU64::new(60));
    let m = minutes.clone();
    let rec = Arc::new(RecordingNotifier::default());
    let sched = Arc::new(
        Scheduler::new(
            svc.clone(),
            Arc::new(FakeRunner::with_exit_codes(&[])),
            rec.clone(),
        )
        .with_gh(gh.clone(), Arc::new(move || m.load(Ordering::SeqCst))),
    );
    Env {
        svc,
        store,
        clock,
        gh,
        sched,
        minutes,
        rec,
        seen: AtomicUsize::new(0),
    }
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

fn patch(env: &Env, id: i64, p: TaskPatch) {
    env.svc.update_task(&Actor::Human, id, p).unwrap();
}

fn link(env: &Env, id: i64, url: &str) {
    patch(
        env,
        id,
        TaskPatch {
            pr_url: Some(Some(url.into())),
            ..Default::default()
        },
    );
}

fn set_status(env: &Env, id: i64, status: Status) {
    patch(
        env,
        id,
        TaskPatch {
            status: Some(status),
            ..Default::default()
        },
    );
}

fn block_on_pr(env: &Env, id: i64, url: &str) {
    env.svc
        .add_blockers(&Actor::Human, id, vec![BlockerRef::Pr(url.into())])
        .unwrap();
}

fn gh(state: PrState) -> std::result::Result<GhPr, String> {
    Ok(GhPr {
        state,
        is_draft: false,
        merged_at: (state == PrState::Merged).then(t0),
    })
}

fn get(env: &Env, id: i64) -> Task {
    env.svc.get_task(&Actor::Human, id).unwrap().task
}

fn pr_state(env: &Env, url: &str) -> PrState {
    env.store
        .tx(|tx| ldb::get_pr(tx, url))
        .unwrap()
        .unwrap()
        .state
}

/// Lifecycle notices the scheduler has delivered since the last call (the
/// tick drains the queue into the notifier).
fn notices(env: &Env) -> Vec<String> {
    delivered(env).into_iter().map(|n| n.body).collect()
}

fn delivered(env: &Env) -> Vec<Notification> {
    let all = env.rec.all();
    let from = env.seen.swap(all.len(), Ordering::SeqCst);
    all[from..].to_vec()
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

async fn tick(env: &Env) {
    env.sched.tick().unwrap().finish().await;
}

/// Ticks until no PR is due (one poll per tick), then returns the calls made.
async fn drain(env: &Env) -> Vec<String> {
    let before = env.gh.calls().len();
    for _ in 0..10 {
        tick(env).await;
    }
    env.gh.calls()[before..].to_vec()
}

#[tokio::test]
async fn polls_only_referenced_prs() {
    let env = setup();
    let linked = task(&env);
    link(&env, linked, PR);
    let blocked = task(&env);
    block_on_pr(&env, blocked, PR2);
    // A PR only referenced by a finished task isn't polled.
    let finished = task(&env);
    link(&env, finished, PR3);
    set_status(&env, finished, Status::Done);
    env.gh.set(PR, gh(PrState::Open));
    env.gh.set(PR2, gh(PrState::Open));
    env.gh.set(PR3, gh(PrState::Open));

    let due = env
        .svc
        .prs_due(std::time::Duration::from_secs(3600))
        .unwrap();
    assert_eq!(due, vec![PR.to_string(), PR2.to_string()]);
    // At most one PR per tick.
    tick(&env).await;
    assert_eq!(env.gh.calls(), vec![PR.to_string()]);
    tick(&env).await;
    assert_eq!(env.gh.calls(), vec![PR.to_string(), PR2.to_string()]);
    tick(&env).await;
    assert_eq!(env.gh.calls().len(), 2);
    assert_eq!(pr_state(&env, PR), PrState::Open);
}

#[tokio::test]
async fn respects_interval() {
    let env = setup();
    let id = task(&env);
    link(&env, id, PR);
    env.gh.set(PR, gh(PrState::Open));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    env.clock.advance(Duration::minutes(59));
    assert!(drain(&env).await.is_empty());
    env.clock.advance(Duration::minutes(1));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    // The interval is read at each tick.
    env.minutes.store(5, Ordering::SeqCst);
    env.clock.advance(Duration::minutes(5));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    // Oldest check first.
    let other = task(&env);
    link(&env, other, PR2);
    env.gh.set(PR2, gh(PrState::Open));
    env.clock.advance(Duration::minutes(5));
    assert_eq!(
        env.svc
            .prs_due(std::time::Duration::from_secs(300))
            .unwrap(),
        vec![PR2.to_string(), PR.to_string()]
    );
}

#[tokio::test]
async fn merged_completes_review_task_and_clears_blockers() {
    let env = setup();
    let review = task(&env);
    link(&env, review, PR);
    set_status(&env, review, Status::AwaitingReview);
    let dep = task(&env);
    block_on_pr(&env, dep, PR);
    // Still blocked by another (task) blocker: cleared but no unblocked notice.
    let dep2 = task(&env);
    block_on_pr(&env, dep2, PR);
    env.svc
        .add_blockers(&Actor::Human, dep2, vec![BlockerRef::Task(dep)])
        .unwrap();
    notices(&env);

    env.gh.set(PR, gh(PrState::Merged));
    drain(&env).await;
    assert_eq!(pr_state(&env, PR), PrState::Merged);
    assert_eq!(get(&env, review).status, Status::Done);
    assert_eq!(actions(&env, review).last().unwrap(), "pr_merged");
    assert_eq!(actions(&env, dep).last().unwrap(), "blocker_cleared");
    assert_eq!(actions(&env, dep2).last().unwrap(), "blocker_cleared");
    let n = notices(&env);
    assert_eq!(n.len(), 2, "{n:?}");
    assert!(n.contains(&format!("#{review} done (PR merged)")));
    assert!(n.contains(&format!("#{dep} is unblocked")));
}

#[tokio::test]
async fn merged_while_in_progress_only_notices() {
    let env = setup();
    let open = task(&env);
    link(&env, open, PR);
    let busy = task(&env);
    link(&env, busy, PR);
    env.svc
        .claim_task(&Actor::Agent("bot".into()), busy)
        .unwrap();
    assert_eq!(get(&env, busy).status, Status::InProgress);
    env.gh.set(PR, gh(PrState::Merged));
    drain(&env).await;
    assert_eq!(get(&env, open).status, Status::Open);
    assert_eq!(get(&env, busy).status, Status::InProgress);
    assert_eq!(
        notices(&env),
        vec![
            format!("#{open}'s PR merged but the task is still open"),
            format!("#{busy}'s PR merged but the task is still in progress"),
        ]
    );
}

#[tokio::test]
async fn closed_reopens_review_task() {
    let env = setup();
    let review = task(&env);
    link(&env, review, PR);
    set_status(&env, review, Status::AwaitingReview);
    let other = task(&env);
    link(&env, other, PR);
    notices(&env);
    env.gh.set(PR, gh(PrState::Closed));
    drain(&env).await;
    assert_eq!(get(&env, review).status, Status::Open);
    assert_eq!(actions(&env, review).last().unwrap(), "pr_closed");
    assert_eq!(get(&env, other).status, Status::Open);
    assert_eq!(
        notices(&env),
        vec![
            format!("#{review}'s PR was closed without merging; back to Open"),
            format!("#{other}'s PR was closed without merging"),
        ]
    );
}

#[tokio::test]
async fn closed_pr_blocker_stays_blocked_with_notice() {
    let env = setup();
    let dep = task(&env);
    block_on_pr(&env, dep, PR);
    env.gh.set(PR, gh(PrState::Closed));
    drain(&env).await;
    let views = env.svc.blocker_views(&Actor::Human, dep).unwrap();
    assert!(!views[0].cleared);
    assert_eq!(views[0].state, "closed");
    assert_eq!(
        notices(&env),
        vec![format!(
            "#{dep}'s blocker PR o/r#7 was closed without merging"
        )]
    );
    assert!(!actions(&env, dep).contains(&"blocker_cleared".to_string()));
}

#[tokio::test]
async fn stops_polling_after_terminal_state() {
    let env = setup();
    let a = task(&env);
    link(&env, a, PR);
    let b = task(&env);
    link(&env, b, PR2);
    env.gh.set(PR, gh(PrState::Merged));
    env.gh.set(PR2, gh(PrState::Closed));
    assert_eq!(drain(&env).await.len(), 2);
    env.clock.advance(Duration::days(2));
    assert!(drain(&env).await.is_empty());
    assert!(env
        .svc
        .prs_due(std::time::Duration::from_secs(300))
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn check_now_repolls_closed() {
    let env = setup();
    let a = task(&env);
    link(&env, a, PR);
    env.gh.set(PR, gh(PrState::Closed));
    drain(&env).await;
    notices(&env);
    assert!(drain(&env).await.is_empty());
    // Agents can't.
    assert!(matches!(
        env.svc.check_pr_now(&Actor::Agent("bot".into()), PR),
        Err(Error::Forbidden(_))
    ));
    // Still closed: polled once, no repeat notice.
    env.svc.check_pr_now(&Actor::Human, PR).unwrap();
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    assert!(notices(&env).is_empty());
    // Reopened: polled once, then on the interval again.
    env.svc.check_pr_now(&Actor::Human, PR).unwrap();
    env.gh.set(PR, gh(PrState::Open));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    assert_eq!(pr_state(&env, PR), PrState::Open);
    env.clock.advance(Duration::minutes(60));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    // Check now on an open PR skips the interval.
    env.svc.check_pr_now(&Actor::Human, PR).unwrap();
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
}

#[tokio::test]
async fn gh_error_never_changes_status_and_notifies_once() {
    let env = setup();
    let review = task(&env);
    link(&env, review, PR);
    set_status(&env, review, Status::AwaitingReview);
    let dep = task(&env);
    block_on_pr(&env, dep, PR);
    notices(&env);
    env.gh
        .set(PR, Err("gh: not logged in\nrun gh auth login".into()));
    drain(&env).await;
    let pr = env.store.tx(|tx| ldb::get_pr(tx, PR)).unwrap().unwrap();
    assert_eq!(pr.state, PrState::Unknown);
    assert_eq!(
        pr.last_error.as_deref(),
        Some("gh: not logged in\nrun gh auth login")
    );
    assert!(pr.error_notified);
    assert!(pr.last_checked_at.is_some());
    assert_eq!(get(&env, review).status, Status::AwaitingReview);
    // One notice for the URL, on the first referencing task.
    let n = delivered(&env);
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].task_id, review);
    assert_eq!(n[0].body, "Can't check PR o/r#7: gh: not logged in");
    // The streak continues: polled on the interval, no new notice.
    env.clock.advance(Duration::minutes(60));
    assert_eq!(drain(&env).await, vec![PR.to_string()]);
    assert!(notices(&env).is_empty());
    assert_eq!(get(&env, review).status, Status::AwaitingReview);
}

#[tokio::test]
async fn success_after_error_applies_merge() {
    let env = setup();
    let review = task(&env);
    link(&env, review, PR);
    set_status(&env, review, Status::AwaitingReview);
    env.gh.set(PR, Err("offline".into()));
    drain(&env).await;
    notices(&env);
    env.clock.advance(Duration::minutes(60));
    env.gh.set(PR, gh(PrState::Merged));
    drain(&env).await;
    let pr = env.store.tx(|tx| ldb::get_pr(tx, PR)).unwrap().unwrap();
    assert_eq!(pr.state, PrState::Merged);
    assert_eq!(pr.last_error, None);
    assert!(!pr.error_notified);
    assert_eq!(get(&env, review).status, Status::Done);
    assert_eq!(notices(&env), vec![format!("#{review} done (PR merged)")]);
}

/// A `gh` that waits for a permit per call and counts concurrent calls.
struct GatedGh {
    gate: Semaphore,
    calls: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

#[async_trait]
impl Gh for GatedGh {
    async fn pr_view(&self, _url: &str) -> std::result::Result<GhPr, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let n = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(n, Ordering::SeqCst);
        self.gate.acquire().await.unwrap().forget();
        self.active.fetch_sub(1, Ordering::SeqCst);
        gh(PrState::Open)
    }
}

#[tokio::test]
async fn one_gh_at_a_time() {
    let env = setup();
    for url in [PR, PR2, PR3] {
        let id = task(&env);
        link(&env, id, url);
    }
    let slow = Arc::new(GatedGh {
        gate: Semaphore::new(0),
        calls: AtomicUsize::new(0),
        active: AtomicUsize::new(0),
        max_active: AtomicUsize::new(0),
    });
    let sched = Arc::new(
        Scheduler::new(
            env.svc.clone(),
            Arc::new(FakeRunner::with_exit_codes(&[])),
            Arc::new(RecordingNotifier::default()),
        )
        .with_gh(slow.clone(), Arc::new(|| 60)),
    );
    let first = sched.tick().unwrap();
    while slow.calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    // Later ticks while the first call runs start no other gh.
    let mut pending = vec![first];
    for _ in 0..3 {
        pending.push(sched.tick().unwrap());
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    assert_eq!(slow.calls.load(Ordering::SeqCst), 1);
    slow.gate.add_permits(10);
    for t in pending {
        t.finish().await;
    }
    // Then the others, one per tick.
    for _ in 0..5 {
        sched.tick().unwrap().finish().await;
    }
    assert_eq!(slow.calls.load(Ordering::SeqCst), 3);
    assert_eq!(slow.max_active.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn no_gh_no_polling() {
    let env = setup();
    let id = task(&env);
    link(&env, id, PR);
    let sched = Arc::new(Scheduler::new(
        env.svc.clone(),
        Arc::new(FakeRunner::with_exit_codes(&[])),
        Arc::new(RecordingNotifier::default()),
    ));
    sched.tick().unwrap().finish().await;
    assert!(env.gh.calls().is_empty());
}

#[tokio::test]
async fn merge_unblocks_dependent_of_review_task_and_its_pr_once() {
    let env = setup();
    let review = task(&env);
    link(&env, review, PR);
    set_status(&env, review, Status::AwaitingReview);
    let dep = task(&env);
    block_on_pr(&env, dep, PR);
    env.svc
        .add_blockers(&Actor::Human, dep, vec![BlockerRef::Task(review)])
        .unwrap();
    notices(&env);
    env.gh.set(PR, gh(PrState::Merged));
    drain(&env).await;
    assert_eq!(get(&env, review).status, Status::Done);
    let unblocked = format!("#{dep} is unblocked");
    let n = notices(&env);
    assert_eq!(n.iter().filter(|b| **b == unblocked).count(), 1, "{n:?}");
}
