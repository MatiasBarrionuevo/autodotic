use chrono::{TimeZone, Utc};
use dotic_core::checks::RunOutput;
use dotic_core::launchers::LaunchTrigger;
use dotic_core::lifecycle::{PrState, PullRequest};
use dotic_core::proposals::ProposalField;
use dotic_core::service::*;
use dotic_core::store::lifecycle as ldb;
use dotic_core::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

const PR: &str = "https://github.com/o/r/pull/7";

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

fn bot() -> Actor {
    Actor::Agent("bot".into())
}

fn new_task(policy: AgentPolicy) -> NewTask {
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
    }
}

fn task(env: &Env, policy: AgentPolicy) -> i64 {
    env.svc
        .create_task(&Actor::Human, new_task(policy))
        .unwrap()
        .id
}

/// An agent-ok task claimed by `bot`.
fn claimed(env: &Env) -> i64 {
    let id = task(env, AgentPolicy::AgentOk);
    env.svc.claim_task(&bot(), id).unwrap();
    id
}

fn patch_pr(url: Option<&str>) -> TaskPatch {
    TaskPatch {
        pr_url: Some(url.map(str::to_string)),
        ..Default::default()
    }
}

fn set_review(env: &Env, id: i64, on: bool) {
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                review_required: Some(on),
                ..Default::default()
            },
        )
        .unwrap();
}

fn set_pr_state(env: &Env, url: &str, state: PrState) {
    env.store
        .tx(|tx| {
            ldb::upsert_pr(
                tx,
                &PullRequest {
                    pr_url: url.into(),
                    state,
                    is_draft: Some(false),
                    merged_at: None,
                    last_checked_at: None,
                    last_error: None,
                    error_notified: false,
                },
            )
        })
        .unwrap();
}

fn get(env: &Env, id: i64) -> Task {
    env.svc.get_task(&Actor::Human, id).unwrap().task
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

fn is_forbidden<T: std::fmt::Debug>(r: Result<T>, needle: &str) {
    match r {
        Err(Error::Forbidden(m)) => assert!(m.contains(needle), "{m:?} lacks {needle:?}"),
        other => panic!("expected Forbidden({needle:?}), got {other:?}"),
    }
}

#[test]
fn agent_complete_with_review_goes_awaiting() {
    let env = setup();
    let id = claimed(&env);
    set_review(&env, id, true);
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    let CompleteOutcome::AwaitingReview(t) = out else {
        panic!("expected AwaitingReview, got {out:?}");
    };
    assert_eq!(t.status, Status::AwaitingReview);
    assert_eq!(t.claim, None);
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    assert!(actions(&env, id).contains(&"review_requested".to_string()));
}

#[test]
fn agent_complete_with_pr_goes_awaiting_even_if_toggle_off() {
    let env = setup();
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    assert!(!get(&env, id).review_required);
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::AwaitingReview(_)), "{out:?}");
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    // A linked PR is tracked (polled) and no review notice is sent.
    let pr = env.store.tx(|tx| ldb::get_pr(tx, PR)).unwrap().unwrap();
    assert_eq!(pr.state, PrState::Unknown);
    assert!(notices(&env).is_empty());
}

#[test]
fn agent_complete_plain_goes_done() {
    let env = setup();
    let id = claimed(&env);
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::Done(ref t) if t.status == Status::Done));
    assert_eq!(get(&env, id).status, Status::Done);
    // The human completing a review task closes it.
    let h = claimed(&env);
    set_review(&env, h, true);
    let out = env.svc.complete_or_review(&Actor::Human, h).unwrap();
    assert!(matches!(out, CompleteOutcome::Done(_)), "{out:?}");
    // On a human-only task the agent proposes, as before.
    let ho = task(&env, AgentPolicy::HumanOnly);
    let out = env.svc.complete_or_review(&bot(), ho).unwrap();
    assert!(matches!(out, CompleteOutcome::Proposed(_)), "{out:?}");
}

