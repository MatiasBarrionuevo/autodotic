//! Bookkeeping for per-task worktrees: the rows the scheduler records while
//! preparing a launch and while sweeping closed tasks. Git itself runs in the
//! scheduler, outside any transaction.

use super::Service;
use crate::launchers::LaunchRun;
use crate::projects::{Project, TaskWorkspace};
use crate::store::launchers as ldb;
use crate::store::projects as pdb;
use crate::store::tasks as db;
use crate::store::workspaces as wdb;
use crate::{ActivityEntry, Actor, Error, Result, Status};
use chrono::{DateTime, Utc};
use rusqlite::Transaction;
use std::path::{Path, PathBuf};

use super::fields::{ensure_branch, generate_branch};
use super::{load, log, WorkspacePlan};

const BRANCH_MOVED: &str =
    "the task's branch changed while its worktree was being made; hand it off again";
const NO_OWNER_HANDOFF: &str = "set your branch prefix in Settings before handing off repo tasks";

/// Logs a workspace action on its task by the app, with the workspace (and
/// the keep reason, when there is one) as `after`.
fn log_workspace(
    tx: &Transaction,
    actor: &Actor,
    action: &str,
    w: &TaskWorkspace,
    at: DateTime<Utc>,
) -> Result<()> {
    let after = serde_json::to_value(w).map_err(|e| Error::Invalid(format!("bad json: {e}")))?;
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(w.task_id),
            actor: actor.clone(),
            action: action.into(),
            before: None,
            after: Some(after),
            at,
        },
    )?;
    Ok(())
}

fn load_ws(tx: &Transaction, id: i64) -> Result<TaskWorkspace> {
    wdb::get_workspace(tx, id)?.ok_or(Error::NotFound)
}

/// While the task has a live workspace its branch can't change.
pub(super) fn branch_locked(tx: &Transaction, task_id: i64) -> Result<bool> {
    Ok(wdb::live_workspace_for_task(tx, task_id)?.is_some())
}

impl Service {
    /// The task's live workspace for `repo_path`, if any.
    pub fn live_workspace(&self, task_id: i64, repo_path: &str) -> Result<Option<TaskWorkspace>> {
        self.store
            .tx(|tx| wdb::live_workspace(tx, task_id, repo_path))
    }

    /// The project a workspace plan was made for.
    pub fn workspace_project(&self, plan: &WorkspacePlan) -> Result<Project> {
        self.store.tx(|tx| {
            pdb::get_project(tx, plan.project_id)?
                .ok_or_else(|| Error::Invalid("the task's project no longer exists".into()))
        })
    }

    /// The branch a new worktree of the task is made on (§6.4), or the
    /// launch's failure copy (without the `#N: ` the notification adds).
    /// Needs an owner. Generates the branch when the task has none (logged
    /// `branch_set` by the app), regenerates a stale generated one unless a
    /// live workspace locks it, and refuses a written one that no longer
    /// matches the convention.
    pub fn prepare_branch_for_handoff(&self, task_id: i64) -> std::result::Result<String, String> {
        let Some(owner) = self.branch_owner() else {
            return Err(NO_OWNER_HANDOFF.into());
        };
        let now = self.clock.now();
        self.store
            .tx(|tx| {
                let before = load(tx, task_id)?;
                let mut t = before.clone();
                ensure_branch(tx, &mut t, &owner)?;
                if t.branch.is_none() {
                    // Only a live row whose worktree is being re-created locks
                    // a task that has no branch: nothing in use to protect.
                    generate_branch(tx, &mut t, &owner)?;
                }
                let Some(b) = t.branch.clone() else {
                    return Err(Error::Invalid("the task has no branch".into()));
                };
                if !t.branch_generated
                    && crate::branch::check_pattern(&b, &owner, t.ticket.as_deref()).is_err()
                {
                    return Ok(Err(format!(
                        "branch {b} doesn't match your branch convention; edit it"
                    )));
                }
                if t.branch != before.branch {
                    t.updated_at = now;
                    db::update_task(tx, &t)?;
                    log(
                        tx,
                        &Actor::System,
                        t.id,
                        "branch_set",
                        Some(&before),
                        Some(&t),
                        now,
                    )?;
                }
                Ok(Ok(b))
            })
            .map_err(|e| e.to_string())?
    }

    /// Whether the app made `branch` for this task: some workspace row of
    /// the task, removed or not, was made on it (§6.4a).
    pub fn branch_made_for_task(&self, task_id: i64, branch: &str) -> Result<bool> {
        self.store
            .tx(|tx| wdb::task_had_branch(tx, task_id, branch))
    }

