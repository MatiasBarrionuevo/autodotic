use dotic_core::checks::{Check, CheckRole};
use dotic_core::store::checks as cdb;
use dotic_core::store::projects as pdb;
use dotic_core::Store;
use std::path::PathBuf;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotic-mig008-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("t.db")
}

const NOW: &str = "2026-12-02T00:00:00+00:00";

fn def_json(mode: &str) -> String {
    format!(
        r#"{{"command":"echo hi","working_dir":null,"schedule":{{"type":"interval","every_secs":300}},"conditions":[],"combinator":"all","notify_mode":"{mode}","timeout_secs":60}}"#
    )
}

fn hash_of(def_json: &str) -> String {
    let def: dotic_core::checks::CheckDef = serde_json::from_str(def_json).unwrap();
    dotic_core::checks::def_hash(&def)
}

#[test]
fn migration_roles_and_hashes() {
    let store = Store::open_at_version(&temp_db("roles"), 7).unwrap();
    let (id_a, id_b) = store
        .tx(|tx| {
            for i in 0..2 {
                tx.execute(
                    "INSERT INTO tasks (title, status, agent_policy, created_by, created_at, updated_at) \
                     VALUES (?1, 'open', 'human_only', 'human', ?2, ?2)",
                    rusqlite::params![format!("t{i}"), NOW],
                )?;
            }
            let mut ids = Vec::new();
            for (task, mode) in [(1, "on_match_handoff"), (2, "on_match")] {
                let def = def_json(mode);
                tx.execute(
                    "INSERT INTO checks (task_id, def, approval, approved_hash, approved_at, proposed_by) \
                     VALUES (?1, ?2, 'approved', ?3, ?4, 'human')",
                    rusqlite::params![task, def, hash_of(&def), NOW],
                )?;
                ids.push(tx.last_insert_rowid());
            }
            Ok((ids[0], ids[1]))
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let a: Check = cdb::get_check_for_task(tx, 1, CheckRole::Ready)?.unwrap();
            let b: Check = cdb::get_check_for_task(tx, 2, CheckRole::Done)?.unwrap();
            assert_eq!((a.id, a.role), (id_a, CheckRole::Ready));
            assert_eq!((b.id, b.role), (id_b, CheckRole::Done));
            assert!(cdb::get_check_for_task(tx, 1, CheckRole::Done)?.is_none());
            assert!(cdb::get_check_for_task(tx, 2, CheckRole::Ready)?.is_none());
            for c in [&a, &b] {
                assert_eq!(c.approved_hash.as_deref(), Some(c.current_hash().as_str()));
                assert!(c.is_runnable());
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn project_review_backfill() {
    let store = Store::open_at_version(&temp_db("proj"), 7).unwrap();
    store
        .tx(|tx| {
            tx.execute(
                "INSERT INTO projects (name, repo_path, extra_dirs, created_at, updated_at) VALUES ('with', '/r', '[]', ?1, ?1)",
                [NOW],
            )?;
            tx.execute(
                "INSERT INTO projects (name, extra_dirs, created_at, updated_at) VALUES ('without', '[]', ?1, ?1)",
                [NOW],
            )?;
            Ok(())
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let ps = pdb::list_projects(tx)?;
            assert!(
                ps.iter()
                    .find(|p| p.name == "with")
                    .unwrap()
                    .review_agent_work
            );
            assert!(
                !ps.iter()
                    .find(|p| p.name == "without")
                    .unwrap()
                    .review_agent_work
            );
            Ok(())
        })
        .unwrap();
}
