use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::checks::*;
use dotic_core::launchers::LaunchTrigger;
use dotic_core::proposals::{Proposal, ProposalField, ProposalState};
use dotic_core::service::*;
use dotic_core::store::tasks as db;
use dotic_core::*;
use serde_json::json;
use std::sync::Arc;

struct Env {
    svc: Service,
    store: Arc<Store>,
    clock: Arc<FakeClock>,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap()
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock.clone());
    Env { svc, store, clock }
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

const H: &Actor = &Actor::Human;

fn human_only_task(env: &Env) -> i64 {
    env.svc.create_task(H, nt("work")).unwrap().id
}

fn agent_ok_task(env: &Env) -> i64 {
    let mut n = nt("work");
    n.agent_policy = Some(AgentPolicy::AgentOk);
    env.svc.create_task(H, n).unwrap().id
}

fn notes(s: &str) -> TaskPatch {
    TaskPatch {
        notes: Some(s.into()),
        ..Default::default()
    }
}

fn proposed(r: Result<EditOutcome>) -> ProposalView {
    match r {
        Ok(EditOutcome::Proposed(v)) => v,
        other => panic!("expected Proposed, got {other:?}"),
    }
}

fn applied(r: Result<EditOutcome>) -> Task {
    match r {
        Ok(EditOutcome::Applied(t)) => t,
        other => panic!("expected Applied, got {other:?}"),
    }
}

fn is_invalid<T: std::fmt::Debug>(r: Result<T>, needle: &str) {
    match r {
        Err(Error::Invalid(m)) => assert!(m.contains(needle), "message {m:?} lacks {needle:?}"),
        other => panic!("expected Invalid({needle}), got {other:?}"),
    }
}

fn actions(env: &Env, id: i64) -> Vec<String> {
    env.svc
        .get_task(H, id)
        .unwrap()
        .activity
        .into_iter()
        .map(|e| e.action)
        .collect()
}

fn last_entry(env: &Env, id: i64, action: &str) -> ActivityEntry {
    env.svc
        .get_task(H, id)
        .unwrap()
        .activity
        .into_iter()
        .rev()
        .find(|e| e.action == action)
        .unwrap_or_else(|| panic!("no {action} entry"))
}

fn open_proposals(env: &Env, id: i64) -> Vec<ProposalView> {
    env.svc.get_task(H, id).unwrap().proposals
}

fn plain_check() -> CheckDef {
    CheckDef {
        command: Some("true".into()),
        working_dir: None,
        schedule: Some(Schedule::Interval { every_secs: 300 }),
        conditions: vec![],
        combinator: Combinator::All,
        notify_mode: NotifyMode::Always,
        timeout_secs: 60,
        handoff_launcher_id: None,
    }
}

#[test]
fn agent_edit_on_human_only_creates_proposal_task_unchanged() {
    let env = setup();
    let id = human_only_task(&env);
    let before = env.svc.get_task(H, id).unwrap().task;
    let v = proposed(env.svc.edit_task(&agent("cc"), id, notes("result")));
    assert_eq!(v.proposal.state, ProposalState::Open);
    assert_eq!(v.proposal.agent, "cc");
    assert_eq!(v.proposal.version, 1);
    assert!(v.stale_fields.is_empty());
    let c = &v.proposal.changes[&ProposalField::Notes];
    assert_eq!(
        (c.base.clone(), c.value.clone()),
        (json!(""), json!("result"))
    );
    // Nothing applied to the task.
    let d = env.svc.get_task(H, id).unwrap();
    assert_eq!(d.task, before);
    assert_eq!(d.proposals.len(), 1);
    assert_eq!(actions(&env, id), ["created", "proposal_opened"]);
    let e = last_entry(&env, id, "proposal_opened");
    assert_eq!(e.actor, agent("cc"));
    assert!(e.before.is_none());
    assert_eq!(e.after.unwrap()["agent"], json!("cc"));
    // A human edit still applies directly.
    let t = applied(env.svc.edit_task(H, id, notes("mine")));
    assert_eq!(t.notes, "mine");
}

