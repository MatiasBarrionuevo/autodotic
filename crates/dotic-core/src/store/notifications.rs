//! Persistence for the Activity list (the `notifications` table).

use super::tasks::{parse_ts, ts};
use crate::error::{Error, Result};
use crate::model::NotificationRecord;
use crate::notify::{Level, NotifyKind};
use chrono::{DateTime, Utc};
use rusqlite::{params, Transaction};

/// Inserts one row; `seen` rows get `seen_at = at`.
pub fn insert(
    tx: &Transaction,
    task_id: Option<i64>,
    kind: NotifyKind,
    level: Level,
    title: &str,
    body: &str,
    at: DateTime<Utc>,
    seen: bool,
) -> Result<()> {
    tx.execute(
        "INSERT INTO notifications (task_id, kind, level, title, body, created_at, seen_at) \
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            task_id,
            kind.key(),
            level.key(),
            title,
            body,
            ts(&at),
            seen.then(|| ts(&at)),
        ],
    )?;
    Ok(())
}

/// Newest first.
pub fn list(tx: &Transaction, limit: usize) -> Result<Vec<NotificationRecord>> {
    let mut stmt = tx.prepare(
        "SELECT id, task_id, kind, level, title, body, created_at, seen_at \
         FROM notifications ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        Ok((|| -> Result<NotificationRecord> {
            let kind: String = r.get(2)?;
            let level: String = r.get(3)?;
            Ok(NotificationRecord {
                id: r.get(0)?,
                task_id: r.get(1)?,
                kind: NotifyKind::parse(&kind)
                    .ok_or_else(|| Error::Invalid(format!("bad notification kind {kind:?}")))?,
                level: Level::parse(&level)
                    .ok_or_else(|| Error::Invalid(format!("bad notification level {level:?}")))?,
                title: r.get(4)?,
                body: r.get(5)?,
                created_at: parse_ts(&r.get::<_, String>(6)?)?,
                seen: r.get::<_, Option<String>>(7)?.is_some(),
            })
        })())
    })?;
    rows.map(|r| r?).collect()
}

pub fn unseen_count(tx: &Transaction) -> Result<usize> {
    let n: i64 = tx.query_row(
        "SELECT COUNT(*) FROM notifications WHERE seen_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

pub fn mark_seen(tx: &Transaction, now: DateTime<Utc>) -> Result<()> {
    tx.execute(
        "UPDATE notifications SET seen_at = ?1 WHERE seen_at IS NULL",
        [ts(&now)],
    )?;
    Ok(())
}

pub fn max_id(tx: &Transaction) -> Result<i64> {
    Ok(
        tx.query_row("SELECT COALESCE(MAX(id), 0) FROM notifications", [], |r| {
            r.get(0)
        })?,
    )
}

/// Deletes rows created before `older_than`; returns how many.
pub fn prune(tx: &Transaction, older_than: DateTime<Utc>) -> Result<usize> {
    Ok(tx.execute(
        "DELETE FROM notifications WHERE created_at < ?1",
        [ts(&older_than)],
    )?)
}