    /// Records the worktree just made at `path` on `branch`: the task's live
    /// row for the repo when it points there on the same branch (setup must
    /// run again: the folder is new), else a new row (logged
    /// `workspace_created`). A live row elsewhere or on another branch (the
    /// project was renamed; an old detached worktree was re-made on the
    /// branch) is marked removed first, so it still records which branch
    /// it was made on (§6.4a). Refused when `branch` is no longer the task's
    /// branch (edited while the worktree was being made).
    pub fn begin_workspace(
        &self,
        task_id: i64,
        plan: &WorkspacePlan,
        path: &Path,
        base_ref: &str,
        branch: Option<&str>,
    ) -> Result<TaskWorkspace> {
        let now = self.clock.now();
        let path = path.to_string_lossy().into_owned();
        let mut replaced = None;
        let ws = self.store.tx(|tx| {
            replaced = None;
            // The branch was stored before the worktree was made; until
            // this row exists nothing locks it, so an edit may have moved it.
            if let Some(b) = branch {
                if load(tx, task_id)?.branch.as_deref() != Some(b) {
                    return Err(Error::Invalid(BRANCH_MOVED.into()));
                }
            }
            if let Some(mut w) = wdb::live_workspace(tx, task_id, &plan.repo_path)? {
                if w.path == path && w.branch.as_deref() == branch {
                    if w.setup_ok {
                        wdb::set_setup_ok(tx, w.id, false)?;
                        w.setup_ok = false;
                    }
                    return Ok(w);
                }
                wdb::mark_removed(tx, w.id, now)?;
                w.removed_at = Some(now);
                log_workspace(tx, &Actor::System, "workspace_removed", &w, now)?;
                crate::tokens::delete_workspace_tokens(tx, w.id)?;
                replaced = Some(w.id);
            }
            let mut w = TaskWorkspace {
                id: 0,
                task_id,
                project_id: Some(plan.project_id),
                repo_path: plan.repo_path.clone(),
                path: path.clone(),
                base_ref: base_ref.to_string(),
                setup_ok: false,
                created_at: now,
                removed_at: None,
                keep_reason: None,
                branch: branch.map(String::from),
            };
            w.id = wdb::insert_workspace(tx, &w)?;
            log_workspace(tx, &Actor::System, "workspace_created", &w, now)?;
            Ok(w)
        })?;
        if let Some(id) = replaced {
            self.remove_continue_file(id);
        }
        Ok(ws)
    }

    fn remove_continue_file(&self, ws_id: i64) {
        if let Some(dir) = &self.launch_mcp_dir {
            crate::launch_mcp::remove_config(&dir.join(format!("continue-ws-{ws_id}.json")));
        }
    }

    /// Deletes Continue tokens (and their files) whose workspace is removed
    /// or missing or whose task is closed or deleted, including a kept
    /// workspace of a closed task. Run by the cleanup sweep.
    pub fn sweep_continue_tokens(&self) -> Result<()> {
        for id in self
            .store
            .tx(crate::tokens::delete_orphan_continue_tokens)?
        {
            self.remove_continue_file(id);
        }
        Ok(())
    }

    pub fn workspace_setup_done(&self, id: i64, ok: bool) -> Result<()> {
        self.store.tx(|tx| wdb::set_setup_ok(tx, id, ok))
    }

    /// Records that a launch run uses this workspace, and forgets any keep
    /// reason: the next close of the task decides again.
    pub fn attach_workspace(&self, run_id: i64, ws_id: i64) -> Result<()> {
        self.store.tx(|tx| {
            wdb::set_run_workspace(tx, run_id, ws_id)?;
            wdb::set_keep_reason(tx, ws_id, None)
        })
    }

