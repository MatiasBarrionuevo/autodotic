//! Project management and the auto-fill of a task's project from its source.

use super::handoff::armed_launcher_users;
use super::{load, log, Service};
use crate::perms::{authorize, Action};
use crate::projects::{Project, DEFAULT_SETUP_TIMEOUT_SECS};
use crate::store::launchers as ldb;
use crate::store::projects as pdb;
use crate::store::tasks as db;
use crate::store::workspaces as wdb;
use crate::{ActivityEntry, Actor, Error, Result, Task, TaskFilter};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ProjectInput {
    pub name: String,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub extra_dirs: Vec<String>,
    #[serde(default)]
    pub setup_command: Option<String>,
    /// `None` means the default of 600 s.
    #[serde(default)]
    pub setup_timeout_secs: Option<u64>,
    #[serde(default)]
    pub default_launcher_id: Option<i64>,
    /// Whether new tasks in this project want review before done. `None`:
    /// on when the project has a repo (new projects), unchanged (updates).
    #[serde(default)]
    pub review_agent_work: Option<bool>,
}

/// The absolute, symlink-free form of an existing folder.
pub(crate) fn canonical(path: &str) -> Result<String> {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|_| Error::Invalid(format!("folder does not exist: {path}")))
}

/// The configured project of the task, if its project name has a row.
pub(crate) fn project_for_task(tx: &Transaction, t: &Task) -> Result<Option<Project>> {
    match t
        .project
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        Some(name) => pdb::get_project_by_name(tx, name),
        None => Ok(None),
    }
}

/// Sets the task's project from `source.repo_path` when the project is empty
/// and a configured project has that (canonical) repo. Never overwrites a
/// project; a source path that can't be canonicalised is ignored.
pub(super) fn autofill_project(tx: &Transaction, t: &mut Task) -> Result<()> {
    if t.project.as_deref().is_some_and(|p| !p.trim().is_empty()) {
        return Ok(());
    }
    let Some(repo) = t.source.as_ref().and_then(|s| s.repo_path.as_deref()) else {
        return Ok(());
    };
    let Ok(repo) = canonical(repo) else {
        return Ok(());
    };
    for p in pdb::list_projects(tx)? {
        let matches = p
            .repo_path
            .as_deref()
            .and_then(|r| canonical(r).ok())
            .is_some_and(|r| r == repo);
        if matches {
            t.project = Some(p.name);
            break;
        }
    }
    Ok(())
}

pub(super) fn forbid_non_human(actor: &Actor, now: DateTime<Utc>) -> Result<()> {
    authorize(actor, None, &Action::ManageProjects, now)
}

fn project_json(p: &Project) -> Result<serde_json::Value> {
    serde_json::to_value(p).map_err(|e| Error::Invalid(format!("bad json: {e}")))
}

fn log_project(
    tx: &Transaction,
    actor: &Actor,
    action: &str,
    before: Option<&Project>,
    after: Option<&Project>,
    at: DateTime<Utc>,
) -> Result<()> {
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: None,
            actor: actor.clone(),
            action: action.into(),
            before: before.map(project_json).transpose()?,
            after: after.map(project_json).transpose()?,
            at,
        },
    )?;
    Ok(())
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_ref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Validated, normalised fields of `input`; `own_id` is the project being edited.
fn clean(tx: &Transaction, input: &ProjectInput, own_id: Option<i64>) -> Result<Project> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(Error::Invalid("project name is empty".into()));
    }
    if let Some(other) = pdb::get_project_by_name(tx, &name)? {
        if Some(other.id) != own_id {
            return Err(Error::Invalid(format!(
                "a project named \"{name}\" already exists"
            )));
        }
    }
    let repo_path = non_empty(&input.repo_path)
        .map(|p| canonical(&p))
        .transpose()?;
    let extra_dirs = input
        .extra_dirs
        .iter()
        .map(|d| d.trim())
        .filter(|d| !d.is_empty())
        .map(canonical)
        .collect::<Result<Vec<_>>>()?;
    let timeout = input
        .setup_timeout_secs
        .unwrap_or(DEFAULT_SETUP_TIMEOUT_SECS);
    if timeout == 0 {
        return Err(Error::Invalid("setup timeout must be positive".into()));
    }
    if let Some(lid) = input.default_launcher_id {
        let ok =
            own_id.is_some() && ldb::get_launcher(tx, lid)?.is_some_and(|l| l.project_id == own_id);
        if !ok {
            return Err(Error::Invalid(
                "the default launcher must be one of this project's launchers".into(),
            ));
        }
    }
    let review_agent_work = input.review_agent_work.unwrap_or(repo_path.is_some());
    let now = Utc::now();
    Ok(Project {
        id: own_id.unwrap_or(0),
        name,
        repo_path,
        base_branch: non_empty(&input.base_branch),
        extra_dirs,
        setup_command: non_empty(&input.setup_command),
        setup_timeout_secs: timeout,
        default_launcher_id: input.default_launcher_id,
        review_agent_work,
        created_at: now,
        updated_at: now,
    })
}

