//! Persistence for edit proposals. The store layer applies no merge or
//! staleness rules; that is the service's job.

use super::tasks::{json_err, opt_ts, parse_ts, ts};
use crate::error::{Error, Result};
use crate::proposals::{Proposal, ProposalState};
use rusqlite::{params, OptionalExtension, Row, Transaction};

fn state_str(s: ProposalState) -> &'static str {
    match s {
        ProposalState::Open => "open",
        ProposalState::Approved => "approved",
        ProposalState::Rejected => "rejected",
        ProposalState::Withdrawn => "withdrawn",
    }
}

fn parse_state(s: &str) -> Result<ProposalState> {
    Ok(match s {
        "open" => ProposalState::Open,
        "approved" => ProposalState::Approved,
        "rejected" => ProposalState::Rejected,
        "withdrawn" => ProposalState::Withdrawn,
        _ => return Err(Error::Invalid(format!("bad proposal state {s:?}"))),
    })
}

const COLS: &str = "id, task_id, agent, changes, base_snapshot, notified, version, state, reason, \
                    created_at, updated_at, decided_at";

fn row_to_proposal(r: &Row) -> Result<Proposal> {
    Ok(Proposal {
        id: r.get(0)?,
        task_id: r.get(1)?,
        agent: r.get(2)?,
        changes: serde_json::from_str(&r.get::<_, String>(3)?).map_err(json_err)?,
        base_snapshot: serde_json::from_str(&r.get::<_, String>(4)?).map_err(json_err)?,
        notified: r.get(5)?,
        version: r.get(6)?,
        state: parse_state(&r.get::<_, String>(7)?)?,
        reason: r.get(8)?,
        created_at: parse_ts(&r.get::<_, String>(9)?)?,
        updated_at: parse_ts(&r.get::<_, String>(10)?)?,
        decided_at: opt_ts(r.get(11)?)?,
    })
}

fn query_all(tx: &Transaction, sql: &str, p: impl rusqlite::Params) -> Result<Vec<Proposal>> {
    let mut stmt = tx.prepare(sql)?;
    let rows = stmt.query_map(p, |r| Ok(row_to_proposal(r)))?;
    rows.map(|r| r?).collect()
}

fn query_one(tx: &Transaction, sql: &str, p: impl rusqlite::Params) -> Result<Option<Proposal>> {
    tx.query_row(sql, p, |r| Ok(row_to_proposal(r)))
        .optional()?
        .transpose()
}

/// Inserts the proposal (ignoring `p.id`) and returns the assigned id.
pub fn insert_proposal(tx: &Transaction, p: &Proposal) -> Result<i64> {
    tx.execute(
        "INSERT INTO edit_proposals (task_id, agent, changes, base_snapshot, notified, version, \
         state, reason, created_at, updated_at, decided_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            p.task_id,
            p.agent,
            serde_json::to_string(&p.changes).map_err(json_err)?,
            serde_json::to_string(&p.base_snapshot).map_err(json_err)?,
            p.notified,
            p.version,
            state_str(p.state),
            p.reason,
            ts(&p.created_at),
            ts(&p.updated_at),
            p.decided_at.as_ref().map(ts),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Writes every mutable column as given (task and agent are fixed at creation).
pub fn update_proposal(tx: &Transaction, p: &Proposal) -> Result<()> {
    let n = tx.execute(
        "UPDATE edit_proposals SET changes=?2, base_snapshot=?3, notified=?4, version=?5, state=?6, \
         reason=?7, updated_at=?8, decided_at=?9 WHERE id=?1",
        params![
            p.id,
            serde_json::to_string(&p.changes).map_err(json_err)?,
            serde_json::to_string(&p.base_snapshot).map_err(json_err)?,
            p.notified,
            p.version,
            state_str(p.state),
            p.reason,
            ts(&p.updated_at),
            p.decided_at.as_ref().map(ts),
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn get_proposal(tx: &Transaction, id: i64) -> Result<Option<Proposal>> {
    query_one(
        tx,
        &format!("SELECT {COLS} FROM edit_proposals WHERE id = ?1"),
        [id],
    )
}

pub fn get_open(tx: &Transaction, task_id: i64, agent: &str) -> Result<Option<Proposal>> {
    query_one(
        tx,
        &format!("SELECT {COLS} FROM edit_proposals WHERE task_id = ?1 AND agent = ?2 AND state = 'open'"),
        params![task_id, agent],
    )
}

/// All open proposals, oldest first.
pub fn list_open(tx: &Transaction) -> Result<Vec<Proposal>> {
    query_all(
        tx,
        &format!("SELECT {COLS} FROM edit_proposals WHERE state = 'open' ORDER BY created_at, id"),
        [],
    )
}

pub fn list_open_for_task(tx: &Transaction, task_id: i64) -> Result<Vec<Proposal>> {
    query_all(
        tx,
        &format!(
            "SELECT {COLS} FROM edit_proposals WHERE task_id = ?1 AND state = 'open' ORDER BY created_at, id"
        ),
        [task_id],
    )
}

/// The most recently approved or rejected proposal for this task and agent.
pub fn last_decided(tx: &Transaction, task_id: i64, agent: &str) -> Result<Option<Proposal>> {
    query_one(
        tx,
        &format!(
            "SELECT {COLS} FROM edit_proposals WHERE task_id = ?1 AND agent = ?2 \
             AND state IN ('approved','rejected') ORDER BY decided_at DESC, id DESC LIMIT 1"
        ),
        params![task_id, agent],
    )
}

/// Open proposals not yet notified; marks them notified, so each is returned once.
pub fn take_open_unnotified(tx: &Transaction) -> Result<Vec<Proposal>> {
    let mut out = query_all(
        tx,
        &format!(
            "SELECT {COLS} FROM edit_proposals WHERE state = 'open' AND notified = 0 ORDER BY created_at, id"
        ),
        [],
    )?;
    tx.execute(
        "UPDATE edit_proposals SET notified = 1 WHERE state = 'open' AND notified = 0",
        [],
    )?;
    for p in &mut out {
        p.notified = true;
    }
    Ok(out)
}
