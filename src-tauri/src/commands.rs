//! Tauri commands for the UI. Every call acts as `Actor::Human`; mutations
//! publish `"data-changed"` so the UI refreshes.

use crate::settings::Settings;
use crate::startup::McpServer;
use crate::{notifier, tray};
use chrono::{DateTime, Utc};
use dotic_core::checks::{Check, CheckDef, CheckRole, CheckRun, TestOutcome};
use dotic_core::launch_mcp;
use dotic_core::launchers::{LaunchRun, LaunchTrigger, Launcher};
use dotic_core::lifecycle::PullRequest;
use dotic_core::notify::{Level, Notification, Notifier, NotifyKind};
use dotic_core::projects::{Project, TaskWorkspace};
use dotic_core::prs::{can_merge_prs, parse_blocker_ref, BlockerRef};
use dotic_core::service::ProjectInput;
use dotic_core::service::{
    ApproveAllResult, BlockerView, DuplicateCandidate, EditOutcome, LauncherInput, NewTask,
    ProposalView, Service, TaskDetail, TaskPatch,
};
use dotic_core::tokens::{self, AgentToken};
use dotic_core::transcript::{self, TranscriptEntry};
use dotic_core::workspace::{self, ShellGit};
use dotic_core::{
    ActivityEntry, Actor, AgentPolicy, Comment, SourceContext, Status, Store, Task, TaskFilter,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt as _;

pub const DATA_CHANGED: &str = "data-changed";

pub struct AppState {
    pub service: Service,
    pub store: Arc<Store>,
    pub mcp: Arc<McpServer>,
    pub scheduler: Arc<dotic_core::scheduler::Scheduler>,
    /// Shared with the scheduler, which reads the PR poll interval live.
    pub settings: Arc<Mutex<Settings>>,
    pub settings_path: PathBuf,
    /// Last published data fingerprint; the poller emits when it moves.
    pub fingerprint: Mutex<Option<dotic_core::service::DataFingerprint>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Emits `"data-changed"` and refreshes the tray counts, recording the
/// current fingerprint so the poller does not publish the same change again.
pub fn publish_change(app: &AppHandle) {
    let state = app.state::<AppState>();
    if let Ok(fp) = state.service.data_fingerprint() {
        *lock(&state.fingerprint) = Some(fp);
    }
    if let Err(e) = app.emit(DATA_CHANGED, ()) {
        eprintln!("emit {DATA_CHANGED} failed: {e}");
    }
    tray::refresh(app);
}

/// Poller step: publishes changes made outside the UI (MCP, scheduler).
pub fn publish_if_changed(app: &AppHandle) {
    let state = app.state::<AppState>();
    let fp = match state.service.data_fingerprint() {
        Ok(fp) => fp,
        Err(e) => {
            eprintln!("data fingerprint failed: {e}");
            return;
        }
    };
    if *lock(&state.fingerprint) != Some(fp) {
        publish_change(app);
    }
}

type CmdResult<T> = Result<T, String>;

fn err(e: dotic_core::Error) -> String {
    e.to_string()
}

/// Runs blocking core work (database, possibly git) off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> dotic_core::Result<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)
}

const HUMAN: Actor = Actor::Human;

// ---- DTOs --------------------------------------------------------------

/// Missing field -> `None` (unchanged); `null` -> `Some(None)` (clear).
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TaskFilterDto {
    pub status: Option<Vec<Status>>,
    pub policy: Option<AgentPolicy>,
    pub project: Option<String>,
    pub claimed_by: Option<String>,
    pub due_before: Option<DateTime<Utc>>,
}

impl From<TaskFilterDto> for TaskFilter {
    fn from(f: TaskFilterDto) -> Self {
        TaskFilter {
            status: f.status,
            policy: f.policy,
            project: f.project,
            claimed_by: f.claimed_by,
            due_before: f.due_before,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct NewTaskDto {
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub remind_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source: Option<SourceContext>,
    #[serde(default)]
    pub agent_policy: Option<AgentPolicy>,
    #[serde(default)]
    pub review_required: Option<bool>,
    #[serde(default)]
    pub ticket: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub out_of_scope: String,
}

impl From<NewTaskDto> for NewTask {
    fn from(n: NewTaskDto) -> Self {
        NewTask {
            title: n.title,
            notes: n.notes,
            due_at: n.due_at,
            remind_at: n.remind_at,
            project: n.project,
            tags: n.tags,
            source: n.source,
            agent_policy: n.agent_policy,
            review_required: n.review_required,
            ticket: n.ticket,
            branch: n.branch,
            out_of_scope: n.out_of_scope,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskPatchDto {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub due_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub remind_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "double_option")]
    pub project: Option<Option<String>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub agent_policy: Option<AgentPolicy>,
    #[serde(default)]
    pub source: Option<SourceContext>,
    #[serde(default)]
    pub status: Option<Status>,
    /// Any PR reference form; `null` unlinks.
    #[serde(default, deserialize_with = "double_option")]
    pub pr_url: Option<Option<String>>,
    #[serde(default)]
    pub review_required: Option<bool>,
    /// `null` clears.
    #[serde(default, deserialize_with = "double_option")]
    pub ticket: Option<Option<String>>,
    /// `null` clears.
    #[serde(default, deserialize_with = "double_option")]
    pub branch: Option<Option<String>>,
    #[serde(default)]
    pub out_of_scope: Option<String>,
}

impl From<TaskPatchDto> for TaskPatch {
    fn from(p: TaskPatchDto) -> Self {
        TaskPatch {
            title: p.title,
            notes: p.notes,
            due_at: p.due_at,
            remind_at: p.remind_at,
            project: p.project,
            tags: p.tags,
            agent_policy: p.agent_policy,
            source: p.source,
            status: p.status,
            pr_url: p.pr_url,
            review_required: p.review_required,
            ticket: p.ticket,
            branch: p.branch,
            out_of_scope: p.out_of_scope,
        }
    }
}

/// A check plus the hash of its current definition; the UI passes that hash
/// back to `approve_check` as proof of what it displayed.
#[derive(Debug, Serialize)]
pub struct CheckDto {
    #[serde(flatten)]
    pub check: Check,
    pub current_hash: String,
}

impl From<Check> for CheckDto {
    fn from(check: Check) -> Self {
        CheckDto {
            current_hash: check.current_hash(),
            check,
        }
    }
}

/// A task in the list, flattened, plus whether it has a check (any state),
/// for the ⏱ marker.
#[derive(Debug, Serialize)]
pub struct TaskListItemDto {
    #[serde(flatten)]
    pub task: Task,
    pub has_check: bool,
    pub blockers: Vec<dotic_core::service::BlockerView>,
    /// True while any blocker is uncleared.
    pub blocked: bool,
    pub pr: Option<PullRequest>,
}

impl From<dotic_core::service::TaskListEntry> for TaskListItemDto {
    fn from(e: dotic_core::service::TaskListEntry) -> Self {
        TaskListItemDto {
            task: e.task,
            has_check: e.has_check,
            blockers: e.blockers,
            blocked: e.blocked,
            pr: e.pr,
        }
    }
}

/// A task's checks, at most one per role.
#[derive(Debug, Serialize)]
pub struct TaskChecksDto {
    pub ready: Option<CheckDto>,
    pub done: Option<CheckDto>,
}

#[derive(Debug, Serialize)]
pub struct TaskDetailDto {
    pub task: Task,
    pub comments: Vec<Comment>,
    pub activity: Vec<ActivityEntry>,
    pub checks: TaskChecksDto,
    pub proposals: Vec<ProposalView>,
    pub blockers: Vec<BlockerView>,
    /// True while any blocker is uncleared.
    pub blocked: bool,
    /// The linked PR as last polled; `None` with no link.
    pub pr: Option<PullRequest>,
}

impl TaskDetailDto {
    fn new(d: TaskDetail, pr: Option<PullRequest>) -> Self {
        TaskDetailDto {
            task: d.task,
            comments: d.comments,
            activity: d.activity,
            checks: TaskChecksDto {
                ready: d.checks.ready.map(CheckDto::from),
                done: d.checks.done.map(CheckDto::from),
            },
            proposals: d.proposals,
            blockers: d.blockers,
            blocked: d.blocked,
            pr,
        }
    }
}

/// A launcher plus the ids of tasks whose armed hand-off uses it.
#[derive(Debug, Serialize)]
pub struct LauncherDto {
    #[serde(flatten)]
    pub launcher: Launcher,
    pub used_by: Vec<i64>,
    /// Whether the command can merge PRs (the UI warns when it can).
    pub can_merge_prs: bool,
}

fn launcher_dto(state: &AppState, launcher: Launcher) -> CmdResult<LauncherDto> {
    let used_by = state
        .service
        .launcher_users(&HUMAN, launcher.id)
        .map_err(err)?;
    let can_merge_prs = can_merge_prs(&launcher.command);
    Ok(LauncherDto {
        launcher,
        used_by,
        can_merge_prs,
    })
}

#[derive(Debug, Serialize)]
pub struct PendingCheckDto {
    pub task: Task,
    pub check: CheckDto,
}

/// An open proposal with its task and whether the task has a check.
#[derive(Debug, Serialize)]
pub struct PendingProposalDto {
    pub task: Task,
    pub proposal: ProposalView,
    pub has_check: bool,
}

#[derive(Debug, Serialize)]
pub struct SkippedProposalDto {
    pub id: i64,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct ApproveAllResultDto {
    pub approved: Vec<i64>,
    pub skipped: Vec<SkippedProposalDto>,
}

impl From<ApproveAllResult> for ApproveAllResultDto {
    fn from(r: ApproveAllResult) -> Self {
        ApproveAllResultDto {
            approved: r.approved,
            skipped: r
                .skipped
                .into_iter()
                .map(|(id, reason)| SkippedProposalDto { id, reason })
                .collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TokenDto {
    pub id: i64,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

impl From<AgentToken> for TokenDto {
    fn from(t: AgentToken) -> Self {
        TokenDto {
            id: t.id,
            name: t.name,
            created_at: t.created_at,
            last_used_at: t.last_used_at,
            revoked: t.revoked,
        }
    }
}

/// `plaintext` is shown once; only its hash is stored.
#[derive(Debug, Serialize)]
pub struct CreatedTokenDto {
    pub token: TokenDto,
    pub plaintext: String,
}

/// A live workspace plus what removing it would lose, computed on demand.
#[derive(Debug, Serialize)]
pub struct TaskWorkspaceDto {
    #[serde(flatten)]
    pub workspace: TaskWorkspace,
    pub unsaved: Option<String>,
}

// ---- Commands ----------------------------------------------------------

#[tauri::command]
pub async fn list_tasks(
    state: State<'_, AppState>,
    filter: Option<TaskFilterDto>,
) -> CmdResult<Vec<TaskListItemDto>> {
    let filter = filter.unwrap_or_default().into();
    let tasks = state
        .service
        .list_tasks_with_lifecycle(&HUMAN, filter)
        .map_err(err)?;
    Ok(tasks.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn get_task(state: State<'_, AppState>, id: i64) -> CmdResult<TaskDetailDto> {
    let detail = state.service.get_task(&HUMAN, id).map_err(err)?;
    let pr = state.service.pr_status(&HUMAN, id).map_err(err)?;
    Ok(TaskDetailDto::new(detail, pr))
}

#[tauri::command]
pub async fn create_task(
    app: AppHandle,
    state: State<'_, AppState>,
    input: NewTaskDto,
) -> CmdResult<Task> {
    // May run git (written-branch check): keep it off the async threads.
    let service = state.service.clone();
    let t = blocking(move || service.create_task(&HUMAN, input.into())).await?;
    publish_change(&app);
    Ok(t)
}

/// Possible duplicates of task `task_id` (at most 3), for the hint after quick add.
#[tauri::command]
pub async fn similar_tasks(
    state: State<'_, AppState>,
    task_id: i64,
) -> CmdResult<Vec<DuplicateCandidate>> {
    state.service.similar_tasks(&HUMAN, task_id).map_err(err)
}

#[tauri::command]
pub async fn update_task(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    patch: TaskPatchDto,
) -> CmdResult<Task> {
    let service = state.service.clone();
    let t = blocking(move || service.update_task(&HUMAN, id, patch.into())).await?;
    publish_change(&app);
    Ok(t)
}

#[tauri::command]
pub async fn add_comment(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    text: String,
) -> CmdResult<Comment> {
    let c = state.service.add_comment(&HUMAN, id, text).map_err(err)?;
    publish_change(&app);
    Ok(c)
}

#[tauri::command]
pub async fn delete_task(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.service.delete_task(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn set_check(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
    role: CheckRole,
    def: CheckDef,
) -> CmdResult<CheckDto> {
    let c = state
        .service
        .set_check(&HUMAN, task_id, role, def)
        .map_err(err)?;
    publish_change(&app);
    Ok(c.into())
}

fn parse_refs(refs: &[String]) -> CmdResult<Vec<BlockerRef>> {
    refs.iter()
        .map(|r| parse_blocker_ref(r).map_err(err))
        .collect()
}

/// Each ref is `#30`/`30` (a task) or any PR reference form.
#[tauri::command]
pub async fn add_blockers(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
    refs: Vec<String>,
) -> CmdResult<Task> {
    let refs = parse_refs(&refs)?;
    let t = state
        .service
        .add_blockers(&HUMAN, task_id, refs)
        .map_err(err)?;
    publish_change(&app);
    Ok(t)
}

#[tauri::command]
pub async fn remove_blockers(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
    refs: Vec<String>,
) -> CmdResult<Task> {
    let refs = parse_refs(&refs)?;
    let out = state
        .service
        .remove_blockers(&HUMAN, task_id, refs)
        .map_err(err)?;
    publish_change(&app);
    match out {
        EditOutcome::Applied(t) => Ok(t),
        // Only an agent's removal is proposed; the human's is applied.
        EditOutcome::Proposed(_) => Err("blocker removal was queued as a proposal".into()),
    }
}

/// Polls the PR on the next scheduler tick, outside the interval.
#[tauri::command]
pub async fn check_pr_now(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
) -> CmdResult<()> {
    state.service.check_pr_now(&HUMAN, &url).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn approve_check(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    expected_hash: String,
) -> CmdResult<CheckDto> {
    let c = state
        .service
        .approve_check(&HUMAN, id, &expected_hash)
        .map_err(err)?;
    publish_change(&app);
    Ok(c.into())
}

#[tauri::command]
pub async fn reject_check(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<CheckDto> {
    let c = state.service.reject_check(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(c.into())
}

#[tauri::command]
pub async fn delete_check(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.service.delete_check(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

/// "Test": runs the given definition (the editor's unsaved form, or a
/// pending check) and reports what it found. Changes nothing, so there is
/// nothing to publish. Human-only: no MCP tool calls this.
#[tauri::command]
pub async fn test_check(
    state: State<'_, AppState>,
    role: CheckRole,
    def: CheckDef,
) -> CmdResult<TestOutcome> {
    state.scheduler.test_def(role, &def).await.map_err(err)
}

#[tauri::command]
pub async fn run_now(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    // Errors surface here; the run itself (which may hand off and wait on a
    // launcher) continues in the background.
    let run = crate::startup::run_check_now(&state.service, &state.scheduler, id).map_err(err);
    publish_change(&app);
    let run = run?;
    tauri::async_runtime::spawn(async move {
        if let Err(e) = run.await {
            eprintln!("run now failed: {e}");
        }
        publish_change(&app);
    });
    Ok(())
}

#[tauri::command]
pub async fn list_launchers(state: State<'_, AppState>) -> CmdResult<Vec<LauncherDto>> {
    let all = state.service.list_launchers(&HUMAN).map_err(err)?;
    all.into_iter().map(|l| launcher_dto(&state, l)).collect()
}

#[tauri::command]
pub async fn create_launcher(
    app: AppHandle,
    state: State<'_, AppState>,
    input: LauncherInput,
) -> CmdResult<LauncherDto> {
    let l = state.service.create_launcher(&HUMAN, input).map_err(err)?;
    publish_change(&app);
    launcher_dto(&state, l)
}

#[tauri::command]
pub async fn update_launcher(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    input: LauncherInput,
) -> CmdResult<LauncherDto> {
    let l = state
        .service
        .update_launcher(&HUMAN, id, input)
        .map_err(err)?;
    publish_change(&app);
    launcher_dto(&state, l)
}

#[tauri::command]
pub async fn delete_launcher(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.service.delete_launcher(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn set_default_launcher(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> CmdResult<LauncherDto> {
    let l = state
        .service
        .set_default_launcher(&HUMAN, id)
        .map_err(err)?;
    publish_change(&app);
    launcher_dto(&state, l)
}

#[tauri::command]
pub async fn set_handoff(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
    at: DateTime<Utc>,
    launcher_id: Option<i64>,
) -> CmdResult<Task> {
    let t = state
        .service
        .set_handoff(&HUMAN, task_id, at, launcher_id)
        .map_err(err)?;
    publish_change(&app);
    Ok(t)
}

#[tauri::command]
pub async fn cancel_handoff(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
) -> CmdResult<Task> {
    let t = state.service.cancel_handoff(&HUMAN, task_id).map_err(err)?;
    publish_change(&app);
    Ok(t)
}

/// Hands the task off now (also "Launch again"): the hand-off is recorded
/// before returning, the launch runs in the background.
#[tauri::command]
pub async fn hand_off_now(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: i64,
    launcher_id: Option<i64>,
) -> CmdResult<Task> {
    let ticket = state
        .service
        .hand_off(&HUMAN, task_id, launcher_id, LaunchTrigger::Manual)
        .map_err(err)?;
    let task = ticket.task.clone();
    publish_change(&app);
    let scheduler = state.scheduler.clone();
    tauri::async_runtime::spawn(async move {
        scheduler.launch(ticket).await;
        publish_change(&app);
    });
    Ok(task)
}

/// Runs of exactly one of a task (hand-off panel) or a launcher (Settings).
#[tauri::command]
pub async fn list_launch_runs(
    state: State<'_, AppState>,
    task_id: Option<i64>,
    launcher_id: Option<i64>,
    limit: usize,
) -> CmdResult<Vec<LaunchRun>> {
    state
        .service
        .list_launch_runs(&HUMAN, task_id, launcher_id, limit)
        .map_err(err)
}

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> CmdResult<Vec<Project>> {
    state.service.list_projects(&HUMAN).map_err(err)
}

#[tauri::command]
pub async fn create_project(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ProjectInput,
) -> CmdResult<Project> {
    let input = workspace::validate_repo(&ShellGit::new(), input).await?;
    let p = state.service.create_project(&HUMAN, input).map_err(err)?;
    publish_change(&app);
    Ok(p)
}

#[tauri::command]
pub async fn update_project(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    input: ProjectInput,
) -> CmdResult<Project> {
    let input = workspace::validate_repo(&ShellGit::new(), input).await?;
    let p = state
        .service
        .update_project(&HUMAN, id, input)
        .map_err(err)?;
    publish_change(&app);
    Ok(p)
}

#[tauri::command]
pub async fn delete_project(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.service.delete_project(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn unconfigured_projects(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    state.service.unconfigured_project_names().map_err(err)
}

#[tauri::command]
pub async fn copy_launcher(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    to_project: Option<i64>,
) -> CmdResult<LauncherDto> {
    let l = state
        .service
        .copy_launcher(&HUMAN, id, to_project)
        .map_err(err)?;
    publish_change(&app);
    launcher_dto(&state, l)
}

/// The task's live workspaces, each with what removing it would lose.
#[tauri::command]
pub async fn task_workspaces(
    state: State<'_, AppState>,
    task_id: i64,
) -> CmdResult<Vec<TaskWorkspaceDto>> {
    let all = state
        .service
        .task_workspaces(&HUMAN, task_id)
        .map_err(err)?;
    let git = ShellGit::new();
    let mut out = Vec::with_capacity(all.len());
    for workspace in all {
        // A missing folder or a failing git leaves "unknown" (null).
        let unsaved = workspace::unsaved_work(&git, Path::new(&workspace.path))
            .await
            .ok()
            .flatten();
        out.push(TaskWorkspaceDto { workspace, unsaved });
    }
    Ok(out)
}

/// Removes the workspace's folder and marks it removed. Without `force`, work
/// that would be lost returns `unsaved: <reason>` so the UI can offer
/// "Remove anyway".
#[tauri::command]
pub async fn remove_workspace(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    force: bool,
) -> CmdResult<()> {
    // The scheduler holds the workspace's cleanup slot for the whole removal,
    // so a launch that fires meanwhile waits instead of running in a deleted
    // folder.
    let result = state
        .scheduler
        .remove_workspace_manually(&HUMAN, id, force)
        .await;
    publish_change(&app);
    result?;
    Ok(())
}

/// Reveals the workspace folder in the file manager. The path is only ever a
/// separate process argument.
#[tauri::command]
pub async fn open_workspace(state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    let w = state
        .service
        .live_workspace_by_id(&HUMAN, id)
        .map_err(err)?;
    let mut cmd = reveal_command(Path::new(&w.path));
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't open {}: {e}", w.path))
}

fn reveal_command(path: &Path) -> std::process::Command {
    if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg("-R").arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    }
}

/// The run's saved Claude session as transcript entries; `None` when the run
/// has no session or its file is gone.
#[tauri::command]
pub async fn read_transcript(
    state: State<'_, AppState>,
    run_id: i64,
) -> CmdResult<Option<Vec<TranscriptEntry>>> {
    let run = state.service.launch_run(&HUMAN, run_id).map_err(err)?;
    let Some(session) = run.session_id else {
        return Ok(None);
    };
    let Some(home) = std::env::var_os("HOME") else {
        return Ok(None);
    };
    Ok(read_session(&PathBuf::from(home).join(".claude"), &session))
}

fn read_session(claude_home: &Path, session_id: &str) -> Option<Vec<TranscriptEntry>> {
    let file = transcript::find_transcript(claude_home, session_id)?;
    let text = std::fs::read_to_string(file).ok()?;
    Some(transcript::parse_transcript(&text))
}

/// Resumes the run's Claude session in a new Terminal window, with the run's
/// own MCP identity. Task text never reaches the shell: the folder, session
/// id and config path are separate `osascript` arguments, quoted there with
/// `quoted form of`.
#[tauri::command]
pub async fn continue_session(state: State<'_, AppState>, run_id: i64) -> CmdResult<()> {
    if !cfg!(target_os = "macos") {
        return Err("Continue is only supported on macOS".into());
    }
    let (dir, session) = state.service.continue_target(&HUMAN, run_id).map_err(err)?;
    let port = state.mcp.current_port();
    if port == 0 {
        return Err("the AuTo-DoTic MCP server isn't running".into());
    }
    let mcp_dir = state
        .service
        .launch_mcp_dir()
        .ok_or("launch MCP folder is not configured")?
        .to_path_buf();
    let m = state.service.continue_mcp(run_id, &mcp_dir).map_err(err)?;
    launch_mcp::write_config(&m.path, port, &m.token)
        .map_err(|e| format!("couldn't write the MCP config: {e}"))?;
    let mut cmd = std::process::Command::new("osascript");
    cmd.args(continue_osascript_args(&dir, &session, &m.path));
    let out = tauri::async_runtime::spawn_blocking(move || cmd.output())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("couldn't run osascript: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Terminal didn't open: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// argv for `osascript`: the script lines, then (folder, session id, config).
fn continue_osascript_args(dir: &Path, session: &str, config: &Path) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = [
        "-e",
        "on run argv",
        "-e",
        "tell application \"Terminal\" to do script (\"cd \" & quoted form of item 1 of argv & \" && claude --resume \" & quoted form of item 2 of argv & \" --mcp-config \" & quoted form of item 3 of argv)",
        "-e",
        "tell application \"Terminal\" to activate",
        "-e",
        "end run",
    ]
    .iter()
    .map(Into::into)
    .collect();
    a.push(dir.into());
    a.push(session.into());
    a.push(config.into());
    a
}

#[tauri::command]
pub async fn list_pending_checks(state: State<'_, AppState>) -> CmdResult<Vec<PendingCheckDto>> {
    let pending = state.service.list_pending_checks(&HUMAN).map_err(err)?;
    Ok(pending
        .into_iter()
        .map(|(task, check)| PendingCheckDto {
            task,
            check: check.into(),
        })
        .collect())
}

#[tauri::command]
pub async fn list_open_proposals(state: State<'_, AppState>) -> CmdResult<Vec<PendingProposalDto>> {
    let open = state.service.list_open_proposals(&HUMAN).map_err(err)?;
    Ok(open
        .into_iter()
        .map(|(task, proposal, has_check)| PendingProposalDto {
            task,
            proposal,
            has_check,
        })
        .collect())
}

#[tauri::command]
pub async fn approve_proposal(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    version: i64,
) -> CmdResult<Task> {
    let t = state
        .service
        .approve_proposal(&HUMAN, id, version)
        .map_err(err)?;
    publish_change(&app);
    Ok(t)
}

#[tauri::command]
pub async fn reject_proposal(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    state.service.reject_proposal(&HUMAN, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn approve_all_proposals(
    app: AppHandle,
    state: State<'_, AppState>,
    items: Vec<(i64, i64)>,
) -> CmdResult<ApproveAllResultDto> {
    let r = state.service.approve_all(&HUMAN, &items).map_err(err)?;
    publish_change(&app);
    Ok(r.into())
}

#[tauri::command]
pub async fn get_check_runs(
    state: State<'_, AppState>,
    id: i64,
    limit: usize,
) -> CmdResult<Vec<CheckRun>> {
    state.service.get_check_runs(&HUMAN, id, limit).map_err(err)
}

#[tauri::command]
pub async fn list_tokens(state: State<'_, AppState>) -> CmdResult<Vec<TokenDto>> {
    let all = tokens::list_tokens(&state.store).map_err(err)?;
    Ok(all.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn create_token(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
) -> CmdResult<CreatedTokenDto> {
    let (token, plaintext) =
        tokens::create_token(&state.store, &name, state.service.now()).map_err(err)?;
    publish_change(&app);
    Ok(CreatedTokenDto {
        token: token.into(),
        plaintext,
    })
}

#[tauri::command]
pub async fn revoke_token(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    tokens::revoke_token(&state.store, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn delete_token(app: AppHandle, state: State<'_, AppState>, id: i64) -> CmdResult<()> {
    tokens::delete_token(&state.store, id).map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn test_notification(app: AppHandle, level: Level) -> CmdResult<()> {
    if !matches!(level, Level::Urgent | Level::Normal) {
        return Err("Only Urgent and Normal can be tested".into());
    }
    // Shown like a real pop-up but never recorded in Activity.
    notifier::TauriNotifier::new(app).notify(Notification {
        title: "Test notification".into(),
        body: "Notifications are working.".into(),
        task_id: 0,
        kind: NotifyKind::Reminder,
        level,
    });
    Ok(())
}

#[tauri::command]
pub async fn list_notifications(
    state: State<'_, AppState>,
) -> CmdResult<Vec<dotic_core::model::NotificationRecord>> {
    state.service.list_notifications(200).map_err(err)
}

#[tauri::command]
pub async fn unseen_notification_count(state: State<'_, AppState>) -> CmdResult<usize> {
    state.service.unseen_notification_count().map_err(err)
}

#[tauri::command]
pub async fn mark_notifications_seen(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.service.mark_notifications_seen().map_err(err)?;
    publish_change(&app);
    Ok(())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> CmdResult<Settings> {
    Ok(lock(&state.settings).clone())
}

/// Applies and saves the settings. A port change first binds the new port;
/// only then is the old server stopped and the new port saved. If the new
/// port cannot be bound the old server and saved port stay, the other
/// settings are still applied, a notification is shown and the error is
/// returned.
#[tauri::command]
pub async fn set_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> CmdResult<()> {
    settings.validate()?;
    let old = lock(&state.settings).clone();
    if settings.launch_at_login != old.launch_at_login {
        apply_autostart(&app, settings.launch_at_login)?;
    }
    let mut applied = settings.clone();
    let mut port_error = None;
    if settings.mcp_port != old.mcp_port {
        if let Err(msg) = state.mcp.start(settings.mcp_port).await {
            applied.mcp_port = old.mcp_port;
            port_error = Some(msg);
        }
    }
    applied
        .save(&state.settings_path)
        .map_err(|e| format!("couldn't save settings: {e}"))?;
    let owner_changed = applied.owner_changed_from(&old);
    *lock(&state.settings) = applied;
    if owner_changed {
        // Generated branches follow the new prefix (written ones stay).
        // Clearing the owner leaves them as they are. The settings are
        // already saved, so a failure here is logged and notified, never
        // returned: that would read as a failed save and skip the port error.
        let service = state.service.clone();
        match blocking(move || service.on_owner_changed()).await {
            Ok(0) => {}
            Ok(_) => publish_change(&app),
            Err(e) => {
                eprintln!("settings: regenerating branches failed: {e}");
                notifier::notify_system(
                    &app,
                    &format!("Settings saved, but updating branch names failed: {e}"),
                );
            }
        }
    }
    if let Some(msg) = port_error {
        notifier::notify_system(&app, &msg);
        return Err(msg);
    }
    Ok(())
}

/// Makes the OS login item match `enabled`.
pub fn apply_autostart(app: &AppHandle, enabled: bool) -> CmdResult<()> {
    let auto = app.autolaunch();
    let result = if enabled {
        auto.enable()
    } else {
        auto.disable()
    };
    result.map_err(|e| format!("couldn't change launch at login: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dotic_core::checks::{CheckDef, Combinator, NotifyMode, Schedule};
    use dotic_core::{AgentPolicy, Status};
    use serde_json::json;

    #[test]
    fn task_patch_dto_tells_missing_from_null_from_value() {
        let p: TaskPatchDto = serde_json::from_value(json!({
            "title": "New",
            "due_at": null,
            "remind_at": "2026-11-29T10:00:00Z",
            "status": "done"
        }))
        .unwrap();
        let p: TaskPatch = p.into();
        assert_eq!(p.title.as_deref(), Some("New"));
        assert_eq!(p.due_at, Some(None), "null clears");
        assert!(p.remind_at.unwrap().is_some(), "value sets");
        assert_eq!(p.project, None, "missing leaves unchanged");
        assert_eq!(p.notes, None);
        assert_eq!(p.status, Some(Status::Done));
    }

    #[test]
    fn dtos_carry_ticket_branch_and_out_of_scope() {
        let p: TaskPatchDto = serde_json::from_value(
            json!({ "ticket": "AB-1", "branch": null, "out_of_scope": "no refactors" }),
        )
        .unwrap();
        let p: TaskPatch = p.into();
        assert_eq!(p.ticket, Some(Some("AB-1".into())));
        assert_eq!(p.branch, Some(None), "null clears");
        assert_eq!(p.out_of_scope.as_deref(), Some("no refactors"));
        let p: TaskPatch = TaskPatchDto::default().into();
        assert!(p.ticket.is_none() && p.branch.is_none() && p.out_of_scope.is_none());
        let n: NewTaskDto = serde_json::from_value(
            json!({ "title": "t", "ticket": "AB-1", "branch": "mx/x", "out_of_scope": "o" }),
        )
        .unwrap();
        let n: NewTask = n.into();
        assert_eq!(n.ticket.as_deref(), Some("AB-1"));
        assert_eq!(n.branch.as_deref(), Some("mx/x"));
        assert_eq!(n.out_of_scope, "o");
    }

    #[test]
    fn new_task_dto_fills_defaults() {
        let n: NewTaskDto = serde_json::from_value(json!({ "title": "Buy milk" })).unwrap();
        let n: NewTask = n.into();
        assert_eq!(n.title, "Buy milk");
        assert_eq!(n.notes, "");
        assert!(n.tags.is_empty());
        assert!(n.source.is_none() && n.agent_policy.is_none() && n.due_at.is_none());
        let n: NewTaskDto =
            serde_json::from_value(json!({ "title": "x", "agent_policy": "agent_ok" })).unwrap();
        assert_eq!(NewTask::from(n).agent_policy, Some(AgentPolicy::AgentOk));
    }

    #[test]
    fn task_filter_dto_maps_every_field() {
        let f: TaskFilterDto = serde_json::from_value(json!({
            "status": ["open", "in_progress"],
            "policy": "human_only",
            "project": "api",
            "claimed_by": "claude-code",
            "due_before": "2026-11-29T00:00:00Z"
        }))
        .unwrap();
        let f: TaskFilter = f.into();
        assert_eq!(f.status, Some(vec![Status::Open, Status::InProgress]));
        assert_eq!(f.policy, Some(AgentPolicy::HumanOnly));
        assert_eq!(f.project.as_deref(), Some("api"));
        assert_eq!(f.claimed_by.as_deref(), Some("claude-code"));
        assert!(f.due_before.is_some());
        let empty: TaskFilter = serde_json::from_value::<TaskFilterDto>(json!({}))
            .unwrap()
            .into();
        assert!(empty.status.is_none() && empty.due_before.is_none());
    }

    fn sample_check() -> Check {
        Check {
            role: dotic_core::checks::CheckRole::Done,
            id: 7,
            task_id: 3,
            def: CheckDef {
                command: Some("df -h".into()),
                working_dir: None,
                schedule: Some(Schedule::Interval { every_secs: 900 }),
                conditions: vec![],
                combinator: Combinator::All,
                notify_mode: NotifyMode::OnMatch,
                timeout_secs: 60,
                handoff_launcher_id: None,
            },
            approval: dotic_core::checks::ApprovalState::Pending,
            approved_hash: None,
            approved_at: None,
            proposed_by: dotic_core::Actor::Agent("claude-code".into()),
            paused: false,
            last_match: None,
            next_run_at: None,
            stopped_reason: None,
            run_requested: false,
        }
    }

    #[test]
    fn check_dto_carries_current_hash_next_to_check_fields() {
        let c = sample_check();
        let v = serde_json::to_value(CheckDto::from(c.clone())).unwrap();
        assert_eq!(v["current_hash"], json!(c.current_hash()));
        assert_eq!(v["id"], json!(7));
        assert_eq!(v["approval"], json!("pending"));
        assert_eq!(v["def"]["command"], json!("df -h"));
    }

    #[test]
    fn task_list_item_dto_flattens_task_and_adds_has_check() {
        let now = chrono::Utc::now();
        let t = Task {
            id: 4,
            title: "Check disk".into(),
            notes: String::new(),
            status: Status::Open,
            agent_policy: AgentPolicy::HumanOnly,
            due_at: None,
            remind_at: None,
            project: None,
            tags: vec![],
            created_by: dotic_core::Actor::Human,
            source: None,
            claim: None,
            created_at: now,
            handoff: Default::default(),
            pr_url: None,
            review_required: false,
            pr_linked_at: None,
            pr_linked_by: None,
            ticket: None,
            branch: None,
            branch_generated: false,
            out_of_scope: String::new(),
            updated_at: now,
        };
        let v = serde_json::to_value(TaskListItemDto::from(dotic_core::service::TaskListEntry {
            task: t,
            has_check: true,
            blockers: vec![],
            blocked: false,
            pr: None,
        }))
        .unwrap();
        assert_eq!(v["id"], json!(4));
        assert_eq!(v["title"], json!("Check disk"));
        assert_eq!(v["status"], json!("open"));
        assert_eq!(v["has_check"], json!(true));
        assert_eq!(v["blocked"], json!(false));
        assert_eq!(v["blockers"], json!([]));
        assert!(v["pr"].is_null());
        assert!(v.get("task").is_none(), "task fields are flattened");
    }

    #[test]
    fn token_dto_maps_fields_and_never_has_a_hash() {
        let t = AgentToken {
            id: 1,
            name: "cc".into(),
            created_at: chrono::Utc::now(),
            last_used_at: None,
            revoked: true,
        };
        let v = serde_json::to_value(TokenDto::from(t)).unwrap();
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["created_at", "id", "last_used_at", "name", "revoked"]
        );
        assert_eq!(v["revoked"], json!(true));
    }

    #[test]
    fn osascript_gets_paths_and_session_as_separate_arguments() {
        let evil = Path::new("/w/a b; rm -rf ~/'x'");
        let a = continue_osascript_args(
            evil,
            "0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d",
            Path::new("/c.json"),
        );
        assert_eq!(a.len(), 11);
        assert_eq!(a[8], evil.as_os_str());
        assert_eq!(a[9], "0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d");
        assert_eq!(a[10], "/c.json");
        // None of the script lines carries a path or id.
        assert!(a[..8]
            .iter()
            .all(|l| !l.to_string_lossy().contains("rm -rf")));
        assert_eq!(a[1], "on run argv");
        assert!(a[3]
            .to_string_lossy()
            .contains("quoted form of item 3 of argv"));
    }

    #[test]
    fn reveal_passes_the_path_as_one_argument() {
        let c = reveal_command(Path::new("/w/a b"));
        let args: Vec<_> = c.get_args().collect();
        assert_eq!(args.last().unwrap(), &Path::new("/w/a b").as_os_str());
    }

    #[test]
    fn read_session_is_none_for_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_session(dir.path(), "0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d").is_none());
        let p = dir.path().join("projects").join("x");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(
            p.join("0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d.jsonl"),
            "{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
        )
        .unwrap();
        let got = read_session(dir.path(), "0b9c1a2e-3d4f-4a5b-8c6d-7e8f9a0b1c2d").unwrap();
        assert_eq!(got, vec![TranscriptEntry::User { text: "hi".into() }]);
    }

    #[test]
    fn approve_all_proposals_reports_skipped() {
        let r = dotic_core::service::ApproveAllResult {
            approved: vec![1],
            skipped: vec![(2, "changed since you looked".into())],
        };
        let v = serde_json::to_value(ApproveAllResultDto::from(r)).unwrap();
        assert_eq!(
            v,
            json!({"approved": [1], "skipped": [{"id": 2, "reason": "changed since you looked"}]})
        );
    }
}
