use chrono::{TimeZone, Utc};
use dotic_core::lifecycle::BlockerKind;
use dotic_core::proposals::ProposalField;
use dotic_core::prs::BlockerRef;
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::store::tasks as db;
use dotic_core::*;
use serde_json::json;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
}

fn setup() -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock);
    Env { svc, store }
}

fn agent(n: &str) -> Actor {
    Actor::Agent(n.into())
}

fn task(env: &Env, policy: AgentPolicy) -> i64 {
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
                agent_policy: Some(policy),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

fn pr(n: u32) -> BlockerRef {
    BlockerRef::Pr(format!("https://github.com/o/r/pull/{n}"))
}

fn notices(env: &Env) -> Vec<String> {
    env.store
        .tx(|tx| Ok(ldb::take_notices(tx)?.into_iter().map(|n| n.body).collect()))
        .unwrap()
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

fn blockers(env: &Env, id: i64) -> usize {
    env.svc.get_task(&Actor::Human, id).unwrap().blockers.len()
}

fn err_text(e: Error) -> String {
    match e {
        Error::Forbidden(m) | Error::Invalid(m) => m,
        other => format!("{other:?}"),
    }
}

#[test]
fn agent_adds_blocker_directly() {
    let env = setup();
    let a = task(&env, AgentPolicy::HumanOnly);
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&agent("x"), a, vec![BlockerRef::Task(b), pr(5)])
        .unwrap();
    let d = env.svc.get_task(&Actor::Human, a).unwrap();
    assert!(d.blocked);
    assert_eq!(d.blockers.len(), 2);
    assert_eq!(d.blockers[0].label, "#2");
    assert_eq!(d.blockers[0].state, "open");
    assert_eq!(d.blockers[1].label, "o/r#5");
    assert_eq!(d.blockers[1].state, "unknown");
    assert!(!d.blockers[0].cleared);
    assert_eq!(d.blockers[0].blocker.kind, BlockerKind::Task);
    assert_eq!(
        actions(&env, a)
            .iter()
            .filter(|x| *x == "blocker_added")
            .count(),
        2
    );
    // The PR is tracked.
    let tracked = env
        .store
        .tx(|tx| ldb::get_pr(tx, "https://github.com/o/r/pull/5"))
        .unwrap();
    assert!(tracked.is_some());
}

#[test]
fn self_block_refused() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let e = env
        .svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(a)])
        .unwrap_err();
    assert_eq!(err_text(e), "a task can't block itself");
}

#[test]
fn cycle_refused_with_path() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    let c = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    env.svc
        .add_blockers(&Actor::Human, b, vec![BlockerRef::Task(c)])
        .unwrap();
    let e = env
        .svc
        .add_blockers(&Actor::Human, c, vec![BlockerRef::Task(a)])
        .unwrap_err();
    assert_eq!(err_text(e), "that would make a cycle: #3 → #1 → #2 → #3");
    assert_eq!(blockers(&env, c), 0);
    let e = env
        .svc
        .add_blockers(&Actor::Human, b, vec![BlockerRef::Task(a)])
        .unwrap_err();
    assert_eq!(err_text(e), "that would make a cycle: #2 → #1 → #2");
}

#[test]
fn duplicate_pr_blocker_is_noop() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    env.svc.add_blockers(&Actor::Human, a, vec![pr(5)]).unwrap();
    env.svc
        .add_blockers(&Actor::Human, a, vec![pr(5), pr(5)])
        .unwrap();
    assert_eq!(blockers(&env, a), 1);
    assert_eq!(
        actions(&env, a)
            .iter()
            .filter(|x| *x == "blocker_added")
            .count(),
        1
    );
}

