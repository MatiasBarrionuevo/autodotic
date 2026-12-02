//! Persistence for launchers and their launch runs.

use super::tasks::{json_err, opt_ts, parse_ts, ts};
use crate::checks::RunOutput;
use crate::error::{Error, Result};
use crate::launchers::{LaunchRun, LaunchTrigger, Launcher};
use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension, Row, Transaction};

const LAUNCHER_COLS: &str =
    "id, name, command, working_dir, timeout_secs, is_default, enabled, project_id, needs_repo, \
     created_at, updated_at";

fn row_to_launcher(r: &Row) -> Result<Launcher> {
    let timeout: i64 = r.get(4)?;
    Ok(Launcher {
        id: r.get(0)?,
        name: r.get(1)?,
        command: r.get(2)?,
        working_dir: r.get(3)?,
        timeout_secs: u64::try_from(timeout)
            .map_err(|_| Error::Invalid(format!("bad launcher timeout {timeout}")))?,
        is_default: r.get(5)?,
        enabled: r.get(6)?,
        project_id: r.get(7)?,
        needs_repo: r.get(8)?,
        created_at: parse_ts(&r.get::<_, String>(9)?)?,
        updated_at: parse_ts(&r.get::<_, String>(10)?)?,
    })
}

fn timeout_i64(secs: u64) -> Result<i64> {
    i64::try_from(secs).map_err(|_| Error::Invalid("launcher timeout too large".into()))
}