#[test]
fn successive_calls_merge_and_notify_once() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    proposed(env.svc.edit_task(&a, id, notes("n")));
    assert_eq!(env.svc.take_proposal_notifications().unwrap().len(), 1);
    let v = proposed(env.svc.complete_or_propose(&a, id));
    assert_eq!(v.proposal.version, 2);
    let fields: Vec<_> = v.proposal.changes.keys().copied().collect();
    assert_eq!(fields, [ProposalField::Notes, ProposalField::Status]);
    assert_eq!(
        v.proposal.changes[&ProposalField::Status].value,
        json!("done")
    );
    assert_eq!(open_proposals(&env, id).len(), 1);
    assert_eq!(env.svc.get_task(H, id).unwrap().task.status, Status::Open);
    // The merge doesn't announce again.
    assert!(env.svc.take_proposal_notifications().unwrap().is_empty());
    assert_eq!(
        actions(&env, id),
        ["created", "proposal_opened", "proposal_updated"]
    );
}

#[test]
fn successive_calls_notify_once_when_merged_before_taking() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    proposed(env.svc.edit_task(&a, id, notes("n")));
    proposed(env.svc.complete_or_propose(&a, id));
    let n = env.svc.take_proposal_notifications().unwrap();
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].0.id, id);
    assert_eq!(n[0].1.version, 2);
    assert!(env.svc.take_proposal_notifications().unwrap().is_empty());
}

#[test]
fn revert_to_base_closes_as_withdrawn() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    proposed(env.svc.edit_task(&a, id, notes("n")));
    let v = proposed(env.svc.edit_task(&a, id, notes("")));
    assert_eq!(v.proposal.state, ProposalState::Withdrawn);
    assert!(v.proposal.changes.is_empty());
    assert!(open_proposals(&env, id).is_empty());
    assert_eq!(
        actions(&env, id),
        ["created", "proposal_opened", "proposal_withdrawn"]
    );
    // A request that changes nothing never stores a proposal.
    let t = applied(env.svc.edit_task(&a, id, notes("")));
    assert_eq!(t.notes, "");
    assert!(open_proposals(&env, id).is_empty());
    assert_eq!(actions(&env, id).len(), 3);
}

#[test]
fn mixed_source_and_notes() {
    let env = setup();
    let id = human_only_task(&env);
    let src = SourceContext {
        branch: Some("main".into()),
        ..Default::default()
    };
    let patch = TaskPatch {
        notes: Some("n".into()),
        source: Some(src.clone()),
        agent_policy: Some(AgentPolicy::HumanOnly),
        ..Default::default()
    };
    let v = proposed(env.svc.edit_task(&agent("cc"), id, patch));
    let fields: Vec<_> = v.proposal.changes.keys().copied().collect();
    assert_eq!(fields, [ProposalField::Notes]);
    let t = env.svc.get_task(H, id).unwrap().task;
    assert_eq!(t.source, Some(src));
    assert_eq!(t.notes, "");
    assert_eq!(actions(&env, id), ["created", "updated", "proposal_opened"]);
    // Loosening the policy is still forbidden and nothing is written.
    let bad = TaskPatch {
        notes: Some("x".into()),
        agent_policy: Some(AgentPolicy::AgentOk),
        ..Default::default()
    };
    assert!(matches!(
        env.svc.edit_task(&agent("cc"), id, bad),
        Err(Error::Forbidden(_))
    ));
    assert_eq!(open_proposals(&env, id)[0].proposal.version, 1);
}

#[test]
fn approve_applies_as_human_with_side_effects() {
    let env = setup();
    let id = human_only_task(&env);
    env.svc
        .set_check(H, id, CheckRole::Done, plain_check())
        .unwrap();
    env.svc
        .create_launcher(
            H,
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
        .unwrap();
    env.svc
        .set_handoff(H, id, t0() + Duration::hours(3), None)
        .unwrap();
    // A stray claim on a human-only task (not reachable through the service).
    set_directly(&env, id, |t| {
        t.claim = Some(Claim {
            agent: "other".into(),
            claimed_at: t0(),
            lease_expires_at: t0() + Duration::hours(2),
        })
    });
    let a = agent("cc");
    proposed(env.svc.edit_task(&a, id, notes("done it")));
    let v = proposed(env.svc.complete_or_propose(&a, id));
    env.clock.advance(Duration::minutes(5));
    let t = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(t.status, Status::Done);
    assert_eq!(t.notes, "done it");
    assert!(t.claim.is_none());
    assert_eq!(t.handoff.state, HandoffState::None);
    let d = env.svc.get_task(H, id).unwrap();
    assert_eq!(d.task, t);
    assert!(d.checks.done.unwrap().paused);
    assert!(d.proposals.is_empty());
    let tail: Vec<_> = d.activity.iter().rev().take(4).rev().collect();
    let names: Vec<_> = tail.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        names,
        [
            "updated",
            "check_paused",
            "handoff_cancelled",
            "proposal_approved"
        ]
    );
    assert!(tail.iter().all(|e| e.actor == Actor::Human));
    let after = tail[3].after.as_ref().unwrap();
    assert_eq!(after["agent"], json!("cc"));
    assert_eq!(after["state"], json!("approved"));
    // An approved proposal can't be approved or rejected again.
    is_invalid(
        env.svc
            .approve_proposal(H, v.proposal.id, v.proposal.version),
        "not open",
    );
    is_invalid(env.svc.reject_proposal(H, v.proposal.id), "not open");
}

