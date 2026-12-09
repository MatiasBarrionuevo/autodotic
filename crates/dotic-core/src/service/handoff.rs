//! Launcher management and hand-off bookkeeping.

use super::lifecycle::Hold;
use super::proposals::close_open_proposals;
use super::{is_blocked, json, load, log, project_for_task, Service};
use crate::checks::{ApprovalState, Check, CheckDef, CheckRole, RunOutput, StopReason};
use crate::launchers::{
    expand_command, validate_command, LaunchRun, LaunchTrigger, Launcher,
    DEFAULT_LAUNCH_TIMEOUT_SECS, TEST_MARKER,
};
use crate::perms::{authorize, Action};
use crate::store::checks as cdb;
use crate::store::launchers as ldb;
use crate::store::projects as pdb;
use crate::store::tasks as db;
use crate::tokens;
use crate::{
    ActivityEntry, Actor, AgentPolicy, Error, HandoffState, Result, Status, Task, TaskFilter,
};
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::Transaction;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Deserialize)]
pub struct LauncherInput {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub working_dir: Option<String>,
    /// `None` means the default of 1800 s.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    pub enabled: bool,
    /// `None` = General. Fixed once created; use `copy_launcher` to move.
    #[serde(default)]
    pub project_id: Option<i64>,
    #[serde(default)]
    pub needs_repo: bool,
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

/// A name is unique within its project and never shadows (or is shadowed by)
/// a General launcher: only launchers of two different projects may share one.
fn name_clashes(
    tx: &Transaction,
    name: &str,
    project_id: Option<i64>,
    own_id: Option<i64>,
) -> Result<bool> {
    Ok(ldb::list_launchers(tx)?.into_iter().any(|o| {
        Some(o.id) != own_id
            && o.name == name
            && (o.project_id == project_id || o.project_id.is_none() || project_id.is_none())
    }))
}

fn ensure_name_free(
    tx: &Transaction,
    name: &str,
    project_id: Option<i64>,
    own_id: Option<i64>,
) -> Result<()> {
    if name_clashes(tx, name, project_id, own_id)? {
        return Err(Error::Invalid(format!(
            "a launcher named \"{name}\" already exists"
        )));
    }
    Ok(())
}

/// Validates the input and returns (name, command, working_dir, timeout).
fn clean(
    tx: &Transaction,
    input: &LauncherInput,
    project_id: Option<i64>,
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
    if input.enabled && input.command.contains(TEST_MARKER) {
        return Err(Error::Invalid(format!(
            "replace {TEST_MARKER} with the real test command before enabling this launcher"
        )));
    }
    ensure_name_free(tx, &name, project_id, own_id)?;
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
            .any(|o| o.id != l.id && o.enabled && o.project_id.is_none())
    {
        return Err(Error::Invalid(
            "make another launcher the default first".into(),
        ));
    }
    Ok(())
}

fn is_live(t: &Task) -> bool {
    matches!(
        t.status,
        Status::Open | Status::InProgress | Status::AwaitingReview
    )
}

/// Why an automatic trigger (time, check match, when-ready) must wait
/// instead of firing: the task is awaiting review, or blocked. Held, not
/// failed: the trigger stays armed and fires once the task is back to Open
/// or unblocked. The human's Hand off now is never held.
fn held(tx: &Transaction, t: &Task) -> Result<Option<String>> {
    match super::lifecycle::hold(tx, t)? {
        None => Ok(None),
        Some(Hold::AwaitingReview) => Ok(Some(format!(
            "#{} is awaiting review; its hand-off waits",
            t.id
        ))),
        Some(Hold::Blocked) => super::lifecycle::blocked_reason(tx, t.id),
    }
}

/// The task's check if it is an armed check hand-off: the task is live and
/// the check hands off, hasn't stopped and isn't rejected (pending counts).
fn armed_check(tx: &Transaction, t: &Task) -> Result<Option<Check>> {
    if !is_live(t) {
        return Ok(None);
    }
    Ok(
        cdb::get_check_for_task(tx, t.id, CheckRole::Ready)?.filter(|c| {
            c.def.handoff_launcher_id.is_some()
                && c.stopped_reason.is_none()
                && c.approval != ApprovalState::Rejected
        }),
    )
}

/// The task's project launchers plus the General ones, enabled or not.
pub(crate) fn launchers_for_task(tx: &Transaction, t: &Task) -> Result<Vec<Launcher>> {
    let pid = project_for_task(tx, t)?.map(|p| p.id);
    Ok(ldb::list_launchers(tx)?
        .into_iter()
        .filter(|l| l.project_id.is_none() || l.project_id == pid)
        .collect())
}

/// The launcher, which must exist, be enabled and be in the task's scope.
/// Never substituted.
pub(crate) fn usable_for_task(tx: &Transaction, t: &Task, id: i64) -> Result<Launcher> {
    let l = ldb::get_launcher(tx, id)?
        .ok_or_else(|| Error::Invalid(format!("launcher {id} does not exist")))?;
    if !launchers_for_task(tx, t)?.iter().any(|o| o.id == id) {
        return Err(Error::Invalid(format!(
            "launcher \"{}\" can't be used for #{}",
            l.name, t.id
        )));
    }
    if !l.enabled {
        return Err(Error::Invalid(format!(
            "launcher \"{}\" is disabled",
            l.name
        )));
    }
    Ok(l)
}

pub(crate) fn launcher_by_name_for_task(
    tx: &Transaction,
    t: &Task,
    name: &str,
) -> Result<Option<Launcher>> {
    Ok(launchers_for_task(tx, t)?
        .into_iter()
        .find(|l| l.name == name))
}

/// The project's default launcher if usable for the task, else the app default.
fn default_launcher(tx: &Transaction, t: &Task) -> Result<Launcher> {
    if let Some(id) = project_for_task(tx, t)?.and_then(|p| p.default_launcher_id) {
        if let Ok(l) = usable_for_task(tx, t, id) {
            return Ok(l);
        }
    }
    ldb::list_launchers(tx)?
        .into_iter()
        .find(|l| l.project_id.is_none() && l.is_default && l.enabled)
        .ok_or_else(|| Error::Invalid("no default launcher is set".into()))
}

/// Arming a hand-off while a launch of the task is still running would let
/// the new trigger fire into (and overwrite) that launch, so it is refused.
pub(super) fn ensure_no_running_launch(tx: &Transaction, task_id: i64) -> Result<()> {
    if ldb::has_unfinished_launch(tx, task_id)? {
        return Err(Error::Invalid(format!(
            "a launch is still running for #{task_id}; wait for it to finish before arming a hand-off"
        )));
    }
    Ok(())
}

/// A human arming a hand-off check (setting or approving it): the
/// `check_handoff_def` rules, and no launch of the task may be running.
pub(super) fn check_handoff_arm(tx: &Transaction, task: &Task, def: &CheckDef) -> Result<()> {
    check_handoff_def(tx, task, def)?;
    if def.handoff_launcher_id.is_some() {
        ensure_no_running_launch(tx, task.id)?;
        pin_project(tx, task)?;
    }
    Ok(())
}

/// Records the project the hand-off is armed for; firing refuses if the
/// task's project has changed since.
fn pin_project(tx: &Transaction, task: &Task) -> Result<()> {
    let mut t = task.clone();
    t.handoff.project = task.project.clone();
    if t.handoff.project != task.handoff.project {
        db::update_task(tx, &t)?;
    }
    Ok(())
}

/// `set_check` rules for a hand-off definition: its launcher must be usable,
/// and the task must not already have a scheduled time hand-off.
pub(super) fn check_handoff_def(tx: &Transaction, task: &Task, def: &CheckDef) -> Result<()> {
    let Some(id) = def.handoff_launcher_id else {
        return Ok(());
    };
    usable_for_task(tx, task, id)?;
    if task.handoff.state == HandoffState::Scheduled {
        return Err(Error::Invalid(format!(
            "#{} already has a scheduled hand-off; cancel it first",
            task.id
        )));
    }
    Ok(())
}

/// A finished task can't hand off: a scheduled time hand-off is dropped.
/// Returns the task as stored.
pub(super) fn disarm_time_on_finish(
    tx: &Transaction,
    actor: &Actor,
    task: Task,
    now: DateTime<Utc>,
) -> Result<Task> {
    if is_live(&task) || task.handoff.state != HandoffState::Scheduled {
        return Ok(task);
    }
    let mut t = task.clone();
    t.handoff.at = None;
    t.handoff.launcher_id = None;
    t.handoff.project = None;
    t.handoff.state = HandoffState::None;
    t.updated_at = now;
    db::update_task(tx, &t)?;
    log(
        tx,
        actor,
        t.id,
        "handoff_cancelled",
        Some(&task),
        Some(&t),
        now,
    )?;
    Ok(t)
}

/// What the caller needs to start a launch that `hand_off` recorded.
#[derive(Debug, Clone)]
pub struct HandoffTicket {
    pub task: Task,
    pub launcher: Launcher,
    pub trigger: LaunchTrigger,
    pub run_id: i64,
    pub command: String,
    /// Set only when the command contains `{session_id}`.
    pub session_id: Option<String>,
    /// Set when the task's project has a repo.
    pub workspace: Option<WorkspacePlan>,
    /// Set when the command contains `{mcp_config}`.
    pub mcp: Option<LaunchMcp>,
}

/// What the runner needs to prepare the project's worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePlan {
    pub project_id: i64,
    pub repo_path: String,
    pub base_branch: Option<String>,
    pub setup_command: Option<String>,
    pub setup_timeout_secs: u64,
}

