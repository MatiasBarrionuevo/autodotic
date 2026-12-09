use chrono::{TimeZone, Utc};
use dotic_core::launchers::{LaunchRun, LaunchTrigger};
use dotic_core::projects::TaskWorkspace;
use dotic_core::service::*;
use dotic_core::store::{launchers as ldb, tasks as tdb, workspaces as wdb};
use dotic_core::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

static N: AtomicU32 = AtomicU32::new(0);

fn tmp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "dotic-sp-{}-{}-{tag}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&p).unwrap();
    std::fs::canonicalize(p).unwrap()
}

struct Env {
    svc: Service,
    store: Arc<Store>,
}

fn setup() -> Env {
    let clock = Arc::new(FakeClock::new(
        Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap(),
    ));
    let store = Arc::new(Store::open_in_memory().unwrap());
    Env {
        svc: Service::new(store.clone(), clock),
        store,
    }
}

fn agent() -> Actor {
    Actor::Agent("bot".into())
}

fn input(name: &str, repo: Option<&PathBuf>) -> ProjectInput {
    ProjectInput {
        name: name.into(),
        repo_path: repo.map(|p| p.to_string_lossy().into_owned()),
        base_branch: None,
        extra_dirs: vec![],
        setup_command: None,
        setup_timeout_secs: None,
        default_launcher_id: None,
        review_agent_work: None,
    }
}

fn new_task(project: Option<&str>, source: Option<SourceContext>) -> NewTask {
    NewTask {
        title: "t".into(),
        notes: String::new(),
        due_at: None,
        remind_at: None,
        project: project.map(Into::into),
        tags: vec![],
        source,
        agent_policy: None,
        review_required: None,
        ticket: None,
        branch: None,
        out_of_scope: String::new(),
    }
}

