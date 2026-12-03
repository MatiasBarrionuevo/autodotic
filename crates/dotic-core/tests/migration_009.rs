use dotic_core::store::launchers as ldb;
use dotic_core::Store;
use std::path::PathBuf;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotic-mig009-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("t.db")
}

const OLD: &str = "then comment the PR link on the task and complete the task";
const NEW: &str = "then set the task's pr_url with update_task and complete the task";

/// Migration 010 rewrites the branch/scope wording after 009 ran.
fn then_010(s: String) -> String {
    s.replace(
        "create a new branch here for your work.",
        "you are on the task's branch (see branch in get_task); commit there and push that branch. Do not create or switch branches.",
    )
    .replace(
        "When something is unclear",
        "The task's out_of_scope lists what not to touch: comment on the task instead of doing it. When something is unclear",
    )
}

#[test]
fn starters_with_007_text_updated_edited_left_alone() {
    let store = Store::open_at_version(&temp_db("starters"), 8).unwrap();
    let (code_cmd, tests_id, copy_cmd) = store
        .tx(|tx| {
            let ls = ldb::list_launchers(tx)?;
            let code = ls.iter().find(|l| l.name == "code").unwrap();
            let ct = ls.iter().find(|l| l.name == "code + tests").unwrap();
            assert!(code.command.contains(OLD) && ct.command.contains(OLD));
            // Matias uses `code`: enabled and default, command unchanged.
            tx.execute("UPDATE launchers SET is_default = 0", [])?;
            tx.execute(
                "UPDATE launchers SET enabled = 1, is_default = 1 WHERE id = ?1",
                [code.id],
            )?;
            // An edited starter, and an enabled copy of a pristine command.
            tx.execute(
                "UPDATE launchers SET command = command || ' --extra' WHERE id = ?1",
                [ct.id],
            )?;
            tx.execute(
                "INSERT INTO launchers (name, command, timeout_secs, is_default, enabled, needs_repo, \
                 created_at, updated_at) VALUES ('mine', ?1, 60, 0, 1, 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
                [&code.command],
            )?;
            // An existing install has history.
            tx.execute(
                "INSERT INTO activity (task_id, actor, action, before, after, at) \
                 VALUES (NULL, 'human', 'launcher_updated', NULL, NULL, '2026-12-01T00:00:00Z')",
                [],
            )?;
            Ok((code.command.clone(), ct.id, code.command.clone()))
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    store
        .tx(|tx| {
            let ls = ldb::list_launchers(tx)?;
            let code = ls.iter().find(|l| l.name == "code").unwrap();
            assert_eq!(code.command, then_010(code_cmd.replace(OLD, NEW)));
            assert!(code.enabled && code.is_default, "flags are kept");
            let ct = ldb::get_launcher(tx, tests_id)?.unwrap();
            assert!(ct.command.contains(OLD) && ct.command.ends_with("--extra"));
            let mine = ls.iter().find(|l| l.name == "mine").unwrap();
            assert_eq!(
                mine.command,
                then_010(copy_cmd.replace(OLD, NEW)),
                "the exact 007 text is updated wherever it is"
            );
            let ro = ls.iter().find(|l| l.name == "read-only").unwrap();
            assert!(!ro.command.contains("pr_url"));

            // The pristine change is logged with the prior row.
            let rows: Vec<(String, String)> = tx
                .prepare(
                    "SELECT before, after FROM activity WHERE action='launcher_updated' AND actor='system' ORDER BY id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            assert_eq!(rows.len(), 2);
            let before: serde_json::Value = serde_json::from_str(&rows[0].0).unwrap();
            let after: serde_json::Value = serde_json::from_str(&rows[0].1).unwrap();
            assert_eq!(before["name"], "code");
            assert!(before["command"].as_str().unwrap().contains(OLD));
            assert!(after["command"].as_str().unwrap().contains(NEW));
            assert_eq!(before["enabled"], true);
            assert_eq!(after["enabled"], true);
            assert_eq!(after["is_default"], true);
            let mine_before: serde_json::Value = serde_json::from_str(&rows[1].0).unwrap();
            assert_eq!(mine_before["name"], "mine");
            Ok(())
        })
        .unwrap();
}

#[test]
fn fresh_install_starters_use_pr_url_prompt() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            for l in ldb::list_launchers(tx)? {
                assert!(!l.command.contains(OLD), "{}: {}", l.name, l.command);
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn fresh_install_logs_nothing() {
    let store = Store::open_in_memory().unwrap();
    store
        .tx(|tx| {
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM activity", [], |r| r.get(0))?;
            assert_eq!(n, 0);
            Ok(())
        })
        .unwrap();
}
