use dotic_core::launchers::TEST_MARKER;
use dotic_core::store::launchers as ldb;
use dotic_core::store::projects as pdb;
use dotic_core::Store;
use std::path::PathBuf;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotic-mig007-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("t.db")
}

fn insert_task(tx: &rusqlite::Transaction, project: Option<&str>) {
    tx.execute(
        "INSERT INTO tasks (title, status, agent_policy, project, created_by, created_at, updated_at) \
         VALUES ('t', 'open', 'human_only', ?1, 'human', '2026-11-29T00:00:00+00:00', '2026-11-29T00:00:00+00:00')",
        [project],
    )
    .unwrap();
}

fn v6_store(name: &str, clash: bool) -> Store {
    let store = Store::open_at_version(&temp_db(name), 6).unwrap();
    store
        .tx(|tx| {
            insert_task(tx, Some("London"));
            insert_task(tx, Some("London"));
            insert_task(tx, None);
            tx.execute(
                "UPDATE launchers SET command='edited {id}', enabled=1, is_default=1 WHERE name='git + gh'",
                [],
            )?;
            tx.execute(
                "INSERT INTO launchers (name, command, timeout_secs, is_default, enabled, created_at, updated_at) \
                 VALUES ('mine', 'echo {id}', 60, 0, 1, '2026-11-30T00:00:00+00:00', '2026-11-30T00:00:00+00:00')",
                [],
            )?;
            if clash {
                tx.execute(
                    "INSERT INTO launchers (name, command, timeout_secs, is_default, enabled, created_at, updated_at) \
                     VALUES ('code', 'echo {id}', 60, 0, 1, '2026-11-30T00:00:00+00:00', '2026-11-30T00:00:00+00:00')",
                    [],
                )?;
            }
            Ok(())
        })
        .unwrap();
    store
}

#[test]
fn upgrades_v1_db() {
    let store = v6_store("upgrade", false);
    let (git_id, ro_id) = store
        .tx(|tx| {
            let g: i64 =
                tx.query_row("SELECT id FROM launchers WHERE name='git + gh'", [], |r| {
                    r.get(0)
                })?;
            let r: i64 =
                tx.query_row("SELECT id FROM launchers WHERE name='read-only'", [], |r| {
                    r.get(0)
                })?;
            Ok((g, r))
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let projects = pdb::list_projects(tx)?;
            assert_eq!(projects.len(), 1);
            assert_eq!(projects[0].name, "London");
            assert_eq!(projects[0].repo_path, None);
            assert_eq!(projects[0].setup_timeout_secs, 600);
            assert!(projects[0].extra_dirs.is_empty());

            let ls = ldb::list_launchers(tx)?;
            let mine = ls.iter().find(|l| l.name == "mine").unwrap();
            assert_eq!(mine.command, "echo {id}");
            assert_eq!(mine.project_id, None);
            assert!(!mine.needs_repo);
            assert!(mine.enabled);

            let code = ldb::get_launcher(tx, git_id)?.unwrap();
            assert_eq!(code.name, "code");
            assert!(!code.enabled && !code.is_default && code.needs_repo);
            assert_eq!(code.project_id, None);
            for tok in [
                "{session_id}",
                "{mcp_config}",
                "--append-system-prompt",
                "{id}",
            ] {
                assert!(
                    code.command.contains(tok),
                    "{tok} missing: {}",
                    code.command
                );
            }
            let ro = ldb::get_launcher(tx, ro_id)?.unwrap();
            assert_eq!(ro.name, "read-only");
            assert!(!ro.enabled && !ro.is_default && ro.needs_repo);
            for tok in ["{session_id}", "{mcp_config}", "--append-system-prompt"] {
                assert!(ro.command.contains(tok));
            }

            let ct = ls.iter().find(|l| l.name == "code + tests").unwrap();
            assert!(!ct.enabled && ct.needs_repo);
            assert!(ct.command.contains(TEST_MARKER));

            let old: String = tx.query_row(
                "SELECT before FROM activity WHERE action='launcher_updated' AND actor='system' \
                 AND before LIKE '%edited {id}%'",
                [],
                |r| r.get(0),
            )?;
            let v: serde_json::Value = serde_json::from_str(&old).unwrap();
            assert_eq!(v["command"], "edited {id}");
            let n: i64 = tx.query_row(
                "SELECT COUNT(*) FROM activity WHERE action='launcher_updated' AND actor='system' \
                 AND after NOT LIKE '%pr_url with update_task%'",
                [],
                |r| r.get(0),
            )?;
            // Only the edited `git + gh` seed is logged; `read-only` is untouched.
            // (Migration 009's own starter-prompt entries are excluded.)
            assert_eq!(n, 1);
            Ok(())
        })
        .unwrap();
}

