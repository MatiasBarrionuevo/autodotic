//! Ticket, branch and out_of_scope on create and update: generation,
//! validation, one task per branch, regeneration and the workspace lock.

use chrono::{TimeZone, Utc};
use dotic_core::service::*;
use dotic_core::*;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const OWNER: &str = "mbarrionuevo";
const LOCKED: &str = "the branch is in use by the task's workspace; remove the workspace first";

struct Env {
    svc: Service,
    store: Arc<Store>,
    owner: Arc<Mutex<Option<String>>>,
    refs: Arc<Mutex<Option<bool>>>,
    /// How many times git was asked.
    ref_calls: Arc<AtomicUsize>,
}

fn env_with(owner: Option<&str>) -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let owner = Arc::new(Mutex::new(owner.map(str::to_string)));
    let refs = Arc::new(Mutex::new(Some(true)));
    let ref_calls = Arc::new(AtomicUsize::new(0));
    let (o, r, c) = (owner.clone(), refs.clone(), ref_calls.clone());
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock)
        .with_branch_owner(Arc::new(move || o.lock().unwrap().clone()))
        .with_ref_check(Arc::new(move |_: &str| {
            c.fetch_add(1, Ordering::SeqCst);
            *r.lock().unwrap()
        }));
    Env {
        svc,
        store,
        owner,
        refs,
        ref_calls,
    }
}

fn env() -> Env {
    env_with(Some(OWNER))
}

fn h() -> Actor {
    Actor::Human
}

fn agent() -> Actor {
    Actor::Agent("cc".into())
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

fn ticketed(title: &str, ticket: &str) -> NewTask {
    NewTask {
        ticket: Some(ticket.into()),
        ..nt(title)
    }
}

fn written(title: &str, ticket: Option<&str>, branch: &str) -> NewTask {
    NewTask {
        ticket: ticket.map(str::to_string),
        branch: Some(branch.into()),
        ..nt(title)
    }
}

fn invalid<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(Error::Invalid(m)) => m,
        other => panic!("expected Invalid, got {other:?}"),
    }
}

fn count(e: &Env) -> usize {
    e.svc.list_tasks(&h(), TaskFilter::default()).unwrap().len()
}

fn get(e: &Env, id: i64) -> Task {
    e.svc.get_task(&h(), id).unwrap().task
}

fn branch_sets(e: &Env, id: i64) -> Vec<ActivityEntry> {
    e.svc
        .get_task(&h(), id)
        .unwrap()
        .activity
        .into_iter()
        .filter(|a| a.action == "branch_set")
        .collect()
}

fn set_ticket(e: &Env, id: i64, ticket: Option<&str>) -> Result<Task> {
    e.svc.update_task(
        &h(),
        id,
        TaskPatch {
            ticket: Some(ticket.map(str::to_string)),
            ..Default::default()
        },
    )
}

fn set_status(e: &Env, id: i64, status: Status) -> Result<Task> {
    e.svc.update_task(
        &h(),
        id,
        TaskPatch {
            status: Some(status),
            ..Default::default()
        },
    )
}

fn set_branch(e: &Env, id: i64, branch: &str) -> Result<Task> {
    e.svc.update_task(
        &h(),
        id,
        TaskPatch {
            branch: Some(Some(branch.into())),
            ..Default::default()
        },
    )
}

