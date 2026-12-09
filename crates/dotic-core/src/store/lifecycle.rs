//! Persistence for blockers, tracked pull requests and lifecycle notices.

use super::tasks::{actor_str, opt_ts, parse_actor, parse_ts, ts};
use crate::error::{Error, Result};
use crate::lifecycle::{Blocker, BlockerKind, LifecycleNotice, PrState, PullRequest};
use crate::notify::NotifyKind;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction};

fn kind_str(k: BlockerKind) -> &'static str {
    match k {
        BlockerKind::Task => "task",
        BlockerKind::Pr => "pr",
    }
}

fn parse_kind(s: &str) -> Result<BlockerKind> {
    Ok(match s {
        "task" => BlockerKind::Task,
        "pr" => BlockerKind::Pr,
        _ => return Err(Error::Invalid(format!("bad blocker kind {s:?}"))),
    })
}

fn pr_state_str(s: PrState) -> &'static str {
    match s {
        PrState::Unknown => "unknown",
        PrState::Open => "open",
        PrState::Merged => "merged",
        PrState::Closed => "closed",
    }
}

fn parse_pr_state(s: &str) -> Result<PrState> {
    Ok(match s {
        "unknown" => PrState::Unknown,
        "open" => PrState::Open,
        "merged" => PrState::Merged,
        "closed" => PrState::Closed,
        _ => return Err(Error::Invalid(format!("bad PR state {s:?}"))),
    })
}

const BLOCKER_COLS: &str = "id, task_id, kind, blocker_task_id, pr_url, added_by, added_at";

fn row_to_blocker(r: &Row) -> Result<Blocker> {
    Ok(Blocker {
        id: r.get(0)?,
        task_id: r.get(1)?,
        kind: parse_kind(&r.get::<_, String>(2)?)?,
        blocker_task_id: r.get(3)?,
        pr_url: r.get(4)?,
        added_by: parse_actor(&r.get::<_, String>(5)?)?,
        added_at: parse_ts(&r.get::<_, String>(6)?)?,
    })
}