#[test]
fn agents_cannot_approve_reject_or_list() {
    let env = setup();
    let id = human_only_task(&env);
    let v = proposed(env.svc.edit_task(&agent("cc"), id, notes("n")));
    let a = agent("cc");
    for r in [
        env.svc.approve_proposal(&a, v.proposal.id, 1).map(|_| ()),
        env.svc.reject_proposal(&a, v.proposal.id).map(|_| ()),
        env.svc.approve_all(&a, &[(v.proposal.id, 1)]).map(|_| ()),
        env.svc.list_open_proposals(&a).map(|_| ()),
    ] {
        assert!(matches!(r, Err(Error::Forbidden(_))), "{r:?}");
    }
    assert_eq!(open_proposals(&env, id).len(), 1);
}

#[test]
fn system_cannot_approve_reject_or_list() {
    let env = setup();
    let id = human_only_task(&env);
    let v = proposed(env.svc.edit_task(&agent("cc"), id, notes("n")));
    let s = &Actor::System;
    for r in [
        env.svc.approve_proposal(s, v.proposal.id, 1).map(|_| ()),
        env.svc.reject_proposal(s, v.proposal.id).map(|_| ()),
        env.svc.approve_all(s, &[(v.proposal.id, 1)]).map(|_| ()),
        env.svc.list_open_proposals(s).map(|_| ()),
    ] {
        assert!(matches!(r, Err(Error::Forbidden(_))), "{r:?}");
    }
    assert_eq!(open_proposals(&env, id).len(), 1);
    assert_eq!(env.svc.get_task(H, id).unwrap().task.notes, "");
}

#[test]
fn approve_all_reports_other_errors_with_error_text() {
    let env = setup();
    let id = human_only_task(&env);
    let p = proposed(env.svc.edit_task(&agent("cc"), id, notes("n"))).proposal;
    env.svc.reject_proposal(H, p.id).unwrap();
    let r = env
        .svc
        .approve_all(H, &[(p.id, p.version), (9999, 1)])
        .unwrap();
    assert!(r.approved.is_empty());
    assert_eq!(
        r.skipped,
        [
            (p.id, format!("Invalid: proposal #{} is not open", p.id)),
            (9999, "Not found".to_string()),
        ]
    );
}

/// Bypasses the service (and so its close hooks), e.g. to leave a proposal
/// open on a task that left the proposal scope.
fn set_directly(env: &Env, id: i64, f: impl FnOnce(&mut Task)) {
    env.store
        .tx(|tx| {
            let mut t = db::get_task(tx, id)?.unwrap();
            f(&mut t);
            db::update_task(tx, &t)
        })
        .unwrap();
}

#[test]
fn approve_refused_when_task_left_proposal_scope() {
    let env = setup();
    let leave: [fn(&mut Task); 2] = [
        |t| t.agent_policy = AgentPolicy::AgentOk,
        |t| t.status = Status::Cancelled,
    ];
    for f in leave {
        let id = human_only_task(&env);
        let p = proposed(env.svc.edit_task(&agent("cc"), id, notes("n"))).proposal;
        set_directly(&env, id, f);
        is_invalid(
            env.svc.approve_proposal(H, p.id, p.version),
            "no longer human-only",
        );
        assert_eq!(env.svc.get_task(H, id).unwrap().task.notes, "");
    }
}

#[test]
fn approve_with_old_version_fails() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    let v1 = proposed(env.svc.edit_task(&a, id, notes("n")));
    proposed(env.svc.edit_task(&a, id, notes("n2")));
    is_invalid(
        env.svc.approve_proposal(H, v1.proposal.id, 1),
        "proposal changed since you looked",
    );
    assert_eq!(env.svc.get_task(H, id).unwrap().task.notes, "");
    let t = env.svc.approve_proposal(H, v1.proposal.id, 2).unwrap();
    assert_eq!(t.notes, "n2");
}