/// Records a live workspace for the task (no git involved).
fn lock(e: &Env, task_id: i64, label: &str) -> i64 {
    let p = e
        .svc
        .create_project(
            &h(),
            ProjectInput {
                name: format!("P-{label}"),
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
        repo_path: format!("/tmp/repo-{label}"),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 600,
    };
    e.svc
        .begin_workspace(
            task_id,
            &plan,
            Path::new(&format!("/tmp/wt-{label}")),
            "main",
            None,
        )
        .unwrap()
        .id
}

#[test]
fn create_generates_branch() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login error", "pds-1"))
        .unwrap();
    assert_eq!(t.ticket.as_deref(), Some("PDS-1"));
    assert_eq!(
        t.branch.as_deref(),
        Some("mbarrionuevo/pds-1_fix-login-error")
    );
    assert!(t.branch_generated);
    let stored = get(&e, t.id);
    assert_eq!(stored.branch, t.branch);
    assert!(stored.branch_generated);
    // The created snapshot carries the branch.
    let detail = e.svc.get_task(&h(), t.id).unwrap();
    let created = detail
        .activity
        .iter()
        .find(|a| a.action == "created")
        .unwrap();
    assert_eq!(
        created.after.as_ref().unwrap()["branch"],
        "mbarrionuevo/pds-1_fix-login-error"
    );
}

