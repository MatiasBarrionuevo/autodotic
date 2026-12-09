use chrono::{Duration, TimeZone, Utc};
use dotic_core::projects::*;
use dotic_core::store::launchers as ldb;
use dotic_core::store::projects as pdb;
use dotic_core::store::tasks as tdb;
use dotic_core::store::workspaces as wdb;
use dotic_core::*;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap()
}

fn project(name: &str) -> Project {
    Project {
        id: 0,
        name: name.into(),
        repo_path: Some("/repos/my repo".into()),
        base_branch: Some("main".into()),
        extra_dirs: vec!["/a b/c".into(), "/it's/here".into()],
        setup_command: Some("npm ci".into()),
        setup_timeout_secs: 900,
        default_launcher_id: None,
        review_agent_work: true,
        created_at: t0(),
        updated_at: t0(),
    }
}

fn task(project: Option<&str>, status: Status) -> Task {
    Task {
        id: 0,
        title: "t".into(),
        notes: String::new(),
        status,
        agent_policy: AgentPolicy::HumanOnly,
        due_at: None,
        remind_at: None,
        project: project.map(Into::into),
        tags: vec![],
        created_by: Actor::Human,
        source: None,
        claim: None,
        handoff: Default::default(),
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

fn ws(task_id: i64, path: &str) -> TaskWorkspace {
    TaskWorkspace {
        id: 0,
        task_id,
        project_id: None,
        repo_path: "/repos/my repo".into(),
        path: path.into(),
        base_ref: "origin/main".into(),
        setup_ok: false,
        created_at: t0(),
        removed_at: None,
        keep_reason: None,
        branch: None,
    }
}

#[test]
fn project_roundtrip_and_crud() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let id = pdb::insert_project(tx, &project("London"))?;
            let got = pdb::get_project(tx, id)?.unwrap();
            assert_eq!(
                got,
                Project {
                    id,
                    ..project("London")
                }
            );
            assert_eq!(pdb::get_project_by_name(tx, "London")?.unwrap().id, id);
            assert!(pdb::get_project_by_name(tx, "nope")?.is_none());

            let mut upd = got.clone();
            upd.repo_path = None;
            upd.extra_dirs = vec![];
            upd.updated_at = t0() + Duration::hours(1);
            pdb::update_project(tx, &upd)?;
            assert_eq!(pdb::get_project(tx, id)?.unwrap(), upd);
            assert_eq!(pdb::list_projects(tx)?.len(), 1);

            pdb::delete_project(tx, id)?;
            assert!(pdb::get_project(tx, id)?.is_none());
            assert!(matches!(pdb::delete_project(tx, id), Err(Error::NotFound)));
            Ok(())
        })
        .unwrap();
}

#[test]
fn rename_task_projects_rewrites_project_and_handoff_project() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let a = tdb::insert_task(tx, &task(Some("London"), Status::Open))?;
            let mut pinned = task(None, Status::Open);
            pinned.handoff.project = Some("London".into());
            let b = tdb::insert_task(tx, &pinned)?;
            let c = tdb::insert_task(tx, &task(Some("Paris"), Status::Open))?;
            let changed = pdb::rename_task_projects(tx, "London", "Londres")?;
            assert_eq!(changed, vec![a, b]);
            assert_eq!(
                tdb::get_task(tx, a)?.unwrap().project.as_deref(),
                Some("Londres")
            );
            let tb = tdb::get_task(tx, b)?.unwrap();
            assert_eq!(tb.handoff.project.as_deref(), Some("Londres"));
            assert_eq!(
                tdb::get_task(tx, c)?.unwrap().project.as_deref(),
                Some("Paris")
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn launcher_new_fields_roundtrip() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let pid = pdb::insert_project(tx, &project("London"))?;
            let l = launchers::Launcher {
                id: 0,
                name: "x".into(),
                command: "c {id}".into(),
                working_dir: None,
                timeout_secs: 60,
                is_default: false,
                enabled: true,
                project_id: Some(pid),
                needs_repo: true,
                created_at: t0(),
                updated_at: t0(),
            };
            let id = ldb::insert_launcher(tx, &l)?;
            assert_eq!(
                ldb::get_launcher(tx, id)?.unwrap(),
                launchers::Launcher { id, ..l.clone() }
            );
            let mut l2 = l.clone();
            l2.id = id;
            l2.project_id = None;
            l2.needs_repo = false;
            ldb::update_launcher(tx, &l2)?;
            assert_eq!(ldb::get_launcher(tx, id)?.unwrap(), l2);
            Ok(())
        })
        .unwrap();
}