#[test]
fn entering_review_with_merged_pr_completes() {
    let env = setup();
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    // Merged mid-run: after the agent linked it.
    set_pr_merged(&env, PR, Some(t0() + chrono::Duration::hours(1)));
    // Setting the PR alone doesn't change status.
    assert_eq!(get(&env, id).status, Status::InProgress);
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::Done(ref t) if t.status == Status::Done));
    let t = get(&env, id);
    assert_eq!(t.status, Status::Done);
    let acts = actions(&env, id);
    assert!(acts.contains(&"review_requested".to_string()));
    assert_eq!(acts.last().unwrap(), "pr_merged");
    let last = env.svc.get_task(&Actor::Human, id).unwrap().activity;
    assert_eq!(last.last().unwrap().actor, Actor::System);
    assert_eq!(notices(&env), vec![format!("#{id} done (PR merged)")]);
}

#[test]
fn entering_review_with_closed_pr_reopens_and_notices() {
    let env = setup();
    let id = task(&env, AgentPolicy::AgentOk);
    env.svc
        .update_task(&Actor::Human, id, patch_pr(Some(PR)))
        .unwrap();
    set_pr_state(&env, PR, PrState::Closed);
    let t = env
        .svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    // The cached closed state may be stale: wait for a fresh poll.
    assert_eq!(t.status, Status::AwaitingReview);
    assert!(notices(&env).is_empty());
    poll(&env, PR, PrState::Closed);
    let t = get(&env, id);
    assert_eq!(t.status, Status::Open);
    assert_eq!(t.agent_policy, AgentPolicy::AgentOk);
    assert_eq!(actions(&env, id).last().unwrap(), "pr_closed");
    assert_eq!(
        notices(&env),
        vec![format!(
            "#{id}'s PR was closed without merging; back to Open"
        )]
    );
}

#[test]
fn pr_edit_while_in_review_settles() {
    let env = setup();
    let to_review = |id: i64| {
        env.svc
            .update_task(
                &Actor::Human,
                id,
                TaskPatch {
                    status: Some(Status::AwaitingReview),
                    ..Default::default()
                },
            )
            .unwrap();
    };
    let merged = "https://github.com/o/r/pull/8";
    let closed = "https://github.com/o/r/pull/9";
    set_pr_state(&env, merged, PrState::Merged);
    set_pr_state(&env, closed, PrState::Closed);
    // Linking an already-merged PR to a task in review completes it.
    let a = task(&env, AgentPolicy::AgentOk);
    to_review(a);
    notices(&env);
    let t = env
        .svc
        .update_task(&Actor::Human, a, patch_pr(Some(merged)))
        .unwrap();
    assert_eq!(t.status, Status::Done);
    assert_eq!(get(&env, a).status, Status::Done);
    assert_eq!(actions(&env, a).last().unwrap(), "pr_merged");
    assert_eq!(notices(&env), vec![format!("#{a} done (PR merged)")]);
    // Changing the link to an already-closed PR reopens it once a fresh
    // poll confirms it is still closed.
    let b = task(&env, AgentPolicy::AgentOk);
    env.svc
        .update_task(&Actor::Human, b, patch_pr(Some(PR)))
        .unwrap();
    to_review(b);
    assert_eq!(get(&env, b).status, Status::AwaitingReview);
    let t = env
        .svc
        .update_task(&Actor::Human, b, patch_pr(Some(closed)))
        .unwrap();
    assert_eq!(t.status, Status::AwaitingReview);
    assert!(notices(&env).is_empty());
    poll(&env, closed, PrState::Closed);
    assert_eq!(get(&env, b).status, Status::Open);
    assert_eq!(actions(&env, b).last().unwrap(), "pr_closed");
    assert_eq!(
        notices(&env),
        vec![format!(
            "#{b}'s PR was closed without merging; back to Open"
        )]
    );
}