#[test]
fn agent_remove_on_human_only_is_proposal_and_approve_removes() {
    let env = setup();
    let a = task(&env, AgentPolicy::HumanOnly);
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b), pr(5)])
        .unwrap();
    let out = env
        .svc
        .remove_blockers(&agent("x"), a, vec![BlockerRef::Task(b)])
        .unwrap();
    let EditOutcome::Proposed(v) = out else {
        panic!("expected a proposal");
    };
    assert_eq!(
        v.proposal.changes[&ProposalField::BlockersRemoved].value,
        json!(["#2"])
    );
    assert_eq!(blockers(&env, a), 2);
    // A second call merges into the same proposal.
    let EditOutcome::Proposed(v2) = env
        .svc
        .remove_blockers(&agent("x"), a, vec![pr(5)])
        .unwrap()
    else {
        panic!("expected a proposal");
    };
    assert_eq!(v2.proposal.id, v.proposal.id);
    assert_eq!(
        v2.proposal.changes[&ProposalField::BlockersRemoved].value,
        json!(["#2", "https://github.com/o/r/pull/5"])
    );
    env.svc
        .approve_proposal(&Actor::Human, v2.proposal.id, v2.proposal.version)
        .unwrap();
    assert_eq!(blockers(&env, a), 0);
    assert!(actions(&env, a).contains(&"blocker_removed".to_string()));
}

#[test]
fn approving_blocker_removal_is_stale_when_ref_already_gone() {
    let env = setup();
    let a = task(&env, AgentPolicy::HumanOnly);
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    let EditOutcome::Proposed(v) = env
        .svc
        .remove_blockers(&agent("x"), a, vec![BlockerRef::Task(b)])
        .unwrap()
    else {
        panic!()
    };
    env.svc
        .remove_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    let e = env
        .svc
        .approve_proposal(&Actor::Human, v.proposal.id, v.proposal.version)
        .unwrap_err();
    assert!(err_text(e).contains("blockers_removed"));
}

#[test]
fn agent_remove_on_agent_ok_forbidden() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    let e = env
        .svc
        .remove_blockers(&agent("x"), a, vec![BlockerRef::Task(b)])
        .unwrap_err();
    assert!(matches!(&e, Error::Forbidden(m) if m == "ask the human in a comment"));
    assert_eq!(blockers(&env, a), 1);
}

#[test]
fn human_removes_directly() {
    let env = setup();
    let a = task(&env, AgentPolicy::HumanOnly);
    let b = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    let out = env
        .svc
        .remove_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    assert!(matches!(out, EditOutcome::Applied(_)));
    assert_eq!(blockers(&env, a), 0);
    assert!(actions(&env, a).contains(&"blocker_removed".to_string()));
}

#[test]
fn done_blocker_unblocks_and_notices_once() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    assert!(notices(&env).is_empty());
    env.svc.complete_task(&Actor::Human, b).unwrap();
    let d = env.svc.get_task(&Actor::Human, a).unwrap();
    assert!(!d.blocked);
    assert!(d.blockers[0].cleared);
    assert_eq!(d.blockers[0].state, "done");
    assert_eq!(notices(&env), vec!["#1 is unblocked".to_string()]);
    assert!(notices(&env).is_empty());
    let cleared: Vec<_> = d
        .activity
        .iter()
        .filter(|e| e.action == "blocker_cleared")
        .collect();
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].actor, Actor::System);
}

#[test]
fn done_via_update_task_also_unblocks() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    env.svc
        .update_task(
            &Actor::Human,
            b,
            TaskPatch {
                status: Some(Status::Done),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(notices(&env), vec!["#1 is unblocked".to_string()]);
}

#[test]
fn still_blocked_by_another_gives_no_unblocked_notice() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b), pr(5)])
        .unwrap();
    env.svc.complete_task(&Actor::Human, b).unwrap();
    assert!(notices(&env).is_empty());
    assert!(env.svc.get_task(&Actor::Human, a).unwrap().blocked);
}

#[test]
fn cancelled_blocker_keeps_blocked_and_notifies_once() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    env.svc
        .update_task(
            &Actor::Human,
            b,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    let d = env.svc.get_task(&Actor::Human, a).unwrap();
    assert!(d.blocked);
    assert!(!d.blockers[0].cleared);
    assert_eq!(d.blockers[0].state, "cancelled");
    assert_eq!(
        notices(&env),
        vec!["#1's blocker #2 was cancelled".to_string()]
    );
    assert!(notices(&env).is_empty());
}

