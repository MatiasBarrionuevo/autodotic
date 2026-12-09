use crate::error::{Error, Result};
use crate::model::*;
use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, OptionalExtension, Row, Transaction};

pub(super) fn ts(t: &DateTime<Utc>) -> String {
    t.to_rfc3339()
}

pub(super) fn parse_ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| Error::Invalid(format!("bad timestamp {s:?}: {e}")))
}

pub(super) fn opt_ts(s: Option<String>) -> Result<Option<DateTime<Utc>>> {
    s.as_deref().map(parse_ts).transpose()
}

fn status_str(s: Status) -> &'static str {
    match s {
        Status::Open => "open",
        Status::InProgress => "in_progress",
        Status::AwaitingReview => "awaiting_review",
        Status::Done => "done",
        Status::Cancelled => "cancelled",
    }
}

fn parse_status(s: &str) -> Result<Status> {
    Ok(match s {
        "open" => Status::Open,
        "in_progress" => Status::InProgress,
        "awaiting_review" => Status::AwaitingReview,
        "done" => Status::Done,
        "cancelled" => Status::Cancelled,
        _ => return Err(Error::Invalid(format!("bad status {s:?}"))),
    })
}

fn handoff_state_str(s: HandoffState) -> &'static str {
    match s {
        HandoffState::None => "none",
        HandoffState::Scheduled => "scheduled",
        HandoffState::Fired => "fired",
        HandoffState::Failed => "failed",
        HandoffState::Incomplete => "incomplete",
    }
}

fn parse_handoff_state(s: &str) -> Result<HandoffState> {
    Ok(match s {
        "none" => HandoffState::None,
        "scheduled" => HandoffState::Scheduled,
        "fired" => HandoffState::Fired,
        "failed" => HandoffState::Failed,
        "incomplete" => HandoffState::Incomplete,
        _ => return Err(Error::Invalid(format!("bad handoff state {s:?}"))),
    })
}

fn policy_str(p: AgentPolicy) -> &'static str {
    match p {
        AgentPolicy::HumanOnly => "human_only",
        AgentPolicy::AgentOk => "agent_ok",
    }
}

fn parse_policy(s: &str) -> Result<AgentPolicy> {
    Ok(match s {
        "human_only" => AgentPolicy::HumanOnly,
        "agent_ok" => AgentPolicy::AgentOk,
        _ => return Err(Error::Invalid(format!("bad policy {s:?}"))),
    })
}

pub(super) fn actor_str(a: &Actor) -> String {
    match a {
        Actor::Human => "human".into(),
        Actor::Agent(n) => format!("agent:{n}"),
        Actor::System => "system".into(),
    }
}

pub(super) fn parse_actor(s: &str) -> Result<Actor> {
    if s == "human" {
        Ok(Actor::Human)
    } else if s == "system" {
        Ok(Actor::System)
    } else if let Some(n) = s.strip_prefix("agent:") {
        Ok(Actor::Agent(n.to_string()))
    } else {
        Err(Error::Invalid(format!("bad actor {s:?}")))
    }
}

pub(super) fn json_err(e: serde_json::Error) -> Error {
    Error::Invalid(format!("bad json: {e}"))
}

const TASK_COLS: &str =
    "id, title, notes, status, agent_policy, due_at, remind_at, project, tags, \
     created_by, source, claim_agent, claimed_at, lease_expires_at, created_at, updated_at, \
     handoff_at, handoff_launcher_id, handoff_state, handed_off_at, handoff_project, \
     pr_url, review_required, pr_linked_at, pr_linked_by, ticket, branch, branch_generated, \
     out_of_scope";

fn row_to_task(r: &Row) -> Result<Task> {
    let source: Option<String> = r.get(10)?;
    let claim_agent: Option<String> = r.get(11)?;
    let claimed_at: Option<String> = r.get(12)?;
    let lease: Option<String> = r.get(13)?;
    let claim = match (claim_agent, claimed_at, lease) {
        (Some(agent), Some(c), Some(l)) => Some(Claim {
            agent,
            claimed_at: parse_ts(&c)?,
            lease_expires_at: parse_ts(&l)?,
        }),
        _ => None,
    };
    Ok(Task {
        id: r.get(0)?,
        title: r.get(1)?,
        notes: r.get(2)?,
        status: parse_status(&r.get::<_, String>(3)?)?,
        agent_policy: parse_policy(&r.get::<_, String>(4)?)?,
        due_at: opt_ts(r.get(5)?)?,
        remind_at: opt_ts(r.get(6)?)?,
        project: r.get(7)?,
        tags: serde_json::from_str(&r.get::<_, String>(8)?).map_err(json_err)?,
        created_by: parse_actor(&r.get::<_, String>(9)?)?,
        source: source
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(json_err)?,
        claim,
        handoff: HandoffInfo {
            at: opt_ts(r.get(16)?)?,
            launcher_id: r.get(17)?,
            state: parse_handoff_state(&r.get::<_, String>(18)?)?,
            handed_off_at: opt_ts(r.get(19)?)?,
            project: r.get(20)?,
        },
        pr_url: r.get(21)?,
        review_required: r.get(22)?,
        pr_linked_at: opt_ts(r.get(23)?)?,
        pr_linked_by: r
            .get::<_, Option<String>>(24)?
            .as_deref()
            .map(parse_actor)
            .transpose()?,
        ticket: r.get(25)?,
        branch: r.get(26)?,
        branch_generated: r.get(27)?,
        out_of_scope: r.get(28)?,
        created_at: parse_ts(&r.get::<_, String>(14)?)?,
        updated_at: parse_ts(&r.get::<_, String>(15)?)?,
    })
}