#[test]
fn review_without_pr_notices_once() {
    let env = setup();
    let id = claimed(&env);
    set_review(&env, id, true);
    env.svc.complete_or_review(&bot(), id).unwrap();
    assert_eq!(
        notices(&env),
        vec![format!("#{id} is ready for your review")]
    );
    // Editing while in review doesn't announce it again.
    env.svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                title: Some("renamed".into()),
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(notices(&env).is_empty());
}

#[test]
fn claim_refused_in_review() {
    let env = setup();
    let id = claimed(&env);
    set_review(&env, id, true);
    env.svc.complete_or_review(&bot(), id).unwrap();
    is_forbidden(env.svc.claim_task(&bot(), id), "awaiting review");
    is_forbidden(
        env.svc.claim_task(&Actor::Agent("other".into()), id),
        "awaiting review",
    );
}

#[test]
fn agent_cannot_mark_review_done() {
    let env = setup();
    let id = claimed(&env);
    set_review(&env, id, true);
    env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(
        env.svc.complete_or_review(&bot(), id),
        Err(Error::Forbidden(_))
    ));
    for s in [Status::Done, Status::InProgress, Status::Cancelled] {
        let r = env.svc.update_task(
            &bot(),
            id,
            TaskPatch {
                status: Some(s),
                ..Default::default()
            },
        );
        assert!(matches!(r, Err(Error::Forbidden(_))), "{s:?}: {r:?}");
    }
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
}

