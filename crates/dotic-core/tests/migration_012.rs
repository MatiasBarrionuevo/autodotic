use dotic_core::notify::NotifyKind;
use dotic_core::service::Service;
use dotic_core::{Store, SystemClock};
use std::path::PathBuf;
use std::sync::Arc;

fn temp_db(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dotic-mig012-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("t.db")
}

const NOW: &str = "2026-12-02T00:00:00+00:00";

#[test]
fn migration_012_keeps_queued_notices() {
    let store = Arc::new(Store::open_at_version(&temp_db("notices"), 11).unwrap());
    store
        .tx(|tx| {
            tx.execute(
                "INSERT INTO tasks (title, status, agent_policy, created_by, created_at, updated_at) \
                 VALUES ('t', 'open', 'human_only', 'human', ?1, ?1)",
                [NOW],
            )?;
            tx.execute(
                "INSERT INTO lifecycle_notices (task_id, body, created_at) VALUES (1, 'old body', ?1)",
                [NOW],
            )?;
            Ok(())
        })
        .unwrap();
    store.migrate_to_latest().unwrap();
    let svc = Service::new(store, Arc::new(SystemClock));
    let got = svc.take_lifecycle_notices().unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1, NotifyKind::PrNeedsLook);
    assert_eq!(got[0].2, "old body");
}