fn src(repo: &str) -> SourceContext {
    SourceContext {
        repo_path: Some(repo.into()),
        branch: None,
        session_url: None,
        note: None,
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn activity(env: &Env, action: &str) -> usize {
    env.store
        .tx(|tx| {
            let all = tdb::list_tasks(tx, &TaskFilter::default())?;
            let mut n = 0;
            for t in all {
                n += tdb::list_activity(tx, t.id)?
                    .iter()
                    .filter(|a| a.action == action)
                    .count();
            }
            Ok(n)
        })
        .unwrap()
}

/// Non-task activity rows with this action: (actor, has_before, has_after).
fn global_activity(env: &Env, action: &str) -> Vec<(String, bool, bool)> {
    env.store
        .tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT actor, before IS NOT NULL, after IS NOT NULL FROM activity \
                 WHERE task_id IS NULL AND action = ?1 ORDER BY id",
            )?;
            let rows = stmt.query_map([action], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap()
}

#[test]
fn project_changes_are_logged() {
    let env = setup();
    let h = Actor::Human;
    let p = env.svc.create_project(&h, input("A", None)).unwrap();
    assert_eq!(
        global_activity(&env, "project_created"),
        [("human".to_string(), false, true)]
    );
    env.svc.update_project(&h, p.id, input("A2", None)).unwrap();
    assert_eq!(
        global_activity(&env, "project_updated"),
        [("human".to_string(), true, true)]
    );
    env.svc.delete_project(&h, p.id).unwrap();
    assert_eq!(
        global_activity(&env, "project_deleted"),
        [("human".to_string(), true, false)]
    );
}

#[test]
fn agents_cannot_change_projects() {
    let env = setup();
    let p = env
        .svc
        .create_project(&Actor::Human, input("A", None))
        .unwrap();
    assert!(matches!(
        env.svc.create_project(&agent(), input("B", None)),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        env.svc.update_project(&agent(), p.id, input("B", None)),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        env.svc.delete_project(&agent(), p.id),
        Err(Error::Forbidden(_))
    ));
    assert!(matches!(
        env.svc.create_project(&Actor::System, input("B", None)),
        Err(Error::Forbidden(_))
    ));
    assert_eq!(env.svc.list_projects(&agent()).unwrap().len(), 1);
}

#[test]
fn validates_names_and_dirs() {
    let env = setup();
    let h = Actor::Human;
    assert!(matches!(
        env.svc.create_project(&h, input("  ", None)),
        Err(Error::Invalid(_))
    ));
    let p = env.svc.create_project(&h, input(" A ", None)).unwrap();
    assert_eq!(p.name, "A");
    assert!(matches!(
        env.svc.create_project(&h, input("A", None)),
        Err(Error::Invalid(_))
    ));
    let mut bad = input("B", None);
    bad.extra_dirs = vec!["/definitely/not/here".into()];
    let e = env.svc.create_project(&h, bad).unwrap_err();
    assert!(e.to_string().contains("folder does not exist"), "{e}");
    // default launcher must belong to the project
    let mut bad = input("C", None);
    bad.default_launcher_id = Some(999);
    assert!(matches!(
        env.svc.update_project(&h, p.id, bad),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn rename_rewrites_tasks_and_pins() {
    let env = setup();
    let h = Actor::Human;
    let p = env.svc.create_project(&h, input("Old", None)).unwrap();
    let t1 = env
        .svc
        .create_task(&h, new_task(Some("Old"), None))
        .unwrap();
    let t2 = env
        .svc
        .create_task(&h, new_task(Some("Other"), None))
        .unwrap();
    env.store
        .tx(|tx| {
            let mut t = tdb::get_task(tx, t2.id)?.unwrap();
            t.handoff.project = Some("Old".into());
            tdb::update_task(tx, &t)
        })
        .unwrap();
    let up = env
        .svc
        .update_project(&h, p.id, input("New", None))
        .unwrap();
    assert_eq!(up.name, "New");
    env.store
        .tx(|tx| {
            let a = tdb::get_task(tx, t1.id)?.unwrap();
            let b = tdb::get_task(tx, t2.id)?.unwrap();
            assert_eq!(a.project.as_deref(), Some("New"));
            assert_eq!(b.project.as_deref(), Some("Other"));
            assert_eq!(b.handoff.project.as_deref(), Some("New"));
            Ok(())
        })
        .unwrap();
    assert_eq!(activity(&env, "project_renamed"), 2);
    for id in [t1.id, t2.id] {
        env.store
            .tx(|tx| {
                let a = tdb::list_activity(tx, id)?
                    .into_iter()
                    .find(|a| a.action == "project_renamed")
                    .unwrap();
                assert_eq!(a.actor, Actor::Human);
                assert!(a.before.is_some() && a.after.is_some());
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn delete_refused_with_live_workspace() {
    let env = setup();
    let h = Actor::Human;
    let p = env.svc.create_project(&h, input("A", None)).unwrap();
    let t = env.svc.create_task(&h, new_task(None, None)).unwrap();
    env.store
        .tx(|tx| {
            wdb::insert_workspace(
                tx,
                &TaskWorkspace {
                    id: 0,
                    task_id: t.id,
                    project_id: Some(p.id),
                    repo_path: "/r".into(),
                    path: "/w".into(),
                    base_ref: "main".into(),
                    setup_ok: false,
                    created_at: Utc::now(),
                    removed_at: None,
                    keep_reason: None,
                    branch: None,
                },
            )
        })
        .unwrap();
    let e = env.svc.delete_project(&h, p.id).unwrap_err();
    assert!(matches!(e, Error::Invalid(_)));
    assert!(e.to_string().contains("workspaces on disk"), "{e}");
    // and deleting the task is refused too
    let e = env.svc.delete_task(&h, t.id).unwrap_err();
    assert!(e.to_string().contains("remove its workspace first"), "{e}");
}

#[test]
fn delete_task_refused_with_live_workspace() {
    // covered together with the project case above; this variant uses no project
    let env = setup();
    let h = Actor::Human;
    let t = env.svc.create_task(&h, new_task(None, None)).unwrap();
    env.store
        .tx(|tx| {
            wdb::insert_workspace(
                tx,
                &TaskWorkspace {
                    id: 0,
                    task_id: t.id,
                    project_id: None,
                    repo_path: "/r".into(),
                    path: "/w".into(),
                    base_ref: "main".into(),
                    setup_ok: false,
                    created_at: Utc::now(),
                    removed_at: None,
                    keep_reason: None,
                    branch: None,
                },
            )
        })
        .unwrap();
    let e = env.svc.delete_task(&h, t.id).unwrap_err();
    assert!(e.to_string().contains("remove its workspace first"), "{e}");
}

#[test]
fn delete_refused_when_launcher_armed() {
    let env = setup();
    let h = Actor::Human;
    let p = env.svc.create_project(&h, input("A", None)).unwrap();
    let l = env
        .svc
        .create_launcher(
            &h,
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
    env.store
        .tx(|tx| {
            let mut l = dotic_core::store::launchers::get_launcher(tx, l.id)?.unwrap();
            l.project_id = Some(p.id);
            dotic_core::store::launchers::update_launcher(tx, &l)
        })
        .unwrap();
    let t = env.svc.create_task(&h, new_task(Some("A"), None)).unwrap();
    let at = Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
    env.svc.set_handoff(&h, t.id, at, Some(l.id)).unwrap();
    let e = env.svc.delete_project(&h, p.id).unwrap_err();
    assert!(matches!(e, Error::Invalid(_)), "{e}");
    assert!(e.to_string().contains("used by armed hand-offs"), "{e}");
    env.svc.cancel_handoff(&h, t.id).unwrap();
    env.svc.delete_project(&h, p.id).unwrap();
    assert!(env.svc.list_projects(&h).unwrap().is_empty());
}

#[test]
fn autofill_from_source_on_create() {
    let env = setup();
    let repo = tmp_dir("repo");
    env.svc
        .create_project(&Actor::Human, input("Proj", Some(&repo)))
        .unwrap();
    let t = env
        .svc
        .create_task(&agent(), new_task(None, Some(src(&s(&repo)))))
        .unwrap();
    assert_eq!(t.project.as_deref(), Some("Proj"));
    // human-only task, source added via update_task directly (no proposal)
    let t2 = env
        .svc
        .create_task(&Actor::Human, new_task(None, None))
        .unwrap();
    assert_eq!(t2.agent_policy, AgentPolicy::HumanOnly);
    let t2 = env
        .svc
        .update_task(
            &agent(),
            t2.id,
            TaskPatch {
                source: Some(src(&s(&repo))),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t2.project.as_deref(), Some("Proj"));
    // and through the proposals entry point
    let t3 = env
        .svc
        .create_task(&Actor::Human, new_task(None, None))
        .unwrap();
    env.svc
        .edit_task(
            &agent(),
            t3.id,
            TaskPatch {
                source: Some(src(&s(&repo))),
                ..Default::default()
            },
        )
        .unwrap();
    env.store
        .tx(|tx| {
            assert_eq!(
                tdb::get_task(tx, t3.id)?.unwrap().project.as_deref(),
                Some("Proj")
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn autofill_matches_canonical_path() {
    let env = setup();
    let repo = tmp_dir("repo");
    let link = tmp_dir("links").join("lnk");
    std::os::unix::fs::symlink(&repo, &link).unwrap();
    env.svc
        .create_project(&Actor::Human, input("Proj", Some(&repo)))
        .unwrap();
    let t = env
        .svc
        .create_task(
            &agent(),
            new_task(None, Some(src(&format!("{}/", link.display())))),
        )
        .unwrap();
    assert_eq!(t.project.as_deref(), Some("Proj"));
    // a nonexistent source path is silently ignored
    let t = env
        .svc
        .create_task(&agent(), new_task(None, Some(src("/no/such/dir"))))
        .unwrap();
    assert_eq!(t.project, None);
}

#[test]
fn autofill_never_overwrites_project() {
    let env = setup();
    let repo = tmp_dir("repo");
    env.svc
        .create_project(&Actor::Human, input("Proj", Some(&repo)))
        .unwrap();
    let t = env
        .svc
        .create_task(&agent(), new_task(Some("Mine"), Some(src(&s(&repo)))))
        .unwrap();
    assert_eq!(t.project.as_deref(), Some("Mine"));
    let t = env
        .svc
        .update_task(
            &Actor::Human,
            t.id,
            TaskPatch {
                source: Some(src(&s(&repo))),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(t.project.as_deref(), Some("Mine"));
}

#[test]
fn unconfigured_names() {
    let env = setup();
    let h = Actor::Human;
    env.svc.create_project(&h, input("Known", None)).unwrap();
    env.svc
        .create_task(&h, new_task(Some("Known"), None))
        .unwrap();
    env.svc
        .create_task(&h, new_task(Some("Zed"), None))
        .unwrap();
    env.svc
        .create_task(&h, new_task(Some("Zed"), None))
        .unwrap();
    env.svc
        .create_task(&h, new_task(Some("Abe"), None))
        .unwrap();
    env.svc.create_task(&h, new_task(None, None)).unwrap();
    assert_eq!(
        env.svc.unconfigured_project_names().unwrap(),
        ["Abe", "Zed"]
    );
}

// ---- Continue / manual Remove ------------------------------------------

const SESSION: &str = "0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d";

/// A task with one live workspace and one launch run on it. `ended` decides
/// whether the run has finished.
fn with_run(env: &Env, ended: bool, session: Option<&str>) -> (i64, i64, i64) {
    let t = env
        .svc
        .create_task(&Actor::Human, new_task(None, None))
        .unwrap();
    let now = Utc::now();
    let (ws, run) = env
        .store
        .tx(|tx| {
            let ws = wdb::insert_workspace(
                tx,
                &TaskWorkspace {
                    id: 0,
                    task_id: t.id,
                    project_id: None,
                    repo_path: "/r".into(),
                    path: "/w/task".into(),
                    base_ref: "main".into(),
                    setup_ok: true,
                    created_at: now,
                    removed_at: None,
                    keep_reason: None,
                    branch: None,
                },
            )?;
            let run = ldb::insert_launch_run(
                tx,
                &LaunchRun {
                    id: 0,
                    task_id: t.id,
                    launcher_id: None,
                    launcher_name: "Claude".into(),
                    command: "x".into(),
                    trigger: LaunchTrigger::Manual,
                    started_at: now,
                    ended_at: ended.then_some(now),
                    output: None,
                    interrupted: false,
                    session_id: session.map(Into::into),
                    workspace_id: Some(ws),
                },
            )?;
            Ok((ws, run))
        })
        .unwrap();
    (t.id, ws, run)
}

#[test]
fn continue_target_returns_path_and_session() {
    let env = setup();
    let (_, _, run) = with_run(&env, true, Some(SESSION));
    let (path, sid) = env.svc.continue_target(&Actor::Human, run).unwrap();
    assert_eq!(path, PathBuf::from("/w/task"));
    assert_eq!(sid, SESSION);
    assert!(matches!(
        env.svc.continue_target(&agent(), run),
        Err(Error::Forbidden(_))
    ));
}

#[test]
fn continue_target_refused_when_task_done() {
    let env = setup();
    let (task, _, run) = with_run(&env, true, Some(SESSION));
    env.svc.complete_task(&Actor::Human, task).unwrap();
    let e = env.svc.continue_target(&Actor::Human, run).unwrap_err();
    assert!(matches!(e, Error::Invalid(_)), "{e}");
}

#[test]
fn continue_target_refused_while_launch_runs() {
    let env = setup();
    let (task, _, run) = with_run(&env, false, Some(SESSION));
    let e = env.svc.continue_target(&Actor::Human, run).unwrap_err();
    assert!(
        e.to_string()
            .ends_with(&format!("a launch is still running for #{task}")),
        "{e}"
    );
}

#[test]
fn continue_target_refused_without_session_or_live_workspace() {
    let env = setup();
    let (_, _, run) = with_run(&env, true, None);
    assert!(env.svc.continue_target(&Actor::Human, run).is_err());
    let (_, ws, run) = with_run(&env, true, Some(SESSION));
    env.svc
        .remove_workspace_manually(&Actor::Human, ws)
        .unwrap();
    assert!(env.svc.continue_target(&Actor::Human, run).is_err());
}

#[test]
fn manual_remove_marks_row_logs_and_works_on_open_tasks() {
    let env = setup();
    let (_, ws, _) = with_run(&env, true, None);
    // An open task: the sweep would not touch it, a manual Remove may.
    assert!(!env.svc.workspace_removed(ws).unwrap());
    env.svc
        .remove_workspace_manually(&Actor::Human, ws)
        .unwrap();
    let w = env
        .store
        .tx(|tx| wdb::get_workspace(tx, ws))
        .unwrap()
        .unwrap();
    assert!(w.removed_at.is_some());
    assert_eq!(activity(&env, "workspace_removed"), 1);
    let actor: String = env
        .store
        .tx(|tx| {
            Ok(tx.query_row(
                "SELECT actor FROM activity WHERE action='workspace_removed'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(actor, "human");
    // Already gone: refused, not logged twice.
    assert!(env
        .svc
        .remove_workspace_manually(&Actor::Human, ws)
        .is_err());
    assert_eq!(activity(&env, "workspace_removed"), 1);
}

#[test]
fn manual_remove_refused_while_launch_runs_and_for_agents() {
    let env = setup();
    let (task, ws, _) = with_run(&env, false, None);
    let want = format!("a launch is still running for #{task}");
    let e = env
        .svc
        .remove_workspace_manually(&Actor::Human, ws)
        .unwrap_err();
    assert!(e.to_string().ends_with(&want), "{e}");
    let e = env
        .svc
        .workspace_for_removal(&Actor::Human, ws)
        .unwrap_err();
    assert!(e.to_string().ends_with(&want), "{e}");
    let (_, ws2, _) = with_run(&env, true, None);
    assert!(matches!(
        env.svc.remove_workspace_manually(&agent(), ws2),
        Err(Error::Forbidden(_))
    ));
}

#[test]
fn manual_remove_deletes_continue_tokens_and_file() {
    let dir = tmp_dir("rm");
    let clock = Arc::new(FakeClock::new(
        Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap(),
    ));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock).with_launch_mcp_dir(dir.clone());
    let env = Env {
        svc: svc.clone(),
        store: store.clone(),
    };
    let (_, ws, run) = with_run(&env, true, Some(SESSION));
    let m = svc.continue_mcp(run, &dir).unwrap();
    launch_mcp::write_config(&m.path, 1, &m.token).unwrap();
    assert!(m.path.exists());
    svc.remove_workspace_manually(&Actor::Human, ws).unwrap();
    assert!(!m.path.exists());
    assert!(tokens::verify_token(&store, &m.token, Utc::now())
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn validate_repo_writes_back_the_trimmed_base() {
    use dotic_core::workspace::{validate_repo, ShellGit};
    let dir = tmp_dir("trim");
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    let mut i = input("A", Some(&dir));
    i.base_branch = Some("  main \n".into());
    let out = validate_repo(&ShellGit::new(), i).await.unwrap();
    assert_eq!(out.base_branch.as_deref(), Some("main"));
    let mut i = input("A", Some(&dir));
    i.base_branch = Some("   ".into());
    // blank: needs a detectable default, which a fresh repo lacks
    assert!(validate_repo(&ShellGit::new(), i).await.is_err());
}

#[test]
fn delete_task_succeeds_after_its_workspace_was_removed() {
    let env = setup();
    let h = Actor::Human;
    let (task, ws, _run) = with_run(&env, true, Some(SESSION));
    // Refused while the workspace is live.
    let e = env.svc.delete_task(&h, task).unwrap_err();
    assert!(e.to_string().contains("remove its workspace first"), "{e}");
    env.svc.remove_workspace_manually(&h, ws).unwrap();
    env.svc.delete_task(&h, task).unwrap();
    assert!(env
        .store
        .tx(|tx| wdb::get_workspace(tx, ws))
        .unwrap()
        .is_none());
    assert!(matches!(env.svc.get_task(&h, task), Err(Error::NotFound)));
}

#[test]
fn data_fingerprint_changes_when_a_launch_run_finishes() {
    let env = setup();
    let (task, _ws, run) = with_run(&env, false, Some(SESSION));
    // The agent completed the task before its process exited.
    env.svc.complete_task(&Actor::Human, task).unwrap();
    let before = env.svc.data_fingerprint().unwrap();
    let out = dotic_core::checks::RunOutput {
        exit_code: Some(0),
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
        truncated: false,
    };
    let outcome = env.svc.finish_launch(run, out, false).unwrap();
    assert!(matches!(outcome, LaunchOutcome::Completed), "{outcome:?}");
    assert_ne!(env.svc.data_fingerprint().unwrap(), before);
}

#[test]
fn repo_change_refused_while_project_has_live_workspaces() {
    let env = setup();
    let h = Actor::Human;
    let (r1, r2) = (tmp_dir("repo1"), tmp_dir("repo2"));
    let p = env.svc.create_project(&h, input("A", Some(&r1))).unwrap();
    let t = env.svc.create_task(&h, new_task(Some("A"), None)).unwrap();
    let ws = env
        .store
        .tx(|tx| {
            wdb::insert_workspace(
                tx,
                &TaskWorkspace {
                    id: 0,
                    task_id: t.id,
                    project_id: Some(p.id),
                    repo_path: s(&r1),
                    path: "/w".into(),
                    base_ref: "main".into(),
                    setup_ok: false,
                    created_at: Utc::now(),
                    removed_at: None,
                    keep_reason: None,
                    branch: None,
                },
            )
        })
        .unwrap();
    let e = env
        .svc
        .update_project(&h, p.id, input("A", Some(&r2)))
        .unwrap_err();
    assert!(e.to_string().contains("remove its workspaces first"), "{e}");
    let e = env
        .svc
        .update_project(&h, p.id, input("A", None))
        .unwrap_err();
    assert!(e.to_string().contains("remove its workspaces first"), "{e}");
    // Other edits still go through.
    let mut same = input("A", Some(&r1));
    same.setup_command = Some("make".into());
    env.svc.update_project(&h, p.id, same).unwrap();
    // Once the workspace is removed the repo can change.
    env.svc.remove_workspace_manually(&h, ws).unwrap();
    let p = env
        .svc
        .update_project(&h, p.id, input("A", Some(&r2)))
        .unwrap();
    assert_eq!(p.repo_path, Some(s(&r2)));
}