/// The per-run MCP config to write: the file path and the token it holds.
/// The plaintext token lives only in memory and in that file.
#[derive(Clone, PartialEq, Eq)]
pub struct LaunchMcp {
    pub path: PathBuf,
    pub token: String,
}

// Hand-written so the plaintext token never reaches a log or panic message.
impl std::fmt::Debug for LaunchMcp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchMcp")
            .field("path", &self.path)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// A random (version 4) UUID, lowercase, 8-4-4-4-12.
fn new_session_id() -> String {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// How a launch ended, as recorded by [`Service::finish_launch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// The task was done or awaiting review when the run ended.
    Completed,
    /// Exited 0 but the task isn't done.
    Incomplete,
    /// Non-zero exit, timeout or failure to start, with a one-line reason.
    Failed(String),
    /// Killed because the app shut down.
    Interrupted,
    /// The task was deleted while the launch ran.
    Gone,
}

/// The message of a refused hand-off, without the error kind prefix.
pub(crate) fn refusal_reason(e: &Error) -> String {
    match e {
        Error::Invalid(m) | Error::Forbidden(m) => m.clone(),
        other => other.to_string(),
    }
}

/// What [`Service::hand_off_on_match`] did.
// A short-lived return value, matched once by the scheduler; boxing the
// ticket would only add an allocation.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum CheckHandoff {
    /// Handed off: start the launch from the ticket.
    Fired(HandoffTicket),
    /// Refused while still armed: marked `Failed` with this reason.
    Failed(Task, String),
    /// The check changed or was disarmed since it ran: nothing happened.
    Skipped,
}