#[test]
fn agent_can_send_review_back_to_open_on_agent_ok() {
    let env = setup();
    let id = claimed(&env);
    // An agent moves its claimed task into review via update_task.
    let t = env
        .svc
        .update_task(
            &bot(),
            id,
            TaskPatch {
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.status, Status::AwaitingReview);
    assert_eq!(t.claim, None);
    let t = env
        .svc
        .update_task(
            &bot(),
            id,
            TaskPatch {
                status: Some(Status::Open),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.status, Status::Open);
    env.svc.claim_task(&bot(), id).unwrap();
    // On a human-only task, review is proposable but leaving it isn't.
    let ho = task(&env, AgentPolicy::HumanOnly);
    let out = env
        .svc
        .edit_task(
            &bot(),
            ho,
            TaskPatch {
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    let EditOutcome::Proposed(v) = out else {
        panic!("expected a proposal");
    };
    env.svc
        .approve_proposal(&Actor::Human, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(get(&env, ho).status, Status::AwaitingReview);
    let r = env.svc.edit_task(
        &bot(),
        ho,
        TaskPatch {
            status: Some(Status::Open),
            ..Default::default()
        },
    );
    assert!(r.is_err(), "{r:?}");
}

#[test]
fn agent_sets_empty_pr_url() {
    let env = setup();
    let id = claimed(&env);
    let t = env
        .svc
        .update_task(&bot(), id, patch_pr(Some("O/R#7")))
        .unwrap();
    assert_eq!(t.pr_url.as_deref(), Some(PR));
    assert_eq!(t.status, Status::InProgress);
    assert!(env.store.tx(|tx| ldb::get_pr(tx, PR)).unwrap().is_some());
    // Bad references are rejected.
    assert!(matches!(
        env.svc.update_task(&bot(), id, patch_pr(Some("nope"))),
        Err(Error::Invalid(_))
    ));
    // On a human-only task, even setting it is a proposal.
    let ho = task(&env, AgentPolicy::HumanOnly);
    let out = env.svc.edit_task(&bot(), ho, patch_pr(Some(PR))).unwrap();
    let EditOutcome::Proposed(v) = out else {
        panic!("expected a proposal");
    };
    assert!(v.proposal.changes.contains_key(&ProposalField::PrUrl));
    env.svc
        .approve_proposal(&Actor::Human, v.proposal.id, v.proposal.version)
        .unwrap();
    assert_eq!(get(&env, ho).pr_url.as_deref(), Some(PR));
}

#[test]
fn bare_pr_number_uses_the_project_origin() {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "dotic-review-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let env = setup();
    let svc = env.svc.clone().with_origin_resolver(Arc::new(|_: &Path| {
        Some("git@github.com:O/R.git".to_string())
    }));
    svc.create_project(&Actor::Human, project_input("P", Some(&dir), None))
        .unwrap();
    let mut nt = new_task(AgentPolicy::AgentOk);
    nt.project = Some("P".into());
    let id = svc.create_task(&Actor::Human, nt).unwrap().id;
    let t = svc
        .update_task(&Actor::Human, id, patch_pr(Some("#7")))
        .unwrap();
    assert_eq!(t.pr_url.as_deref(), Some(PR));
    // Without a resolver a bare number is rejected; no project, likewise.
    assert!(env
        .svc
        .update_task(&Actor::Human, id, patch_pr(Some("8")))
        .is_err());
    let other = task(&env, AgentPolicy::AgentOk);
    assert!(svc
        .update_task(&Actor::Human, other, patch_pr(Some("#8")))
        .is_err());
}

#[test]
fn agent_replace_pr_url_proposal_or_forbidden() {
    let env = setup();
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    let other = "https://github.com/o/r/pull/8";
    is_forbidden(
        env.svc.update_task(&bot(), id, patch_pr(Some(other))),
        "ask the human in a comment",
    );
    is_forbidden(
        env.svc.edit_task(&bot(), id, patch_pr(None)),
        "ask the human in a comment",
    );
    // Re-setting the same PR isn't a change.
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    assert_eq!(get(&env, id).pr_url.as_deref(), Some(PR));
    // Human-only: replacing is a proposal; the human replaces directly.
    let ho = task(&env, AgentPolicy::HumanOnly);
    env.svc
        .update_task(&Actor::Human, ho, patch_pr(Some(PR)))
        .unwrap();
    let out = env.svc.edit_task(&bot(), ho, patch_pr(None)).unwrap();
    assert!(matches!(out, EditOutcome::Proposed(_)), "{out:?}");
    assert_eq!(get(&env, ho).pr_url.as_deref(), Some(PR));
    env.svc
        .update_task(&Actor::Human, ho, patch_pr(Some(other)))
        .unwrap();
    assert_eq!(get(&env, ho).pr_url.as_deref(), Some(other));
}

#[test]
fn agent_review_off_proposal_or_forbidden() {
    let env = setup();
    let id = claimed(&env);
    let on = TaskPatch {
        review_required: Some(true),
        ..Default::default()
    };
    let off = TaskPatch {
        review_required: Some(false),
        ..Default::default()
    };
    assert!(
        env.svc
            .update_task(&bot(), id, on.clone())
            .unwrap()
            .review_required
    );
    is_forbidden(
        env.svc.update_task(&bot(), id, off.clone()),
        "ask the human in a comment",
    );
    // Human-only: turning it on applies directly, off is a proposal.
    let ho = task(&env, AgentPolicy::HumanOnly);
    let out = env.svc.edit_task(&bot(), ho, on).unwrap();
    assert!(matches!(out, EditOutcome::Applied(ref t) if t.review_required));
    let out = env.svc.edit_task(&bot(), ho, off.clone()).unwrap();
    let EditOutcome::Proposed(v) = out else {
        panic!("expected a proposal");
    };
    assert!(v
        .proposal
        .changes
        .contains_key(&ProposalField::ReviewRequired));
    assert!(get(&env, ho).review_required);
    env.svc
        .approve_proposal(&Actor::Human, v.proposal.id, v.proposal.version)
        .unwrap();
    assert!(!get(&env, ho).review_required);
    // The human turns it off directly.
    set_review(&env, id, false);
    assert!(!get(&env, id).review_required);
}

fn project_input(name: &str, repo: Option<&Path>, review: Option<bool>) -> ProjectInput {
    ProjectInput {
        name: name.into(),
        repo_path: repo.map(|p| p.to_string_lossy().into_owned()),
        base_branch: None,
        extra_dirs: vec![],
        setup_command: None,
        setup_timeout_secs: None,
        default_launcher_id: None,
        review_agent_work: review,
    }
}

#[test]
fn review_default_from_project() {
    let env = setup();
    let dir = std::env::temp_dir();
    let with_repo = env
        .svc
        .create_project(&Actor::Human, project_input("Repo", Some(&dir), None))
        .unwrap();
    assert!(with_repo.review_agent_work);
    let general = env
        .svc
        .create_project(&Actor::Human, project_input("General", None, None))
        .unwrap();
    assert!(!general.review_agent_work);
    let forced = env
        .svc
        .create_project(&Actor::Human, project_input("Off", Some(&dir), Some(false)))
        .unwrap();
    assert!(!forced.review_agent_work);
    // Updates keep the stored value unless given.
    let kept = env
        .svc
        .update_project(
            &Actor::Human,
            general.id,
            project_input("General", None, None),
        )
        .unwrap();
    assert!(!kept.review_agent_work);
    let on = env
        .svc
        .update_project(
            &Actor::Human,
            general.id,
            project_input("General", None, Some(true)),
        )
        .unwrap();
    assert!(on.review_agent_work);

    let in_project = |name: Option<&str>, review: Option<bool>| {
        let mut nt = new_task(AgentPolicy::AgentOk);
        nt.project = name.map(str::to_string);
        nt.review_required = review;
        env.svc.create_task(&Actor::Human, nt).unwrap()
    };
    assert!(in_project(Some("Repo"), None).review_required);
    assert!(!in_project(Some("Off"), None).review_required);
    assert!(!in_project(None, None).review_required);
    assert!(!in_project(Some("Repo"), Some(false)).review_required);
    assert!(in_project(None, Some(true)).review_required);
    // Moving a task to another project doesn't change its toggle.
    let t = in_project(Some("Off"), None);
    let t = env
        .svc
        .update_task(
            &Actor::Human,
            t.id,
            TaskPatch {
                project: Some(Some("Repo".into())),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!t.review_required);
}

#[test]
fn launch_completed_when_awaiting_review() {
    let env = setup();
    let l = env
        .svc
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
        .unwrap();
    let id = task(&env, AgentPolicy::HumanOnly);
    set_review(&env, id, true);
    let tk = env
        .svc
        .hand_off(&Actor::Human, id, Some(l.id), LaunchTrigger::Manual)
        .unwrap();
    env.svc.claim_task(&bot(), id).unwrap();
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::AwaitingReview(_)), "{out:?}");
    let outcome = env
        .svc
        .finish_launch(
            tk.run_id,
            RunOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            },
            false,
        )
        .unwrap();
    assert_eq!(outcome, LaunchOutcome::Completed);
}

#[test]
fn complete_or_propose_routes_to_review() {
    let env = setup();
    // review_required: an agent's completion through the older entry point
    // still goes to review.
    let id = claimed(&env);
    set_review(&env, id, true);
    let out = env.svc.complete_or_propose(&bot(), id).unwrap();
    assert!(
        matches!(&out, EditOutcome::Applied(t) if t.status == Status::AwaitingReview),
        "{out:?}"
    );
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    // A linked PR does the same, with the toggle off.
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    let out = env.svc.complete_or_propose(&bot(), id).unwrap();
    assert!(
        matches!(&out, EditOutcome::Applied(t) if t.status == Status::AwaitingReview),
        "{out:?}"
    );
    // Human completion is unaffected, and a plain agent task still completes.
    let h = claimed(&env);
    set_review(&env, h, true);
    let out = env.svc.complete_or_propose(&Actor::Human, h).unwrap();
    assert!(
        matches!(&out, EditOutcome::Applied(t) if t.status == Status::Done),
        "{out:?}"
    );
    let p = claimed(&env);
    let out = env.svc.complete_or_propose(&bot(), p).unwrap();
    assert!(
        matches!(&out, EditOutcome::Applied(t) if t.status == Status::Done),
        "{out:?}"
    );
    // A human-only task is still proposed.
    let ho = task(&env, AgentPolicy::HumanOnly);
    let out = env.svc.complete_or_propose(&bot(), ho).unwrap();
    assert!(matches!(out, EditOutcome::Proposed(_)), "{out:?}");
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap()
}

/// The PR as cached merged at `merged_at`.
fn set_pr_merged(env: &Env, url: &str, merged_at: Option<chrono::DateTime<Utc>>) {
    env.store
        .tx(|tx| {
            ldb::upsert_pr(
                tx,
                &PullRequest {
                    pr_url: url.into(),
                    state: PrState::Merged,
                    is_draft: Some(false),
                    merged_at,
                    last_checked_at: Some(t0()),
                    last_error: None,
                    error_notified: false,
                },
            )
        })
        .unwrap();
}

fn poll_merged(env: &Env, url: &str, merged_at: chrono::DateTime<Utc>) {
    env.svc
        .apply_pr_result(
            url,
            Ok(dotic_core::prs::GhPr {
                state: PrState::Merged,
                is_draft: false,
                merged_at: Some(merged_at),
            }),
        )
        .unwrap();
}

fn premerged_notice(id: i64) -> String {
    format!("#{id}'s PR was merged before it was linked; check it and mark done")
}

#[test]
fn agent_linked_premerged_pr_stays_in_review_and_notices() {
    let env = setup();
    let before_link = t0() - chrono::Duration::days(1);
    // Entry to review with the merge already cached.
    let id = claimed(&env);
    set_pr_merged(&env, PR, Some(before_link));
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::AwaitingReview(_)), "{out:?}");
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    assert!(!actions(&env, id).contains(&"pr_merged".to_string()));
    assert_eq!(notices(&env), vec![premerged_notice(id)]);
    // No merge date at all is not proof either.
    let pr2 = "https://github.com/o/r/pull/20";
    let id2 = claimed(&env);
    set_pr_merged(&env, pr2, None);
    env.svc
        .update_task(&bot(), id2, patch_pr(Some(pr2)))
        .unwrap();
    env.svc.complete_or_review(&bot(), id2).unwrap();
    assert_eq!(get(&env, id2).status, Status::AwaitingReview);
    assert_eq!(notices(&env), vec![premerged_notice(id2)]);
    // The poll that sees the merge.
    let pr3 = "https://github.com/o/r/pull/30";
    let id3 = claimed(&env);
    env.svc
        .update_task(&bot(), id3, patch_pr(Some(pr3)))
        .unwrap();
    env.svc.complete_or_review(&bot(), id3).unwrap();
    assert!(notices(&env).is_empty());
    poll_merged(&env, pr3, before_link);
    assert_eq!(get(&env, id3).status, Status::AwaitingReview);
    assert_eq!(notices(&env), vec![premerged_notice(id3)]);
    // Once: a later poll with the same state says nothing more.
    poll_merged(&env, pr3, before_link);
    assert!(notices(&env).is_empty());
    assert_eq!(get(&env, id3).status, Status::AwaitingReview);
    // The human can still close it.
    env.svc.complete_task(&Actor::Human, id3).unwrap();
    assert_eq!(get(&env, id3).status, Status::Done);
}

#[test]
fn human_linked_premerged_pr_completes() {
    let env = setup();
    let before_link = t0() - chrono::Duration::days(1);
    set_pr_merged(&env, PR, Some(before_link));
    let id = claimed(&env);
    env.svc
        .update_task(&Actor::Human, id, patch_pr(Some(PR)))
        .unwrap();
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::Done(_)), "{out:?}");
    assert_eq!(get(&env, id).status, Status::Done);
    assert_eq!(actions(&env, id).last().unwrap(), "pr_merged");
    assert_eq!(notices(&env), vec![format!("#{id} done (PR merged)")]);
    // The poll that sees the merge.
    let pr2 = "https://github.com/o/r/pull/21";
    let id2 = claimed(&env);
    env.svc
        .update_task(&Actor::Human, id2, patch_pr(Some(pr2)))
        .unwrap();
    env.svc.complete_or_review(&bot(), id2).unwrap();
    assert_eq!(get(&env, id2).status, Status::AwaitingReview);
    poll_merged(&env, pr2, before_link);
    assert_eq!(get(&env, id2).status, Status::Done);
    assert_eq!(notices(&env), vec![format!("#{id2} done (PR merged)")]);
}