    /// Keeps the workspace for `reason`. Returns whether it was not kept
    /// already (only then is it logged and worth a notification).
    /// Applies only while it is still a cleanup candidate (the task may have
    /// been reopened and relaunched since the sweep picked it).
    pub fn keep_workspace(&self, id: i64, reason: &str) -> Result<bool> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            if !wdb::is_cleanup_candidate(tx, id)? {
                return Ok(false);
            }
            let mut w = load_ws(tx, id)?;
            wdb::set_keep_reason(tx, id, Some(reason))?;
            w.keep_reason = Some(reason.to_string());
            log_workspace(tx, &Actor::System, "workspace_kept", &w, now)?;
            Ok(true)
        })
    }

    /// The sweep removed the workspace's folder: marks the row removed and
    /// logs it, only while it is still a cleanup candidate. Returns whether
    /// it applied; when not (a launch started meanwhile), the row stays live
    /// and that launch re-creates the folder.
    pub fn workspace_removed(&self, id: i64) -> Result<bool> {
        let now = self.clock.now();
        let removed = self.store.tx(|tx| {
            if !wdb::is_cleanup_candidate(tx, id)? {
                return Ok(false);
            }
            let mut w = load_ws(tx, id)?;
            wdb::mark_removed(tx, id, now)?;
            w.removed_at = Some(now);
            log_workspace(tx, &Actor::System, "workspace_removed", &w, now)?;
            crate::tokens::delete_workspace_tokens(tx, id)?;
            Ok(true)
        })?;
        if removed {
            self.remove_continue_file(id);
        }
        Ok(removed)
    }

    /// Whether the sweep may still remove this workspace.
    pub fn workspace_removable(&self, id: i64) -> Result<bool> {
        self.store.tx(|tx| wdb::is_cleanup_candidate(tx, id))
    }

    /// Live, unkept workspaces of done or cancelled tasks with no launch
    /// still running.
    pub fn workspace_cleanup_candidates(&self) -> Result<Vec<TaskWorkspace>> {
        self.store.tx(wdb::cleanup_candidates)
    }

    /// The folder for Continue config files, when configured.
    pub fn launch_mcp_dir(&self) -> Option<&Path> {
        self.launch_mcp_dir.as_deref()
    }

    /// The task's live workspaces, oldest first.
    pub fn task_workspaces(&self, actor: &Actor, task_id: i64) -> Result<Vec<TaskWorkspace>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            crate::perms::authorize(actor, None, &crate::perms::Action::Read, now)?;
            wdb::live_workspaces_for_task(tx, task_id)
        })
    }

    /// A live workspace by id (Open in Finder).
    pub fn live_workspace_by_id(&self, actor: &Actor, id: i64) -> Result<TaskWorkspace> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            crate::perms::authorize(actor, None, &crate::perms::Action::Read, now)?;
            let w = load_ws(tx, id)?;
            if w.removed_at.is_some() {
                return Err(Error::Invalid("workspace already removed".into()));
            }
            Ok(w)
        })
    }

    /// One launch run (to find its session).
    pub fn launch_run(&self, actor: &Actor, run_id: i64) -> Result<LaunchRun> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            crate::perms::authorize(actor, None, &crate::perms::Action::Read, now)?;
            ldb::get_launch_run(tx, run_id)?.ok_or(Error::NotFound)
        })
    }

    /// What Continue would open: the run's live workspace folder and its
    /// Claude session id. Human only. Refused unless the task is open or in
    /// progress, the workspace is live, the run has a session and no launch
    /// of the task is still running.
    pub fn continue_target(&self, actor: &Actor, run_id: i64) -> Result<(PathBuf, String)> {
        self.store.tx(|tx| {
            super::projects::forbid_non_human(actor, self.clock.now())?;
            let run = ldb::get_launch_run(tx, run_id)?.ok_or(Error::NotFound)?;
            if ldb::has_unfinished_launch(tx, run.task_id)? {
                return Err(running(run.task_id));
            }
            let session = run.session_id.clone().ok_or_else(|| {
                Error::Invalid(format!("launch #{run_id} has no session to continue"))
            })?;
            let ws = run
                .workspace_id
                .map(|id| wdb::get_workspace(tx, id))
                .transpose()?
                .flatten()
                .filter(|w| w.removed_at.is_none())
                .ok_or_else(|| Error::Invalid(format!("launch #{run_id}'s workspace is gone")))?;
            let open = db::get_task(tx, run.task_id)?.is_some_and(|t| {
                matches!(
                    t.status,
                    Status::Open | Status::InProgress | Status::AwaitingReview
                )
            });
            if !open {
                return Err(Error::Invalid(
                    "the task is closed; reopen it to continue".into(),
                ));
            }
            Ok((PathBuf::from(ws.path), session))
        })
    }

    /// The live workspace a manual Remove would act on, before any folder is
    /// touched. Human only; refused while a launch of the task is running.
    pub fn workspace_for_removal(&self, actor: &Actor, id: i64) -> Result<TaskWorkspace> {
        self.store.tx(|tx| {
            super::projects::forbid_non_human(actor, self.clock.now())?;
            let w = load_ws(tx, id)?;
            if w.removed_at.is_some() {
                return Err(Error::Invalid("workspace already removed".into()));
            }
            if ldb::has_unfinished_launch(tx, w.task_id)? {
                return Err(running(w.task_id));
            }
            Ok(w)
        })
    }

    /// The user removed the workspace's folder by hand (any task status, kept
    /// or not): marks the row removed, logs `workspace_removed` by the human
    /// and deletes its Continue tokens and file. The "no launch running"
    /// check is repeated here, inside the transaction, so it cannot race a
    /// launch the scheduler just started.
    pub fn remove_workspace_manually(&self, actor: &Actor, id: i64) -> Result<()> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            super::projects::forbid_non_human(actor, now)?;
            let mut w = load_ws(tx, id)?;
            if w.removed_at.is_some() {
                return Err(Error::Invalid("workspace already removed".into()));
            }
            if ldb::has_unfinished_launch(tx, w.task_id)? {
                return Err(running(w.task_id));
            }
            wdb::mark_removed(tx, id, now)?;
            w.removed_at = Some(now);
            log_workspace(tx, actor, "workspace_removed", &w, now)?;
            crate::tokens::delete_workspace_tokens(tx, id)?;
            Ok(())
        })?;
        self.remove_continue_file(id);
        Ok(())
    }
}

fn running(task_id: i64) -> Error {
    Error::Invalid(format!("a launch is still running for #{task_id}"))
}
