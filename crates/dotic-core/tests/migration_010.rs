use chrono::{TimeZone, Utc};
use dotic_core::store::launchers as ldb;
use dotic_core::store::tasks as tdb;
use dotic_core::*;
use std::path::PathBuf;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotic-mig010-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("t.db")
}

fn task(title: &str, status: Status, branch: Option<&str>) -> Task {
    let t0 = Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
    Task {
        id: 0,
        title: title.into(),
        notes: String::new(),
        status,
        agent_policy: AgentPolicy::HumanOnly,
        due_at: None,
        remind_at: None,
        project: None,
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
        branch: branch.map(String::from),
        branch_generated: false,
        out_of_scope: String::new(),
        created_at: t0,
        updated_at: t0,
    }
}

#[test]
fn adds_columns_with_defaults() {
    let store = Store::open_at_version(&temp_db("cols"), 9).unwrap();
    store
        .tx(|tx| {
            tx.execute(
                "INSERT INTO tasks (title, status, agent_policy, created_by, created_at, updated_at) \
                 VALUES ('old', 'open', 'human_only', 'human', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let t = tdb::list_tasks(tx, &TaskFilter::default())?.remove(0);
            assert_eq!((t.ticket, t.branch), (None, None));
            assert!(!t.branch_generated);
            assert_eq!(t.out_of_scope, "");
            Ok(())
        })
        .unwrap();
}

#[test]
fn starters_unchanged_from_009_are_rewritten() {
    let store = Store::open_at_version(&temp_db("starters"), 9).unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            for l in ldb::list_launchers(tx)?
                .iter()
                .filter(|l| l.name.starts_with("code"))
            {
                assert!(
                    l.command.contains("Do not create or switch branches"),
                    "{}",
                    l.name
                );
                assert!(l.command.contains("out_of_scope"), "{}", l.name);
                assert!(
                    !l.command.contains("create a new branch here"),
                    "{}",
                    l.name
                );
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn edited_starter_is_left_alone() {
    let store = Store::open_at_version(&temp_db("edited"), 9).unwrap();
    let edited = store
        .tx(|tx| {
            tx.execute(
                "UPDATE launchers SET command = command || ' --extra' WHERE name = 'code'",
                [],
            )?;
            let l = ldb::list_launchers(tx)?
                .into_iter()
                .find(|l| l.name == "code")
                .unwrap();
            Ok(l.command)
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let l = ldb::list_launchers(tx)?
                .into_iter()
                .find(|l| l.name == "code")
                .unwrap();
            assert_eq!(l.command, edited);
            assert!(l.command.contains("create a new branch here"));
            Ok(())
        })
        .unwrap();
}

#[test]
fn branch_unique_among_live_tasks() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let first = tdb::insert_task(tx, &task("a", Status::Open, Some("me/x")))?;
            assert!(tdb::insert_task(tx, &task("b", Status::InProgress, Some("me/x"))).is_err());
            let mut t = tdb::get_task(tx, first)?.unwrap();
            t.status = Status::Cancelled;
            tdb::update_task(tx, &t)?;
            tdb::insert_task(tx, &task("c", Status::Open, Some("me/x")))?;
            Ok(())
        })
        .unwrap();
}
