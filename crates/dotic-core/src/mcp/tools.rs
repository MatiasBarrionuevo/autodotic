//! The MCP tools agents use. Arguments mirror `NewTask`/`TaskPatch`/
//! `TaskFilter` in snake_case with RFC 3339 dates; results are JSON text.
//! The actor always comes from the verified token (`auth::layer`), never
//! from tool arguments.

use crate::checks::{ApprovalState, Check, CheckDef, CheckRole, StopReason};
pub use crate::error::error_text;
use crate::proposals::{Proposal, ProposalField, ProposalState};
use crate::service::{
    EditOutcome, LauncherScope, NewTask, ProposalView, Service, TaskDetail, TaskPatch,
};
use crate::{
    ActivityEntry, Actor, AgentPolicy, Comment, Error, HandoffState, SourceContext, Status, Task,
    TaskFilter,
};
use chrono::{DateTime, Utc};
use http::request::Parts;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::Extension;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;

type ToolResult = std::result::Result<CallToolResult, ErrorData>;

/// Second content block of a `create_task` result that attached no check.
pub const CHECK_HINT: &str = "Tip: if finishing this task can be verified by a command (CI status, PR merged, deploy reachable, file exists), attach a check with propose_check(task_id, check) so the human is notified when it holds. Skip this if nothing can verify it.";

/// Distinguishes an absent field (`None`) from an explicit `null` (`Some(None)`).
fn double_option<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct ListTasksArgs {
    /// Only tasks in one of these statuses.
    #[serde(default)]
    pub status: Option<Vec<Status>>,
    /// Only tasks with this agent policy.
    #[serde(default)]
    pub policy: Option<AgentPolicy>,
    #[serde(default)]
    pub project: Option<String>,
    /// Only tasks currently claimed by this agent name.
    #[serde(default)]
    pub claimed_by: Option<String>,
    /// Only tasks due before this RFC 3339 time.
    #[serde(default)]
    pub due_before: Option<DateTime<Utc>>,
}

/// For tools without arguments; any argument is an error.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct ListLaunchersArgs {
    /// Only launchers usable for this task (its project's plus General).
    #[serde(default)]
    pub task_id: Option<i64>,
    /// Only this project's launchers plus the General ones.
    #[serde(default)]
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct TaskIdArgs {
    pub task_id: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct CreateTaskArgs {
    pub title: String,
    #[serde(default)]
    pub notes: String,
    /// RFC 3339 due date.
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
    /// RFC 3339 time for a one-shot reminder notification.
    #[serde(default)]
    pub remind_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Where this task came from (repo, branch, session link, note).
    #[serde(default)]
    pub source: Option<SourceContext>,
    /// Optional check to propose with the task (same shape as propose_check's
    /// `check`); it waits for human approval. Leave `handoff_launcher_id`
    /// unset; name the launcher in `handoff_launcher`.
    #[serde(default)]
    pub check: Option<CheckDef>,
    /// Name of an enabled launcher (see list_launchers) to hand the task to
    /// when the inline check's condition starts matching. Requires `check`.
    #[serde(default)]
    pub handoff_launcher: Option<String>,
}

/// Omitted fields are left unchanged; `null` clears a clearable field.
#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct UpdateTaskArgs {
    pub task_id: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<DateTime<Utc>>")]
    pub due_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<DateTime<Utc>>")]
    pub remind_at: Option<Option<DateTime<Utc>>>,
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<String>")]
    pub project: Option<Option<String>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// Agents may only set `human_only`.
    #[serde(default)]
    pub agent_policy: Option<AgentPolicy>,
    #[serde(default)]
    pub source: Option<SourceContext>,
    /// Only `"open"`: propose reopening a done human-only task.
    #[serde(default)]
    pub status: Option<ReopenStatus>,
}