#[test]
fn fired_reminder_makes_proposal_stale() {
    let env = setup();
    let mut n = nt("work");
    n.remind_at = Some(t0() + Duration::hours(1));
    let id = env.svc.create_task(H, n).unwrap().id;
    // The proposal moves the reminder; the firing changes it underneath.
    let later = Some(t0() + Duration::hours(5));
    let v = proposed(env.svc.edit_task(
        &agent("cc"),
        id,
        TaskPatch {
            remind_at: Some(later),
            ..Default::default()
        },
    ));
    env.clock.advance(Duration::hours(2));
    assert!(env.svc.fire_reminder(id).unwrap().is_some());
    is_invalid(
        env.svc
            .approve_proposal(H, v.proposal.id, v.proposal.version),
        "task changed since proposed: remind_at",
    );
    let views = open_proposals(&env, id);
    assert_eq!(views[0].stale_fields, [ProposalField::RemindAt]);
    // The agent's next call that includes remind_at rebases it.
    let v = proposed(env.svc.edit_task(
        &agent("cc"),
        id,
        TaskPatch {
            remind_at: Some(later),
            ..Default::default()
        },
    ));
    assert!(v.stale_fields.is_empty());
    env.svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
}

#[test]
fn fired_reminder_does_not_stale_unrelated_proposal() {
    let env = setup();
    let mut n = nt("work");
    n.remind_at = Some(t0() + Duration::hours(1));
    let id = env.svc.create_task(H, n).unwrap().id;
    let v = proposed(env.svc.edit_task(&agent("cc"), id, notes("n")));
    env.clock.advance(Duration::hours(2));
    assert!(env.svc.fire_reminder(id).unwrap().is_some());
    let views = open_proposals(&env, id);
    assert!(
        views[0].stale_fields.is_empty(),
        "{:?}",
        views[0].stale_fields
    );
    assert_eq!(views[0].proposal.version, v.proposal.version);
    let t = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(t.notes, "n");
    assert_eq!(t.remind_at, None);
}

#[test]
fn noop_merge_keeps_version_and_logs_nothing() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    let v1 = proposed(env.svc.complete_or_propose(&a, id));
    env.clock.advance(Duration::minutes(1));
    let v2 = proposed(env.svc.complete_or_propose(&a, id));
    assert_eq!(v2.proposal.version, v1.proposal.version);
    assert_eq!(v2.proposal.updated_at, v1.proposal.updated_at);
    assert_eq!(actions(&env, id), ["created", "proposal_opened"]);
    env.svc
        .approve_proposal(H, v1.proposal.id, v1.proposal.version)
        .unwrap();
}

#[test]
fn approve_with_corrupt_value_fails_closed_and_stays_open() {
    let env = setup();
    let id = human_only_task(&env);
    let v = proposed(env.svc.edit_task(&agent("cc"), id, notes("n")));
    let mut p = v.proposal.clone();
    p.changes.get_mut(&ProposalField::Notes).unwrap().value = json!(42);
    env.store
        .tx(|tx| dotic_core::store::proposals::update_proposal(tx, &p))
        .unwrap();
    is_invalid(env.svc.approve_proposal(H, p.id, p.version), "notes");
    let views = open_proposals(&env, id);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].proposal.state, ProposalState::Open);
    assert_eq!(env.svc.get_task(H, id).unwrap().task.notes, "");
}

#[test]
fn approving_one_agent_stales_other() {
    let env = setup();
    let id = human_only_task(&env);
    let va = proposed(env.svc.edit_task(&agent("a"), id, notes("from a")));
    let vb = proposed(env.svc.edit_task(
        &agent("b"),
        id,
        TaskPatch {
            title: Some("from b".into()),
            ..Default::default()
        },
    ));
    assert_ne!(va.proposal.id, vb.proposal.id);
    env.svc
        .approve_proposal(H, va.proposal.id, va.proposal.version)
        .unwrap();
    let views = open_proposals(&env, id);
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].proposal.agent, "b");
    assert_eq!(views[0].stale_fields, [ProposalField::Notes]);
    is_invalid(
        env.svc
            .approve_proposal(H, vb.proposal.id, vb.proposal.version),
        "task changed since proposed: notes",
    );
    // A stale proposal can still be rejected.
    let p = env.svc.reject_proposal(H, vb.proposal.id).unwrap();
    assert_eq!(p.state, ProposalState::Rejected);
    assert_eq!(p.reason, None);
    assert_eq!(p.decided_at, Some(t0()));
}