#[test]
fn ticket_is_validated_and_out_of_scope_stored() {
    let e = env();
    let m = invalid(e.svc.create_task(&h(), ticketed("x", "nope")));
    assert!(m.contains("PDS-123"), "{m}");
    assert_eq!(count(&e), 0);
    let t = e
        .svc
        .create_task(
            &agent(),
            NewTask {
                out_of_scope: "don't touch the API".into(),
                ..ticketed("y", " abc-12 ")
            },
        )
        .unwrap();
    assert_eq!(t.ticket.as_deref(), Some("ABC-12"));
    assert_eq!(get(&e, t.id).out_of_scope, "don't touch the API");
    let t = e
        .svc
        .update_task(
            &h(),
            t.id,
            TaskPatch {
                out_of_scope: Some("only the UI".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.out_of_scope, "only the UI");
    let m = invalid(set_ticket(&e, t.id, Some("12-ABC")));
    assert!(m.contains("PDS-123"), "{m}");
}

#[test]
fn generated_branch_for_symbol_only_title() {
    let e = env();
    let t = e.svc.create_task(&h(), nt("🔥🔥")).unwrap();
    assert_eq!(t.branch, Some(format!("{OWNER}/task-{}", t.id)));
    assert!(t.branch_generated);
}

#[test]
fn no_owner_leaves_branch_empty() {
    let e = env_with(None);
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login error", "pds-1"))
        .unwrap();
    assert_eq!(t.branch, None);
    assert!(!t.branch_generated);
    assert_eq!(t.ticket.as_deref(), Some("PDS-1"));
    // An invalid configured owner counts as none.
    *e.owner.lock().unwrap() = Some("M/x".into());
    assert_eq!(e.svc.branch_owner(), None);
    let t = e.svc.create_task(&h(), nt("Other")).unwrap();
    assert_eq!(t.branch, None);
}

#[test]
fn written_branch_without_owner_refused() {
    let e = env_with(None);
    let m = invalid(
        e.svc
            .create_task(&h(), written("x", None, "mbarrionuevo/x")),
    );
    assert!(
        m.contains("Set your branch prefix in Settings first."),
        "{m}"
    );
    assert_eq!(count(&e), 0);
    let t = e.svc.create_task(&h(), nt("x")).unwrap();
    let m = invalid(set_branch(&e, t.id, "mbarrionuevo/x"));
    assert!(
        m.contains("Set your branch prefix in Settings first."),
        "{m}"
    );
}

#[test]
fn written_branch_validated() {
    let e = env();
    // Ticket mismatch.
    invalid(
        e.svc
            .create_task(&h(), written("x", Some("PDS-1"), "mbarrionuevo/PDS-2_x")),
    );
    // Wrong owner, bad characters.
    invalid(e.svc.create_task(&h(), written("x", None, "someone/x")));
    invalid(
        e.svc
            .create_task(&h(), written("x", None, "mbarrionuevo/Bad_Name")),
    );
    assert_eq!(count(&e), 0);
    // A valid written branch is kept as written.
    let t = e
        .svc
        .create_task(&h(), written("x", Some("PDS-1"), " mbarrionuevo/PDS-1_x "))
        .unwrap();
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-1_x"));
    assert!(!t.branch_generated);
    // No ticket part is fine even when the task has a ticket.
    e.svc
        .create_task(&h(), written("x", Some("PDS-1"), "mbarrionuevo/plain"))
        .unwrap();
    // git rejects it.
    *e.refs.lock().unwrap() = Some(false);
    invalid(
        e.svc
            .create_task(&h(), written("x", None, "mbarrionuevo/y")),
    );
    assert_eq!(count(&e), 2);
    invalid(set_branch(&e, t.id, "mbarrionuevo/y"));
    // git can't run: the pattern alone decides.
    *e.refs.lock().unwrap() = None;
    e.svc
        .create_task(&h(), written("x", None, "mbarrionuevo/z"))
        .unwrap();
    invalid(
        e.svc
            .create_task(&h(), written("x", None, "mbarrionuevo/Z")),
    );
    assert_eq!(count(&e), 3);
    let t = set_branch(&e, t.id, "mbarrionuevo/PDS-1_y").unwrap();
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-1_y"));
}

#[test]
fn written_branch_taken_refused() {
    let e = env();
    let a = e
        .svc
        .create_task(&h(), written("a", None, "mbarrionuevo/shared"))
        .unwrap();
    let m = invalid(
        e.svc
            .create_task(&h(), written("b", None, "mbarrionuevo/shared")),
    );
    assert!(
        m.contains(&format!("#{} already uses this branch", a.id)),
        "{m}"
    );
    assert_eq!(count(&e), 1);
    let b = e.svc.create_task(&h(), nt("b")).unwrap();
    let m = invalid(set_branch(&e, b.id, "mbarrionuevo/shared"));
    assert!(
        m.contains(&format!("#{} already uses this branch", a.id)),
        "{m}"
    );
    // A cancelled task doesn't hold its branch.
    e.svc
        .update_task(
            &h(),
            a.id,
            TaskPatch {
                status: Some(Status::Cancelled),
                ..Default::default()
            },
        )
        .unwrap();
    let b = set_branch(&e, b.id, "mbarrionuevo/shared").unwrap();
    assert_eq!(b.branch.as_deref(), Some("mbarrionuevo/shared"));
}

#[test]
fn generated_collision_gets_id_suffix() {
    let e = env();
    let a = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    assert_eq!(a.branch.as_deref(), Some("mbarrionuevo/fix-login-error"));
    let b = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    assert_eq!(b.branch, Some(format!("{OWNER}/fix-login-error-{}", b.id)));
    assert!(b.branch_generated);
}

#[test]
fn ticket_change_regenerates_generated_branch() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login error", "PDS-1"))
        .unwrap();
    let t = set_ticket(&e, t.id, Some("pds-2")).unwrap();
    assert_eq!(t.ticket.as_deref(), Some("PDS-2"));
    assert_eq!(
        t.branch.as_deref(),
        Some("mbarrionuevo/pds-2_fix-login-error")
    );
    assert!(t.branch_generated);
    assert_eq!(get(&e, t.id).branch, t.branch);
    let sets = branch_sets(&e, t.id);
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].actor, Actor::System);
    assert_eq!(
        sets[0].before.as_ref().unwrap()["branch"],
        "mbarrionuevo/pds-1_fix-login-error"
    );
    assert_eq!(
        sets[0].after.as_ref().unwrap()["branch"],
        "mbarrionuevo/pds-2_fix-login-error"
    );
    // Clearing the ticket drops it from the branch.
    let t = set_ticket(&e, t.id, None).unwrap();
    assert_eq!(t.ticket, None);
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/fix-login-error"));
    // Setting the same ticket again changes nothing.
    let t = set_ticket(&e, t.id, Some("PDS-3")).unwrap();
    let again = set_ticket(&e, t.id, Some("pds-3")).unwrap();
    assert_eq!(again.branch, t.branch);
    assert_eq!(branch_sets(&e, t.id).len(), 3);
}

