pub mod checks;
pub mod launchers;
pub mod proposals;
pub mod tasks;
pub mod tokens;

use crate::error::Result;
use rusqlite::{Connection, Transaction, TransactionBehavior};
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

    fn init(mut conn: Connection) -> Result<Store> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Returns the resulting mode (e.g. "memory" for in-memory DBs); ignore it.
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        migrations()
            .to_latest(&mut conn)
            .map_err(|e| crate::Error::Invalid(format!("migration failed: {e}")))?;
        Ok(Store {
            conn: Mutex::new(conn),
        })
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