/// Inserts the blocker (ignoring `b.id`) and returns the assigned id.
pub fn insert_blocker(tx: &Transaction, b: &Blocker) -> Result<i64> {
    tx.execute(
        "INSERT INTO task_blockers (task_id, kind, blocker_task_id, pr_url, added_by, added_at) \
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            b.task_id,
            kind_str(b.kind),
            b.blocker_task_id,
            b.pr_url,
            actor_str(&b.added_by),
            ts(&b.added_at),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn delete_blocker(tx: &Transaction, id: i64) -> Result<()> {
    if tx.execute("DELETE FROM task_blockers WHERE id = ?1", [id])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn list_blockers(tx: &Transaction, task_id: i64) -> Result<Vec<Blocker>> {
    let sql = format!("SELECT {BLOCKER_COLS} FROM task_blockers WHERE task_id = ?1 ORDER BY id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([task_id], |r| Ok(row_to_blocker(r)))?;
    rows.map(|r| r?).collect()
}

/// Ids of tasks that list `blocker_task_id` as a blocker.
pub fn tasks_blocked_by_task(tx: &Transaction, blocker_task_id: i64) -> Result<Vec<i64>> {
    let mut stmt = tx
        .prepare("SELECT task_id FROM task_blockers WHERE blocker_task_id = ?1 ORDER BY task_id")?;
    let rows = stmt.query_map([blocker_task_id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Ids of tasks that list the (canonical) PR URL as a blocker.
pub fn tasks_blocked_by_pr(tx: &Transaction, pr_url: &str) -> Result<Vec<i64>> {
    let mut stmt =
        tx.prepare("SELECT task_id FROM task_blockers WHERE pr_url = ?1 ORDER BY task_id")?;
    let rows = stmt.query_map([pr_url], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn row_to_pr(r: &Row) -> Result<PullRequest> {
    Ok(PullRequest {
        pr_url: r.get(0)?,
        state: parse_pr_state(&r.get::<_, String>(1)?)?,
        is_draft: r.get(2)?,
        merged_at: opt_ts(r.get(3)?)?,
        last_checked_at: opt_ts(r.get(4)?)?,
        last_error: r.get(5)?,
        error_notified: r.get(6)?,
    })
}

/// Inserts or replaces the row for `pr.pr_url`.
pub fn upsert_pr(tx: &Transaction, pr: &PullRequest) -> Result<()> {
    tx.execute(
        "INSERT INTO pull_requests (pr_url, state, is_draft, merged_at, last_checked_at, \
         last_error, error_notified) VALUES (?1,?2,?3,?4,?5,?6,?7) \
         ON CONFLICT(pr_url) DO UPDATE SET state=excluded.state, is_draft=excluded.is_draft, \
         merged_at=excluded.merged_at, last_checked_at=excluded.last_checked_at, \
         last_error=excluded.last_error, error_notified=excluded.error_notified",
        params![
            pr.pr_url,
            pr_state_str(pr.state),
            pr.is_draft,
            pr.merged_at.as_ref().map(ts),
            pr.last_checked_at.as_ref().map(ts),
            pr.last_error,
            pr.error_notified,
        ],
    )?;
    Ok(())
}

pub fn get_pr(tx: &Transaction, pr_url: &str) -> Result<Option<PullRequest>> {
    tx.query_row(
        "SELECT pr_url, state, is_draft, merged_at, last_checked_at, last_error, error_notified \
         FROM pull_requests WHERE pr_url = ?1",
        [pr_url],
        |r| Ok(row_to_pr(r)),
    )
    .optional()?
    .transpose()
}

/// Inserts an `Unknown` row when none exists; an existing row is left alone.
pub fn ensure_pr(tx: &Transaction, pr_url: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO pull_requests (pr_url, state) VALUES (?1, 'unknown')",
        [pr_url],
    )?;
    Ok(())
}

/// PRs that a non-terminal task links (`pr_url`) or lists as a blocker.
pub fn referenced_prs(tx: &Transaction) -> Result<Vec<PullRequest>> {
    let mut stmt = tx.prepare(
        "SELECT pr_url, state, is_draft, merged_at, last_checked_at, last_error, error_notified \
         FROM pull_requests WHERE pr_url IN ( \
           SELECT pr_url FROM tasks WHERE pr_url IS NOT NULL \
             AND status NOT IN ('done', 'cancelled') \
           UNION \
           SELECT b.pr_url FROM task_blockers b JOIN tasks t ON t.id = b.task_id \
             WHERE b.pr_url IS NOT NULL AND t.status NOT IN ('done', 'cancelled')) \
         ORDER BY pr_url",
    )?;
    let rows = stmt.query_map([], |r| Ok(row_to_pr(r)))?;
    rows.map(|r| r?).collect()
}

/// Ids of tasks whose `pr_url` is the (canonical) URL.
pub fn tasks_linking_pr(tx: &Transaction, pr_url: &str) -> Result<Vec<i64>> {
    let mut stmt = tx.prepare("SELECT id FROM tasks WHERE pr_url = ?1 ORDER BY id")?;
    let rows = stmt.query_map([pr_url], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn push_notice(
    tx: &Transaction,
    task_id: i64,
    kind: NotifyKind,
    body: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO lifecycle_notices (task_id, kind, body, created_at) VALUES (?1,?2,?3,?4)",
        params![task_id, kind.key(), body, ts(&now)],
    )?;
    Ok(())
}

/// Returns all queued notices, oldest first, and deletes them.
pub fn take_notices(tx: &Transaction) -> Result<Vec<LifecycleNotice>> {
    let mut stmt = tx
        .prepare("SELECT id, task_id, kind, body, created_at FROM lifecycle_notices ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok((|| -> Result<LifecycleNotice> {
            Ok(LifecycleNotice {
                id: r.get(0)?,
                task_id: r.get(1)?,
                // An unknown kind (never written by this app) still gets delivered.
                kind: NotifyKind::parse(&r.get::<_, String>(2)?).unwrap_or(NotifyKind::PrNeedsLook),
                body: r.get(3)?,
                created_at: parse_ts(&r.get::<_, String>(4)?)?,
            })
        })())
    })?;
    let out: Vec<LifecycleNotice> = rows.map(|r| r?).collect::<Result<_>>()?;
    drop(stmt);
    tx.execute("DELETE FROM lifecycle_notices", [])?;
    Ok(out)
}
