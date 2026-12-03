//! Persistence for checks and their run history. The store layer never
//! changes approval state on its own; that is the service's job.

use super::tasks::{actor_str, json_err, opt_ts, parse_actor, parse_ts, ts};
use crate::checks::{ApprovalState, Check, CheckRole, CheckRun, StopReason};
use crate::error::{Error, Result};
use rusqlite::{params, OptionalExtension, Row, Transaction};

fn approval_str(a: ApprovalState) -> &'static str {
    match a {
        ApprovalState::Pending => "pending",
        ApprovalState::Approved => "approved",
        ApprovalState::Rejected => "rejected",
    }
}

fn stop_str(s: StopReason) -> &'static str {
    match s {
        StopReason::HandedOff => "handed_off",
        StopReason::Cancelled => "cancelled",
    }
}

fn parse_stop(s: &str) -> Result<StopReason> {
    Ok(match s {
        "handed_off" => StopReason::HandedOff,
        "cancelled" => StopReason::Cancelled,
        _ => return Err(Error::Invalid(format!("bad stop reason {s:?}"))),
    })
}

fn role_str(r: CheckRole) -> &'static str {
    match r {
        CheckRole::Ready => "ready",
        CheckRole::Done => "done",
    }
}

fn parse_role(s: &str) -> Result<CheckRole> {
    Ok(match s {
        "ready" => CheckRole::Ready,
        "done" => CheckRole::Done,
        _ => return Err(Error::Invalid(format!("bad check role {s:?}"))),
    })
}

fn parse_approval(s: &str) -> Result<ApprovalState> {
    Ok(match s {
        "pending" => ApprovalState::Pending,
        "approved" => ApprovalState::Approved,
        "rejected" => ApprovalState::Rejected,
        _ => return Err(Error::Invalid(format!("bad approval state {s:?}"))),
    })
}

const CHECK_COLS: &str =
    "id, task_id, def, approval, approved_hash, approved_at, proposed_by, paused, last_match, next_run_at, stopped_reason, run_requested, role";

fn row_to_check(r: &Row) -> Result<Check> {
    Ok(Check {
        id: r.get(0)?,
        task_id: r.get(1)?,
        role: parse_role(&r.get::<_, String>(12)?)?,
        def: serde_json::from_str(&r.get::<_, String>(2)?).map_err(json_err)?,
        approval: parse_approval(&r.get::<_, String>(3)?)?,
        approved_hash: r.get(4)?,
        approved_at: opt_ts(r.get(5)?)?,
        proposed_by: parse_actor(&r.get::<_, String>(6)?)?,
        paused: r.get(7)?,
        last_match: r.get(8)?,
        next_run_at: opt_ts(r.get(9)?)?,
        stopped_reason: r
            .get::<_, Option<String>>(10)?
            .as_deref()
            .map(parse_stop)
            .transpose()?,
        run_requested: r.get(11)?,
    })
}

