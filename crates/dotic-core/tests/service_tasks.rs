use chrono::{Duration, TimeZone, Utc};
use dotic_core::service::*;
use dotic_core::*;
use std::sync::Arc;

fn setup() -> (Service, Arc<FakeClock>) {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let svc = Service::new(Arc::new(Store::open_in_memory().unwrap()), clock.clone());
    (svc, clock)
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

fn agent(n: &str) -> Actor {
    Actor::Agent(n.into())
}

fn agent_ok_task(svc: &Service) -> i64 {
    let mut n = nt("work");
    n.agent_policy = Some(AgentPolicy::AgentOk);
    svc.create_task(&Actor::Human, n).unwrap().id
}

#[test]
fn agent_created_task_is_human_only_even_if_requested_agent_ok() {
    let (svc, _) = setup();
    let mut n = nt("from agent");
    n.agent_policy = Some(AgentPolicy::AgentOk);
    let t = svc.create_task(&agent("a"), n).unwrap();
    assert_eq!(t.agent_policy, AgentPolicy::HumanOnly);
    assert_eq!(t.created_by, agent("a"));
    let h = svc.create_task(&Actor::Human, {
        let mut n = nt("h");
        n.agent_policy = Some(AgentPolicy::AgentOk);
        n
    });
    assert_eq!(h.unwrap().agent_policy, AgentPolicy::AgentOk);
    assert!(matches!(
        svc.create_task(&Actor::Human, nt("  ")),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn claim_then_complete_by_same_agent() {
    let (svc, _) = setup();
    let id = agent_ok_task(&svc);
    let a = agent("a");
    let t = svc.claim_task(&a, id).unwrap();
    assert_eq!(t.status, Status::InProgress);
    assert_eq!(t.claim.as_ref().unwrap().agent, "a");
    let t = svc.complete_task(&a, id).unwrap();
    assert_eq!(t.status, Status::Done);
    assert!(t.claim.is_none());
    let d = svc.get_task(&a, id).unwrap();
    let actions: Vec<_> = d.activity.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["created", "claimed", "completed"]);
}

#[test]
fn release_returns_to_open_and_clears_claim() {
    let (svc, _) = setup();
    let id = agent_ok_task(&svc);
    svc.claim_task(&agent("a"), id).unwrap();
    let t = svc.release_task(&agent("a"), id).unwrap();
    assert_eq!(t.status, Status::Open);
    assert!(t.claim.is_none());
}

#[test]
fn concurrent_claims_exactly_one_wins() {
    let (svc, _) = setup();
    let id = agent_ok_task(&svc);
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let svc = svc.clone();
            let name = if i % 2 == 0 { "a" } else { "b" };
            std::thread::spawn(move || (name, svc.claim_task(&Actor::Agent(name.into()), id)))
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
    // The same agent re-claiming is allowed by perms, so wins come from one agent only.
    let winner = winners[0].0;
    assert!(winners.iter().all(|(n, _)| *n == winner));
    for (n, r) in &results {
        if *n != winner {
            match r {
                Err(Error::Forbidden(m)) => assert!(m.contains(winner), "{m}"),
                other => panic!("expected Forbidden, got {other:?}"),
            }
        }
    }
    let t = svc.get_task(&Actor::Human, id).unwrap().task;
    assert_eq!(t.claim.unwrap().agent, winner);
}

#[test]
fn action_renews_lease() {
    let (svc, clock) = setup();
    let id = agent_ok_task(&svc);
    let a = agent("a");
    let t0 = clock.now();
    svc.claim_task(&a, id).unwrap();
    clock.advance(Duration::minutes(90));
    svc.add_comment(&a, id, "progress".into()).unwrap();
    let t = svc.get_task(&a, id).unwrap().task;
    assert_eq!(
        t.claim.unwrap().lease_expires_at,
        t0 + Duration::minutes(90) + CLAIM_LEASE
    );
}

#[test]
fn expired_claim_returns_task_to_open() {
    let (svc, clock) = setup();
    let id = agent_ok_task(&svc);
    svc.claim_task(&agent("a"), id).unwrap();
    clock.advance(CLAIM_LEASE + Duration::seconds(1));
    assert_eq!(svc.expire_claims().unwrap(), 1);
    let d = svc.get_task(&Actor::Human, id).unwrap();
    assert_eq!(d.task.status, Status::Open);
    assert!(d.task.claim.is_none());
    let last = d.activity.last().unwrap();
    assert_eq!(last.action, "claim_expired");
    assert_eq!(last.actor, agent("a"));
    assert_eq!(svc.expire_claims().unwrap(), 0);
}

#[test]
fn agent_update_on_human_only_is_forbidden_and_writes_no_activity() {
    let (svc, _) = setup();
    let id = svc.create_task(&Actor::Human, nt("mine")).unwrap().id;
    let patch = TaskPatch {
        title: Some("x".into()),
        ..Default::default()
    };
    assert!(matches!(
        svc.update_task(&agent("a"), id, patch),
        Err(Error::Forbidden(_))
    ));
    let d = svc.get_task(&Actor::Human, id).unwrap();
    assert_eq!(d.task.title, "mine");
    assert_eq!(d.activity.len(), 1);
}

#[test]
fn refused_patch_writes_nothing() {
    let (svc, _) = setup();
    let id = agent_ok_task(&svc);
    let a = agent("a");
    svc.claim_task(&a, id).unwrap();
    // title is allowed, status is not: whole patch refused.
    let patch = TaskPatch {
        title: Some("new".into()),
        status: Some(Status::Done),
        ..Default::default()
    };
    assert!(matches!(
        svc.update_task(&a, id, patch),
        Err(Error::Forbidden(_))
    ));
    let d = svc.get_task(&a, id).unwrap();
    assert_eq!(d.task.title, "work");
    assert_eq!(d.activity.len(), 2);
    // agents can't loosen policy or cancel
    let p = TaskPatch {
        status: Some(Status::Cancelled),
        ..Default::default()
    };
    assert!(svc.update_task(&a, id, p).is_err());
    let p = TaskPatch {
        agent_policy: Some(AgentPolicy::HumanOnly),
        ..Default::default()
    };
    assert_eq!(
        svc.update_task(&a, id, p).unwrap().agent_policy,
        AgentPolicy::HumanOnly
    );
}

#[test]
fn human_can_cancel_and_clear_optional_fields() {
    let (svc, clock) = setup();
    let mut n = nt("t");
    n.due_at = Some(clock.now());
    let id = svc.create_task(&Actor::Human, n).unwrap().id;
    let p = TaskPatch {
        due_at: Some(None),
        status: Some(Status::Cancelled),
        ..Default::default()
    };
    let t = svc.update_task(&Actor::Human, id, p).unwrap();
    assert_eq!(t.due_at, None);
    assert_eq!(t.status, Status::Cancelled);
}

#[test]
fn every_mutation_logs_activity_with_actor() {
    let (svc, _) = setup();
    let h = Actor::Human;
    let a = agent("a");
    let id = agent_ok_task(&svc);
    svc.update_task(
        &h,
        id,
        TaskPatch {
            notes: Some("n".into()),
            ..Default::default()
        },
    )
    .unwrap();
    svc.add_comment(&h, id, "hi".into()).unwrap();
    svc.claim_task(&a, id).unwrap();
    svc.release_task(&a, id).unwrap();
    svc.claim_task(&a, id).unwrap();
    svc.complete_task(&a, id).unwrap();
    let acts = svc.get_task(&h, id).unwrap().activity;
    let got: Vec<_> = acts
        .iter()
        .map(|e| (e.action.as_str(), e.actor.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("created", h.clone()),
            ("updated", h.clone()),
            ("commented", h.clone()),
            ("claimed", a.clone()),
            ("released", a.clone()),
            ("claimed", a.clone()),
            ("completed", a.clone()),
        ]
    );
    assert!(acts[1].before.is_some() && acts[1].after.is_some());
    assert!(acts[0].before.is_none() && acts[0].after.is_some());
    svc.delete_task(&h, id).unwrap();
    assert!(matches!(svc.get_task(&h, id), Err(Error::NotFound)));
}

#[test]
fn agents_cannot_delete_and_list_filters() {
    let (svc, _) = setup();
    let id = agent_ok_task(&svc);
    svc.create_task(&Actor::Human, nt("other")).unwrap();
    assert!(matches!(
        svc.delete_task(&agent("a"), id),
        Err(Error::Forbidden(_))
    ));
    let f = TaskFilter {
        policy: Some(AgentPolicy::AgentOk),
        ..Default::default()
    };
    assert_eq!(svc.list_tasks(&agent("a"), f).unwrap().len(), 1);
}

#[test]
fn tightening_policy_while_holding_the_claim_releases_it() {
    let (svc, _clock) = setup();
    let id = svc
        .create_task(
            &Actor::Human,
            NewTask {
                agent_policy: Some(AgentPolicy::AgentOk),
                ..nt("Fix flaky test")
            },
        )
        .unwrap()
        .id;
    let a = Actor::Agent("cc".into());
    svc.claim_task(&a, id).unwrap();
    let t = svc
        .update_task(
            &a,
            id,
            TaskPatch {
                agent_policy: Some(AgentPolicy::HumanOnly),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.agent_policy, AgentPolicy::HumanOnly);
    assert_eq!(t.claim, None);
    assert_eq!(t.status, Status::Open);
}