#[test]
fn fresh_install_logs_no_seed_upgrade() {
    let store = Store::open_at_version(&temp_db("fresh"), 6).unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM activity", [], |r| r.get(0))?;
            assert_eq!(n, 0);
            // The upgrade itself still applied to both seeds.
            let ls = ldb::list_launchers(tx)?;
            assert!(ls.iter().any(|l| l.name == "code" && l.needs_repo));
            assert!(ls.iter().any(|l| l.name == "read-only" && l.needs_repo));
            Ok(())
        })
        .unwrap();
}

#[test]
fn renames_code_on_clash() {
    let store = v6_store("clash", true);
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let ls = ldb::list_launchers(tx)?;
            assert!(ls
                .iter()
                .any(|l| l.name == "code" && l.command == "echo {id}"));
            let starter = ls.iter().find(|l| l.name == "code (starter)").unwrap();
            assert!(starter.needs_repo && !starter.enabled);
            Ok(())
        })
        .unwrap();
}

#[test]
fn launch_run_keeps_launcher_link_through_rebuild() {
    let store = Store::open_at_version(&temp_db("link"), 6).unwrap();
    store
        .tx(|tx| {
            insert_task(tx, None);
            tx.execute(
                "INSERT INTO launch_runs (task_id, launcher_id, launcher_name, command, trigger, started_at) \
                 VALUES (1, (SELECT id FROM launchers WHERE name='git + gh'), 'git + gh', 'x', 'manual', '2026-11-29T00:00:00+00:00')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let id: Option<i64> =
                tx.query_row("SELECT launcher_id FROM launch_runs", [], |r| r.get(0))?;
            assert!(id.is_some());
            Ok(())
        })
        .unwrap();
}

#[test]
fn backfills_handoff_pin_so_armed_handoffs_still_fire() {
    use chrono::{TimeZone, Utc};
    use dotic_core::launchers::LaunchTrigger;
    use dotic_core::service::Service;
    use dotic_core::{Actor, FakeClock, HandoffState};
    use std::sync::Arc;
    let store = Arc::new(v6_store("pin", false));
    let launcher: i64 = store
        .tx(|tx| {
            let l = tx.query_row("SELECT id FROM launchers WHERE name='mine'", [], |r| {
                r.get(0)
            })?;
            tx.execute(
                "UPDATE tasks SET agent_policy='agent_ok', handoff_state='scheduled', \
                 handoff_at='2026-11-29T08:00:00+00:00', handoff_launcher_id=?1 WHERE id=1",
                [l],
            )?;
            Ok(l)
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    let pins: Vec<Option<String>> = store
        .tx(|tx| {
            let mut st = tx.prepare("SELECT handoff_project FROM tasks ORDER BY id")?;
            let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
            Ok(v)
        })
        .unwrap();
    assert_eq!(
        pins,
        vec![Some("London".into()), Some("London".into()), None]
    );
    let clock = Arc::new(FakeClock::new(
        Utc.with_ymd_and_hms(2026, 11, 29, 9, 0, 0).unwrap(),
    ));
    let svc = Service::new(store, clock);
    let tk = svc
        .hand_off(&Actor::System, 1, Some(launcher), LaunchTrigger::Time)
        .unwrap();
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
}

/// Adds a comment on a task that doesn't exist, behind the FK's back.
fn add_dangling_comment(path: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
    conn.execute(
        "INSERT INTO comments (task_id, author, text, created_at) \
         VALUES (999, 'human', 'x', '2026-11-29T00:00:00+00:00')",
        [],
    )
    .unwrap();
}

#[test]
fn foreign_key_check_runs_only_when_migrations_were_applied() {
    // Up to date: an old dangling row must not stop the app from starting.
    let path = temp_db("fkcheck-current");
    drop(Store::open(&path).unwrap());
    add_dangling_comment(&path);
    Store::open(&path).unwrap();

    // This open migrates: the check runs and fails it.
    let path = temp_db("fkcheck-migrating");
    drop(Store::open_at_version(&path, 6).unwrap());
    add_dangling_comment(&path);
    let e = Store::open(&path).err().expect("migrating open checks FKs");
    assert!(e.to_string().contains("foreign key check failed"), "{e}");
}
