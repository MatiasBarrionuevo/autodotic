//! Persistence for per-task git workspaces.

use super::tasks::{opt_ts, parse_ts, ts};
use crate::error::{Error, Result};
use crate::projects::TaskWorkspace;
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction};

const COLS: &str = "id, task_id, project_id, repo_path, path, base_ref, setup_ok, created_at, \
     removed_at, keep_reason, branch";

fn row_to_workspace(r: &Row) -> Result<TaskWorkspace> {
    Ok(TaskWorkspace {
        id: r.get(0)?,
        task_id: r.get(1)?,
        project_id: r.get(2)?,
        repo_path: r.get(3)?,
        path: r.get(4)?,
        base_ref: r.get(5)?,
        setup_ok: r.get(6)?,
        created_at: parse_ts(&r.get::<_, String>(7)?)?,
        removed_at: opt_ts(r.get(8)?)?,
        keep_reason: r.get(9)?,
        branch: r.get(10)?,
    })
}

/// Inserts the workspace (ignoring `w.id`) and returns the assigned id.
pub fn insert_workspace(tx: &Transaction, w: &TaskWorkspace) -> Result<i64> {
    tx.execute(
        "INSERT INTO task_workspaces (task_id, project_id, repo_path, path, base_ref, setup_ok, \
         created_at, removed_at, keep_reason, branch) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            w.task_id,
            w.project_id,
            w.repo_path,
            w.path,
            w.base_ref,
            w.setup_ok,
            ts(&w.created_at),
            w.removed_at.as_ref().map(ts),
            w.keep_reason,
            w.branch,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn get_workspace(tx: &Transaction, id: i64) -> Result<Option<TaskWorkspace>> {
    let sql = format!("SELECT {COLS} FROM task_workspaces WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_workspace(r)))
        .optional()?
        .transpose()
}

/// The live (not removed) workspace of a task for a repo, if any.
pub fn live_workspace(
    tx: &Transaction,
    task_id: i64,
    repo_path: &str,
) -> Result<Option<TaskWorkspace>> {
    let sql = format!(
        "SELECT {COLS} FROM task_workspaces \
         WHERE task_id = ?1 AND repo_path = ?2 AND removed_at IS NULL"
    );
    tx.query_row(&sql, params![task_id, repo_path], |r| {
        Ok(row_to_workspace(r))
    })
    .optional()?
    .transpose()
}

/// The task's first live (not removed) workspace in any repo, if any.
pub fn live_workspace_for_task(tx: &Transaction, task_id: i64) -> Result<Option<TaskWorkspace>> {
    let sql = format!(
        "SELECT {COLS} FROM task_workspaces WHERE task_id = ?1 AND removed_at IS NULL \
         ORDER BY id LIMIT 1"
    );
    tx.query_row(&sql, [task_id], |r| Ok(row_to_workspace(r)))
        .optional()?
        .transpose()
}

pub fn live_workspaces_for_task(tx: &Transaction, task_id: i64) -> Result<Vec<TaskWorkspace>> {
    let sql = format!(
        "SELECT {COLS} FROM task_workspaces WHERE task_id = ?1 AND removed_at IS NULL ORDER BY id"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([task_id], |r| Ok(row_to_workspace(r)))?;
    rows.map(|r| r?).collect()
}

pub fn live_workspaces_for_project(
    tx: &Transaction,
    project_id: i64,
) -> Result<Vec<TaskWorkspace>> {
    let sql = format!(
        "SELECT {COLS} FROM task_workspaces WHERE project_id = ?1 AND removed_at IS NULL ORDER BY id"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([project_id], |r| Ok(row_to_workspace(r)))?;
    rows.map(|r| r?).collect()
}

fn expect_one(n: usize) -> Result<()> {
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn set_setup_ok(tx: &Transaction, id: i64, ok: bool) -> Result<()> {
    expect_one(tx.execute(
        "UPDATE task_workspaces SET setup_ok=?2 WHERE id=?1",
        params![id, ok],
    )?)
}

/// Whether any workspace row of the task, removed or not, was made on `branch`.
pub fn task_had_branch(tx: &Transaction, task_id: i64, branch: &str) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM task_workspaces WHERE task_id = ?1 AND branch = ?2 LIMIT 1",
            params![task_id, branch],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Whether a workspace of another task, removed or not, was made on `branch`
/// (that task may be reopened and hand it off again).
/// Case-insensitive: branches that differ only in case are the same branch.
pub fn branch_recorded_for_other(tx: &Transaction, branch: &str, task_id: i64) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM task_workspaces WHERE branch = ?1 COLLATE NOCASE AND task_id <> ?2 LIMIT 1",
            params![branch, task_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Whether a workspace of this task (removed ones included) was made on
/// exactly this branch, so the ref exists in git.
pub fn branch_recorded_for_task(tx: &Transaction, branch: &str, task_id: i64) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM task_workspaces WHERE branch = ?1 AND task_id = ?2 LIMIT 1",
            params![branch, task_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub fn set_keep_reason(tx: &Transaction, id: i64, reason: Option<&str>) -> Result<()> {
    expect_one(tx.execute(
        "UPDATE task_workspaces SET keep_reason=?2 WHERE id=?1",
        params![id, reason],
    )?)
}

pub fn mark_removed(tx: &Transaction, id: i64, now: DateTime<Utc>) -> Result<()> {
    expect_one(tx.execute(
        "UPDATE task_workspaces SET removed_at=?2 WHERE id=?1",
        params![id, ts(&now)],
    )?)
}

/// Live workspaces nobody asked to keep, whose task is done or cancelled and
/// has no launch run still going.
const CANDIDATE: &str = "w.removed_at IS NULL AND w.keep_reason IS NULL \
     AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = w.task_id \
                 AND t.status IN ('done','cancelled')) \
     AND NOT EXISTS (SELECT 1 FROM launch_runs r \
                     WHERE r.task_id = w.task_id AND r.ended_at IS NULL)";

pub fn cleanup_candidates(tx: &Transaction) -> Result<Vec<TaskWorkspace>> {
    let sql = format!("SELECT {COLS} FROM task_workspaces w WHERE {CANDIDATE} ORDER BY w.id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok(row_to_workspace(r)))?;
    rows.map(|r| r?).collect()
}

/// Whether this workspace is (still) a cleanup candidate.
pub fn is_cleanup_candidate(tx: &Transaction, id: i64) -> Result<bool> {
    let sql =
        format!("SELECT EXISTS (SELECT 1 FROM task_workspaces w WHERE w.id = ?1 AND {CANDIDATE})");
    Ok(tx.query_row(&sql, [id], |r| r.get(0))?)
}

pub fn set_run_workspace(tx: &Transaction, run_id: i64, workspace_id: i64) -> Result<()> {
    expect_one(tx.execute(
        "UPDATE launch_runs SET workspace_id=?2 WHERE id=?1",
        params![run_id, workspace_id],
    )?)
}