#[test]
fn approve_all_skips_stale() {
    let env = setup();
    let x = human_only_task(&env);
    let y = human_only_task(&env);
    let z = human_only_task(&env);
    let a = agent("cc");
    let px = proposed(env.svc.edit_task(&a, x, notes("x"))).proposal;
    let py = proposed(env.svc.edit_task(&a, y, notes("y"))).proposal;
    let pz = proposed(env.svc.edit_task(&a, z, notes("z"))).proposal;
    // y goes stale under the human; z changes after render.
    env.svc
        .update_task(
            H,
            y,
            TaskPatch {
                title: Some("renamed".into()),
                ..Default::default()
            },
        )
        .unwrap();
    proposed(env.svc.edit_task(&a, z, notes("z2")));
    let r = env
        .svc
        .approve_all(
            H,
            &[
                (px.id, px.version),
                (py.id, py.version),
                (pz.id, pz.version),
            ],
        )
        .unwrap();
    assert_eq!(r.approved, [px.id]);
    assert_eq!(
        r.skipped,
        [
            (py.id, "changed since you looked".to_string()),
            (pz.id, "changed since you looked".to_string()),
        ]
    );
    assert_eq!(env.svc.get_task(H, x).unwrap().task.notes, "x");
    assert_eq!(env.svc.get_task(H, y).unwrap().task.notes, "");
    let listed = env.svc.list_open_proposals(H).unwrap();
    let ids: Vec<_> = listed.iter().map(|(t, _, _)| t.id).collect();
    assert_eq!(ids, [y, z]);
}

#[test]
fn list_open_proposals_reports_staleness_and_checks() {
    let env = setup();
    let x = human_only_task(&env);
    let y = human_only_task(&env);
    env.svc
        .set_check(H, y, CheckRole::Done, plain_check())
        .unwrap();
    proposed(env.svc.edit_task(&agent("cc"), x, notes("x")));
    proposed(env.svc.edit_task(&agent("cc"), y, notes("y")));
    env.svc.update_task(H, x, notes("human")).unwrap();
    let listed = env.svc.list_open_proposals(H).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].0.id, x);
    assert_eq!(listed[0].1.stale_fields, [ProposalField::Notes]);
    assert!(!listed[0].2);
    assert_eq!(listed[1].0.id, y);
    assert!(listed[1].1.stale_fields.is_empty());
    assert!(listed[1].2);
}

#[test]
fn identical_reproposal_after_reject_refused() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    let v = proposed(env.svc.edit_task(&a, id, notes("n")));
    env.clock.advance(Duration::minutes(1));
    env.svc.reject_proposal(H, v.proposal.id).unwrap();
    let at = (t0() + Duration::minutes(1)).to_rfc3339();
    match env.svc.edit_task(&a, id, notes("n")) {
        Err(Error::Invalid(m)) => assert_eq!(
            m,
            format!(
                "You proposed exactly this and it was rejected at {at}; add a comment instead."
            )
        ),
        other => panic!("expected refusal, got {other:?}"),
    }
    assert!(open_proposals(&env, id).is_empty());
    // Another agent may propose the same thing.
    proposed(env.svc.edit_task(&agent("other"), id, notes("n")));
}

#[test]
fn different_values_after_reject_allowed() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    let v = proposed(env.svc.edit_task(&a, id, notes("n")));
    env.svc.reject_proposal(H, v.proposal.id).unwrap();
    let v2 = proposed(env.svc.edit_task(&a, id, notes("better")));
    assert_ne!(v2.proposal.id, v.proposal.id);
    assert_eq!(v2.proposal.version, 1);
    assert_eq!(
        actions(&env, id),
        [
            "created",
            "proposal_opened",
            "proposal_rejected",
            "proposal_opened"
        ]
    );
}

fn assert_closed(env: &Env, p: &Proposal, reason: &str, actor: &Actor) {
    assert!(open_proposals(env, p.task_id).is_empty());
    let e = env
        .svc
        .get_task(H, p.task_id)
        .unwrap()
        .activity
        .into_iter()
        .find(|e| e.action == "proposal_rejected" && e.after.as_ref().unwrap()["id"] == json!(p.id))
        .expect("proposal_rejected entry");
    assert_eq!(&e.actor, actor);
    let after = e.after.unwrap();
    assert_eq!(after["state"], json!("rejected"));
    assert_eq!(after["reason"], json!(reason));
}