#[test]
fn delete_refused_while_blocking() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    let c = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(c)])
        .unwrap();
    env.svc
        .add_blockers(&Actor::Human, b, vec![BlockerRef::Task(c)])
        .unwrap();
    let e = env.svc.delete_task(&Actor::Human, c).unwrap_err();
    assert!(matches!(&e, Error::Forbidden(m) if m
        == "#3 blocks #1, #2; remove it from their blockers or cancel it instead"));
    env.svc.complete_task(&Actor::Human, a).unwrap();
    env.svc.complete_task(&Actor::Human, b).unwrap();
    env.svc.delete_task(&Actor::Human, c).unwrap();
    assert!(env.svc.get_task(&Actor::Human, c).is_err());
    // The finished dependents just lose the dangling blocker.
    assert_eq!(blockers(&env, a), 0);
}

#[test]
fn deleting_the_dependent_drops_its_blockers() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    env.svc.delete_task(&Actor::Human, a).unwrap();
    env.svc.delete_task(&Actor::Human, b).unwrap();
}

#[test]
fn blocked_claim_refused_with_labels() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b), pr(5)])
        .unwrap();
    let e = env.svc.claim_task(&agent("x"), a).unwrap_err();
    assert!(matches!(&e, Error::Forbidden(m) if m == "blocked by #2, PR o/r#5"));
    env.svc.complete_task(&Actor::Human, b).unwrap();
    let e = env.svc.claim_task(&agent("x"), a).unwrap_err();
    assert!(matches!(&e, Error::Forbidden(m) if m == "blocked by PR o/r#5"));
}

#[test]
fn no_unblocked_notice_when_handoff_armed() {
    let env = setup();
    let a = task(&env, AgentPolicy::AgentOk);
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .add_blockers(&Actor::Human, a, vec![BlockerRef::Task(b)])
        .unwrap();
    env.store
        .tx(|tx| {
            let mut t = db::get_task(tx, a)?.unwrap();
            t.handoff.state = HandoffState::Scheduled;
            db::update_task(tx, &t)
        })
        .unwrap();
    env.svc.complete_task(&Actor::Human, b).unwrap();
    assert!(notices(&env).is_empty());
    // It still cleared.
    assert!(!env.svc.get_task(&Actor::Human, a).unwrap().blocked);
}

#[test]
fn list_tasks_with_lifecycle_reports_blockers_and_pr_state() {
    let env = setup();
    let blocker = task(&env, AgentPolicy::HumanOnly);
    let t = task(&env, AgentPolicy::HumanOnly);
    let plain = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .add_blockers(&Actor::Human, t, vec![BlockerRef::Task(blocker), pr(2173)])
        .unwrap();
    env.svc
        .update_task(
            &Actor::Human,
            t,
            TaskPatch {
                pr_url: Some(Some("https://github.com/o/r/pull/9".into())),
                ..Default::default()
            },
        )
        .unwrap();
    let got = env
        .svc
        .list_tasks_with_lifecycle(&Actor::Human, TaskFilter::default())
        .unwrap();
    let e = got.iter().find(|e| e.task.id == t).unwrap();
    assert!(e.blocked);
    let labels: Vec<_> = e.blockers.iter().map(|b| b.label.clone()).collect();
    assert_eq!(labels, vec![format!("#{blocker}"), "o/r#2173".to_string()]);
    let pr = e.pr.as_ref().unwrap();
    assert_eq!(pr.pr_url, "https://github.com/o/r/pull/9");
    assert_eq!(pr.state, dotic_core::lifecycle::PrState::Unknown);
    let p = got.iter().find(|e| e.task.id == plain).unwrap();
    assert!(!p.blocked && p.blockers.is_empty() && p.pr.is_none());
}