#[test]
fn agent_linked_pr_merged_after_link_completes() {
    let env = setup();
    let after_link = t0() + chrono::Duration::hours(1);
    // Merged mid-run, already cached when the agent completes.
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    set_pr_merged(&env, PR, Some(after_link));
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    assert!(matches!(out, CompleteOutcome::Done(_)), "{out:?}");
    assert_eq!(notices(&env), vec![format!("#{id} done (PR merged)")]);
    // Merged while in review, seen by the poll.
    let pr2 = "https://github.com/o/r/pull/22";
    let id2 = claimed(&env);
    env.svc
        .update_task(&bot(), id2, patch_pr(Some(pr2)))
        .unwrap();
    env.svc.complete_or_review(&bot(), id2).unwrap();
    assert_eq!(get(&env, id2).status, Status::AwaitingReview);
    poll_merged(&env, pr2, after_link);
    assert_eq!(get(&env, id2).status, Status::Done);
    assert_eq!(actions(&env, id2).last().unwrap(), "pr_merged");
    assert_eq!(notices(&env), vec![format!("#{id2} done (PR merged)")]);
}

#[test]
fn pr_link_provenance_recorded_and_cleared() {
    let env = setup();
    let id = claimed(&env);
    let t = env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    assert_eq!(t.pr_linked_by, Some(bot()));
    assert_eq!(t.pr_linked_at, Some(t0()));
    assert_eq!(get(&env, id).pr_linked_by, Some(bot()));
    // Re-sending the same link keeps who linked it.
    let t = env
        .svc
        .update_task(&Actor::Human, id, patch_pr(Some(PR)))
        .unwrap();
    assert_eq!(t.pr_linked_by, Some(bot()));
    let t = env
        .svc
        .update_task(&Actor::Human, id, patch_pr(Some("o/r#8")))
        .unwrap();
    assert_eq!(t.pr_linked_by, Some(Actor::Human));
    let t = env
        .svc
        .update_task(&Actor::Human, id, patch_pr(None))
        .unwrap();
    assert_eq!((t.pr_linked_at, t.pr_linked_by), (None, None));
    assert_eq!(get(&env, id).pr_linked_by, None);
    // Created with a link.
    let (t, _) = env
        .svc
        .create_task_full(
            &bot(),
            new_task(AgentPolicy::AgentOk),
            None,
            vec![],
            Some(PR.into()),
        )
        .unwrap();
    assert_eq!(get(&env, t.id).pr_linked_by, Some(bot()));
    assert_eq!(get(&env, t.id).pr_linked_at, Some(t0()));
}

