pub mod checks;
pub mod launchers;
pub mod lifecycle;
pub mod notifications;
pub mod projects;
pub mod proposals;
pub mod tasks;
pub mod tokens;
pub mod workspaces;

use crate::error::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use rusqlite_migration::{Migrations, M};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// Append new migrations here (e.g. 002_tokens.sql, 003_checks.sql); order matters.
fn migrations() -> Migrations<'static> {
    Migrations::new(vec![
        M::up(include_str!("../../migrations/001_init.sql")),
        M::up(include_str!("../../migrations/002_tokens.sql")),
        M::up(include_str!("../../migrations/003_checks.sql")),
        M::up(include_str!("../../migrations/004_notified.sql")),
        M::up(include_str!("../../migrations/005_handoff.sql")),
        M::up(include_str!("../../migrations/006_edit_proposals.sql")),
        M::up(include_str!("../../migrations/007_launch_workspace.sql")),
        M::up(include_str!("../../migrations/008_task_lifecycle.sql")),
        M::up(include_str!("../../migrations/009_lifecycle_starters.sql")),
        M::up(include_str!("../../migrations/010_task_fields.sql")),
        M::up(include_str!("../../migrations/011_task_fts.sql")),
        M::up(include_str!("../../migrations/012_notification_levels.sql")),
    ])
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        Self::init_to(conn, None)
    }

    /// Migrates up to `target` migrations (all when `None`) with foreign keys
    /// OFF, so table rebuilds can't fire ON DELETE actions; then turns them ON
    /// and, if this open applied a migration, fails if any row violates one.
    fn init_to(mut conn: Connection, target: Option<usize>) -> Result<Store> {
        // Returns the resulting mode (e.g. "memory" for in-memory DBs); ignore it.
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        Self::run_migrations(&mut conn, target)?;
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    fn run_migrations(conn: &mut Connection, target: Option<usize>) -> Result<()> {
        let version = |c: &Connection| -> Result<i64> {
            Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
        };
        conn.pragma_update(None, "foreign_keys", "OFF")?;
        let before = version(conn)?;
        let m = migrations();
        match target {
            Some(v) => m.to_version(conn, v),
            None => m.to_latest(conn),
        }
        .map_err(|e| crate::Error::Invalid(format!("migration failed: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Only a migration run can have broken a reference; on other opens
        // the check could only stop the app from starting.
        if version(conn)? == before {
            return Ok(());
        }
        let violation: Option<String> = conn
            .query_row("PRAGMA foreign_key_check", [], |r| {
                Ok(format!(
                    "{} row {:?} -> {}",
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?
                ))
            })
            .optional()?;
        if let Some(v) = violation {
            return Err(crate::Error::Invalid(format!(
                "foreign key check failed after migration: {v}"
            )));
        }
        Ok(())
    }

    /// Test helper: opens a DB migrated only up to `version` migrations.
    #[cfg(feature = "testing")]
    pub fn open_at_version(path: &Path, version: usize) -> Result<Store> {
        Self::init_to(Connection::open(path)?, Some(version))
    }

    /// Test helper: applies the remaining migrations.
    #[cfg(feature = "testing")]
    pub fn migrate_to_latest(&self) -> Result<()> {
        Self::run_migrations(&mut self.lock(), None)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Run `f` inside an IMMEDIATE transaction; commits on Ok, rolls back on Err.
    pub fn tx<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}