#[test]
fn cancel_closes_open_proposals() {
    let env = setup();
    let id = human_only_task(&env);
    let pa = proposed(env.svc.edit_task(&agent("a"), id, notes("a"))).proposal;
    proposed(env.svc.edit_task(&agent("b"), id, notes("b")));
    env.svc
        .update_task(
            H,
            id,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    assert_closed(&env, &pa, "task_cancelled", H);
    let n = actions(&env, id)
        .iter()
        .filter(|a| *a == "proposal_rejected")
        .count();
    assert_eq!(n, 2);
    // A reason-closed proposal doesn't block re-proposing; the cancelled task does.
    assert_eq!(
        env.svc
            .edit_task(&agent("a"), id, notes("a"))
            .unwrap_err()
            .to_string(),
        "forbidden: task is cancelled"
    );
}

#[test]
fn policy_to_agent_ok_closes_open_proposals() {
    let env = setup();
    let id = human_only_task(&env);
    let p = proposed(env.svc.edit_task(&agent("a"), id, notes("a"))).proposal;
    env.svc
        .update_task(
            H,
            id,
            TaskPatch {
                agent_policy: Some(AgentPolicy::AgentOk),
                ..Default::default()
            },
        )
        .unwrap();
    assert_closed(&env, &p, "task_agent_ok", H);
    // Back on human-only, the same values may be proposed again.
    env.svc
        .update_task(
            H,
            id,
            TaskPatch {
                agent_policy: Some(AgentPolicy::HumanOnly),
                ..Default::default()
            },
        )
        .unwrap();
    proposed(env.svc.edit_task(&agent("a"), id, notes("a")));
}

#[test]
fn handoff_fire_closes_open_proposals() {
    let env = setup();
    env.svc
        .create_launcher(
            H,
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
        .unwrap();
    let id = human_only_task(&env);
    let p = proposed(env.svc.edit_task(&agent("a"), id, notes("a"))).proposal;
    env.svc
        .hand_off(H, id, None, LaunchTrigger::Manual)
        .unwrap();
    assert_closed(&env, &p, "task_agent_ok", &Actor::System);
}

#[test]
fn reopen_only_on_done() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    let reopen = || TaskPatch {
        status: Some(Status::Open),
        ..Default::default()
    };
    let msg = "status can only be proposed as open on a done task";
    is_invalid(env.svc.edit_task(&a, id, reopen()), msg);
    for s in [Status::Done, Status::InProgress, Status::Cancelled] {
        let patch = TaskPatch {
            status: Some(s),
            ..Default::default()
        };
        is_invalid(env.svc.edit_task(&a, id, patch), msg);
    }
    env.svc.complete_task(H, id).unwrap();
    let v = proposed(env.svc.edit_task(&a, id, reopen()));
    assert_eq!(
        v.proposal.changes[&ProposalField::Status].value,
        json!("open")
    );
    let t = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(t.status, Status::Open);
    // On an agent-ok task status still goes through claim/release/complete.
    let ok = agent_ok_task(&env);
    env.svc.claim_task(&a, ok).unwrap();
    assert!(matches!(
        env.svc.edit_task(&a, ok, reopen()),
        Err(Error::Forbidden(_))
    ));
}

#[test]
fn complete_on_done_is_invalid() {
    let env = setup();
    let id = human_only_task(&env);
    env.svc.complete_task(H, id).unwrap();
    is_invalid(
        env.svc.complete_or_propose(&agent("cc"), id),
        "task is already done",
    );
    // On an agent-ok task it is plain complete_task.
    let ok = agent_ok_task(&env);
    assert!(matches!(
        env.svc.complete_or_propose(&agent("cc"), ok),
        Err(Error::Forbidden(_))
    ));
    env.svc.claim_task(&agent("cc"), ok).unwrap();
    let t = applied(env.svc.complete_or_propose(&agent("cc"), ok));
    assert_eq!(t.status, Status::Done);
    // And for a human.
    let h = human_only_task(&env);
    let t = applied(env.svc.complete_or_propose(H, h));
    assert_eq!(t.status, Status::Done);
}

#[test]
fn agent_get_task_sees_only_own_proposal_and_last_decided() {
    let env = setup();
    let id = human_only_task(&env);
    let (a, b) = (agent("a"), agent("b"));
    let pa = proposed(env.svc.edit_task(&a, id, notes("a"))).proposal;
    let pb = proposed(env.svc.edit_task(&b, id, notes("b"))).proposal;
    let d = env.svc.get_task(&a, id).unwrap();
    assert_eq!(d.proposals.len(), 1);
    assert_eq!(d.proposals[0].proposal.id, pa.id);
    assert!(d.last_decided_proposal.is_none());
    let rejected = env.svc.reject_proposal(H, pb.id).unwrap();
    let d = env.svc.get_task(&b, id).unwrap();
    assert!(d.proposals.is_empty());
    assert_eq!(d.last_decided_proposal, Some(rejected));
    // The human sees every open proposal but no last-decided one.
    let d = env.svc.get_task(H, id).unwrap();
    assert_eq!(d.proposals.len(), 1);
    assert!(d.last_decided_proposal.is_none());
}

#[test]
fn withdraw_proposal_by_its_agent() {
    let env = setup();
    let id = human_only_task(&env);
    let a = agent("cc");
    assert!(matches!(
        env.svc.withdraw_proposal(&a, id),
        Err(Error::NotFound)
    ));
    proposed(env.svc.edit_task(&a, id, notes("n")));
    assert!(matches!(
        env.svc.withdraw_proposal(&agent("other"), id),
        Err(Error::NotFound)
    ));
    let p = env.svc.withdraw_proposal(&a, id).unwrap();
    assert_eq!(p.state, ProposalState::Withdrawn);
    assert!(open_proposals(&env, id).is_empty());
    assert_eq!(last_entry(&env, id, "proposal_withdrawn").actor, a);
    // A withdrawn proposal doesn't count as rejected.
    proposed(env.svc.edit_task(&a, id, notes("n")));
}

#[test]
fn due_change_proposal_ignores_agent_due_rule() {
    let env = setup();
    let mut n = nt("work");
    n.due_at = Some(t0() + Duration::hours(1));
    let id = env.svc.create_task(H, n).unwrap().id;
    env.svc
        .set_check(H, id, CheckRole::Done, plain_check())
        .unwrap();
    let later = t0() + Duration::days(1);
    let v = proposed(env.svc.edit_task(
        &agent("cc"),
        id,
        TaskPatch {
            due_at: Some(Some(later)),
            ..Default::default()
        },
    ));
    let t = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(t.due_at, Some(later));
}

#[test]
fn agent_ok_task_edit_unchanged() {
    let env = setup();
    let id = agent_ok_task(&env);
    let a = agent("cc");
    assert_eq!(
        env.svc
            .edit_task(&a, id, notes("n"))
            .unwrap_err()
            .to_string(),
        "forbidden: you must hold an active claim on this task"
    );
    env.svc.claim_task(&a, id).unwrap();
    let t = applied(env.svc.edit_task(&a, id, notes("n")));
    assert_eq!(t.notes, "n");
    assert!(open_proposals(&env, id).is_empty());
}

#[test]
fn empty_title_proposal_is_invalid() {
    let env = setup();
    let id = human_only_task(&env);
    let patch = TaskPatch {
        title: Some("   ".into()),
        ..Default::default()
    };
    is_invalid(
        env.svc.edit_task(&agent("cc"), id, patch),
        "title must not be empty",
    );
}

#[test]
fn deleting_task_removes_its_proposals() {
    let env = setup();
    let id = human_only_task(&env);
    proposed(env.svc.edit_task(&agent("cc"), id, notes("n")));
    env.svc.delete_task(H, id).unwrap();
    assert!(env.svc.list_open_proposals(H).unwrap().is_empty());
}

// ---- ticket, branch, out_of_scope ----

const OWNER: &str = "mbarrionuevo";

fn setup_owner() -> Env {
    let e = setup();
    Env {
        svc: Service::new(e.store.clone(), e.clock.clone())
            .with_branch_owner(Arc::new(|| Some(OWNER.to_string()))),
        ..e
    }
}

fn fields_patch(ticket: &str, branch: &str, oos: &str) -> TaskPatch {
    TaskPatch {
        ticket: Some(Some(ticket.into())),
        branch: Some(Some(branch.into())),
        out_of_scope: Some(oos.into()),
        ..Default::default()
    }
}

fn lock_branch(env: &Env, task_id: i64) {
    let p = env
        .svc
        .create_project(
            H,
            ProjectInput {
                name: "P".into(),
                repo_path: None,
                base_branch: None,
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap();
    let plan = WorkspacePlan {
        project_id: p.id,
        repo_path: "/tmp/repo-x".into(),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 600,
    };
    env.svc
        .begin_workspace(
            task_id,
            &plan,
            std::path::Path::new("/tmp/wt-x"),
            "main",
            None,
        )
        .unwrap();
}

#[test]
fn agent_proposes_ticket_branch_out_of_scope_on_human_only() {
    let env = setup_owner();
    let id = human_only_task(&env);
    let before = env.svc.get_task(H, id).unwrap().task;
    let v = proposed(env.svc.edit_task(
        &agent("cc"),
        id,
        fields_patch("pds-7", "mbarrionuevo/PDS-7_mine", "no refactors"),
    ));
    let names: Vec<_> = v.proposal.changes.keys().map(|f| f.name()).collect();
    assert_eq!(names, ["ticket", "branch", "out_of_scope"]);
    assert_eq!(
        v.proposal.changes[&ProposalField::Ticket].value,
        json!("PDS-7")
    );
    // Nothing applied yet.
    let still = env.svc.get_task(H, id).unwrap().task;
    assert_eq!(still.ticket, None);
    assert_eq!(still.branch, before.branch);
    assert_eq!(still.out_of_scope, "");
    let t = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(t.ticket.as_deref(), Some("PDS-7"));
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-7_mine"));
    assert!(!t.branch_generated);
    assert_eq!(t.out_of_scope, "no refactors");
    let d = env.svc.get_task(H, id).unwrap();
    assert!(d.proposals.is_empty());
    assert!(d
        .activity
        .iter()
        .any(|a| a.action == "proposal_approved" && a.actor == Actor::Human));
}

#[test]
fn branch_proposal_validated_at_proposal_time() {
    let env = setup_owner();
    let id = human_only_task(&env);
    let a = agent("cc");
    for bad in ["otherowner/x", "mbarrionuevo/Bad_Name", "no-slash"] {
        let r = env.svc.edit_task(&a, id, branch_patch(bad));
        assert!(matches!(r, Err(Error::Invalid(_))), "{bad}: {r:?}");
    }
    // Held by another task.
    let other = env.svc.create_task(H, nt("o")).unwrap();
    let r = env
        .svc
        .edit_task(&a, id, branch_patch(other.branch.as_deref().unwrap()));
    assert!(matches!(r, Err(Error::Invalid(_))), "{r:?}");
    assert!(env.svc.get_task(H, id).unwrap().proposals.is_empty());
    assert!(env.svc.list_open_proposals(H).unwrap().is_empty());
    // No owner configured.
    let bare = setup();
    let id2 = human_only_task(&bare);
    let r = bare.svc.edit_task(&a, id2, branch_patch("mbarrionuevo/x"));
    assert!(
        matches!(&r, Err(Error::Invalid(m)) if m.contains("branch prefix")),
        "{r:?}"
    );
    assert!(bare.svc.list_open_proposals(H).unwrap().is_empty());
}

fn branch_patch(b: &str) -> TaskPatch {
    TaskPatch {
        branch: Some(Some(b.into())),
        ..Default::default()
    }
}

#[test]
fn branch_proposal_approval_refused_while_locked() {
    let env = setup_owner();
    let id = human_only_task(&env);
    let v = proposed(
        env.svc
            .edit_task(&agent("cc"), id, branch_patch("mbarrionuevo/mine")),
    );
    lock_branch(&env, id);
    let r = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version);
    assert!(
        matches!(&r, Err(Error::Invalid(m)) if m.contains("branch is in use by the task's workspace")),
        "{r:?}"
    );
    let d = env.svc.get_task(H, id).unwrap();
    assert_eq!(d.proposals.len(), 1);
    assert_eq!(d.proposals[0].proposal.state, ProposalState::Open);
    assert_ne!(d.task.branch.as_deref(), Some("mbarrionuevo/mine"));
}

#[test]
fn stale_out_of_scope_blocks_approval() {
    let env = setup_owner();
    let id = human_only_task(&env);
    let v = proposed(env.svc.edit_task(
        &agent("cc"),
        id,
        TaskPatch {
            out_of_scope: Some("agent view".into()),
            ..Default::default()
        },
    ));
    env.svc
        .update_task(
            H,
            id,
            TaskPatch {
                out_of_scope: Some("human view".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let d = env.svc.get_task(H, id).unwrap();
    assert_eq!(d.proposals[0].stale_fields, [ProposalField::OutOfScope]);
    let r = env
        .svc
        .approve_proposal(H, v.proposal.id, v.proposal.version);
    assert!(
        matches!(&r, Err(Error::Invalid(m)) if m.contains("out_of_scope")),
        "{r:?}"
    );
    assert_eq!(
        env.svc.get_task(H, id).unwrap().task.out_of_scope,
        "human view"
    );
}
