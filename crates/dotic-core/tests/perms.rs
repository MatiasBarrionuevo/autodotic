use chrono::{DateTime, Duration, TimeZone, Utc};
use dotic_core::perms::{authorize, Action, EditField};
use dotic_core::{Actor, AgentPolicy, Claim, Error, Status, Task};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 28, 12, 0, 0).unwrap()
}

fn agent(name: &str) -> Actor {
    Actor::Agent(name.to_string())
}

fn task(policy: AgentPolicy, status: Status, claim: Option<Claim>) -> Task {
    Task {
        id: 1,
        title: "t".into(),
        notes: String::new(),
        status,
        agent_policy: policy,
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        created_by: Actor::Human,
        source: None,
        claim,
        handoff: Default::default(),
        pr_url: None,
        review_required: false,
        pr_linked_at: None,
        pr_linked_by: None,
        ticket: None,
        branch: None,
        branch_generated: false,
        out_of_scope: String::new(),
        created_at: now(),
        updated_at: now(),
    }
}

fn human_only() -> Task {
    task(AgentPolicy::HumanOnly, Status::Open, None)
}

fn agent_ok() -> Task {
    task(AgentPolicy::AgentOk, Status::Open, None)
}

fn claim(by: &str, expires_in: Duration) -> Claim {
    Claim {
        agent: by.into(),
        claimed_at: now() - Duration::hours(1),
        lease_expires_at: now() + expires_in,
    }
}

fn claimed_by(by: &str, expires_in: Duration) -> Task {
    task(
        AgentPolicy::AgentOk,
        Status::InProgress,
        Some(claim(by, expires_in)),
    )
}

fn forbidden(r: Result<(), Error>) -> String {
    match r {
        Err(Error::Forbidden(m)) => m,
        other => panic!("expected Forbidden, got {other:?}"),
    }
}

fn all_actions() -> Vec<Action> {
    vec![
        Action::Read,
        Action::Comment,
        Action::AddSource,
        Action::Claim,
        Action::Release,
        Action::Complete,
        Action::Edit(EditField::Title),
        Action::Edit(EditField::Notes),
        Action::Edit(EditField::DueAt),
        Action::Edit(EditField::RemindAt),
        Action::Edit(EditField::Project),
        Action::Edit(EditField::Tags),
        Action::Edit(EditField::Status),
        Action::SetPolicy(AgentPolicy::HumanOnly),
        Action::SetPolicy(AgentPolicy::AgentOk),
        Action::Cancel,
        Action::Delete,
        Action::ProposeCheck,
        Action::ApproveCheck,
        Action::DeleteCheck,
        Action::ManageTokens,
        Action::ManageLaunchers,
        Action::CancelHandoff,
        Action::ProposeEdit,
        Action::ApproveProposal,
        Action::RejectProposal,
        Action::WithdrawProposal,
    ]
}

#[test]
fn human_can_do_everything() {
    let t = human_only();
    for a in all_actions() {
        assert!(
            authorize(&Actor::Human, Some(&t), &a, now()).is_ok(),
            "{a:?}"
        );
    }
}

#[test]
fn agent_cannot_claim_human_only() {
    let r = authorize(&agent("cc"), Some(&human_only()), &Action::Claim, now());
    assert!(forbidden(r).contains("human-only"));
}

#[test]
fn agent_can_claim_open_agent_ok() {
    assert!(authorize(&agent("cc"), Some(&agent_ok()), &Action::Claim, now()).is_ok());
}

#[test]
fn agent_cannot_claim_task_held_by_other_agent() {
    let t = claimed_by("cursor", Duration::hours(1));
    let m = forbidden(authorize(&agent("cc"), Some(&t), &Action::Claim, now()));
    assert!(m.contains("cursor"));
}

#[test]
fn agent_can_claim_when_other_claim_expired() {
    let t = claimed_by("cursor", Duration::minutes(-1));
    assert!(authorize(&agent("cc"), Some(&t), &Action::Claim, now()).is_ok());
}

#[test]
fn claim_expiring_exactly_now_is_expired() {
    let t = claimed_by("cursor", Duration::zero());
    assert!(authorize(&agent("cc"), Some(&t), &Action::Claim, now()).is_ok());
}