/// The PR as polled at t0 in `state`.
fn set_pr_polled(env: &Env, url: &str, state: PrState) {
    env.store
        .tx(|tx| {
            ldb::upsert_pr(
                tx,
                &PullRequest {
                    pr_url: url.into(),
                    state,
                    is_draft: Some(false),
                    merged_at: None,
                    last_checked_at: Some(t0()),
                    last_error: None,
                    error_notified: false,
                },
            )
        })
        .unwrap();
}

fn last_checked(env: &Env, url: &str) -> Option<chrono::DateTime<Utc>> {
    env.store
        .tx(|tx| ldb::get_pr(tx, url))
        .unwrap()
        .unwrap()
        .last_checked_at
}

fn poll(env: &Env, url: &str, state: PrState) {
    env.svc
        .apply_pr_result(
            url,
            Ok(dotic_core::prs::GhPr {
                state,
                is_draft: false,
                merged_at: None,
            }),
        )
        .unwrap();
}

#[test]
fn reopened_pr_is_repolled_on_entering_review() {
    let env = setup();
    let hour = std::time::Duration::from_secs(3600);
    // Closed when last polled, reopened since.
    set_pr_polled(&env, PR, PrState::Closed);
    let id = claimed(&env);
    env.svc.update_task(&bot(), id, patch_pr(Some(PR))).unwrap();
    // Linking a new value re-polls the cached row.
    assert_eq!(last_checked(&env, PR), None);
    set_pr_polled(&env, PR, PrState::Closed);
    assert!(env.svc.prs_due(hour).unwrap().is_empty());
    let out = env.svc.complete_or_review(&bot(), id).unwrap();
    // No bounce from the cached Closed: the fresh poll decides.
    assert!(
        matches!(&out, CompleteOutcome::AwaitingReview(t) if t.status == Status::AwaitingReview),
        "{out:?}"
    );
    assert!(notices(&env).is_empty());
    assert_eq!(last_checked(&env, PR), None);
    assert_eq!(env.svc.prs_due(hour).unwrap(), vec![PR.to_string()]);
    poll(&env, PR, PrState::Open);
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    assert!(notices(&env).is_empty());

    // Still closed on the fresh poll: back to Open, once.
    let pr2 = "https://github.com/o/r/pull/40";
    set_pr_polled(&env, pr2, PrState::Closed);
    let id2 = task(&env, AgentPolicy::AgentOk);
    env.svc
        .update_task(&Actor::Human, id2, patch_pr(Some(pr2)))
        .unwrap();
    set_pr_polled(&env, pr2, PrState::Closed);
    env.svc
        .update_task(
            &Actor::Human,
            id2,
            TaskPatch {
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(get(&env, id2).status, Status::AwaitingReview);
    assert_eq!(env.svc.prs_due(hour).unwrap(), vec![pr2.to_string()]);
    poll(&env, pr2, PrState::Closed);
    assert_eq!(get(&env, id2).status, Status::Open);
    assert_eq!(actions(&env, id2).last().unwrap(), "pr_closed");
    assert_eq!(
        notices(&env),
        vec![format!(
            "#{id2}'s PR was closed without merging; back to Open"
        )]
    );
    assert!(env.svc.prs_due(hour).unwrap().is_empty());
}

#[test]
fn human_moving_to_review_gets_no_ready_notice() {
    let env = setup();
    let id = task(&env, AgentPolicy::AgentOk);
    let t = env
        .svc
        .update_task(
            &Actor::Human,
            id,
            TaskPatch {
                status: Some(Status::AwaitingReview),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.status, Status::AwaitingReview);
    assert!(actions(&env, id).contains(&"review_requested".to_string()));
    assert!(notices(&env).is_empty());
    // An agent sending it there is still announced.
    let a = claimed(&env);
    set_review(&env, a, true);
    env.svc.complete_or_review(&bot(), a).unwrap();
    assert_eq!(
        notices(&env),
        vec![format!("#{a} is ready for your review")]
    );
}

#[test]
fn complete_task_routes_agents_through_review() {
    let env = setup();
    let id = claimed(&env);
    set_review(&env, id, true);
    let t = env.svc.complete_task(&bot(), id).unwrap();
    assert_eq!(t.status, Status::AwaitingReview);
    assert_eq!(get(&env, id).status, Status::AwaitingReview);
    // The human still closes directly, review or not.
    let t = env.svc.complete_task(&Actor::Human, id).unwrap();
    assert_eq!(t.status, Status::Done);
    // A plain agent task still completes.
    let p = claimed(&env);
    assert_eq!(
        env.svc.complete_task(&bot(), p).unwrap().status,
        Status::Done
    );
}
