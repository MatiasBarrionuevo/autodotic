use chrono::{Duration, TimeZone, Utc};
use dotic_core::checks::{
    alert_decision, def_hash, AlertDecision, ApprovalState, Check, CheckDef, NotifyMode, RunOutput,
    StopReason,
};
use dotic_core::launchers::{
    expand_command, shell_quote, validate_command, LaunchRun, LaunchTrigger,
    DEFAULT_LAUNCH_TIMEOUT_SECS, TEST_MARKER,
};
use dotic_core::service::{LauncherInput, Service};
use dotic_core::store::{checks as cdb, launchers as ldb, tasks as tdb};
use dotic_core::*;
use std::sync::Arc;

/// Hash of the JSON in `old_check_def_hash_is_unchanged`, computed on the
/// commit before `handoff_launcher_id` existed.
const V1_HASH: &str = "2cea39860df8ec54c17469f9494ec35a5aa5ff46fe1943e46bbffd64b15ad0c3";

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 29, 9, 0, 0).unwrap()
}

fn base_task() -> Task {
    Task {
        id: 0,
        title: "t".into(),
        notes: String::new(),
        status: Status::Open,
        agent_policy: AgentPolicy::HumanOnly,
        due_at: None,
        remind_at: None,
        project: None,
        tags: vec![],
        created_by: Actor::Human,
        source: None,
        claim: None,
        handoff: HandoffInfo::default(),
        pr_url: None,
        review_required: false,
        pr_linked_at: None,
        pr_linked_by: None,
        ticket: None,
        branch: None,
        branch_generated: false,
        out_of_scope: String::new(),
        created_at: t0(),
        updated_at: t0(),
    }
}

#[test]
fn old_check_def_hash_is_unchanged() {
    // A v1 definition serialized before this change must hash identically.
    let def: CheckDef = serde_json::from_str(
        r#"{"command":"echo hi","working_dir":null,
      "schedule":{"type":"interval","every_secs":300},"conditions":[],"combinator":"all",
      "notify_mode":"on_match","timeout_secs":60}"#,
    )
    .unwrap();
    assert_eq!(def.handoff_launcher_id, None);
    assert!(!serde_json::to_string(&def).unwrap().contains("handoff"));
    assert_eq!(def_hash(&def), V1_HASH);
}

#[test]
fn migration_seeds_three_disabled_launchers() {
    let store = Store::open_in_memory().unwrap();
    let ls = store.tx(ldb::list_launchers).unwrap();
    assert_eq!(
        ls.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["read-only", "code", "code + tests"]
    );
    assert!(ls
        .iter()
        .all(|l| !l.enabled && !l.is_default && l.timeout_secs == DEFAULT_LAUNCH_TIMEOUT_SECS));
    assert_eq!(DEFAULT_LAUNCH_TIMEOUT_SECS, 1800);
    assert!(ls.iter().all(|l| l.command.contains("{id}")));
}

#[test]
fn expand_replaces_only_exact_id_token() {
    assert_eq!(
        expand_command("x {id} y {id} {ids} {ID} {{id}}", 42, None, &[], None),
        "x 42 y 42 {ids} {ID} {42}"
    );
}