#[test]
fn agent_can_reclaim_own_active_claim() {
    let t = claimed_by("cc", Duration::hours(1));
    assert!(authorize(&agent("cc"), Some(&t), &Action::Claim, now()).is_ok());
}

#[test]
fn agent_cannot_claim_done_or_cancelled() {
    for s in [Status::Done, Status::Cancelled] {
        let t = task(AgentPolicy::AgentOk, s, None);
        let m = forbidden(authorize(&agent("cc"), Some(&t), &Action::Claim, now()));
        assert!(m.contains("already finished"));
    }
}

#[test]
fn agent_cannot_complete_without_claim() {
    forbidden(authorize(
        &agent("cc"),
        Some(&agent_ok()),
        &Action::Complete,
        now(),
    ));
}

#[test]
fn agent_cannot_complete_with_expired_own_claim() {
    let t = claimed_by("cc", Duration::minutes(-5));
    forbidden(authorize(&agent("cc"), Some(&t), &Action::Complete, now()));
}

#[test]
fn agent_cannot_complete_other_agents_claim() {
    let t = claimed_by("cursor", Duration::hours(1));
    let m = forbidden(authorize(&agent("cc"), Some(&t), &Action::Complete, now()));
    assert!(m.contains("cursor"));
}

#[test]
fn agent_with_claim_can_release_complete_and_edit() {
    let t = claimed_by("cc", Duration::hours(1));
    for a in [
        Action::Release,
        Action::Complete,
        Action::Edit(EditField::Title),
        Action::Edit(EditField::Tags),
    ] {
        assert!(
            authorize(&agent("cc"), Some(&t), &a, now()).is_ok(),
            "{a:?}"
        );
    }
}

#[test]
fn agent_cannot_edit_status_even_with_claim() {
    let t = claimed_by("cc", Duration::hours(1));
    let m = forbidden(authorize(
        &agent("cc"),
        Some(&t),
        &Action::Edit(EditField::Status),
        now(),
    ));
    assert!(m.contains("claim, release or complete"));
}

#[test]
fn agent_cannot_edit_human_only_even_with_claim() {
    let mut t = claimed_by("cc", Duration::hours(1));
    t.agent_policy = AgentPolicy::HumanOnly;
    for a in [
        Action::Release,
        Action::Complete,
        Action::Edit(EditField::Notes),
    ] {
        assert!(forbidden(authorize(&agent("cc"), Some(&t), &a, now())).contains("human-only"));
    }
}

#[test]
fn agent_can_tighten_but_not_loosen_policy() {
    assert!(authorize(
        &agent("cc"),
        Some(&agent_ok()),
        &Action::SetPolicy(AgentPolicy::HumanOnly),
        now()
    )
    .is_ok());
    assert!(authorize(
        &agent("cc"),
        Some(&human_only()),
        &Action::SetPolicy(AgentPolicy::HumanOnly),
        now()
    )
    .is_ok());
    forbidden(authorize(
        &agent("cc"),
        Some(&human_only()),
        &Action::SetPolicy(AgentPolicy::AgentOk),
        now(),
    ));
    forbidden(authorize(
        &agent("cc"),
        Some(&agent_ok()),
        &Action::SetPolicy(AgentPolicy::AgentOk),
        now(),
    ));
}

#[test]
fn agent_never_deletes_approves_cancels_or_manages_tokens() {
    let t = claimed_by("cc", Duration::hours(1));
    for a in [
        Action::Delete,
        Action::ApproveCheck,
        Action::DeleteCheck,
        Action::Cancel,
        Action::ManageTokens,
    ] {
        forbidden(authorize(&agent("cc"), Some(&t), &a, now()));
    }
    assert!(
        forbidden(authorize(&agent("cc"), Some(&t), &Action::Delete, now()))
            .contains("cannot delete")
    );
    forbidden(authorize(&agent("cc"), None, &Action::ManageTokens, now()));
}