/// One line saying why a launch failed: the first non-empty stderr line,
/// else "timed out", else "interrupted", else the exit status.
pub fn failure_reason(out: &RunOutput, interrupted: bool) -> String {
    if let Some(line) = out.stderr.lines().map(str::trim).find(|l| !l.is_empty()) {
        return line.chars().take(200).collect();
    }
    if out.timed_out {
        return "timed out".into();
    }
    if interrupted {
        return "interrupted".into();
    }
    match out.exit_code {
        Some(code) => format!("exit code {code}"),
        None => "failed to run".into(),
    }
}

/// Sets the hand-off state to `Failed` and logs `handoff_failed` by the app,
/// with the reason next to the task in the entry's `after`.
fn record_failed(
    tx: &Transaction,
    before: &Task,
    mut t: Task,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<Task> {
    t.handoff.state = HandoffState::Failed;
    t.updated_at = now;
    db::update_task(tx, &t)?;
    let mut after = json(&t)?;
    if let Some(obj) = after.as_object_mut() {
        obj.insert("reason".into(), reason.into());
    }
    db::insert_activity(
        tx,
        &ActivityEntry {
            id: 0,
            task_id: Some(t.id),
            actor: Actor::System,
            action: "handoff_failed".into(),
            before: Some(json(before)?),
            after: Some(after),
            at: now,
        },
    )?;
    Ok(t)
}

/// `hand_off` inside the caller's transaction. Every refusal returns before
/// anything is written.
fn fire(
    tx: &Transaction,
    actor: &Actor,
    task_id: i64,
    launcher_id: Option<i64>,
    trigger: LaunchTrigger,
    mcp_dir: Option<&Path>,
    now: DateTime<Utc>,
) -> Result<HandoffTicket> {
    let before = load(tx, task_id)?;
    if !is_live(&before) {
        return Err(Error::Invalid(format!(
            "#{task_id} is finished; only open tasks can be handed off"
        )));
    }
    if trigger != LaunchTrigger::Manual {
        if let Some(why) = held(tx, &before)? {
            return Err(Error::Invalid(why));
        }
    }
    if ldb::has_unfinished_launch(tx, task_id)? {
        return Err(Error::Invalid(format!(
            "a launch is already running for #{task_id}"
        )));
    }
    let check = cdb::get_check_for_task(tx, task_id, CheckRole::Ready)?;
    // The trigger must still hold (it may have been disarmed since it
    // was selected) and fires only with the launcher it was armed with.
    if trigger != LaunchTrigger::Manual && before.handoff.project != before.project {
        return Err(Error::Invalid(
            "project changed since the hand-off was armed — re-arm it".into(),
        ));
    }
    let armed_with = match trigger {
        LaunchTrigger::Time => {
            let due = before.handoff.state == HandoffState::Scheduled
                && before.handoff.at.is_some_and(|at| at <= now);
            if !due {
                return Err(Error::Invalid(format!(
                    "#{task_id} has no due time hand-off"
                )));
            }
            before.handoff.launcher_id
        }
        LaunchTrigger::CheckMatch => {
            let c = check.as_ref().filter(|c| {
                c.is_runnable()
                    && c.stopped_reason.is_none()
                    && before.due_at.is_none_or(|d| now < d)
            });
            match c.and_then(|c| c.def.handoff_launcher_id) {
                Some(id) => Some(id),
                None => {
                    return Err(Error::Invalid(format!(
                        "#{task_id} has no approved, running hand-off check"
                    )))
                }
            }
        }
        LaunchTrigger::Manual => None,
    };
    if let (Some(armed), Some(asked)) = (armed_with, launcher_id) {
        if armed != asked {
            return Err(Error::Invalid(format!(
                "#{task_id} is armed with launcher {armed}, not {asked}"
            )));
        }
    }
    let launcher = match armed_with.or(launcher_id).or(before.handoff.launcher_id) {
        Some(id) => usable_for_task(tx, &before, id)?,
        None if trigger == LaunchTrigger::Manual => default_launcher(tx, &before)?,
        None => return Err(Error::Invalid(format!("#{task_id} has no launcher"))),
    };
    let project = project_for_task(tx, &before)?;
    let repo = project
        .as_ref()
        .and_then(|p| p.repo_path.as_deref().map(|r| (p, r)));
    if launcher.needs_repo && repo.is_none() {
        return Err(Error::Invalid(format!(
            "#{task_id} has no project repo; launcher '{}' needs one",
            launcher.name
        )));
    }
    let wants_mcp = launcher.command.contains("{mcp_config}");
    if wants_mcp && mcp_dir.is_none() {
        return Err(Error::Invalid("launch MCP folder is not configured".into()));
    }
    let session_id = launcher
        .command
        .contains("{session_id}")
        .then(new_session_id);
    let workspace = repo.map(|(p, r)| WorkspacePlan {
        project_id: p.id,
        repo_path: r.to_string(),
        base_branch: p.base_branch.clone(),
        setup_command: p.setup_command.clone(),
        setup_timeout_secs: p.setup_timeout_secs,
    });
    let add_dirs = project
        .as_ref()
        .map(|p| p.extra_dirs.clone())
        .unwrap_or_default();
    let mut t = before.clone();
    t.agent_policy = AgentPolicy::AgentOk;
    t.handoff.state = HandoffState::Fired;
    t.handoff.handed_off_at = Some(now);
    t.handoff.at = None;
    t.handoff.launcher_id = Some(launcher.id);
    t.updated_at = now;
    db::update_task(tx, &t)?;
    if let Some(mut c) = check {
        if c.def.handoff_launcher_id.is_some() && c.stopped_reason.is_none() {
            c.stopped_reason = Some(StopReason::HandedOff);
            cdb::update_check(tx, &c)?;
        }
    }
    // Inserted before expanding: the MCP token and config path need the run id.
    let run_id = ldb::insert_launch_run(
        tx,
        &LaunchRun {
            id: 0,
            task_id,
            launcher_id: Some(launcher.id),
            launcher_name: launcher.name.clone(),
            command: launcher.command.clone(),
            trigger,
            started_at: now,
            ended_at: None,
            output: None,
            interrupted: false,
            session_id: session_id.clone(),
            workspace_id: None,
        },
    )?;
    let mcp = match (wants_mcp, mcp_dir) {
        (true, Some(dir)) => {
            let (_, token) = tokens::create_token_tx(
                tx,
                &format!("launch #{run_id} ({})", launcher.name),
                now,
                Some(run_id),
                None,
            )?;
            Some(LaunchMcp {
                path: dir.join(format!("run-{run_id}.json")),
                token,
            })
        }
        _ => None,
    };
    let command = expand_command(
        &launcher.command,
        task_id,
        session_id.as_deref(),
        &add_dirs,
        mcp.as_ref().map(|m| m.path.as_path()),
    );
    ldb::set_launch_run_command(tx, run_id, &command)?;
    log(
        tx,
        actor,
        task_id,
        "handoff_fired",
        Some(&before),
        Some(&t),
        now,
    )?;
    // The task is agent-ok now: the agent edits it directly.
    close_open_proposals(tx, task_id, "task_agent_ok", &Actor::System, now)?;
    Ok(HandoffTicket {
        task: t,
        launcher,
        trigger,
        run_id,
        command,
        session_id,
        workspace,
        mcp,
    })
}

/// `mark_handoff_failed` inside the caller's transaction.
fn mark_failed(
    tx: &Transaction,
    task_id: i64,
    trigger: LaunchTrigger,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<Option<Task>> {
    let Some(before) = db::get_task(tx, task_id)? else {
        return Ok(None);
    };
    if !is_live(&before) {
        return Ok(None);
    }
    // A held trigger (in review or blocked) waits; it hasn't failed.
    if trigger != LaunchTrigger::Manual && held(tx, &before)?.is_some() {
        return Ok(None);
    }
    // A launch still running owns the hand-off state: a refusal now (e.g.
    // "a launch is already running") is not that launch's failure.
    if ldb::has_unfinished_launch(tx, task_id)? {
        return Ok(None);
    }
    let mut t = before.clone();
    match trigger {
        LaunchTrigger::Time => {
            let armed = before.handoff.state == HandoffState::Scheduled
                && before.handoff.at.is_some_and(|at| at <= now);
            if !armed {
                return Ok(None);
            }
            t.handoff.at = None;
        }
        LaunchTrigger::CheckMatch => {
            // Past due a check never hands off, so that refusal is
            // not a failure either.
            if before.due_at.is_some_and(|d| now >= d) {
                return Ok(None);
            }
            let Some(mut c) = cdb::get_check_for_task(tx, task_id, CheckRole::Ready)?.filter(|c| {
                c.def.handoff_launcher_id.is_some() && c.stopped_reason.is_none() && c.is_runnable()
            }) else {
                return Ok(None);
            };
            c.stopped_reason = Some(StopReason::HandedOff);
            cdb::update_check(tx, &c)?;
        }
        LaunchTrigger::Manual => return Ok(None),
    }
    record_failed(tx, &before, t, reason, now).map(Some)
}

/// Tasks with an armed hand-off on this launcher: a scheduled time hand-off,
/// or a live task whose still-running, non-rejected check hands off to it.
pub(crate) fn armed_launcher_users(tx: &Transaction, launcher_id: i64) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for t in db::list_tasks(tx, &TaskFilter::default())? {
        let time_armed = t.handoff.state == HandoffState::Scheduled
            && t.handoff.launcher_id == Some(launcher_id);
        let check_armed =
            armed_check(tx, &t)?.is_some_and(|c| c.def.handoff_launcher_id == Some(launcher_id));
        if time_armed || check_armed {
            out.push(t.id);
        }
    }
    Ok(out)
}

/// Which launchers a read of the launcher list covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherScope {
    /// Every launcher, whatever its project.
    All,
    /// The launchers usable for this task: its project's plus the General ones.
    Task(i64),
    /// The named project's launchers plus the General ones; `None` (no
    /// project) means the General ones only.
    Project(Option<String>),
}