fn run(task_id: i64, ended: bool) -> launchers::LaunchRun {
    launchers::LaunchRun {
        id: 0,
        task_id,
        launcher_id: None,
        launcher_name: "l".into(),
        command: "c".into(),
        trigger: launchers::LaunchTrigger::Manual,
        started_at: t0(),
        ended_at: if ended { Some(t0()) } else { None },
        output: None,
        interrupted: false,
        session_id: Some("sess".into()),
        workspace_id: None,
    }
}

#[test]
fn workspace_basics_and_run_link() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let t = tdb::insert_task(tx, &task(None, Status::Open))?;
            let id = wdb::insert_workspace(tx, &ws(t, "/w/1"))?;
            assert_eq!(
                wdb::get_workspace(tx, id)?.unwrap(),
                TaskWorkspace {
                    id,
                    ..ws(t, "/w/1")
                }
            );
            assert_eq!(
                wdb::live_workspace(tx, t, "/repos/my repo")?.unwrap().id,
                id
            );
            assert!(wdb::live_workspace(tx, t, "/other")?.is_none());
            assert_eq!(wdb::live_workspaces_for_task(tx, t)?.len(), 1);
            wdb::set_setup_ok(tx, id, true)?;
            wdb::set_keep_reason(tx, id, Some("2 unpushed"))?;
            let g = wdb::get_workspace(tx, id)?.unwrap();
            assert!(g.setup_ok);
            assert_eq!(g.keep_reason.as_deref(), Some("2 unpushed"));
            let rid = ldb::insert_launch_run(tx, &run(t, true))?;
            wdb::set_run_workspace(tx, rid, id)?;
            let r = ldb::get_launch_run(tx, rid)?.unwrap();
            assert_eq!(r.workspace_id, Some(id));
            assert_eq!(r.session_id.as_deref(), Some("sess"));
            wdb::mark_removed(tx, id, t0())?;
            assert!(wdb::live_workspace(tx, t, "/repos/my repo")?.is_none());
            assert!(wdb::live_workspaces_for_task(tx, t)?.is_empty());
            let id2 = wdb::insert_workspace(tx, &ws(t, "/w/2"))?;
            assert!(id2 > id);
            Ok(())
        })
        .unwrap();
    // The FK cascades (the service refuses deleting a task with a live
    // workspace); removed rows must never block deleting their task.
    store
        .tx(|tx| {
            let t = tdb::insert_task(tx, &task(None, Status::Open))?;
            let w = wdb::insert_workspace(tx, &ws(t, "/w/3"))?;
            wdb::mark_removed(tx, w, t0())?;
            tdb::delete_task(tx, t)?;
            assert!(wdb::get_workspace(tx, w)?.is_none());
            Ok(())
        })
        .unwrap();
}

#[test]
fn cleanup_candidates_filters() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let done = tdb::insert_task(tx, &task(None, Status::Done))?;
            let cancelled = tdb::insert_task(tx, &task(None, Status::Cancelled))?;
            let open = tdb::insert_task(tx, &task(None, Status::Open))?;
            let kept = tdb::insert_task(tx, &task(None, Status::Done))?;
            let running = tdb::insert_task(tx, &task(None, Status::Done))?;
            let removed = tdb::insert_task(tx, &task(None, Status::Done))?;
            let finished = tdb::insert_task(tx, &task(None, Status::Done))?;

            let w_done = wdb::insert_workspace(tx, &ws(done, "/w/done"))?;
            let w_canc = wdb::insert_workspace(tx, &ws(cancelled, "/w/canc"))?;
            wdb::insert_workspace(tx, &ws(open, "/w/open"))?;
            let w_kept = wdb::insert_workspace(tx, &ws(kept, "/w/kept"))?;
            wdb::set_keep_reason(tx, w_kept, Some("dirty"))?;
            wdb::insert_workspace(tx, &ws(running, "/w/running"))?;
            ldb::insert_launch_run(tx, &run(running, false))?;
            let w_rem = wdb::insert_workspace(tx, &ws(removed, "/w/removed"))?;
            wdb::mark_removed(tx, w_rem, t0())?;
            let w_fin = wdb::insert_workspace(tx, &ws(finished, "/w/finished"))?;
            ldb::insert_launch_run(tx, &run(finished, true))?;

            let mut ids: Vec<i64> = wdb::cleanup_candidates(tx)?
                .into_iter()
                .map(|w| w.id)
                .collect();
            ids.sort();
            assert_eq!(ids, vec![w_done, w_canc, w_fin]);
            Ok(())
        })
        .unwrap();
}