#[test]
fn agent_can_comment_add_source_read_propose_on_human_only() {
    let t = human_only();
    for a in [
        Action::Read,
        Action::Comment,
        Action::AddSource,
        Action::ProposeCheck,
    ] {
        assert!(
            authorize(&agent("cc"), Some(&t), &a, now()).is_ok(),
            "{a:?}"
        );
    }
}

#[test]
fn no_task_is_valid_only_for_read_and_manage_tokens() {
    assert!(authorize(&Actor::Human, None, &Action::Read, now()).is_ok());
    assert!(authorize(&agent("cc"), None, &Action::Read, now()).is_ok());
    assert!(authorize(&Actor::Human, None, &Action::ManageTokens, now()).is_ok());
    for a in [
        Action::Comment,
        Action::Claim,
        Action::Delete,
        Action::Edit(EditField::Title),
    ] {
        assert!(
            matches!(
                authorize(&Actor::Human, None, &a, now()),
                Err(Error::Invalid(_))
            ),
            "{a:?}"
        );
        assert!(
            matches!(
                authorize(&agent("cc"), None, &a, now()),
                Err(Error::Invalid(_))
            ),
            "{a:?}"
        );
    }
}

#[test]
fn system_actor_is_never_authorized() {
    let t = human_only();
    for a in [
        Action::Read,
        Action::Comment,
        Action::Delete,
        Action::ApproveCheck,
    ] {
        assert!(
            matches!(
                authorize(&Actor::System, Some(&t), &a, now()),
                Err(Error::Forbidden(_))
            ),
            "{a:?}"
        );
    }
}

#[test]
fn agents_cannot_manage_launchers_but_can_cancel_handoffs() {
    let t = human_only();
    let a = Actor::Agent("cc".into());
    let m = forbidden(authorize(&a, None, &Action::ManageLaunchers, now()));
    assert_eq!(m, "agents cannot manage launchers");
    assert!(authorize(&a, Some(&t), &Action::CancelHandoff, now()).is_ok());
}

fn t(h: i64) -> DateTime<Utc> {
    now() + Duration::hours(h)
}

#[test]
fn agent_due_change_with_check() {
    use dotic_core::perms::authorize_due_change;
    let b = Some(t(10));
    assert!(authorize_due_change(&agent("a"), true, b, Some(t(5))).is_ok());
    assert!(matches!(
        authorize_due_change(&agent("a"), true, b, Some(t(20))),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        authorize_due_change(&agent("a"), true, b, None),
        Err(Error::Forbidden(_))
    ));
    assert!(authorize_due_change(&agent("a"), false, b, Some(t(20))).is_ok());
    assert!(authorize_due_change(&Actor::Human, true, b, None).is_ok());
}

#[test]
fn agent_propose_edit_human_only_ok() {
    for status in [Status::Open, Status::InProgress, Status::Done] {
        let t = task(AgentPolicy::HumanOnly, status, None);
        assert!(
            authorize(&agent("cc"), Some(&t), &Action::ProposeEdit, now()).is_ok(),
            "{status:?}"
        );
    }
    assert!(authorize(
        &agent("cc"),
        Some(&human_only()),
        &Action::WithdrawProposal,
        now()
    )
    .is_ok());
}

#[test]
fn agent_propose_edit_on_agent_ok_forbidden() {
    for t in [agent_ok(), claimed_by("cc", Duration::hours(1))] {
        assert_eq!(
            forbidden(authorize(
                &agent("cc"),
                Some(&t),
                &Action::ProposeEdit,
                now()
            )),
            "task is agent-ok: claim it and edit directly"
        );
    }
}

#[test]
fn agent_propose_edit_on_cancelled_forbidden() {
    let t = task(AgentPolicy::HumanOnly, Status::Cancelled, None);
    assert_eq!(
        forbidden(authorize(
            &agent("cc"),
            Some(&t),
            &Action::ProposeEdit,
            now()
        )),
        "task is cancelled"
    );
}

#[test]
fn agent_cannot_approve_proposal() {
    let t = human_only();
    for a in [Action::ApproveProposal, Action::RejectProposal] {
        assert_eq!(
            forbidden(authorize(&agent("cc"), Some(&t), &a, now())),
            "agents cannot approve proposals"
        );
    }
}