/// Inserts the launcher (ignoring `l.id`) and returns the assigned id.
pub fn insert_launcher(tx: &Transaction, l: &Launcher) -> Result<i64> {
    tx.execute(
        "INSERT INTO launchers (name, command, working_dir, timeout_secs, is_default, enabled, \
         project_id, needs_repo, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            l.name,
            l.command,
            l.working_dir,
            timeout_i64(l.timeout_secs)?,
            l.is_default,
            l.enabled,
            l.project_id,
            l.needs_repo,
            ts(&l.created_at),
            ts(&l.updated_at),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Writes every mutable column; `created_at` is immutable.
pub fn update_launcher(tx: &Transaction, l: &Launcher) -> Result<()> {
    let n = tx.execute(
        "UPDATE launchers SET name=?2, command=?3, working_dir=?4, timeout_secs=?5, \
         is_default=?6, enabled=?7, project_id=?8, needs_repo=?9, updated_at=?10 WHERE id=?1",
        params![
            l.id,
            l.name,
            l.command,
            l.working_dir,
            timeout_i64(l.timeout_secs)?,
            l.is_default,
            l.enabled,
            l.project_id,
            l.needs_repo,
            ts(&l.updated_at),
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn delete_launcher(tx: &Transaction, id: i64) -> Result<()> {
    if tx.execute("DELETE FROM launchers WHERE id = ?1", [id])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn get_launcher(tx: &Transaction, id: i64) -> Result<Option<Launcher>> {
    let sql = format!("SELECT {LAUNCHER_COLS} FROM launchers WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_launcher(r)))
        .optional()?
        .transpose()
}

pub fn get_launcher_by_name(tx: &Transaction, name: &str) -> Result<Option<Launcher>> {
    let sql = format!("SELECT {LAUNCHER_COLS} FROM launchers WHERE name = ?1");
    tx.query_row(&sql, [name], |r| Ok(row_to_launcher(r)))
        .optional()?
        .transpose()
}

pub fn list_launchers(tx: &Transaction) -> Result<Vec<Launcher>> {
    let sql = format!("SELECT {LAUNCHER_COLS} FROM launchers ORDER BY id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok(row_to_launcher(r)))?;
    rows.map(|r| r?).collect()
}

fn trigger_str(t: LaunchTrigger) -> &'static str {
    match t {
        LaunchTrigger::Manual => "manual",
        LaunchTrigger::Time => "time",
        LaunchTrigger::CheckMatch => "check_match",
    }
}

fn parse_trigger(s: &str) -> Result<LaunchTrigger> {
    Ok(match s {
        "manual" => LaunchTrigger::Manual,
        "time" => LaunchTrigger::Time,
        "check_match" => LaunchTrigger::CheckMatch,
        _ => return Err(Error::Invalid(format!("bad launch trigger {s:?}"))),
    })
}

const RUN_COLS: &str = "id, task_id, launcher_id, launcher_name, command, trigger, started_at, \
     ended_at, output, interrupted, session_id, workspace_id";

fn row_to_run(r: &Row) -> Result<LaunchRun> {
    let output: Option<String> = r.get(8)?;
    Ok(LaunchRun {
        id: r.get(0)?,
        task_id: r.get(1)?,
        launcher_id: r.get(2)?,
        launcher_name: r.get(3)?,
        command: r.get(4)?,
        trigger: parse_trigger(&r.get::<_, String>(5)?)?,
        started_at: parse_ts(&r.get::<_, String>(6)?)?,
        ended_at: opt_ts(r.get(7)?)?,
        output: output
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(json_err)?,
        interrupted: r.get(9)?,
        session_id: r.get(10)?,
        workspace_id: r.get(11)?,
    })
}

/// Inserts the run (ignoring `run.id`) and returns the assigned id.
pub fn insert_launch_run(tx: &Transaction, run: &LaunchRun) -> Result<i64> {
    tx.execute(
        "INSERT INTO launch_runs (task_id, launcher_id, launcher_name, command, trigger, \
         started_at, ended_at, output, interrupted, session_id, workspace_id) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            run.task_id,
            run.launcher_id,
            run.launcher_name,
            run.command,
            trigger_str(run.trigger),
            ts(&run.started_at),
            run.ended_at.as_ref().map(ts),
            run.output
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(json_err)?,
            run.interrupted,
            run.session_id,
            run.workspace_id,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Rewrites the command stored on a run (it needs the run's id to expand).
pub fn set_launch_run_command(tx: &Transaction, id: i64, command: &str) -> Result<()> {
    let n = tx.execute(
        "UPDATE launch_runs SET command=?2 WHERE id=?1",
        params![id, command],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// How many launch runs have ended (the UI refreshes when one does).
pub fn finished_run_count(tx: &Transaction) -> Result<i64> {
    let sql = "SELECT COUNT(*) FROM launch_runs WHERE ended_at IS NOT NULL";
    Ok(tx.query_row(sql, [], |r| r.get(0))?)
}

pub fn finish_launch_run(
    tx: &Transaction,
    id: i64,
    ended_at: DateTime<Utc>,
    output: &RunOutput,
    interrupted: bool,
) -> Result<()> {
    let n = tx.execute(
        "UPDATE launch_runs SET ended_at=?2, output=?3, interrupted=?4 WHERE id=?1",
        params![
            id,
            ts(&ended_at),
            serde_json::to_string(output).map_err(json_err)?,
            interrupted,
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Forgets the run's session id (its launcher never started).
pub fn clear_run_session(tx: &Transaction, id: i64) -> Result<()> {
    tx.execute("UPDATE launch_runs SET session_id=NULL WHERE id=?1", [id])?;
    Ok(())
}

pub fn get_launch_run(tx: &Transaction, id: i64) -> Result<Option<LaunchRun>> {
    let sql = format!("SELECT {RUN_COLS} FROM launch_runs WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_run(r)))
        .optional()?
        .transpose()
}

/// Most recent runs first.
pub fn list_launch_runs(tx: &Transaction, task_id: i64, limit: usize) -> Result<Vec<LaunchRun>> {
    let sql =
        format!("SELECT {RUN_COLS} FROM launch_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2");
    let mut stmt = tx.prepare(&sql)?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![task_id, limit], |r| Ok(row_to_run(r)))?;
    rows.map(|r| r?).collect()
}

/// Most recent runs of one launcher first.
pub fn list_launch_runs_for_launcher(
    tx: &Transaction,
    launcher_id: i64,
    limit: usize,
) -> Result<Vec<LaunchRun>> {
    let sql = format!(
        "SELECT {RUN_COLS} FROM launch_runs WHERE launcher_id = ?1 ORDER BY id DESC LIMIT ?2"
    );
    let mut stmt = tx.prepare(&sql)?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![launcher_id, limit], |r| Ok(row_to_run(r)))?;
    rows.map(|r| r?).collect()
}

/// True when the task has a launch run that hasn't ended.
pub fn has_unfinished_launch(tx: &Transaction, task_id: i64) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM launch_runs WHERE task_id = ?1 AND ended_at IS NULL)",
        [task_id],
        |r| r.get(0),
    )?)
}

/// Marks every run that never finished as interrupted (ended at `now`) and
/// returns them in their updated state; a second call returns nothing.
pub fn mark_unfinished_interrupted(tx: &Transaction, now: DateTime<Utc>) -> Result<Vec<LaunchRun>> {
    let ids: Vec<i64> = {
        let mut stmt =
            tx.prepare("SELECT id FROM launch_runs WHERE ended_at IS NULL ORDER BY id")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        tx.execute(
            "UPDATE launch_runs SET ended_at=?2, interrupted=1 WHERE id=?1",
            params![id, ts(&now)],
        )?;
        let sql = format!("SELECT {RUN_COLS} FROM launch_runs WHERE id = ?1");
        out.push(tx.query_row(&sql, [id], |r| Ok(row_to_run(r)))??);
    }
    Ok(out)
}