impl Service {
    /// Launchers (enabled or not) within `scope`.
    pub fn launchers_in_scope(
        &self,
        actor: &Actor,
        scope: &LauncherScope,
    ) -> Result<Vec<Launcher>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::Read, now)?;
            match scope {
                LauncherScope::All => ldb::list_launchers(tx),
                LauncherScope::Task(id) => launchers_for_task(tx, &load(tx, *id)?),
                LauncherScope::Project(name) => {
                    let pid = match name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                        Some(n) => Some(
                            pdb::get_project_by_name(tx, n)?
                                .ok_or_else(|| Error::Invalid(format!("unknown project: {n}")))?
                                .id,
                        ),
                        None => None,
                    };
                    Ok(ldb::list_launchers(tx)?
                        .into_iter()
                        .filter(|l| l.project_id.is_none() || l.project_id == pid)
                        .collect())
                }
            }
        })
    }

    /// The enabled launcher called `name` within `scope`.
    pub fn resolve_launcher_name(
        &self,
        actor: &Actor,
        scope: &LauncherScope,
        name: &str,
    ) -> Result<Launcher> {
        let now = self.clock.now();
        let found = match scope {
            LauncherScope::Task(id) => self.store.tx(|tx| {
                authorize(actor, None, &Action::Read, now)?;
                launcher_by_name_for_task(tx, &load(tx, *id)?, name)
            })?,
            _ => self
                .launchers_in_scope(actor, scope)?
                .into_iter()
                .find(|l| l.name == name),
        };
        found
            .filter(|l| l.enabled)
            .ok_or_else(|| Error::Invalid(format!("unknown or disabled launcher: {name}")))
    }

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
            if let Some(pid) = input.project_id {
                if pdb::get_project(tx, pid)?.is_none() {
                    return Err(Error::Invalid(format!("project {pid} does not exist")));
                }
            }
            let (name, command, working_dir, timeout_secs) =
                clean(tx, &input, input.project_id, None)?;
            let has_default = ldb::list_launchers(tx)?.iter().any(|l| l.is_default);
            let mut l = Launcher {
                id: 0,
                name,
                command,
                working_dir,
                timeout_secs,
                is_default: input.enabled && !has_default && input.project_id.is_none(),
                enabled: input.enabled,
                project_id: input.project_id,
                needs_repo: input.needs_repo,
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
            let (name, command, working_dir, timeout_secs) =
                clean(tx, &input, before.project_id, Some(id))?;
            let mut l = Launcher {
                name,
                command,
                working_dir,
                timeout_secs,
                enabled: input.enabled,
                needs_repo: input.needs_repo,
                updated_at: now,
                ..before.clone()
            };
            if before.enabled && !l.enabled {
                ensure_not_in_use(tx, &before)?;
                ensure_default_replaceable(tx, &before)?;
                l.is_default = false;
            } else if l.enabled
                && l.project_id.is_none()
                && !ldb::list_launchers(tx)?.iter().any(|o| o.is_default)
            {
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

    /// Human only: copies a launcher into a project (or to General). The copy
    /// is disabled and never the default; a taken name gets ` (2)`, ` (3)`...
    pub fn copy_launcher(
        &self,
        actor: &Actor,
        id: i64,
        to_project: Option<i64>,
    ) -> Result<Launcher> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let src = load_launcher(tx, id)?;
            if let Some(pid) = to_project {
                if pdb::get_project(tx, pid)?.is_none() {
                    return Err(Error::Invalid(format!("project {pid} does not exist")));
                }
            }
            let mut name = src.name.clone();
            let mut n = 2;
            while name_clashes(tx, &name, to_project, None)? {
                name = format!("{} ({n})", src.name);
                n += 1;
            }
            let mut l = Launcher {
                id: 0,
                name,
                is_default: false,
                enabled: false,
                project_id: to_project,
                created_at: now,
                updated_at: now,
                ..src
            };
            l.id = ldb::insert_launcher(tx, &l)?;
            log_launcher(tx, actor, "launcher_created", None, Some(&l), now)?;
            Ok(l)
        })
    }

    pub fn set_default_launcher(&self, actor: &Actor, id: i64) -> Result<Launcher> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::ManageLaunchers, now)?;
            let target = load_launcher(tx, id)?;
            if target.project_id.is_some() {
                return Err(Error::Invalid(
                    "only a General launcher can be the default; a project's default is set on the project"
                        .into(),
                ));
            }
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

    /// Most recent launch runs first, for exactly one of a task or a launcher.
    pub fn list_launch_runs(
        &self,
        actor: &Actor,
        task_id: Option<i64>,
        launcher_id: Option<i64>,
        limit: usize,
    ) -> Result<Vec<LaunchRun>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            authorize(actor, None, &Action::Read, now)?;
            match (task_id, launcher_id) {
                (Some(t), None) => ldb::list_launch_runs(tx, t, limit),
                (None, Some(l)) => ldb::list_launch_runs_for_launcher(tx, l, limit),
                _ => Err(Error::Invalid(
                    "give exactly one of task_id or launcher_id".into(),
                )),
            }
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

    /// Human only: arms a time hand-off. `None` resolves to the current
    /// default launcher now, and that id is stored.
    pub fn set_handoff(
        &self,
        actor: &Actor,
        task_id: i64,
        at: DateTime<Utc>,
        launcher_id: Option<i64>,
    ) -> Result<Task> {
        match actor {
            Actor::Human => {}
            Actor::Agent(_) => {
                return Err(Error::Forbidden("agents cannot schedule hand-offs".into()))
            }
            Actor::System => {
                return Err(Error::Forbidden(
                    "the system actor cannot schedule hand-offs".into(),
                ))
            }
        }
        let now = self.clock.now();
        if at <= now {
            return Err(Error::Invalid("hand-off time must be in the future".into()));
        }
        self.store.tx(|tx| {
            let before = load(tx, task_id)?;
            if !is_live(&before) {
                return Err(Error::Invalid(format!(
                    "#{task_id} is finished; only open tasks can be handed off"
                )));
            }
            ensure_no_running_launch(tx, task_id)?;
            if armed_check(tx, &before)?.is_some() {
                return Err(Error::Invalid(format!(
                    "#{task_id} already hands off from its check; cancel that first"
                )));
            }
            let launcher = match launcher_id {
                Some(id) => usable_for_task(tx, &before, id)?,
                None => default_launcher(tx, &before)?,
            };
            let mut t = before.clone();
            t.handoff.at = Some(at);
            t.handoff.launcher_id = Some(launcher.id);
            t.handoff.project = before.project.clone();
            t.handoff.state = HandoffState::Scheduled;
            t.updated_at = now;
            db::update_task(tx, &t)?;
            log(
                tx,
                actor,
                task_id,
                "handoff_armed",
                Some(&before),
                Some(&t),
                now,
            )?;
            Ok(t)
        })
    }

    /// Any actor (agents included): disarms the task's armed hand-off,
    /// whether a scheduled time hand-off or a hand-off check.
    pub fn cancel_handoff(&self, actor: &Actor, task_id: i64) -> Result<Task> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let before = load(tx, task_id)?;
            authorize(actor, Some(&before), &Action::CancelHandoff, now)?;
            let time_armed = before.handoff.state == HandoffState::Scheduled;
            let check = armed_check(tx, &before)?;
            if !time_armed && check.is_none() {
                return Err(Error::Invalid(format!("#{task_id} has no armed hand-off")));
            }
            let mut t = before.clone();
            if time_armed {
                t.handoff.at = None;
                t.handoff.launcher_id = None;
                t.handoff.project = None;
                t.handoff.state = HandoffState::None;
                t.updated_at = now;
                db::update_task(tx, &t)?;
            }
            if let Some(mut c) = check {
                c.stopped_reason = Some(StopReason::Cancelled);
                cdb::update_check(tx, &c)?;
            }
            log(
                tx,
                actor,
                task_id,
                "handoff_cancelled",
                Some(&before),
                Some(&t),
                now,
            )?;
            Ok(t)
        })
    }

    /// Fires a hand-off in one transaction: flips the task to agent-ok,
    /// disarms every trigger on it and records an unfinished `LaunchRun`.
    /// The caller starts the launch from the returned ticket. Humans and the
    /// app (time and check triggers) may fire; agents never.
    pub fn hand_off(
        &self,
        actor: &Actor,
        task_id: i64,
        launcher_id: Option<i64>,
        trigger: LaunchTrigger,
    ) -> Result<HandoffTicket> {
        if let Actor::Agent(_) = actor {
            return Err(Error::Forbidden("agents cannot hand off tasks".into()));
        }
        let now = self.clock.now();
        self.store.tx(|tx| {
            fire(
                tx,
                actor,
                task_id,
                launcher_id,
                trigger,
                self.launch_mcp_dir.as_deref(),
                now,
            )
        })
    }

    /// Ids of open or in-progress tasks whose scheduled time hand-off is
    /// due. A blocked task's waits, and so does one awaiting review: it
    /// fires on the first tick after it unblocks or goes back to Open.
    pub fn due_handoffs(&self) -> Result<Vec<i64>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let filter = TaskFilter {
                status: Some(vec![Status::Open, Status::InProgress]),
                ..Default::default()
            };
            let mut ids = Vec::new();
            for t in db::list_tasks(tx, &filter)? {
                let due = t.handoff.state == HandoffState::Scheduled
                    && t.handoff.at.is_some_and(|at| at <= now);
                if due && !is_blocked(tx, t.id)? {
                    ids.push(t.id);
                }
            }
            Ok(ids)
        })
    }

    /// The run ended before its launcher started (workspace, setup or MCP
    /// config failure, or cancelled meanwhile): no session was ever created,
    /// so Read and Continue must not offer one. Call before `finish_launch`.
    pub fn forget_launch_session(&self, run_id: i64) -> Result<()> {
        self.store.tx(|tx| ldb::clear_run_session(tx, run_id))
    }

    /// Records how a launch ended. A task that is done (or awaiting review)
    /// by then is `Completed` whatever the exit (the agent finished the work, then
    /// exited non-zero, timed out or was killed); the run keeps its exit code.
    /// Otherwise a failure (timed out or a non-zero exit) sets the hand-off
    /// `Failed`; exit 0 on a task that isn't done sets it `Incomplete`. The
    /// state only changes while it still says `Fired`, so a hand-off armed
    /// meanwhile is never overwritten.
    pub fn finish_launch(
        &self,
        run_id: i64,
        output: RunOutput,
        interrupted: bool,
    ) -> Result<LaunchOutcome> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            // Runs are deleted with their task.
            let Some(run) = ldb::get_launch_run(tx, run_id)? else {
                return Ok(LaunchOutcome::Gone);
            };
            ldb::finish_launch_run(tx, run_id, now, &output, interrupted)?;
            tokens::delete_launch_tokens(tx, run_id)?;
            let Some(before) = db::get_task(tx, run.task_id)? else {
                return Ok(LaunchOutcome::Gone);
            };
            let fired = before.handoff.state == HandoffState::Fired;
            if matches!(before.status, Status::Done | Status::AwaitingReview) {
                return Ok(LaunchOutcome::Completed);
            }
            if interrupted || output.timed_out || output.exit_code != Some(0) {
                let reason = failure_reason(&output, interrupted);
                let outcome = if interrupted {
                    LaunchOutcome::Interrupted
                } else {
                    LaunchOutcome::Failed(reason.clone())
                };
                if fired {
                    record_failed(tx, &before, before.clone(), &reason, now)?;
                }
                return Ok(outcome);
            }
            if fired {
                let mut t = before.clone();
                t.handoff.state = HandoffState::Incomplete;
                t.updated_at = now;
                db::update_task(tx, &t)?;
                log(
                    tx,
                    &Actor::System,
                    t.id,
                    "handoff_incomplete",
                    Some(&before),
                    Some(&t),
                    now,
                )?;
            }
            Ok(LaunchOutcome::Incomplete)
        })
    }

    /// At startup: marks every launch run that never finished (the app quit
    /// mid-launch) as interrupted and their hand-offs `Failed`. Returns the
    /// affected task ids.
    pub fn recover_interrupted_launches(&self) -> Result<Vec<i64>> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let mut ids = Vec::new();
            for run in ldb::mark_unfinished_interrupted(tx, now)? {
                tokens::delete_launch_tokens(tx, run.id)?;
                if ids.contains(&run.task_id) {
                    continue;
                }
                ids.push(run.task_id);
                if let Some(before) = db::get_task(tx, run.task_id)? {
                    // A task the agent completed didn't fail.
                    if before.handoff.state == HandoffState::Fired && before.status != Status::Done
                    {
                        record_failed(tx, &before, before.clone(), "interrupted", now)?;
                    }
                }
            }
            Ok(ids)
        })
    }

    /// Deletes the token minted for a launch run (the launch ended or never
    /// started).
    pub fn delete_launch_tokens(&self, run_id: i64) -> Result<()> {
        self.store.tx(|tx| tokens::delete_launch_tokens(tx, run_id))
    }

    /// The MCP config for "Continue in Terminal" on a run that has a
    /// workspace. The Continue token's plaintext is gone after the file is
    /// written, so any earlier one is deleted and a new one is minted under
    /// the run's own token name, tied to the workspace and deleted with it.
    /// The returned path is `<mcp_dir>/continue-ws-<workspace id>.json`; the
    /// caller (which knows the MCP port) writes the file with `write_config`.
    pub fn continue_mcp(&self, run_id: i64, mcp_dir: &Path) -> Result<LaunchMcp> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let run = ldb::get_launch_run(tx, run_id)?.ok_or(Error::NotFound)?;
            let ws = run.workspace_id.ok_or_else(|| {
                Error::Invalid(format!("launch #{run_id} has no workspace to continue in"))
            })?;
            let live = crate::store::workspaces::get_workspace(tx, ws)?
                .is_some_and(|w| w.removed_at.is_none());
            let open = db::get_task(tx, run.task_id)?.is_some_and(|t| is_live(&t));
            if !live || !open {
                return Err(Error::Invalid(format!(
                    "launch #{run_id}'s workspace is gone or its task is closed; nothing to continue in"
                )));
            }
            tokens::delete_workspace_tokens(tx, ws)?;
            let (_, token) = tokens::create_token_tx(
                tx,
                &format!("launch #{run_id} ({})", run.launcher_name),
                now,
                None,
                Some(ws),
            )?;
            Ok(LaunchMcp {
                path: mcp_dir.join(format!("continue-ws-{ws}.json")),
                token,
            })
        })
    }

    /// The app could not fire a hand-off (`hand_off` refused it): marks it
    /// `Failed` so it doesn't retry, without ever substituting a launcher.
    /// A no-op returning `None` unless the trigger is still armed (time: the
    /// task is still scheduled and due; check: the task isn't past due and its
    /// check still hands off, is approved and hasn't stopped), so a race with cancel, complete
    /// or delete never reports a false failure. Manual launches have no
    /// trigger to disarm and are never marked here.
    pub fn mark_handoff_failed(
        &self,
        task_id: i64,
        trigger: LaunchTrigger,
        reason: &str,
    ) -> Result<Option<Task>> {
        let now = self.clock.now();
        self.store
            .tx(|tx| mark_failed(tx, task_id, trigger, reason, now))
    }

    /// The app's check-match hand-off after check `check_id` ran definition
    /// `ran_hash` and matched, in one transaction. If the check was replaced
    /// or edited since (a different hash, even only its launcher), the match
    /// belongs to an old definition and nothing happens. Otherwise this is
    /// `hand_off(System, …, CheckMatch)` with the check's launcher, and a
    /// refusal is `mark_handoff_failed`. A task awaiting review or blocked
    /// since the run started (re-checked here) is `Skipped`: the check stays
    /// armed and fires on a later match.
    pub fn hand_off_on_match(&self, check_id: i64, ran_hash: &str) -> Result<CheckHandoff> {
        let now = self.clock.now();
        self.store.tx(|tx| {
            let Some(c) = cdb::get_check(tx, check_id)? else {
                return Ok(CheckHandoff::Skipped);
            };
            if c.current_hash() != ran_hash {
                return Ok(CheckHandoff::Skipped);
            }
            let trigger = LaunchTrigger::CheckMatch;
            match fire(
                tx,
                &Actor::System,
                c.task_id,
                c.def.handoff_launcher_id,
                trigger,
                self.launch_mcp_dir.as_deref(),
                now,
            ) {
                Ok(ticket) => Ok(CheckHandoff::Fired(ticket)),
                // Refusals return before `fire` writes anything.
                Err(e @ (Error::Invalid(_) | Error::Forbidden(_) | Error::NotFound)) => {
                    let reason = refusal_reason(&e);
                    Ok(match mark_failed(tx, c.task_id, trigger, &reason, now)? {
                        Some(t) => CheckHandoff::Failed(t, reason),
                        None => CheckHandoff::Skipped,
                    })
                }
                Err(e) => Err(e),
            }
        })
    }

    /// Fires the hand-off of every approved, unstopped, command-less ready
    /// check whose task is live, not awaiting review and no longer blocked, each exactly like
    /// [`Service::hand_off_on_match`] in its own transaction. Returns what
    /// each did, without the skipped ones: start a launch from each
    /// `Fired` ticket and announce each `Failed`.
    pub fn fire_ready_on_unblock(&self) -> Result<Vec<CheckHandoff>> {
        let now = self.clock.now();
        let armed = self.store.tx(|tx| {
            let mut out = Vec::new();
            for c in cdb::list_by_role(tx, CheckRole::Ready)? {
                if !c.def.hands_off_when_unblocked() {
                    continue;
                }
                let task = load(tx, c.task_id)?;
                if is_live(&task) && c.is_runnable_at(&task, now) && held(tx, &task)?.is_none() {
                    out.push((c.id, c.current_hash()));
                }
            }
            Ok(out)
        })?;
        let mut out = Vec::new();
        for (id, hash) in armed {
            match self.hand_off_on_match(id, &hash)? {
                CheckHandoff::Skipped => {}
                done => out.push(done),
            }
        }
        Ok(out)
    }
}
