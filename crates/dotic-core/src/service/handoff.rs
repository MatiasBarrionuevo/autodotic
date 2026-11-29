//! Launcher management and hand-off bookkeeping.

use super::Service;
use crate::checks::ApprovalState;
use crate::launchers::{validate_command, Launcher, DEFAULT_LAUNCH_TIMEOUT_SECS};
use crate::perms::{authorize, Action};
use crate::store::checks as cdb;
use crate::store::launchers as ldb;
use crate::store::tasks as db;
use crate::{ActivityEntry, Actor, Error, HandoffState, Result, Status, TaskFilter};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;

#[derive(Debug, Clone)]
pub struct LauncherInput {
    pub name: String,
    pub command: String,
    pub working_dir: Option<String>,
    /// `None` means the default of 1800 s.
    pub timeout_secs: Option<u64>,
    pub enabled: bool,
}

fn launcher_json(l: &Launcher) -> Result<serde_json::Value> {
    serde_json::to_value(l).map_err(|e| Error::Invalid(format!("bad json: {e}")))
}

fn log_launcher(
    tx: &Transaction,
    actor: &Actor,
    action: &str,
    before: Option<&Launcher>,
    after: Option<&Launcher>,
    at: DateTime<Utc>,
) -> Result<()> {
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: None,
            actor: actor.clone(),
            action: action.into(),
            before: before.map(launcher_json).transpose()?,
            after: after.map(launcher_json).transpose()?,
            at,
        },
    )?;
    Ok(())
}

fn load_launcher(tx: &Transaction, id: i64) -> Result<Launcher> {
    ldb::get_launcher(tx, id)?.ok_or(Error::NotFound)
}

/// Validates the input and returns (name, command, working_dir, timeout).
fn clean(
    tx: &Transaction,
    input: &LauncherInput,
    own_id: Option<i64>,
) -> Result<(String, String, Option<String>, u64)> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(Error::Invalid("launcher name is empty".into()));
    }
    validate_command(&input.command)?;
    let timeout = input.timeout_secs.unwrap_or(DEFAULT_LAUNCH_TIMEOUT_SECS);
    if timeout == 0 {
        return Err(Error::Invalid("launcher timeout must be positive".into()));
    }
    if let Some(other) = ldb::get_launcher_by_name(tx, &name)? {
        if Some(other.id) != own_id {
            return Err(Error::Invalid(format!(
                "a launcher named \"{name}\" already exists"
            )));
        }
    }
    let dir = input
        .working_dir
        .as_ref()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty());
    Ok((name, input.command.clone(), dir, timeout))
}

fn ids_list(ids: &[i64]) -> String {
    ids.iter()
        .map(|i| format!("#{i}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn ensure_not_in_use(tx: &Transaction, l: &Launcher) -> Result<()> {
    let users = armed_launcher_users(tx, l.id)?;
    if users.is_empty() {
        return Ok(());
    }
    Err(Error::Invalid(format!(
        "launcher \"{}\" is used by armed hand-offs on {}; cancel them or switch launcher first",
        l.name,
        ids_list(&users)
    )))
}

fn ensure_default_replaceable(tx: &Transaction, l: &Launcher) -> Result<()> {
    if l.is_default
        && ldb::list_launchers(tx)?
            .iter()
            .any(|o| o.id != l.id && o.enabled)
    {
        return Err(Error::Invalid(
            "make another launcher the default first".into(),
        ));
    }
    Ok(())
}

/// Tasks with an armed hand-off on this launcher: a scheduled time hand-off,
/// or a live task whose still-running, non-rejected check hands off to it.
pub(crate) fn armed_launcher_users(tx: &Transaction, launcher_id: i64) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for t in db::list_tasks(tx, &TaskFilter::default())? {
        let time_armed = t.handoff.state == HandoffState::Scheduled
            && t.handoff.launcher_id == Some(launcher_id);
        let check_armed = matches!(t.status, Status::Open | Status::InProgress)
            && cdb::get_check_for_task(tx, t.id)?.is_some_and(|c| {
                c.def.handoff_launcher_id == Some(launcher_id)
                    && c.stopped_reason.is_none()
                    && c.approval != ApprovalState::Rejected
            });
        if time_armed || check_armed {
            out.push(t.id);
        }
    }
    Ok(out)
}

impl Service {
    pub fn list_launchers(&self, actor: &Actor) -> Result<Vec<Launcher>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::Read, now)?;
            ldb::list_launchers(tx)
        })
    }

    pub fn create_launcher(&self, actor: &Actor, input: LauncherInput) -> Result<Launcher> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let (name, command, working_dir, timeout_secs) = clean(tx, &input, None)?;
            let has_default = ldb::list_launchers(tx)?.iter().any(|l| l.is_default);
            let mut l = Launcher {
                id: 0,
                name,
                command,
                working_dir,
                timeout_secs,
                is_default: input.enabled && !has_default,
                enabled: input.enabled,
                created_at: now,
                updated_at: now,
            };
            l.id = ldb::insert_launcher(tx, &l)?;
            log_launcher(tx, actor, "launcher_created", None, Some(&l), now)?;
            Ok(l)
        })
    }

    pub fn update_launcher(
        &self,
        actor: &Actor,
        id: i64,
        input: LauncherInput,
    ) -> Result<Launcher> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let before = load_launcher(tx, id)?;
            let (name, command, working_dir, timeout_secs) = clean(tx, &input, Some(id))?;
            let mut l = Launcher {
                name,
                command,
                working_dir,
                timeout_secs,
                enabled: input.enabled,
                updated_at: now,
                ..before.clone()
            };
            if before.enabled && !l.enabled {
                ensure_not_in_use(tx, &before)?;
                ensure_default_replaceable(tx, &before)?;
                l.is_default = false;
            } else if l.enabled && !ldb::list_launchers(tx)?.iter().any(|o| o.is_default) {
                l.is_default = true;
            }
            ldb::update_launcher(tx, &l)?;
            log_launcher(tx, actor, "launcher_updated", Some(&before), Some(&l), now)?;
            Ok(l)
        })
    }

    pub fn delete_launcher(&self, actor: &Actor, id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let before = load_launcher(tx, id)?;
            ensure_not_in_use(tx, &before)?;
            ensure_default_replaceable(tx, &before)?;
            ldb::delete_launcher(tx, id)?;
            log_launcher(tx, actor, "launcher_deleted", Some(&before), None, now)
        })
    }

    pub fn set_default_launcher(&self, actor: &Actor, id: i64) -> Result<Launcher> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let target = load_launcher(tx, id)?;
            if !target.enabled {
                return Err(Error::Invalid(
                    "only an enabled launcher can be the default".into(),
                ));
            }
            for mut other in ldb::list_launchers(tx)? {
                if other.id != id && other.is_default {
                    let before = other.clone();
                    other.is_default = false;
                    other.updated_at = now;
                    ldb::update_launcher(tx, &other)?;
                    log_launcher(
                        tx,
                        actor,
                        "launcher_updated",
                        Some(&before),
                        Some(&other),
                        now,
                    )?;
                }
            }
            let mut l = target.clone();
            if !l.is_default {
                l.is_default = true;
                l.updated_at = now;
                ldb::update_launcher(tx, &l)?;
                log_launcher(tx, actor, "launcher_updated", Some(&target), Some(&l), now)?;
            }
            Ok(l)
        })
    }

    /// Task ids with an armed hand-off on this launcher.
    pub fn launcher_users(&self, actor: &Actor, id: i64) -> Result<Vec<i64>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::Read, now)?;
            armed_launcher_users(tx, id)
        })
    }
}