#[test]
fn validate_command_requires_id() {
    assert!(validate_command("claude -p 'task #{id}'").is_ok());
    assert!(matches!(
        validate_command("claude -p hi"),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(validate_command("   "), Err(Error::Invalid(_))));
}

#[test]
fn on_match_handoff_alerts_like_on_match() {
    use AlertDecision::*;
    let m = NotifyMode::OnMatchHandoff;
    assert_eq!(alert_decision(m, None, true), Notify);
    assert_eq!(alert_decision(m, Some(false), true), Notify);
    assert_eq!(alert_decision(m, Some(true), true), Silent);
    assert_eq!(alert_decision(m, Some(true), false), Recovered);
    assert_eq!(alert_decision(m, Some(false), false), Silent);
    assert_eq!(alert_decision(m, None, false), Silent);
}

fn handoff_def(mode: NotifyMode, command: Option<&str>, launcher: Option<i64>) -> CheckDef {
    CheckDef {
        command: command.map(Into::into),
        working_dir: None,
        schedule: Some(checks::Schedule::Interval { every_secs: 300 }),
        conditions: vec![],
        combinator: checks::Combinator::All,
        notify_mode: mode,
        timeout_secs: 60,
        handoff_launcher_id: launcher,
    }
}

#[test]
fn validate_enforces_handoff_launcher_rules() {
    use checks::CheckRole::{Done, Ready};
    use NotifyMode::*;
    assert!(checks::validate(&handoff_def(OnMatchHandoff, Some("true"), Some(1)), Ready).is_ok());
    // A command-less hand-off waits for blockers: ready checks only.
    assert!(checks::validate(&handoff_def(OnMatchHandoff, None, Some(1)), Ready).is_ok());
    assert!(checks::validate(&handoff_def(OnMatchHandoff, None, Some(1)), Done).is_err());
    assert!(checks::validate(&handoff_def(OnMatchHandoff, Some("true"), None), Ready).is_err());
    assert!(checks::validate(&handoff_def(OnMatch, Some("true"), Some(1)), Done).is_err());
    assert!(checks::validate(&handoff_def(Always, Some("true"), None), Done).is_ok());
}

#[test]
fn task_and_check_new_fields_roundtrip() {
    let store = Store::open_in_memory().unwrap();
    let mut task = base_task();
    task.handoff = HandoffInfo {
        at: Some(t0() + Duration::hours(1)),
        launcher_id: Some(1),
        state: HandoffState::Scheduled,
        handed_off_at: Some(t0() + Duration::minutes(5)),
        project: Some("London".into()),
    };
    let (tid, cid) = store
        .tx(|tx| {
            let tid = tdb::insert_task(tx, &task)?;
            let check = Check {
                id: 0,
                task_id: tid,
                role: checks::CheckRole::Ready,
                def: handoff_def(NotifyMode::OnMatchHandoff, Some("true"), Some(1)),
                approval: ApprovalState::Pending,
                approved_hash: None,
                approved_at: None,
                proposed_by: Actor::Human,
                paused: false,
                last_match: None,
                next_run_at: None,
                stopped_reason: Some(StopReason::HandedOff),
                run_requested: true,
            };
            Ok((tid, cdb::insert_check(tx, &check)?))
        })
        .unwrap();
    store
        .tx(|tx| {
            task.id = tid;
            assert_eq!(tdb::get_task(tx, tid)?.unwrap(), task);
            let c = cdb::get_check(tx, cid)?.unwrap();
            assert_eq!(c.stopped_reason, Some(StopReason::HandedOff));
            assert!(c.run_requested);
            assert_eq!(c.def.handoff_launcher_id, Some(1));
            // update path writes the new columns too
            let mut c2 = c.clone();
            c2.stopped_reason = Some(StopReason::Cancelled);
            c2.run_requested = false;
            cdb::update_check(tx, &c2)?;
            assert_eq!(cdb::get_check(tx, cid)?.unwrap(), c2);
            let mut t2 = task.clone();
            t2.handoff = HandoffInfo::default();
            tdb::update_task(tx, &t2)?;
            assert_eq!(
                tdb::get_task(tx, tid)?.unwrap().handoff,
                HandoffInfo::default()
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn launch_run_roundtrip_and_interrupt_marking() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let tid = tdb::insert_task(tx, &base_task())?;
            let run = LaunchRun {
                id: 0,
                task_id: tid,
                launcher_id: Some(1),
                launcher_name: "read-only".into(),
                command: "claude -p 7".into(),
                trigger: LaunchTrigger::CheckMatch,
                started_at: t0(),
                ended_at: None,
                output: None,
                interrupted: false,
                session_id: Some("s-1".into()),
                workspace_id: None,
            };
            let id = ldb::insert_launch_run(tx, &run)?;
            let got = ldb::list_launch_runs(tx, tid, 10)?;
            assert_eq!(got, vec![LaunchRun { id, ..run.clone() }]);

            let now = t0() + Duration::minutes(3);
            let marked = ldb::mark_unfinished_interrupted(tx, now)?;
            assert_eq!(marked.len(), 1);
            assert!(marked[0].interrupted);
            assert_eq!(marked[0].ended_at, Some(now));
            assert!(ldb::mark_unfinished_interrupted(tx, now)?.is_empty());

            let id2 = ldb::insert_launch_run(
                tx,
                &LaunchRun {
                    trigger: LaunchTrigger::Manual,
                    ..run
                },
            )?;
            let out = RunOutput {
                exit_code: Some(0),
                stdout: "ok".into(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
            };
            ldb::finish_launch_run(tx, id2, now, &out, false)?;
            let got = ldb::list_launch_runs(tx, tid, 10)?;
            assert_eq!(got[0].id, id2);
            assert_eq!(got[0].output, Some(out));
            assert_eq!(got[0].ended_at, Some(now));
            assert!(!got[0].interrupted);
            assert!(ldb::mark_unfinished_interrupted(tx, now)?.is_empty());
            Ok(())
        })
        .unwrap();
}

// ---- launcher management (service) ----

fn setup() -> (Service, Arc<Store>) {
    let clock = Arc::new(FakeClock::new(t0()));
    let store = Arc::new(Store::open_in_memory().unwrap());
    (Service::new(store.clone(), clock), store)
}

fn input(name: &str, enabled: bool) -> LauncherInput {
    LauncherInput {
        project_id: None,
        needs_repo: false,
        name: name.into(),
        command: "claude -p 'task #{id}'".into(),
        working_dir: None,
        timeout_secs: None,
        enabled,
    }
}

fn seeded(svc: &Service, id: i64) -> LauncherInput {
    let l = svc
        .list_launchers(&Actor::Human)
        .unwrap()
        .into_iter()
        .find(|l| l.id == id)
        .unwrap();
    LauncherInput {
        project_id: l.project_id,
        needs_repo: l.needs_repo,
        name: l.name,
        command: l.command,
        working_dir: l.working_dir,
        timeout_secs: Some(l.timeout_secs),
        enabled: l.enabled,
    }
}

fn human() -> Actor {
    Actor::Human
}

#[test]
fn agents_cannot_manage_launchers() {
    let (svc, _) = setup();
    let a = Actor::Agent("cc".into());
    let forbidden = |r: Result<()>| assert!(matches!(r, Err(Error::Forbidden(_))), "{r:?}");
    forbidden(svc.create_launcher(&a, input("x", true)).map(|_| ()));
    forbidden(svc.update_launcher(&a, 1, input("x", true)).map(|_| ()));
    forbidden(svc.delete_launcher(&a, 1));
    forbidden(svc.set_default_launcher(&a, 1).map(|_| ()));
    assert_eq!(svc.list_launchers(&a).unwrap().len(), 3);
}

#[test]
fn create_rejects_missing_id_and_duplicate_name() {
    let (svc, _) = setup();
    let mut bad = input("new", true);
    bad.command = "claude -p hi".into();
    assert!(matches!(
        svc.create_launcher(&human(), bad),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        svc.create_launcher(&human(), input("read-only", true)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(svc.list_launchers(&human()).unwrap().len(), 3);
}

#[test]
fn first_enabled_launcher_becomes_default() {
    let (svc, _) = setup();
    let mut i = seeded(&svc, 1);
    i.enabled = true;
    let l = svc.update_launcher(&human(), 1, i).unwrap();
    assert!(l.is_default && l.enabled);
    // a second enabled launcher does not steal the default
    let b = svc.create_launcher(&human(), input("b", true)).unwrap();
    assert!(!b.is_default);
}

#[test]
fn exactly_one_default() {
    let (svc, _) = setup();
    let a = svc.create_launcher(&human(), input("a", true)).unwrap();
    let b = svc.create_launcher(&human(), input("b", true)).unwrap();
    assert!(a.is_default && !b.is_default);
    let b = svc.set_default_launcher(&human(), b.id).unwrap();
    assert!(b.is_default);
    let ls = svc.list_launchers(&human()).unwrap();
    assert_eq!(ls.iter().filter(|l| l.is_default).count(), 1);
    assert!(!ls.iter().find(|l| l.id == a.id).unwrap().is_default);
    // seeded launcher 1 is still disabled
    assert!(matches!(
        svc.set_default_launcher(&human(), 1),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn cannot_disable_or_delete_default_while_others_enabled() {
    let (svc, _) = setup();
    let a = svc.create_launcher(&human(), input("a", true)).unwrap();
    svc.create_launcher(&human(), input("b", true)).unwrap();
    let mut off = input("a", false);
    off.timeout_secs = Some(a.timeout_secs);
    let e = svc.update_launcher(&human(), a.id, off).unwrap_err();
    assert!(
        matches!(&e, Error::Invalid(m) if m.contains("make another launcher the default first"))
    );
    let e = svc.delete_launcher(&human(), a.id).unwrap_err();
    assert!(
        matches!(&e, Error::Invalid(m) if m.contains("make another launcher the default first"))
    );
    // after switching default both work
    let b = svc
        .list_launchers(&human())
        .unwrap()
        .into_iter()
        .find(|l| l.name == "b")
        .unwrap();
    svc.set_default_launcher(&human(), b.id).unwrap();
    svc.delete_launcher(&human(), a.id).unwrap();
}

#[test]
fn last_enabled_default_can_be_disabled() {
    let (svc, _) = setup();
    let a = svc.create_launcher(&human(), input("a", true)).unwrap();
    let l = svc
        .update_launcher(&human(), a.id, input("a", false))
        .unwrap();
    assert!(!l.enabled && !l.is_default);
    assert!(svc
        .list_launchers(&human())
        .unwrap()
        .iter()
        .all(|l| !l.is_default));
    // re-enabling restores a default
    let l = svc
        .update_launcher(&human(), a.id, input("a", true))
        .unwrap();
    assert!(l.is_default);
}

fn armed_by_time(store: &Store, launcher: i64) -> i64 {
    store
        .tx(|tx| {
            let mut t = base_task();
            t.handoff = HandoffInfo {
                at: Some(t0() + Duration::hours(1)),
                launcher_id: Some(launcher),
                state: HandoffState::Scheduled,
                handed_off_at: None,
                project: None,
            };
            tdb::insert_task(tx, &t)
        })
        .unwrap()
}

fn armed_by_check(
    store: &Store,
    launcher: i64,
    stopped: Option<StopReason>,
    approval: ApprovalState,
) -> i64 {
    store
        .tx(|tx| {
            let tid = tdb::insert_task(tx, &base_task())?;
            cdb::insert_check(
                tx,
                &Check {
                    id: 0,
                    task_id: tid,
                    role: checks::CheckRole::Ready,
                    def: handoff_def(NotifyMode::OnMatchHandoff, Some("true"), Some(launcher)),
                    approval,
                    approved_hash: None,
                    approved_at: None,
                    proposed_by: Actor::Human,
                    paused: false,
                    last_match: None,
                    next_run_at: None,
                    stopped_reason: stopped,
                    run_requested: false,
                },
            )?;
            Ok(tid)
        })
        .unwrap()
}

#[test]
fn cannot_disable_or_delete_launcher_in_use() {
    let (svc, store) = setup();
    let l = svc.create_launcher(&human(), input("l", true)).unwrap();
    svc.create_launcher(&human(), input("other", true)).unwrap();
    svc.set_default_launcher(&human(), 4).unwrap();
    let tid = armed_by_time(&store, l.id);
    assert_eq!(tid, 1);
    let e = svc
        .update_launcher(&human(), l.id, input("l", false))
        .unwrap_err();
    assert!(matches!(&e, Error::Invalid(m) if m.contains("#1")), "{e:?}");
    let e = svc.delete_launcher(&human(), l.id).unwrap_err();
    assert!(matches!(&e, Error::Invalid(m) if m.contains("#1")), "{e:?}");
    let mut edit = input("l", true);
    edit.command = "other {id}".into();
    assert_eq!(
        svc.update_launcher(&human(), l.id, edit).unwrap().command,
        "other {id}"
    );
    assert_eq!(
        svc.launcher_users(&Actor::Agent("cc".into()), l.id)
            .unwrap(),
        vec![1]
    );
}

#[test]
fn armed_users_cover_time_and_live_checks_only() {
    let (svc, store) = setup();
    let l = svc.create_launcher(&human(), input("l", true)).unwrap();
    let a = armed_by_time(&store, l.id);
    let b = armed_by_check(&store, l.id, None, ApprovalState::Approved);
    let c = armed_by_check(&store, l.id, None, ApprovalState::Pending);
    armed_by_check(
        &store,
        l.id,
        Some(StopReason::HandedOff),
        ApprovalState::Approved,
    );
    armed_by_check(&store, l.id, None, ApprovalState::Rejected);
    armed_by_check(&store, l.id + 100, None, ApprovalState::Approved);
    // a finished task's check does not count
    let done = armed_by_check(&store, l.id, None, ApprovalState::Approved);
    store
        .tx(|tx| {
            let mut t = tdb::get_task(tx, done)?.unwrap();
            t.status = Status::Done;
            tdb::update_task(tx, &t)
        })
        .unwrap();
    assert_eq!(svc.launcher_users(&human(), l.id).unwrap(), vec![a, b, c]);
}

#[test]
fn launcher_changes_are_logged_without_task() {
    let (svc, store) = setup();
    let l = svc.create_launcher(&human(), input("l", true)).unwrap();
    svc.update_launcher(&human(), l.id, input("l2", true))
        .unwrap();
    svc.delete_launcher(&human(), l.id).unwrap();
    let n = store
        .tx(|tx| {
            Ok(tx.query_row(
                "SELECT group_concat(action) FROM activity WHERE task_id IS NULL",
                [],
                |r| r.get::<_, String>(0),
            )?)
        })
        .unwrap();
    assert_eq!(n, "launcher_created,launcher_updated,launcher_deleted");
}

#[test]
fn timeout_defaults_to_1800() {
    let (svc, _) = setup();
    let l = svc.create_launcher(&human(), input("a", true)).unwrap();
    assert_eq!(l.timeout_secs, 1800);
    let mut i = input("a", true);
    i.timeout_secs = Some(60);
    assert_eq!(
        svc.update_launcher(&human(), l.id, i).unwrap().timeout_secs,
        60
    );
}

fn project(svc: &Service, name: &str) -> i64 {
    svc.create_project(
        &Actor::Human,
        dotic_core::service::ProjectInput {
            name: name.into(),
            repo_path: None,
            base_branch: None,
            extra_dirs: vec![],
            setup_command: None,
            setup_timeout_secs: None,
            default_launcher_id: None,
            review_agent_work: None,
        },
    )
    .unwrap()
    .id
}

fn scoped(name: &str, project_id: Option<i64>) -> LauncherInput {
    LauncherInput {
        project_id,
        ..input(name, true)
    }
}

#[test]
fn add_dirs_quotes_each_path() {
    let dirs = vec!["/a b".to_string(), "/it's".to_string()];
    assert_eq!(
        expand_command("c {add_dirs} {id}", 1, None, &dirs, None),
        "c --add-dir '/a b' --add-dir '/it'\\''s' 1"
    );
    assert_eq!(shell_quote("it's"), "'it'\\''s'");
}

#[test]
fn expand_replaces_all_placeholders() {
    let dirs = vec!["/x".to_string()];
    let cfg = std::path::Path::new("/tmp/my cfg.json");
    assert_eq!(
        expand_command(
            "c {id} {session_id} {add_dirs} {mcp_config}",
            7,
            Some("abc"),
            &dirs,
            Some(cfg)
        ),
        "c 7 abc --add-dir '/x' --mcp-config '/tmp/my cfg.json'"
    );
}

#[test]
fn expand_without_session_leaves_empty() {
    assert_eq!(
        expand_command(
            "c {id} [{session_id}] [{add_dirs}] [{mcp_config}]",
            7,
            None,
            &[],
            None
        ),
        "c 7 [] [] []"
    );
}

#[test]
fn name_unique_within_project_and_not_shadowing_general() {
    let (svc, _) = setup();
    let h = human();
    let (a, b) = (project(&svc, "A"), project(&svc, "B"));
    svc.create_launcher(&h, scoped("x", Some(a))).unwrap();
    svc.create_launcher(&h, scoped("x", Some(b))).unwrap();
    assert!(matches!(
        svc.create_launcher(&h, scoped("x", Some(a))),
        Err(Error::Invalid(_))
    ));
    // A project launcher can't be named like a General one.
    assert!(matches!(
        svc.create_launcher(&h, scoped("code", Some(a))),
        Err(Error::Invalid(_))
    ));
    // A General one can't be named like an existing project launcher.
    assert!(matches!(
        svc.create_launcher(&h, scoped("x", None)),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        svc.create_launcher(&h, scoped("y", Some(9999))),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn enable_refused_with_test_marker() {
    let (svc, _) = setup();
    let ct = svc
        .list_launchers(&human())
        .unwrap()
        .into_iter()
        .find(|l| l.command.contains(TEST_MARKER))
        .unwrap();
    let mut i = seeded(&svc, ct.id);
    i.enabled = true;
    let e = svc.update_launcher(&human(), ct.id, i).unwrap_err();
    assert!(matches!(e, Error::Invalid(_)), "{e}");
    assert!(e.to_string().contains(TEST_MARKER), "{e}");
    let mut c = input("m", true);
    c.command = format!("run {{id}} {TEST_MARKER}");
    assert!(svc.create_launcher(&human(), c.clone()).is_err());
    c.enabled = false;
    svc.create_launcher(&human(), c).unwrap();
}

#[test]
fn default_must_be_general() {
    let (svc, _) = setup();
    let p = project(&svc, "A");
    let l = svc.create_launcher(&human(), scoped("x", Some(p))).unwrap();
    assert!(!l.is_default);
    let e = svc.set_default_launcher(&human(), l.id).unwrap_err();
    assert!(matches!(e, Error::Invalid(_)), "{e}");
}

#[test]
fn copy_launcher_disabled_with_free_name() {
    let (svc, _) = setup();
    let h = human();
    let (p, q) = (project(&svc, "A"), project(&svc, "B"));
    let g = svc.create_launcher(&h, scoped("g", None)).unwrap();
    // "g" is General, so a project copy would shadow it and gets a suffix.
    let c1 = svc.copy_launcher(&h, g.id, Some(p)).unwrap();
    assert_eq!(
        (c1.name.as_str(), c1.enabled, c1.is_default, c1.project_id),
        ("g (2)", false, false, Some(p))
    );
    let c2 = svc.copy_launcher(&h, g.id, None).unwrap();
    assert_eq!((c2.name.as_str(), c2.enabled), ("g (3)", false));
    // Another project may reuse a project launcher's name.
    let c3 = svc.copy_launcher(&h, c1.id, Some(q)).unwrap();
    assert_eq!(c3.name, "g (2)");
    let c4 = svc.copy_launcher(&h, c1.id, Some(q)).unwrap();
    assert_eq!(c4.name, "g (2) (2)");
    let a = Actor::Agent("cc".into());
    assert!(matches!(
        svc.copy_launcher(&a, g.id, None),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        svc.copy_launcher(&h, g.id, Some(999)),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn expand_is_single_pass() {
    // A substituted path that looks like a placeholder is not expanded again.
    let dirs = vec!["/odd/{mcp_config}/{id}".to_string()];
    let cfg = std::path::Path::new("/cfg.json");
    assert_eq!(
        expand_command("c {add_dirs} {mcp_config}", 7, None, &dirs, Some(cfg)),
        "c --add-dir '/odd/{mcp_config}/{id}' --mcp-config '/cfg.json'"
    );
    assert_eq!(expand_command("é{id}é", 1, None, &[], None), "é1é");
}
