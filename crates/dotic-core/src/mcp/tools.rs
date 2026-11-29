//! The MCP tools agents use. Arguments mirror `NewTask`/`TaskPatch`/
//! `TaskFilter` in snake_case with RFC 3339 dates; results are JSON text.
//! The actor always comes from the verified token (`auth::layer`), never
//! from tool arguments.

use crate::checks::{ApprovalState, Check, CheckDef};
use crate::service::{NewTask, Service, TaskDetail, TaskPatch};
use crate::{
    ActivityEntry, Actor, AgentPolicy, Comment, Error, SourceContext, Status, Task, TaskFilter,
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
    /// `check`); it waits for human approval.
    #[serde(default)]
    pub check: Option<CheckDef>,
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
    pub check: CheckDef,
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
}

impl From<Check> for AgentCheckView {
    fn from(c: Check) -> Self {
        AgentCheckView {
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

impl From<ActivityEntry> for AgentActivityEntry {
    fn from(e: ActivityEntry) -> Self {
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
    check: Option<AgentCheckView>,
}

impl From<TaskDetail> for AgentTaskView {
    fn from(d: TaskDetail) -> Self {
        AgentTaskView {
            task: d.task,
            comments: d.comments,
            activity: d
                .activity
                .into_iter()
                .map(AgentActivityEntry::from)
                .collect(),
            check: d.check.map(AgentCheckView::from),
        }
    }
}

/// The text agents see for a failed call; database details are not leaked.
pub fn error_text(e: &Error) -> String {
    match e {
        Error::Forbidden(m) => format!("Not allowed: {m}"),
        Error::NotFound => "Not found".into(),
        Error::Invalid(m) => format!("Invalid: {m}"),
        Error::Db(_) | Error::Io(_) => "Internal error".into(),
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
            svc.get_task(actor, a.task_id).map(AgentTaskView::from)
        })
        .await
    }

    #[tool(
        description = "Create a task, e.g. a follow-up you could not finish; tasks you create are always human-only until a human marks them agent-ok. If finishing it can be verified by a command (CI green, PR merged, deploy reachable, file exists), pass `check` too (same shape as propose_check's): it lands pending human approval and the human is notified when it holds."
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
        };
        let check = a.check;
        run_texts(&parts, move |actor| {
            let (task, check) = svc.create_task_with_check(actor, input, check)?;
            let second = match check {
                Some(c) => to_json(&AgentCheckView::from(c))?,
                None => CHECK_HINT.to_string(),
            };
            Ok(vec![to_json(&task)?, second])
        })
        .await
    }

    #[tool(
        description = "Edit a task: changing fields other than source and agent_policy requires your active claim on an agent-ok task, agent_policy can only be tightened to human_only, and status changes go through claim_task/release_task/complete_task."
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
            status: None,
        };
        run(&parts, move |actor| {
            svc.update_task(actor, a.task_id, patch)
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

    #[tool(description = "Mark a task done; you must hold an active claim on it.")]
    async fn complete_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| svc.complete_task(actor, a.task_id)).await
    }

    #[tool(
        description = "Propose (or replace) the task's scheduled check. Use it when a task waits on something a command can test (CI status, PR merged, deploy reachable, file exists), so the human is notified instead of polling. Every proposal, with or without a command (a command-less check is a plain recurring reminder), waits for human approval in the app; nothing runs and commands never run until approved, and every proposal you make resets approval to pending. Example, notify once PR 123's required CI checks pass: {\"task_id\": 42, \"check\": {\"command\": \"gh pr checks 123 --required\", \"working_dir\": \"/abs/path/to/repo\", \"schedule\": {\"type\": \"interval\", \"every_secs\": 600}, \"conditions\": [{\"type\": \"exit_code\", \"op\": \"eq\", \"value\": 0}], \"combinator\": \"all\", \"notify_mode\": \"on_match\", \"timeout_secs\": 60}}"
    )]
    async fn propose_check(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<ProposeCheckArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            svc.set_check(actor, a.task_id, a.check)
                .map(AgentCheckView::from)
        })
        .await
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
    instructions = "AuTo-DoTic is the human's to-do list. Record follow-ups you cannot finish with create_task; work on a task only after claim_task succeeds (agent-ok tasks only); never expect a proposed check command to run before a human approves it. When a follow-up can be verified by a command (CI, PR merged, deploy reachable, file exists), attach a check: create_task's check field, or propose_check later. It waits for human approval before it ever runs."
)]
impl ServerHandler for DoticTools {}