#[test]
fn ticket_change_keeps_written_branch() {
    let e = env();
    let t = e
        .svc
        .create_task(
            &h(),
            written("x", Some("PDS-1"), "mbarrionuevo/PDS-1_custom"),
        )
        .unwrap();
    // Never refused because of the branch.
    let t = set_ticket(&e, t.id, Some("PDS-2")).unwrap();
    assert_eq!(t.ticket.as_deref(), Some("PDS-2"));
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-1_custom"));
    assert!(!t.branch_generated);
    assert!(branch_sets(&e, t.id).is_empty());
}

#[test]
fn on_owner_changed_regenerates_unlocked_generated() {
    let e = env();
    let a = e
        .svc
        .create_task(&h(), ticketed("Fix login error", "PDS-1"))
        .unwrap();
    let b = e
        .svc
        .create_task(&h(), written("b", None, "mbarrionuevo/written-one"))
        .unwrap();
    let c = e.svc.create_task(&h(), nt("Locked one")).unwrap();
    lock(&e, c.id, "c");
    let d = e.svc.create_task(&h(), nt("Done one")).unwrap();
    e.svc.complete_task(&h(), d.id).unwrap();
    *e.owner.lock().unwrap() = Some("newowner".into());
    assert_eq!(e.svc.on_owner_changed().unwrap(), 1);
    let a2 = get(&e, a.id);
    assert_eq!(a2.branch.as_deref(), Some("newowner/pds-1_fix-login-error"));
    assert!(a2.branch_generated);
    let sets = branch_sets(&e, a.id);
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].actor, Actor::System);
    assert_eq!(get(&e, b.id).branch, b.branch);
    assert_eq!(get(&e, c.id).branch, c.branch);
    assert_eq!(get(&e, d.id).branch, d.branch);
    // Nothing left to do: idempotent.
    assert_eq!(e.svc.on_owner_changed().unwrap(), 0);
    // No owner: nothing changes.
    *e.owner.lock().unwrap() = None;
    assert_eq!(e.svc.on_owner_changed().unwrap(), 0);
    assert_eq!(get(&e, a.id).branch, a2.branch);
}

