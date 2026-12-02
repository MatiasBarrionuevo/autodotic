use chrono::{TimeZone, Utc};
use dotic_core::projects::TaskWorkspace;
use dotic_core::service::*;
use dotic_core::store::{tasks as tdb, workspaces as wdb};
use dotic_core::*;
use std::path::PathBuf;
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

fn s(p: &PathBuf) -> String {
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
