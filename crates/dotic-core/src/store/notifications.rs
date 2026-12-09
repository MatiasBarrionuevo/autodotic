//! Persistence for the Activity list (the `notifications` table).

use super::tasks::{parse_ts, ts};
use crate::error::Result;
use crate::model::NotificationRecord;
use crate::notify::{Level, NotifyKind};
use chrono::{DateTime, Utc};
use rusqlite::{params, Transaction};

/// Inserts one row; `seen` rows get `seen_at = at`. A row for a task that
/// no longer exists is skipped (it may be deleted while its notice waits).
// One column per argument; a params struct would just repeat the row.
#[allow(clippy::too_many_arguments)]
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
         SELECT ?1,?2,?3,?4,?5,?6,?7 \
         WHERE ?1 IS NULL OR EXISTS (SELECT 1 FROM tasks WHERE id = ?1)",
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

/// Newest first. A row whose kind or level doesn't parse is skipped with a
/// warning, so one bad row never hides the list.
pub fn list(tx: &Transaction, limit: usize) -> Result<Vec<NotificationRecord>> {
    let mut stmt = tx.prepare(
        "SELECT id, task_id, kind, level, title, body, created_at, seen_at \
         FROM notifications ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        Ok((|| -> Result<Option<NotificationRecord>> {
            let id: i64 = r.get(0)?;
            let kind: String = r.get(2)?;
            let level: String = r.get(3)?;
            let (Some(kind), Some(level)) = (NotifyKind::parse(&kind), Level::parse(&level)) else {
                eprintln!("notifications: skipping row {id} with kind {kind:?}, level {level:?}");
                return Ok(None);
            };
            Ok(Some(NotificationRecord {
                id,
                task_id: r.get(1)?,
                kind,
                level,
                title: r.get(4)?,
                body: r.get(5)?,
                created_at: parse_ts(&r.get::<_, String>(6)?)?,
                seen: r.get::<_, Option<String>>(7)?.is_some(),
            }))
        })())
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.extend(row??);
    }
    Ok(out)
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