/// Inserts the task (ignoring `task.id`) and returns the assigned id.
pub fn insert_task(tx: &Transaction, t: &Task) -> Result<i64> {
    tx.execute(
        "INSERT INTO tasks (title, notes, status, agent_policy, due_at, remind_at, project, tags, \
         created_by, source, claim_agent, claimed_at, lease_expires_at, created_at, updated_at, \
         handoff_at, handoff_launcher_id, handoff_state, handed_off_at, handoff_project, \
         pr_url, review_required, pr_linked_at, pr_linked_by, ticket, branch, branch_generated, \
         out_of_scope) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,\
         ?23,?24,?25,?26,?27,?28)",
        params![
            t.title,
            t.notes,
            status_str(t.status),
            policy_str(t.agent_policy),
            t.due_at.as_ref().map(ts),
            t.remind_at.as_ref().map(ts),
            t.project,
            serde_json::to_string(&t.tags).map_err(json_err)?,
            actor_str(&t.created_by),
            t.source
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(json_err)?,
            t.claim.as_ref().map(|c| c.agent.clone()),
            t.claim.as_ref().map(|c| ts(&c.claimed_at)),
            t.claim.as_ref().map(|c| ts(&c.lease_expires_at)),
            ts(&t.created_at),
            ts(&t.updated_at),
            t.handoff.at.as_ref().map(ts),
            t.handoff.launcher_id,
            handoff_state_str(t.handoff.state),
            t.handoff.handed_off_at.as_ref().map(ts),
            t.handoff.project,
            t.pr_url,
            t.review_required,
            t.pr_linked_at.as_ref().map(ts),
            t.pr_linked_by.as_ref().map(actor_str),
            t.ticket,
            t.branch,
            t.branch_generated,
            t.out_of_scope,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn get_task(tx: &Transaction, id: i64) -> Result<Option<Task>> {
    let sql = format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1");
    tx.query_row(&sql, [id], |r| Ok(row_to_task(r)))
        .optional()?
        .transpose()
}

/// Updates mutable columns; `created_by` and `created_at` are immutable provenance.
pub fn update_task(tx: &Transaction, t: &Task) -> Result<()> {
    let n = tx.execute(
        "UPDATE tasks SET title=?2, notes=?3, status=?4, agent_policy=?5, due_at=?6, remind_at=?7, \
         project=?8, tags=?9, source=?10, claim_agent=?11, claimed_at=?12, \
         lease_expires_at=?13, updated_at=?14, handoff_at=?15, handoff_launcher_id=?16, \
         handoff_state=?17, handed_off_at=?18, handoff_project=?19, pr_url=?20, \
         review_required=?21, pr_linked_at=?22, pr_linked_by=?23, ticket=?24, branch=?25, \
         branch_generated=?26, out_of_scope=?27 WHERE id=?1",
        params![
            t.id,
            t.title,
            t.notes,
            status_str(t.status),
            policy_str(t.agent_policy),
            t.due_at.as_ref().map(ts),
            t.remind_at.as_ref().map(ts),
            t.project,
            serde_json::to_string(&t.tags).map_err(json_err)?,
            t.source.as_ref().map(serde_json::to_string).transpose().map_err(json_err)?,
            t.claim.as_ref().map(|c| c.agent.clone()),
            t.claim.as_ref().map(|c| ts(&c.claimed_at)),
            t.claim.as_ref().map(|c| ts(&c.lease_expires_at)),
            ts(&t.updated_at),
            t.handoff.at.as_ref().map(ts),
            t.handoff.launcher_id,
            handoff_state_str(t.handoff.state),
            t.handoff.handed_off_at.as_ref().map(ts),
            t.handoff.project,
            t.pr_url,
            t.review_required,
            t.pr_linked_at.as_ref().map(ts),
            t.pr_linked_by.as_ref().map(actor_str),
            t.ticket,
            t.branch,
            t.branch_generated,
            t.out_of_scope,
        ],
    )?;
    if n == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

/// A task other than `except_task` that holds `branch` and isn't cancelled.
/// Branches that differ only in case are the same branch (macOS refs).
pub fn branch_holder(tx: &Transaction, branch: &str, except_task: i64) -> Result<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT id FROM tasks WHERE branch = ?1 COLLATE NOCASE AND id <> ?2 AND status <> 'cancelled' \
             ORDER BY id LIMIT 1",
            params![branch, except_task],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn delete_task(tx: &Transaction, id: i64) -> Result<()> {
    if tx.execute("DELETE FROM tasks WHERE id = ?1", [id])? == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}

pub fn list_tasks(tx: &Transaction, f: &TaskFilter) -> Result<Vec<Task>> {
    let mut conds: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    if let Some(sts) = &f.status {
        if sts.is_empty() {
            return Ok(vec![]);
        }
        conds.push(format!("status IN ({})", vec!["?"; sts.len()].join(",")));
        args.extend(sts.iter().map(|s| Value::from(status_str(*s).to_string())));
    }
    if let Some(p) = f.policy {
        conds.push("agent_policy = ?".into());
        args.push(Value::from(policy_str(p).to_string()));
    }
    if let Some(p) = &f.project {
        conds.push("project = ?".into());
        args.push(Value::from(p.clone()));
    }
    if let Some(a) = &f.claimed_by {
        conds.push("claim_agent = ?".into());
        args.push(Value::from(a.clone()));
    }
    if let Some(d) = &f.due_before {
        conds.push("due_at IS NOT NULL AND due_at < ?".into());
        args.push(Value::from(ts(d)));
    }
    let mut sql = format!("SELECT {TASK_COLS} FROM tasks");
    if !conds.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&conds.join(" AND "));
    }
    sql.push_str(" ORDER BY id");
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |r| Ok(row_to_task(r)))?;
    rows.map(|r| r?).collect()
}

pub fn insert_comment(tx: &Transaction, c: &Comment) -> Result<i64> {
    tx.execute(
        "INSERT INTO comments (task_id, author, text, created_at) VALUES (?1,?2,?3,?4)",
        params![c.task_id, actor_str(&c.author), c.text, ts(&c.created_at)],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn list_comments(tx: &Transaction, task_id: i64) -> Result<Vec<Comment>> {
    let mut stmt = tx.prepare(
        "SELECT id, task_id, author, text, created_at FROM comments WHERE task_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([task_id], |r| {
        Ok((|| -> Result<Comment> {
            Ok(Comment {
                id: r.get(0)?,
                task_id: r.get(1)?,
                author: parse_actor(&r.get::<_, String>(2)?)?,
                text: r.get(3)?,
                created_at: parse_ts(&r.get::<_, String>(4)?)?,
            })
        })())
    })?;
    rows.map(|r| r?).collect()
}

pub fn insert_activity(tx: &Transaction, a: &ActivityEntry) -> Result<i64> {
    tx.execute(
        "INSERT INTO activity (task_id, actor, action, before, after, at) VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            a.task_id,
            actor_str(&a.actor),
            a.action,
            a.before.as_ref().map(|v| v.to_string()),
            a.after.as_ref().map(|v| v.to_string()),
            ts(&a.at),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn list_activity(tx: &Transaction, task_id: i64) -> Result<Vec<ActivityEntry>> {
    let mut stmt = tx.prepare(
        "SELECT id, task_id, actor, action, before, after, at FROM activity \
         WHERE task_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([task_id], |r| {
        Ok((|| -> Result<ActivityEntry> {
            let before: Option<String> = r.get(4)?;
            let after: Option<String> = r.get(5)?;
            Ok(ActivityEntry {
                id: r.get(0)?,
                task_id: r.get(1)?,
                actor: parse_actor(&r.get::<_, String>(2)?)?,
                action: r.get(3)?,
                before: before
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(json_err)?,
                after: after
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(json_err)?,
                at: parse_ts(&r.get::<_, String>(6)?)?,
            })
        })())
    })?;
    rows.map(|r| r?).collect()
}

/// Highest activity id so far (0 when empty).
pub fn max_activity_id(tx: &Transaction) -> Result<i64> {
    let sql = "SELECT COALESCE(MAX(id), 0) FROM activity";
    let max = tx.query_row(sql, [], |r| r.get(0))?;
    Ok(max)
}

/// Open/in-progress tasks whose due time has passed and that haven't been
/// notified for their current due date. Marks them notified in the same
/// transaction, so each due date notifies exactly once.
pub fn take_due_unnotified(tx: &Transaction, now: &DateTime<Utc>) -> Result<Vec<Task>> {
    let ids: Vec<i64> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM tasks
             WHERE status IN ('open', 'in_progress')
               AND due_at IS NOT NULL AND due_at <= ?1
               AND (due_notified_for IS NULL OR due_notified_for <> due_at)
             ORDER BY due_at, id",
        )?;
        let rows = stmt.query_map([ts(now)], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        tx.execute(
            "UPDATE tasks SET due_notified_for = due_at WHERE id = ?1",
            [id],
        )?;
        if let Some(t) = get_task(tx, id)? {
            out.push(t);
        }
    }
    Ok(out)
}