/// Inserts the check (ignoring `c.id`) and returns the assigned id.
pub fn insert_check(tx: &Transaction, c: &Check) -> Result<i64> {
    tx.execute(
        "INSERT INTO checks (task_id, def, approval, approved_hash, approved_at, proposed_by, \
         paused, last_match, next_run_at, stopped_reason, run_requested, role) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![
            c.task_id,
            serde_json::to_string(&c.def).map_err(json_err)?,
            approval_str(c.approval),
            c.approved_hash,
            c.approved_at.as_ref().map(ts),
            actor_str(&c.proposed_by),
            c.paused,
            c.last_match,
            c.next_run_at.as_ref().map(ts),
            c.stopped_reason.map(stop_str),
            c.run_requested,
            role_str(c.role),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Writes every mutable column as given; does not touch approval on its own.
pub fn update_check(tx: &Transaction, c: &Check) -> Result<()> {
    let n = tx.execute(
        "UPDATE checks SET def=?2, approval=?3, approved_hash=?4, approved_at=?5, proposed_by=?6, \
         paused=?7, last_match=?8, next_run_at=?9, stopped_reason=?10, run_requested=?11, role=?12 WHERE id=?1",
        params![
            c.id,
            serde_json::to_string(&c.def).map_err(json_err)?,
            approval_str(c.approval),
            c.approved_hash,
            c.approved_at.as_ref().map(ts),
            actor_str(&c.proposed_by),
            c.paused,
            c.last_match,
            c.next_run_at.as_ref().map(ts),
            c.stopped_reason.map(stop_str),
            c.run_requested,
            role_str(c.role),
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn get_check(tx: &Transaction, id: i64) -> Result<Option<Check>> {
    let sql = format!("SELECT {CHECK_COLS} FROM checks WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_check(r)))
        .optional()?
        .transpose()
}

pub fn get_check_for_task(
    tx: &Transaction,
    task_id: i64,
    role: CheckRole,
) -> Result<Option<Check>> {
    let sql = format!("SELECT {CHECK_COLS} FROM checks WHERE task_id = ?1 AND role = ?2");
    tx.query_row(&sql, params![task_id, role_str(role)], |r| {
        Ok(row_to_check(r))
    })
    .optional()?
    .transpose()
}

/// Every check of the task, ready before done.
pub fn get_checks_for_task(tx: &Transaction, task_id: i64) -> Result<Vec<Check>> {
    let sql =
        format!("SELECT {CHECK_COLS} FROM checks WHERE task_id = ?1 ORDER BY role = 'done', id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([task_id], |r| Ok(row_to_check(r)))?;
    rows.map(|r| r?).collect()
}

/// Every check of `role`, oldest first.
pub fn list_by_role(tx: &Transaction, role: CheckRole) -> Result<Vec<Check>> {
    let sql = format!("SELECT {CHECK_COLS} FROM checks WHERE role = ?1 ORDER BY id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([role_str(role)], |r| Ok(row_to_check(r)))?;
    rows.map(|r| r?).collect()
}

/// Deletes the check; its runs go with it (`ON DELETE CASCADE`).
pub fn delete_check(tx: &Transaction, id: i64) -> Result<()> {
    if tx.execute("DELETE FROM checks WHERE id = ?1", [id])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// Ids of tasks that have a check, whatever its state.
pub fn task_ids_with_checks(tx: &Transaction) -> Result<std::collections::HashSet<i64>> {
    let mut stmt = tx.prepare("SELECT task_id FROM checks")?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn list_pending(tx: &Transaction) -> Result<Vec<Check>> {
    let sql = format!("SELECT {CHECK_COLS} FROM checks WHERE approval = 'pending' ORDER BY id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok(row_to_check(r)))?;
    rows.map(|r| r?).collect()
}

/// Inserts the run (ignoring `run.id`) and returns the assigned id.
pub fn insert_run(tx: &Transaction, run: &CheckRun) -> Result<i64> {
    tx.execute(
        "INSERT INTO check_runs (check_id, started_at, ended_at, output, matched, notified) \
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            run.check_id,
            ts(&run.started_at),
            ts(&run.ended_at),
            serde_json::to_string(&run.output).map_err(json_err)?,
            run.matched,
            run.notified,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Most recent runs first.
pub fn list_runs(tx: &Transaction, check_id: i64, limit: usize) -> Result<Vec<CheckRun>> {
    let mut stmt = tx.prepare(
        "SELECT id, check_id, started_at, ended_at, output, matched, notified FROM check_runs \
         WHERE check_id = ?1 ORDER BY id DESC LIMIT ?2",
    )?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![check_id, limit], |r| {
        Ok((|| -> Result<CheckRun> {
            Ok(CheckRun {
                id: r.get(0)?,
                check_id: r.get(1)?,
                started_at: parse_ts(&r.get::<_, String>(2)?)?,
                ended_at: parse_ts(&r.get::<_, String>(3)?)?,
                output: serde_json::from_str(&r.get::<_, String>(4)?).map_err(json_err)?,
                matched: r.get(5)?,
                notified: r.get(6)?,
            })
        })())
    })?;
    rows.map(|r| r?).collect()
}

/// Checks that have a next run scheduled (due-ness is decided by the caller).
pub fn list_scheduled(tx: &Transaction) -> Result<Vec<Check>> {
    let sql = format!(
        "SELECT {CHECK_COLS} FROM checks WHERE next_run_at IS NOT NULL ORDER BY next_run_at, id"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok(row_to_check(r)))?;
    rows.map(|r| r?).collect()
}

/// Highest check run id so far (0 when empty).
pub fn max_run_id(tx: &Transaction) -> Result<i64> {
    let sql = "SELECT COALESCE(MAX(id), 0) FROM check_runs";
    let max = tx.query_row(sql, [], |r| r.get(0))?;
    Ok(max)
}

/// Pending checks not yet announced for their current definition. Records the
/// announced hash in the same transaction so each proposal notifies once.
pub fn take_pending_unnotified(tx: &Transaction) -> Result<Vec<Check>> {
    let pending = list_pending(tx)?;
    let mut out = Vec::new();
    for c in pending {
        let hash = c.current_hash();
        let announced: Option<String> = tx.query_row(
            "SELECT pending_notified_hash FROM checks WHERE id = ?1",
            [c.id],
            |r| r.get(0),
        )?;
        if announced.as_deref() != Some(hash.as_str()) {
            tx.execute(
                "UPDATE checks SET pending_notified_hash = ?1 WHERE id = ?2",
                rusqlite::params![hash, c.id],
            )?;
            out.push(c);
        }
    }
    Ok(out)
}