#[test]
fn title_edit_keeps_branch() {
    let e = env();
    let t = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    let t2 = e
        .svc
        .update_task(
            &h(),
            t.id,
            TaskPatch {
                title: Some("Something else entirely".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t2.branch, t.branch);
    assert!(t2.branch_generated);
    assert!(branch_sets(&e, t.id).is_empty());
}

#[test]
fn branch_locked_while_workspace_live() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login error", "PDS-1"))
        .unwrap();
    let ws = lock(&e, t.id, "lock");
    let m = invalid(set_branch(&e, t.id, "mbarrionuevo/other"));
    assert!(m.contains(LOCKED), "{m}");
    // Clearing it is a change too.
    let m = invalid(e.svc.update_task(
        &h(),
        t.id,
        TaskPatch {
            branch: Some(None),
            ..Default::default()
        },
    ));
    assert!(m.contains(LOCKED), "{m}");
    assert_eq!(get(&e, t.id).branch, t.branch);
    // Writing the branch it already has is no change, so no refusal.
    set_branch(&e, t.id, "mbarrionuevo/pds-1_fix-login-error").unwrap();
    let t2 = set_ticket(&e, t.id, Some("PDS-9")).unwrap();
    assert_eq!(t2.ticket.as_deref(), Some("PDS-9"));
    assert_eq!(t2.branch, t.branch);
    assert!(branch_sets(&e, t.id).is_empty());
    e.svc.remove_workspace_manually(&h(), ws).unwrap();
    let t3 = set_branch(&e, t.id, "mbarrionuevo/other").unwrap();
    assert_eq!(t3.branch.as_deref(), Some("mbarrionuevo/other"));
    assert!(!t3.branch_generated);
}

#[test]
fn agent_edits_follow_notes_rules() {
    let e = env();
    let id = e
        .svc
        .create_task(
            &h(),
            NewTask {
                agent_policy: Some(AgentPolicy::AgentOk),
                ..nt("Agent work")
            },
        )
        .unwrap()
        .id;
    let a = agent();
    // Like notes: an agent needs the claim on an agent-ok task.
    assert!(matches!(
        e.svc.update_task(
            &a,
            id,
            TaskPatch {
                ticket: Some(Some("PDS-4".into())),
                ..Default::default()
            }
        ),
        Err(Error::Forbidden(_))
    ));
    e.svc.claim_task(&a, id).unwrap();
    let out = e
        .svc
        .edit_task(
            &a,
            id,
            TaskPatch {
                ticket: Some(Some("pds-4".into())),
                branch: Some(Some("mbarrionuevo/PDS-4_agent-branch".into())),
                out_of_scope: Some("no refactors".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let EditOutcome::Applied(t) = out else {
        panic!("expected a direct edit")
    };
    assert_eq!(t.ticket.as_deref(), Some("PDS-4"));
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-4_agent-branch"));
    assert!(!t.branch_generated);
    assert_eq!(t.out_of_scope, "no refactors");

    // Human-only: proposed like notes, never applied directly.
    let ho = e.svc.create_task(&a, nt("Human only")).unwrap();
    for patch in [
        TaskPatch {
            ticket: Some(Some("PDS-5".into())),
            ..Default::default()
        },
        TaskPatch {
            out_of_scope: Some("x".into()),
            notes: Some("n".into()),
            ..Default::default()
        },
        TaskPatch {
            branch: Some(Some("mbarrionuevo/other".into())),
            ..Default::default()
        },
    ] {
        let out = e.svc.edit_task(&a, ho.id, patch).unwrap();
        assert!(matches!(out, EditOutcome::Proposed(_)));
        let now = get(&e, ho.id);
        assert_eq!(now.ticket, None);
        assert_eq!(now.branch, ho.branch);
        assert_eq!(now.out_of_scope, "");
        assert_eq!(now.notes, "");
    }
    // All three merged into the agent's one pending proposal.
    let pending = e.svc.get_task(&h(), ho.id).unwrap().proposals;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].proposal.changes.len(), 4);
}

#[test]
fn unauthorized_branch_edit_is_forbidden_before_checks() {
    let e = env();
    let other = e
        .svc
        .create_task(&h(), written("o", None, "mbarrionuevo/taken"))
        .unwrap();
    let id = e
        .svc
        .create_task(
            &h(),
            NewTask {
                agent_policy: Some(AgentPolicy::AgentOk),
                ..nt("Agent work")
            },
        )
        .unwrap()
        .id;
    let calls = e.ref_calls.load(Ordering::SeqCst);
    // No claim: Forbidden, not "#N already uses this branch", and no git.
    for branch in ["mbarrionuevo/taken", "mbarrionuevo/fresh"] {
        let r = e.svc.edit_task(
            &agent(),
            id,
            TaskPatch {
                branch: Some(Some(branch.into())),
                ..Default::default()
            },
        );
        match r {
            Err(Error::Forbidden(m)) => assert!(!m.contains(&format!("#{}", other.id)), "{m}"),
            other => panic!("expected Forbidden, got {other:?}"),
        }
    }
    assert_eq!(e.ref_calls.load(Ordering::SeqCst), calls);
    // The human path still asks git.
    set_branch(&e, id, "mbarrionuevo/fresh").unwrap();
    assert_eq!(e.ref_calls.load(Ordering::SeqCst), calls + 1);
}

#[test]
fn reopen_generated_branch_taken_gets_suffix() {
    let e = env();
    let a = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    set_status(&e, a.id, Status::Cancelled).unwrap();
    let b = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    assert_eq!(b.branch, a.branch);
    let a2 = set_status(&e, a.id, Status::Open).unwrap();
    assert_eq!(a2.status, Status::Open);
    assert_eq!(a2.branch, Some(format!("{OWNER}/fix-login-error-{}", a.id)));
    assert!(a2.branch_generated);
    assert_eq!(get(&e, a.id).branch, a2.branch);
    let sets = branch_sets(&e, a.id);
    assert_eq!(sets.len(), 1);
    assert_eq!(sets[0].actor, Actor::System);
    // Completing a cancelled task (the finish path) does the same.
    let c = e.svc.create_task(&h(), nt("Ship it")).unwrap();
    set_status(&e, c.id, Status::Cancelled).unwrap();
    e.svc.create_task(&h(), nt("Ship it")).unwrap();
    let c2 = e.svc.complete_task(&h(), c.id).unwrap();
    assert_eq!(c2.status, Status::Done);
    assert_eq!(c2.branch, Some(format!("{OWNER}/ship-it-{}", c.id)));
}

#[test]
fn reopen_written_branch_taken_refused() {
    let e = env();
    let a = e
        .svc
        .create_task(&h(), written("a", None, "mbarrionuevo/shared"))
        .unwrap();
    set_status(&e, a.id, Status::Cancelled).unwrap();
    let b = e
        .svc
        .create_task(&h(), written("b", None, "mbarrionuevo/shared"))
        .unwrap();
    let m = invalid(set_status(&e, a.id, Status::Open));
    assert!(
        m.contains(&format!("#{} already uses this branch", b.id)),
        "{m}"
    );
    let m = invalid(e.svc.complete_task(&h(), a.id));
    assert!(
        m.contains(&format!("#{} already uses this branch", b.id)),
        "{m}"
    );
    let now = get(&e, a.id);
    assert_eq!(now.status, Status::Cancelled);
    assert_eq!(now.branch, a.branch);
    // Renaming it in the same edit lets it reopen.
    let a2 = e
        .svc
        .update_task(
            &h(),
            a.id,
            TaskPatch {
                status: Some(Status::Open),
                branch: Some(Some("mbarrionuevo/shared-again".into())),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(a2.status, Status::Open);
    assert_eq!(a2.branch.as_deref(), Some("mbarrionuevo/shared-again"));
}

#[test]
fn suffixed_name_taken_falls_back() {
    let e = env();
    // Fresh store: ids are 1, 2, 3.
    let a = e
        .svc
        .create_task(&h(), written("a", None, "mbarrionuevo/fix-login-error"))
        .unwrap();
    assert_eq!(a.id, 1);
    e.svc
        .create_task(&h(), written("b", None, "mbarrionuevo/fix-login-error-3"))
        .unwrap();
    let c = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    assert_eq!(c.id, 3);
    assert_eq!(
        c.branch.as_deref(),
        Some("mbarrionuevo/fix-login-error-3-2")
    );
    assert!(c.branch_generated);
}

// ---- Final review fixes ----

/// Records a live workspace for the task made on `branch` (no git involved).
fn made_on(e: &Env, task_id: i64, label: &str, branch: &str) -> i64 {
    let p = e
        .svc
        .create_project(
            &h(),
            ProjectInput {
                name: format!("P-{label}"),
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
        repo_path: format!("/tmp/repo-{label}"),
        base_branch: None,
        setup_command: None,
        setup_timeout_secs: 600,
    };
    e.svc
        .begin_workspace(
            task_id,
            &plan,
            Path::new(&format!("/tmp/wt-{label}")),
            "main",
            Some(branch),
        )
        .unwrap()
        .id
}

#[test]
fn generated_name_skips_branches_made_for_other_tasks() {
    let e = env();
    let a = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    let name = a.branch.clone().unwrap();
    let ws = made_on(&e, a.id, "a", &name);
    set_status(&e, a.id, Status::Cancelled).unwrap();
    e.svc.remove_workspace_manually(&h(), ws).unwrap();
    // A's removed workspace still holds the name for A.
    let b = e.svc.create_task(&h(), nt("Fix login error")).unwrap();
    assert_eq!(b.branch, Some(format!("{name}-{}", b.id)));
    // Owner and ticket regeneration skip it too.
    set_ticket(&e, b.id, Some("PDS-1")).unwrap();
    set_ticket(&e, b.id, None).unwrap();
    assert_eq!(get(&e, b.id).branch, Some(format!("{name}-{}", b.id)));
    // A reopened keeps its own branch.
    let a2 = set_status(&e, a.id, Status::Open).unwrap();
    assert_eq!(a2.branch, Some(name));
    assert!(branch_sets(&e, a.id).is_empty());
}

#[test]
fn reopen_moves_generated_branch_another_task_made_a_workspace_on() {
    let e = env();
    let a = e.svc.create_task(&h(), nt("Ship it")).unwrap();
    let name = a.branch.clone().unwrap();
    set_status(&e, a.id, Status::Cancelled).unwrap();
    // While A was cancelled, B took the name and was handed off on it.
    let b = e.svc.create_task(&h(), written("b", None, &name)).unwrap();
    made_on(&e, b.id, "b", &name);
    set_status(&e, b.id, Status::Cancelled).unwrap();
    let a2 = set_status(&e, a.id, Status::Open).unwrap();
    assert_eq!(a2.branch, Some(format!("{name}-{}", a.id)));
    assert_eq!(branch_sets(&e, a.id).len(), 1);
}

#[test]
fn written_branch_without_owner_tells_agents_to_omit_it() {
    let e = env_with(None);
    let m = invalid(
        e.svc
            .create_task(&agent(), written("x", None, "mbarrionuevo/x")),
    );
    assert_eq!(m, "omit branch; the human hasn't set a branch prefix yet");
    assert_eq!(count(&e), 0);
    let t = e
        .svc
        .create_task(
            &h(),
            NewTask {
                agent_policy: Some(AgentPolicy::AgentOk),
                ..nt("x")
            },
        )
        .unwrap();
    e.svc.claim_task(&agent(), t.id).unwrap();
    let m = invalid(e.svc.update_task(
        &agent(),
        t.id,
        TaskPatch {
            branch: Some(Some("mbarrionuevo/x".into())),
            ..Default::default()
        },
    ));
    assert_eq!(m, "omit branch; the human hasn't set a branch prefix yet");
    // The human still gets the Settings hint.
    let m = invalid(set_branch(&e, t.id, "mbarrionuevo/x"));
    assert!(
        m.contains("Set your branch prefix in Settings first."),
        "{m}"
    );
}

/// Puts a branch on a task behind the service's back (as an older version
/// generated it), keeping `branch_generated` as it is.
fn force_branch(e: &Env, id: i64, branch: &str) {
    e.store
        .tx(|tx| {
            tx.execute("UPDATE tasks SET branch = ?1 WHERE id = ?2", (branch, id))?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn generated_branch_uses_lowercase_ticket() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login", "PDS-1"))
        .unwrap();
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/pds-1_fix-login"));
    assert_eq!(t.ticket.as_deref(), Some("PDS-1"));
}

#[test]
fn uppercase_generated_branch_is_regenerated_lowercase() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login", "PDS-1"))
        .unwrap();
    force_branch(&e, t.id, "mbarrionuevo/PDS-1_fix-login");
    // At hand-off.
    assert_eq!(
        e.svc.prepare_branch_for_handoff(t.id).unwrap(),
        "mbarrionuevo/pds-1_fix-login"
    );
    assert_eq!(
        get(&e, t.id).branch.as_deref(),
        Some("mbarrionuevo/pds-1_fix-login")
    );
    assert_eq!(branch_sets(&e, t.id).len(), 1);
    // And in the sweep the app runs on an owner change.
    let u = e
        .svc
        .create_task(&h(), ticketed("Fix logout", "PDS-2"))
        .unwrap();
    force_branch(&e, u.id, "mbarrionuevo/PDS-2_fix-logout");
    assert_eq!(e.svc.on_owner_changed().unwrap(), 1);
    assert_eq!(
        get(&e, u.id).branch.as_deref(),
        Some("mbarrionuevo/pds-2_fix-logout")
    );
    // Lowercase ones are left alone.
    assert_eq!(e.svc.on_owner_changed().unwrap(), 0);
}

#[test]
fn uppercase_generated_branch_with_workspace_record_is_kept() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), ticketed("Fix login", "PDS-1"))
        .unwrap();
    force_branch(&e, t.id, "mbarrionuevo/PDS-1_fix-login");
    let ws = made_on(&e, t.id, "a", "mbarrionuevo/PDS-1_fix-login");
    set_status(&e, t.id, Status::Cancelled).unwrap();
    e.svc.remove_workspace_manually(&h(), ws).unwrap();
    set_status(&e, t.id, Status::Open).unwrap();
    // The ref exists in git: renaming it to pds-1 would collide on macOS.
    assert_eq!(e.svc.on_owner_changed().unwrap(), 0);
    assert_eq!(
        e.svc.prepare_branch_for_handoff(t.id).unwrap(),
        "mbarrionuevo/PDS-1_fix-login"
    );
}

#[test]
fn written_uppercase_branch_is_kept() {
    let e = env();
    let t = e
        .svc
        .create_task(&h(), written("x", Some("PDS-1"), "mbarrionuevo/PDS-1_x"))
        .unwrap();
    assert_eq!(t.branch.as_deref(), Some("mbarrionuevo/PDS-1_x"));
    assert_eq!(e.svc.on_owner_changed().unwrap(), 0);
    assert_eq!(
        e.svc.prepare_branch_for_handoff(t.id).unwrap(),
        "mbarrionuevo/PDS-1_x"
    );
}

#[test]
fn branch_holder_ignores_case() {
    let e = env();
    let a = e
        .svc
        .create_task(&h(), written("a", Some("PDS-1"), "mbarrionuevo/pds-1_fix"))
        .unwrap();
    let m = invalid(
        e.svc
            .create_task(&h(), written("b", Some("PDS-1"), "mbarrionuevo/PDS-1_fix")),
    );
    assert_eq!(m, format!("#{} already uses this branch", a.id));
}

#[test]
fn generated_name_skips_case_variant() {
    let e = env();
    e.svc
        .create_task(
            &h(),
            written("a", Some("PDS-1"), "mbarrionuevo/PDS-1_fix-login"),
        )
        .unwrap();
    let b = e
        .svc
        .create_task(&h(), ticketed("Fix login", "PDS-1"))
        .unwrap();
    assert_eq!(
        b.branch,
        Some(format!("mbarrionuevo/pds-1_fix-login-{}", b.id))
    );
}

#[test]
fn generated_name_skips_case_variant_recorded_for_other_task() {
    let e = env();
    let a = e
        .svc
        .create_task(
            &h(),
            written("a", Some("PDS-1"), "mbarrionuevo/PDS-1_fix-login"),
        )
        .unwrap();
    let ws = made_on(&e, a.id, "a", "mbarrionuevo/PDS-1_fix-login");
    set_status(&e, a.id, Status::Cancelled).unwrap();
    e.svc.remove_workspace_manually(&h(), ws).unwrap();
    let b = e
        .svc
        .create_task(&h(), ticketed("Fix login", "PDS-1"))
        .unwrap();
    assert_eq!(
        b.branch,
        Some(format!("mbarrionuevo/pds-1_fix-login-{}", b.id))
    );
}
