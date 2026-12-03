//! Persistence for projects.

use super::tasks::{json_err, parse_ts, ts};
use crate::error::{Error, Result};
use crate::projects::Project;
use rusqlite::{params, OptionalExtension, Row, Transaction};

const COLS: &str = "id, name, repo_path, base_branch, extra_dirs, setup_command, \
     setup_timeout_secs, default_launcher_id, created_at, updated_at, review_agent_work";

fn row_to_project(r: &Row) -> Result<Project> {
    let timeout: i64 = r.get(6)?;
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        repo_path: r.get(2)?,
        base_branch: r.get(3)?,
        extra_dirs: serde_json::from_str(&r.get::<_, String>(4)?).map_err(json_err)?,
        setup_command: r.get(5)?,
        setup_timeout_secs: u64::try_from(timeout)
            .map_err(|_| Error::Invalid(format!("bad setup timeout {timeout}")))?,
        default_launcher_id: r.get(7)?,
        created_at: parse_ts(&r.get::<_, String>(8)?)?,
        updated_at: parse_ts(&r.get::<_, String>(9)?)?,
        review_agent_work: r.get(10)?,
    })
}

fn timeout_i64(secs: u64) -> Result<i64> {
    i64::try_from(secs).map_err(|_| Error::Invalid("setup timeout too large".into()))
}

/// Inserts the project (ignoring `p.id`) and returns the assigned id.
pub fn insert_project(tx: &Transaction, p: &Project) -> Result<i64> {
    tx.execute(
        "INSERT INTO projects (name, repo_path, base_branch, extra_dirs, setup_command, \
         setup_timeout_secs, default_launcher_id, created_at, updated_at, review_agent_work) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            p.name,
            p.repo_path,
            p.base_branch,
            serde_json::to_string(&p.extra_dirs).map_err(json_err)?,
            p.setup_command,
            timeout_i64(p.setup_timeout_secs)?,
            p.default_launcher_id,
            ts(&p.created_at),
            ts(&p.updated_at),
            p.review_agent_work,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Writes every mutable column; `created_at` is immutable.
pub fn update_project(tx: &Transaction, p: &Project) -> Result<()> {
    let n = tx.execute(
        "UPDATE projects SET name=?2, repo_path=?3, base_branch=?4, extra_dirs=?5, \
         setup_command=?6, setup_timeout_secs=?7, default_launcher_id=?8, updated_at=?9, \
         review_agent_work=?10 WHERE id=?1",
        params![
            p.id,
            p.name,
            p.repo_path,
            p.base_branch,
            serde_json::to_string(&p.extra_dirs).map_err(json_err)?,
            p.setup_command,
            timeout_i64(p.setup_timeout_secs)?,
            p.default_launcher_id,
            ts(&p.updated_at),
            p.review_agent_work,
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn delete_project(tx: &Transaction, id: i64) -> Result<()> {
    if tx.execute("DELETE FROM projects WHERE id = ?1", [id])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn get_project(tx: &Transaction, id: i64) -> Result<Option<Project>> {
    let sql = format!("SELECT {COLS} FROM projects WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_project(r)))
        .optional()?
        .transpose()
}

pub fn get_project_by_name(tx: &Transaction, name: &str) -> Result<Option<Project>> {
    let sql = format!("SELECT {COLS} FROM projects WHERE name = ?1");
    tx.query_row(&sql, [name], |r| Ok(row_to_project(r)))
        .optional()?
        .transpose()
}

pub fn list_projects(tx: &Transaction) -> Result<Vec<Project>> {
    let sql = format!("SELECT {COLS} FROM projects ORDER BY name COLLATE NOCASE, id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok(row_to_project(r)))?;
    rows.map(|r| r?).collect()
}

/// Rewrites `project` and `handoff_project` from `old` to `new` on every task
/// and returns the ids of the tasks that changed (ascending).
pub fn rename_task_projects(tx: &Transaction, old: &str, new: &str) -> Result<Vec<i64>> {
    let ids: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM tasks WHERE project = ?1 OR handoff_project = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([old], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    tx.execute(
        "UPDATE tasks SET project = ?2 WHERE project = ?1",
        [old, new],
    )?;
    tx.execute(
        "UPDATE tasks SET handoff_project = ?2 WHERE handoff_project = ?1",
        [old, new],
    )?;
    Ok(ids)
}