impl Service {
    pub fn list_projects(&self, actor: &Actor) -> Result<Vec<Project>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::Read, now)?;
            pdb::list_projects(tx)
        })
    }

    /// Human only.
    pub fn create_project(&self, actor: &Actor, input: ProjectInput) -> Result<Project> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            forbid_non_human(actor, now)?;
            let mut p = clean(tx, &input, None)?;
            p.created_at = now;
            p.updated_at = now;
            p.id = pdb::insert_project(tx, &p)?;
            log_project(tx, actor, "project_created", None, Some(&p), now)?;
            Ok(p)
        })
    }

    /// Human only. A rename rewrites every task's `project` and hand-off pin.
    pub fn update_project(&self, actor: &Actor, id: i64, input: ProjectInput) -> Result<Project> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            forbid_non_human(actor, now)?;
            let before = pdb::get_project(tx, id)?.ok_or(Error::NotFound)?;
            let mut p = clean(tx, &input, Some(id))?;
            p.created_at = before.created_at;
            p.review_agent_work = input
                .review_agent_work
                .unwrap_or(before.review_agent_work);
            p.updated_at = now;
            // A new repo would put new worktrees on the paths of the old
            // repo's live ones (the path depends on the project, not the repo).
            if p.repo_path != before.repo_path {
                let live = wdb::live_workspaces_for_project(tx, id)?;
                if !live.is_empty() {
                    let ids: Vec<String> =
                        live.iter().map(|w| format!("#{}", w.task_id)).collect();
                    return Err(Error::Invalid(format!(
                        "can't change the repo of project \"{}\" while it has workspaces on disk for {}; remove its workspaces first",
                        before.name,
                        ids.join(", ")
                    )));
                }
            }
            let renamed = p.name != before.name;
            let task_before: Vec<Task> = if renamed {
                db::list_tasks(tx, &TaskFilter::default())?
                    .into_iter()
                    .filter(|t| {
                        t.project.as_deref() == Some(&before.name)
                            || t.handoff.project.as_deref() == Some(&before.name)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            pdb::update_project(tx, &p)?;
            if renamed {
                pdb::rename_task_projects(tx, &before.name, &p.name)?;
                for old in &task_before {
                    let new = load(tx, old.id)?;
                    log(
                        tx,
                        &Actor::Human,
                        old.id,
                        "project_renamed",
                        Some(old),
                        Some(&new),
                        now,
                    )?;
                }
            }
            log_project(tx, actor, "project_updated", Some(&before), Some(&p), now)?;
            Ok(p)
        })
    }

    /// Human only. Refused while an armed hand-off uses one of its launchers
    /// or a live workspace belongs to it.
    pub fn delete_project(&self, actor: &Actor, id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            forbid_non_human(actor, now)?;
            let before = pdb::get_project(tx, id)?.ok_or(Error::NotFound)?;
            for l in ldb::list_launchers(tx)?
                .into_iter()
                .filter(|l| l.project_id == Some(id))
            {
                let users = armed_launcher_users(tx, l.id)?;
                if !users.is_empty() {
                    let ids: Vec<String> = users.iter().map(|i| format!("#{i}")).collect();
                    return Err(Error::Invalid(format!(
                        "launcher \"{}\" of project \"{}\" is used by armed hand-offs on {}; cancel them first",
                        l.name,
                        before.name,
                        ids.join(", ")
                    )));
                }
            }
            let live = wdb::live_workspaces_for_project(tx, id)?;
            if !live.is_empty() {
                let ids: Vec<String> = live.iter().map(|w| format!("#{}", w.task_id)).collect();
                return Err(Error::Invalid(format!(
                    "project \"{}\" still has workspaces on disk for {}; remove them first",
                    before.name,
                    ids.join(", ")
                )));
            }
            pdb::delete_project(tx, id)?;
            log_project(tx, actor, "project_deleted", Some(&before), None, now)
        })
    }

    /// Project names used by tasks that have no project row, sorted.
    pub fn unconfigured_project_names(&self) -> Result<Vec<String>> {
        self.store.tx(|tx| {
            let known: std::collections::HashSet<String> = pdb::list_projects(tx)?
                .into_iter()
                .map(|p| p.name)
                .collect();
            let names: std::collections::BTreeSet<String> =
                db::list_tasks(tx, &TaskFilter::default())?
                    .into_iter()
                    .filter_map(|t| t.project)
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty() && !known.contains(n))
                    .collect();
            Ok(names.into_iter().collect())
        })
    }
}