/// The only status an agent can set through `update_task`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReopenStatus {
    Open,
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct AddCommentArgs {
    pub task_id: i64,
    pub text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct ProposeCheckArgs {
    pub task_id: i64,
    /// Leave `handoff_launcher_id` unset; name the launcher in `handoff_launcher`.
    pub check: CheckDef,
    /// Name of an enabled launcher (see list_launchers) to hand the task to
    /// when the check condition starts matching.
    #[serde(default)]
    pub handoff_launcher: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
// Unknown arguments are an error, not silently ignored.
#[serde(deny_unknown_fields)]
pub struct GetCheckRunsArgs {
    pub check_id: i64,
    /// Maximum runs to return (default 20).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// What an agent sees of a check: the definition and its approval state,
/// but not the approved hash.
#[derive(Debug, Serialize)]
struct AgentCheckView {
    id: i64,
    def: CheckDef,
    approval: ApprovalState,
    proposed_by: Actor,
    paused: bool,
    last_match: Option<bool>,
    next_run_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    handoff_launcher: Option<String>,
    stopped_reason: Option<StopReason>,
}

impl AgentCheckView {
    fn new(c: Check, names: &HashMap<i64, String>) -> Self {
        AgentCheckView {
            handoff_launcher: c
                .def
                .handoff_launcher_id
                .and_then(|id| names.get(&id).cloned()),
            stopped_reason: c.stopped_reason,
            id: c.id,
            def: c.def,
            approval: c.approval,
            proposed_by: c.proposed_by,
            paused: c.paused,
            last_match: c.last_match,
            next_run_at: c.next_run_at,
        }
    }
}

/// Points `check` at the enabled launcher named `name` (if any), looked up in
/// `scope`. Agents name launchers; a raw `handoff_launcher_id` is refused.
fn resolve_handoff_launcher(
    svc: &Service,
    actor: &Actor,
    check: &mut CheckDef,
    name: Option<String>,
    scope: &LauncherScope,
) -> crate::Result<()> {
    if check.handoff_launcher_id.is_some() {
        return Err(Error::Invalid(
            "use handoff_launcher (a launcher name) instead of handoff_launcher_id".into(),
        ));
    }
    if let Some(name) = name {
        let launcher = svc.resolve_launcher_name(actor, scope, &name)?;
        check.handoff_launcher_id = Some(launcher.id);
    }
    Ok(())
}

/// Launcher id -> name, for showing agents names instead of ids.
fn launcher_names(svc: &Service, actor: &Actor) -> crate::Result<HashMap<i64, String>> {
    Ok(svc
        .list_launchers(actor)?
        .into_iter()
        .map(|l| (l.id, l.name))
        .collect())
}

/// A task's hand-off as agents see it.
#[derive(Debug, Serialize)]
struct AgentHandoffView {
    state: HandoffState,
    at: Option<DateTime<Utc>>,
    launcher: Option<String>,
}

/// A history entry as agents see it: who did what and which fields changed,
/// instead of two full copies of the task (or check) per entry.
#[derive(Debug, Serialize)]
struct AgentActivityEntry {
    id: i64,
    actor: Actor,
    action: String,
    at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changes: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Fields never shown to agents in a diff: bookkeeping that changes on every
/// write, and the approval proof agents must never see.
const HIDDEN_FIELDS: [&str; 2] = ["updated_at", "approved_hash"];

/// `{field: {from, to}}` for each top-level field that differs. `None` when
/// the entry has no before/after pair (creation, deletion) or nothing changed.
fn changed_fields(
    before: Option<&serde_json::Value>,
    after: Option<&serde_json::Value>,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let (b, a) = (before?.as_object()?, after?.as_object()?);
    let mut out = serde_json::Map::new();
    let keys: std::collections::BTreeSet<&String> = b.keys().chain(a.keys()).collect();
    for k in keys {
        if HIDDEN_FIELDS.contains(&k.as_str()) {
            continue;
        }
        let (from, to) = (b.get(k), a.get(k));
        if from != to {
            out.insert(
                k.clone(),
                serde_json::json!({
                    "from": from.cloned().unwrap_or(serde_json::Value::Null),
                    "to": to.cloned().unwrap_or(serde_json::Value::Null),
                }),
            );
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Extra keys an entry carries next to the task: a failed launch's `reason`
/// is its first stderr line, launch output agents may not see on a
/// human-only task.
const LAUNCH_OUTPUT_FIELDS: [&str; 1] = ["reason"];

impl AgentActivityEntry {
    fn new(mut e: ActivityEntry, human_only: bool) -> Self {
        if human_only {
            for v in [e.before.as_mut(), e.after.as_mut()].into_iter().flatten() {
                if let Some(obj) = v.as_object_mut() {
                    for k in LAUNCH_OUTPUT_FIELDS {
                        obj.remove(k);
                    }
                }
            }
        }
        AgentActivityEntry {
            changes: changed_fields(e.before.as_ref(), e.after.as_ref()),
            id: e.id,
            actor: e.actor,
            action: e.action,
            at: e.at,
        }
    }
}

#[derive(Debug, Serialize)]
struct AgentTaskView {
    task: Task,
    comments: Vec<Comment>,
    activity: Vec<AgentActivityEntry>,
    handoff: AgentHandoffView,
    check: Option<AgentCheckView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_proposal: Option<ProposalView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_decided_proposal: Option<Proposal>,
}

impl AgentTaskView {
    fn new(d: TaskDetail, names: &HashMap<i64, String>) -> Self {
        let human_only = d.task.agent_policy == AgentPolicy::HumanOnly;
        AgentTaskView {
            handoff: AgentHandoffView {
                state: d.task.handoff.state,
                at: d.task.handoff.at,
                launcher: d
                    .task
                    .handoff
                    .launcher_id
                    .and_then(|id| names.get(&id).cloned()),
            },
            task: d.task,
            comments: d.comments,
            activity: d
                .activity
                .into_iter()
                .map(|e| AgentActivityEntry::new(e, human_only))
                .collect(),
            // Interim (Task 8 shows both roles): the ready check, else the done check.
            check: d
                .checks
                .ready
                .or(d.checks.done)
                .map(|c| AgentCheckView::new(c, names)),
            pending_proposal: d.proposals.into_iter().next(),
            last_decided_proposal: d.last_decided_proposal,
        }
    }
}

/// One field of a proposal for the status line: `status → done`,
/// `title → "Fix login"`, `due_at → 2026-12-01T10:00:00Z`, `project → none`,
/// `notes (edited)`.
fn proposed_value_text(f: ProposalField, v: &serde_json::Value) -> String {
    use serde_json::Value;
    let shown = match (f, v) {
        (ProposalField::Notes, _) => return "notes (edited)".into(),
        (_, Value::Null) => "none".into(),
        (
            ProposalField::Status | ProposalField::DueAt | ProposalField::RemindAt,
            Value::String(s),
        ) => s.clone(),
        _ => v.to_string(),
    };
    format!("{} \u{2192} {shown}", f.name())
}

/// Result texts for an edit: the task JSON when applied, otherwise a
/// plain-language status line (never "done") followed by the proposal JSON.
fn outcome_texts(outcome: EditOutcome) -> crate::Result<Vec<String>> {
    match outcome {
        EditOutcome::Applied(task) => Ok(vec![to_json(&task)?]),
        EditOutcome::Proposed(view) => {
            let p = &view.proposal;
            let first = if p.state == ProposalState::Withdrawn {
                format!(
                    "Proposal #{} withdrawn: every field is back to the task's current value; nothing is pending.",
                    p.id
                )
            } else {
                let fields: Vec<String> = p
                    .changes
                    .iter()
                    .map(|(f, c)| proposed_value_text(*f, &c.value))
                    .collect();
                format!(
                    "Pending human approval \u{2014} NOT applied yet. Proposal #{} now contains: {}.",
                    p.id,
                    fields.join(", ")
                )
            };
            Ok(vec![first, to_json(&view)?])
        }
    }
}

fn tool_error(text: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(text)]))
}

/// The agent `auth::layer` attached to this HTTP request.
fn actor(parts: &Parts) -> Option<Actor> {
    parts.extensions.get::<Actor>().cloned()
}

/// Runs a blocking service call and turns its outcome into a tool result
/// with one JSON text block.
async fn run<T, F>(parts: &Parts, f: F) -> ToolResult
where
    T: Serialize + Send + 'static,
    F: FnOnce(&Actor) -> crate::Result<T> + Send + 'static,
{
    run_texts(parts, move |actor| Ok(vec![to_json(&f(actor)?)?])).await
}

/// Runs a blocking service call that yields several text blocks.
async fn run_texts<F>(parts: &Parts, f: F) -> ToolResult
where
    F: FnOnce(&Actor) -> crate::Result<Vec<String>> + Send + 'static,
{
    let Some(actor) = actor(parts) else {
        return tool_error("Not allowed: unauthenticated");
    };
    match tokio::task::spawn_blocking(move || f(&actor)).await {
        Ok(Ok(texts)) => Ok(CallToolResult::success(
            texts.into_iter().map(ContentBlock::text).collect(),
        )),
        Ok(Err(e)) => tool_error(error_text(&e)),
        Err(_) => tool_error("Internal error"),
    }
}

/// Serialization failures surface as "Internal error".
fn to_json<T: Serialize>(value: &T) -> crate::Result<String> {
    serde_json::to_string(value).map_err(|e| Error::Io(std::io::Error::other(e)))
}

#[derive(Clone)]
pub struct DoticTools {
    service: Service,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl DoticTools {
    pub fn new(service: Service) -> Self {
        DoticTools {
            service,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "List tasks, optionally filtered by status, agent policy, project, claimant or due date; every task is readable."
    )]
    async fn list_tasks(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<ListTasksArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        let filter = TaskFilter {
            status: a.status,
            policy: a.policy,
            project: a.project,
            claimed_by: a.claimed_by,
            due_before: a.due_before,
        };
        run(&parts, move |actor| svc.list_tasks(actor, filter)).await
    }

    #[tool(
        description = "Get a task with its comments, activity history and check (with its approval state); every task is readable."
    )]
    async fn get_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            let d = svc.get_task(actor, a.task_id)?;
            Ok(AgentTaskView::new(d, &launcher_names(&svc, actor)?))
        })
        .await
    }

    #[tool(
        description = "Create a task, e.g. a follow-up you could not finish; tasks you create are always human-only until a human marks them agent-ok. If finishing it can be verified by a command (CI green, PR merged, deploy reachable, file exists), pass `check` too (same shape as propose_check's): it lands pending human approval and the human is notified when it holds. To hand the task to an agent once the check holds, also pass handoff_launcher (a name from list_launchers); a hand-off check lands pending too and nothing launches until a human approves it."
    )]
    async fn create_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<CreateTaskArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        let input = NewTask {
            title: a.title,
            notes: a.notes,
            due_at: a.due_at,
            remind_at: a.remind_at,
            project: a.project,
            tags: a.tags,
            source: a.source,
            agent_policy: None,
            review_required: None,
        };
        let check = a.check;
        let handoff_launcher = a.handoff_launcher;
        // The task doesn't exist yet: its project is the one named here.
        let scope = LauncherScope::Project(input.project.clone());
        run_texts(&parts, move |actor| {
            let check = match (check, handoff_launcher) {
                (Some(mut def), name) => {
                    resolve_handoff_launcher(&svc, actor, &mut def, name, &scope)?;
                    // Interim (Task 8 adds `role`): the role follows the mode.
                    Some((CheckRole::default_for(def.notify_mode), def))
                }
                (None, Some(_)) => {
                    return Err(Error::Invalid(
                        "handoff_launcher needs a check: pass `check` with the condition that triggers the hand-off".into(),
                    ))
                }
                (None, None) => None,
            };
            let (task, check) = svc.create_task_with_check(actor, input, check)?;
            let second = match check {
                Some(c) => to_json(&AgentCheckView::new(c, &launcher_names(&svc, actor)?))?,
                None => CHECK_HINT.to_string(),
            };
            Ok(vec![to_json(&task)?, second])
        })
        .await
    }

    #[tool(
        description = "Edit a task. On a human-only task this creates or updates a proposal the human must approve; nothing changes until then. On an agent-ok task you need an active claim. agent_policy can only be tightened to human_only; status accepts only \"open\" (propose reopening a done human-only task)."
    )]
    async fn update_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<UpdateTaskArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        let patch = TaskPatch {
            title: a.title,
            notes: a.notes,
            due_at: a.due_at,
            remind_at: a.remind_at,
            project: a.project,
            tags: a.tags,
            agent_policy: a.agent_policy,
            source: a.source,
            status: a.status.map(|ReopenStatus::Open| Status::Open),
            ..Default::default()
        };
        run_texts(&parts, move |actor| {
            outcome_texts(svc.edit_task(actor, a.task_id, patch)?)
        })
        .await
    }

    #[tool(
        description = "Add a comment to any task (progress notes, findings, hand-off context); it renews your claim if you hold one."
    )]
    async fn add_comment(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<AddCommentArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            svc.add_comment(actor, a.task_id, a.text)
        })
        .await
    }

    #[tool(
        description = "Only tasks marked agent-ok can be claimed; claims expire after 2h of inactivity."
    )]
    async fn claim_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| svc.claim_task(actor, a.task_id)).await
    }

    #[tool(
        description = "Give up your claim and return the task to open; you must hold the active claim."
    )]
    async fn release_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| svc.release_task(actor, a.task_id)).await
    }

    #[tool(
        description = "Mark a task done. On an agent-ok task you must hold an active claim; on a human-only task this proposes completion for the human to approve."
    )]
    async fn complete_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run_texts(&parts, move |actor| {
            outcome_texts(svc.complete_or_propose(actor, a.task_id)?)
        })
        .await
    }

    #[tool(
        description = "Withdraw your open edit proposal on a task (the human-only task is left unchanged); errors if you have none."
    )]
    async fn withdraw_proposal(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| svc.withdraw_proposal(actor, a.task_id)).await
    }

    #[tool(
        description = "Propose (or replace) the task's scheduled check. Use it when a task waits on something a command can test (CI status, PR merged, deploy reachable, file exists), so the human is notified instead of polling. Every proposal, with or without a command (a command-less check is a plain recurring reminder), waits for human approval in the app; nothing runs and commands never run until approved, and every proposal you make resets approval to pending. Set handoff_launcher (a name from list_launchers) to make it a hand-off check: once a human approves it, when the condition starts matching the task flips to agent-ok and the named launcher runs. Example, notify once PR 123's required CI checks pass: {\"task_id\": 42, \"check\": {\"command\": \"gh pr checks 123 --required\", \"working_dir\": \"/abs/path/to/repo\", \"schedule\": {\"type\": \"interval\", \"every_secs\": 600}, \"conditions\": [{\"type\": \"exit_code\", \"op\": \"eq\", \"value\": 0}], \"combinator\": \"all\", \"notify_mode\": \"on_match\", \"timeout_secs\": 60}}"
    )]
    async fn propose_check(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<ProposeCheckArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            let mut check = a.check;
            let scope = LauncherScope::Task(a.task_id);
            resolve_handoff_launcher(&svc, actor, &mut check, a.handoff_launcher, &scope)?;
            // Interim (Task 8 adds `role`): the role follows the mode.
            let role = CheckRole::default_for(check.notify_mode);
            let c = svc.set_check(actor, a.task_id, role, check)?;
            Ok(AgentCheckView::new(c, &launcher_names(&svc, actor)?))
        })
        .await
    }

    #[tool(
        description = "Projects Matias set up. Set a task's `project` to one of these names; hand-offs of that task can use its launchers and the General ones."
    )]
    async fn list_projects(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(_): Parameters<NoArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            let launchers = svc.list_launchers(actor)?;
            Ok(svc
                .list_projects(actor)?
                .into_iter()
                .map(|p| {
                    let names: Vec<&str> = launchers
                        .iter()
                        .filter(|l| l.enabled && l.project_id == Some(p.id))
                        .map(|l| l.name.as_str())
                        .collect();
                    serde_json::json!({
                        "name": p.name, "repo_path": p.repo_path,
                        "base_branch": p.base_branch, "launchers": names
                    })
                })
                .collect::<Vec<_>>())
        })
        .await
    }

    #[tool(
        description = "List the enabled launchers (name, is_default, command, project, needs_repo) that a hand-off check can name in propose_check or create_task. Launchers belong to a project (`project` is its name) or are General (`project` null, usable by every task). Pass `task_id` to list only those usable for that task (its project's plus General), or `project` for a project's plus General; not both."
    )]
    async fn list_launchers(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<ListLaunchersArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            let scope = match (a.task_id, a.project) {
                (Some(_), Some(_)) => {
                    return Err(Error::Invalid(
                        "pass either task_id or project, not both".into(),
                    ))
                }
                (Some(id), None) => LauncherScope::Task(id),
                (None, Some(p)) => LauncherScope::Project(Some(p)),
                (None, None) => LauncherScope::All,
            };
            let project_names: HashMap<i64, String> = svc
                .list_projects(actor)?
                .into_iter()
                .map(|p| (p.id, p.name))
                .collect();
            Ok(svc
                .launchers_in_scope(actor, &scope)?
                .into_iter()
                .filter(|l| l.enabled)
                .map(|l| {
                    serde_json::json!({
                        "name": l.name, "is_default": l.is_default, "command": l.command,
                        "project": l.project_id.and_then(|id| project_names.get(&id)),
                        "needs_repo": l.needs_repo
                    })
                })
                .collect::<Vec<_>>())
        })
        .await
    }

    #[tool(
        description = "Disarm a task's armed hand-off (scheduled or check-based); allowed on any task."
    )]
    async fn cancel_handoff(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| svc.cancel_handoff(actor, a.task_id)).await
    }

    #[tool(
        description = "List a check's recent runs, newest first; command output is included only for agent-ok tasks."
    )]
    async fn get_check_runs(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<GetCheckRunsArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        let limit = a.limit.unwrap_or(20);
        run(&parts, move |actor| {
            svc.get_check_runs(actor, a.check_id, limit)
        })
        .await
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "auto-dotic",
    instructions = "AuTo-DoTic is the human's to-do list. Record follow-ups you cannot finish with create_task; work on a task only after claim_task succeeds (agent-ok tasks only); never expect a proposed check command to run before a human approves it. When a follow-up can be verified by a command (CI, PR merged, deploy reachable, file exists), attach a check: create_task's check field, or propose_check later. It waits for human approval before it ever runs. On human-only tasks, update_task and complete_task create a proposal the human approves; tell the human it is pending, never that it is done."
)]
impl ServerHandler for DoticTools {}
