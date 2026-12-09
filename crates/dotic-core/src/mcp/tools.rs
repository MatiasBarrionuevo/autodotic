//! The MCP tools agents use. Arguments mirror `NewTask`/`TaskPatch`/
//! `TaskFilter` in snake_case with RFC 3339 dates; results are JSON text.
//! The actor always comes from the verified token (`auth::layer`), never
//! from tool arguments.

use crate::checks::{ApprovalState, Check, CheckDef, CheckRole, StopReason};
pub use crate::error::error_text;
use crate::lifecycle::{BlockerKind, PrState, PullRequest};
use crate::proposals::{Proposal, ProposalField, ProposalState};
use crate::prs::{parse_blocker_ref, BlockerRef};
use crate::service::{
    BlockerView, CompleteOutcome, CreateOutcome, DuplicateCandidate, EditOutcome, LauncherScope,
    NewTask, ProposalView, Service, TaskDetail, TaskPatch,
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
/// `complete_task` reply when the task went to review with a PR linked.
pub const REVIEW_PR_COPY: &str =
    "Moved to Awaiting review (PR linked); the human or the PR merge will close it.";
/// `complete_task` reply when the task went to review without a PR.
pub const REVIEW_COPY: &str = "Moved to Awaiting review; the human will close it.";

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
    /// `true`: only tasks with an uncleared blocker; `false`: only tasks without one.
    #[serde(default)]
    pub blocked: Option<bool>,
    /// Only tasks with this ticket (e.g. `ABC-123`; case-insensitive).
    #[serde(default)]
    pub ticket: Option<String>,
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
    /// Role of the inline `check`: `ready` (when the task can be worked on) or
    /// `done` (when it is finished). Default: `ready` if its `notify_mode` is
    /// `on_match_handoff`, else `done`. Requires `check`.
    #[serde(default)]
    pub role: Option<CheckRole>,
    /// Tasks (`"#30"` or `"30"`) or PRs (`"owner/repo#12"` or a GitHub PR URL)
    /// this task waits for. Unknown tasks and bad refs create nothing.
    #[serde(default)]
    pub blocked_by_add: Option<Vec<String>>,
    /// A PR to link (`"owner/repo#12"` or its URL); once linked, completing the
    /// task sends it to Awaiting review.
    #[serde(default)]
    pub pr_url: Option<String>,
    /// Ask for the human's review before the task counts as done. Agents can
    /// only turn this on.
    #[serde(default)]
    pub review_required: Option<bool>,
    /// Issue-tracker key such as `ABC-123` (trimmed, upper-cased).
    #[serde(default)]
    pub ticket: Option<String>,
    /// Git branch for the work, `{owner}/{ticket}_{slug}` with the ticket
    /// lowercased (e.g. `mbarrionuevo/pds-1_fix-login`). Leave it out and one
    /// is generated from the ticket and title.
    #[serde(default)]
    pub branch: Option<String>,
    /// What the agent working on this task must not touch.
    #[serde(default)]
    pub out_of_scope: String,
    /// Ids of tasks a previous refusal listed that you checked and decided are
    /// different work.
    #[serde(default)]
    pub checked_duplicates: Option<Vec<i64>>,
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
    /// `"open"` proposes reopening a done human-only task; `"awaiting_review"`
    /// hands finished work to the human (an open or in-progress task).
    #[serde(default)]
    pub status: Option<AgentStatus>,
    /// Blockers to add: tasks (`"#30"`, `"30"`) or PRs (`"owner/repo#12"`, a PR URL).
    #[serde(default)]
    pub blocked_by_add: Option<Vec<String>>,
    /// Blockers to remove (same forms). On a human-only task this is proposed.
    #[serde(default)]
    pub blocked_by_remove: Option<Vec<String>>,
    /// Link a PR (`"owner/repo#12"` or its URL), or `null` to unlink it.
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(with = "Option<String>")]
    pub pr_url: Option<Option<String>>,
    /// Agents can only turn this on.
    #[serde(default)]
    pub review_required: Option<bool>,
    /// Issue-tracker key; `""` clears it.
    #[serde(default)]
    pub ticket: Option<String>,
    /// Git branch; it must follow `{owner}/{ticket}_{slug}`, the ticket
    /// lowercased (e.g. `mbarrionuevo/pds-1_fix-login`) (or
    /// `{owner}/{slug}` without a ticket). `""` clears it and a new one is
    /// generated.
    #[serde(default)]
    pub branch: Option<String>,
    /// What the agent working on this task must not touch; `""` clears it.
    #[serde(default)]
    pub out_of_scope: Option<String>,
}

/// The statuses an agent can set through `update_task`.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Open,
    AwaitingReview,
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
    /// Which of the task's two checks this is: `ready` or `done`. Default:
    /// `ready` if `check.notify_mode` is `on_match_handoff`, else `done`.
    #[serde(default)]
    pub role: Option<CheckRole>,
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

/// A blocker as agents see it.
#[derive(Debug, Serialize)]
struct AgentBlocker {
    kind: BlockerKind,
    /// `#30`, or `owner/repo#12` for a PR.
    #[serde(rename = "ref")]
    ref_: String,
    /// The blocker task's status, or the PR's state.
    state: String,
    cleared: bool,
}

impl From<BlockerView> for AgentBlocker {
    fn from(v: BlockerView) -> Self {
        AgentBlocker {
            kind: v.blocker.kind,
            ref_: v.label,
            state: v.state,
            cleared: v.cleared,
        }
    }
}

/// A task's linked PR as last polled.
#[derive(Debug, Serialize)]
struct AgentPr {
    url: String,
    state: PrState,
    is_draft: Option<bool>,
    last_checked_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
}

impl From<PullRequest> for AgentPr {
    fn from(p: PullRequest) -> Self {
        AgentPr {
            url: p.pr_url,
            state: p.state,
            is_draft: p.is_draft,
            last_checked_at: p.last_checked_at,
            last_error: p.last_error,
        }
    }
}

#[derive(Debug, Serialize)]
struct AgentChecks {
    ready: Option<AgentCheckView>,
    done: Option<AgentCheckView>,
}

#[derive(Debug, Serialize)]
struct AgentTaskView {
    task: Task,
    blocked: bool,
    blockers: Vec<AgentBlocker>,
    pr: Option<AgentPr>,
    review_required: bool,
    comments: Vec<Comment>,
    activity: Vec<AgentActivityEntry>,
    handoff: AgentHandoffView,
    checks: AgentChecks,
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_proposal: Option<ProposalView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_decided_proposal: Option<Proposal>,
}

impl AgentTaskView {
    fn new(d: TaskDetail, pr: Option<PullRequest>, names: &HashMap<i64, String>) -> Self {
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
            blocked: d.blocked,
            blockers: d.blockers.into_iter().map(AgentBlocker::from).collect(),
            pr: pr.map(AgentPr::from),
            review_required: d.task.review_required,
            task: d.task,
            comments: d.comments,
            activity: d
                .activity
                .into_iter()
                .map(|e| AgentActivityEntry::new(e, human_only))
                .collect(),
            checks: AgentChecks {
                ready: d.checks.ready.map(|c| AgentCheckView::new(c, names)),
                done: d.checks.done.map(|c| AgentCheckView::new(c, names)),
            },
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
        (ProposalField::Notes | ProposalField::OutOfScope, _) => {
            return format!("{} (edited)", f.name())
        }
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

/// Parses blocker refs up front, so a bad one fails before anything is written.
fn parse_refs(refs: Option<Vec<String>>) -> crate::Result<Vec<BlockerRef>> {
    refs.unwrap_or_default()
        .iter()
        .map(|r| parse_blocker_ref(r))
        .collect()
}

/// Result texts for a completion, by where the task ended up.
fn complete_texts(outcome: CompleteOutcome) -> crate::Result<Vec<String>> {
    match outcome {
        CompleteOutcome::Done(t) => Ok(vec![to_json(&t)?]),
        CompleteOutcome::AwaitingReview(t) => {
            let copy = match t.status {
                // The linked PR was already merged: the app closed it.
                Status::Done => return Ok(vec![to_json(&t)?]),
                _ if t.pr_url.is_some() => REVIEW_PR_COPY,
                _ => REVIEW_COPY,
            };
            Ok(vec![copy.to_string(), to_json(&t)?])
        }
        CompleteOutcome::Proposed(v) => outcome_texts(EditOutcome::Proposed(v)),
    }
}

/// Guidance that ends a duplicate refusal.
pub const DUPLICATE_GUIDANCE: &str = "If your task is different work, call create_task again with the same arguments plus checked_duplicates: [ids]. If it is the same work, add a comment on that task instead (or propose edits to it).";

/// The `create_task` refusal: a normal result, not a tool error.
fn refusal_text(candidates: &[DuplicateCandidate]) -> String {
    let mut out = String::from("NOT created: these existing tasks may be the same work:\n");
    for c in candidates {
        let status = serde_json::to_value(c.status)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        let project = c.project.as_deref().unwrap_or("no project");
        out.push_str(&format!("#{} {} ({status}, {project}", c.id, c.title));
        if let Some(t) = &c.ticket {
            out.push_str(&format!(", {t}"));
        }
        out.push_str(")\n");
    }
    out.push_str(DUPLICATE_GUIDANCE);
    out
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
        description = "List tasks, optionally filtered by status (open, in_progress, awaiting_review, done, cancelled), agent policy, project, claimant, due date or whether they are blocked; every task is readable."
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
        let blocked = a.blocked;
        let ticket = a
            .ticket
            .map(|t| t.trim().to_uppercase())
            .filter(|t| !t.is_empty());
        run(&parts, move |actor| {
            let mut tasks = svc.list_tasks(actor, filter)?;
            if let Some(want) = &ticket {
                tasks.retain(|t| t.ticket.as_deref() == Some(want.as_str()));
            }
            if let Some(want) = blocked {
                let mut kept = Vec::with_capacity(tasks.len());
                for t in tasks {
                    let is = svc.blocker_views(actor, t.id)?.iter().any(|v| !v.cleared);
                    if is == want {
                        kept.push(t);
                    }
                }
                tasks = kept;
            }
            Ok(tasks)
        })
        .await
    }

    #[tool(
        description = "Get a task with its comments, activity history, blockers (and whether it is blocked), linked PR with its last polled state, review flag and its ready/done checks (each with its approval state); every task is readable."
    )]
    async fn get_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run(&parts, move |actor| {
            let d = svc.get_task(actor, a.task_id)?;
            let pr = svc.pr_status(actor, a.task_id)?;
            Ok(AgentTaskView::new(d, pr, &launcher_names(&svc, actor)?))
        })
        .await
    }

    #[tool(
        description = "Create a task, e.g. a follow-up you could not finish; it is refused (\"NOT created:\", not an error) when it looks like an existing task: check the listed tasks, then retry with `checked_duplicates` set to their ids if it is different work. `ticket` (e.g. ABC-123), `branch` and `out_of_scope` are optional; when `branch` is omitted one is generated as {owner}/{ticket}_{slug} with the ticket lowercased, e.g. mbarrionuevo/pds-1_fix-login (no ticket: {owner}/{slug}); a given branch must follow {owner}/{ticket}_{slug} (or {owner}/{slug} without a ticket); tasks you create are always human-only until a human marks them agent-ok. If finishing it can be verified by a command (CI green, PR merged, deploy reachable, file exists), pass `check` too (same shape as propose_check's; `role` picks its ready or done slot): it lands pending human approval and the human is notified when it holds. `blocked_by_add` lists tasks (\"#30\") or PRs (\"owner/repo#12\") it waits for; `pr_url` links a PR; `review_required` asks for the human's review before it counts as done. To hand the task to an agent once the check holds, also pass handoff_launcher (a name from list_launchers); a hand-off check lands pending too and nothing launches until a human approves it."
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
            review_required: a.review_required,
            ticket: a.ticket,
            branch: a.branch,
            out_of_scope: a.out_of_scope,
        };
        let checked = a.checked_duplicates.unwrap_or_default();
        let check = a.check;
        let role = a.role;
        let pr_url = a.pr_url;
        let blocked_by = parse_refs(a.blocked_by_add);
        let handoff_launcher = a.handoff_launcher;
        // The task doesn't exist yet: its project is the one named here.
        let scope = LauncherScope::Project(input.project.clone());
        run_texts(&parts, move |actor| {
            let blocked_by = blocked_by?;
            let check = match (check, handoff_launcher) {
                (Some(mut def), name) => {
                    resolve_handoff_launcher(&svc, actor, &mut def, name, &scope)?;
                    let role = role.unwrap_or_else(|| CheckRole::default_for(def.notify_mode));
                    Some((role, def))
                }
                (None, _) if role.is_some() => {
                    return Err(Error::Invalid(
                        "role needs a check: pass `check` too".into(),
                    ))
                }
                (None, Some(_)) => {
                    return Err(Error::Invalid(
                        "handoff_launcher needs a check: pass `check` with the condition that triggers the hand-off".into(),
                    ))
                }
                (None, None) => None,
            };
            let (task, check) = match svc.create_task_checked(
                actor, input, check, blocked_by, pr_url, &checked,
            )? {
                CreateOutcome::Created(t, c) => (t, c),
                CreateOutcome::PossibleDuplicates(c) => return Ok(vec![refusal_text(&c)]),
            };
            let second = match check {
                Some(c) => to_json(&AgentCheckView::new(c, &launcher_names(&svc, actor)?))?,
                None => CHECK_HINT.to_string(),
            };
            Ok(vec![to_json(&task)?, second])
        })
        .await
    }

    #[tool(
        description = "Edit a task, including ticket, branch (\"\" clears it; a cleared or generated branch follows {owner}/{ticket}_{slug} with the ticket lowercased, e.g. mbarrionuevo/pds-1_fix-login; a given branch must follow {owner}/{ticket}_{slug}, or {owner}/{slug} without a ticket) and out_of_scope. On a human-only task this creates or updates a proposal the human must approve; nothing changes until then. On an agent-ok task you need an active claim. agent_policy can only be tightened to human_only; status accepts \"open\" (propose reopening a done human-only task) and \"awaiting_review\" (hand finished work to the human). pr_url links a PR (\"owner/repo#12\" or its URL; a bare number uses the project's repo), null unlinks; replacing or clearing a linked PR, or turning review_required off, needs the human (proposed on a human-only task). blocked_by_add / blocked_by_remove take tasks (\"#30\") or PRs (\"owner/repo#12\"); adding applies directly, removing is proposed on a human-only task. Fields are applied first, then removals, then additions; if a step fails the earlier ones stay applied."
    )]
    async fn update_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<UpdateTaskArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        let has_patch = a.title.is_some()
            || a.notes.is_some()
            || a.due_at.is_some()
            || a.remind_at.is_some()
            || a.project.is_some()
            || a.tags.is_some()
            || a.agent_policy.is_some()
            || a.source.is_some()
            || a.status.is_some()
            || a.pr_url.is_some()
            || a.review_required.is_some()
            || a.ticket.is_some()
            || a.branch.is_some()
            || a.out_of_scope.is_some();
        let add = parse_refs(a.blocked_by_add);
        let remove = parse_refs(a.blocked_by_remove);
        let patch = TaskPatch {
            title: a.title,
            notes: a.notes,
            due_at: a.due_at,
            remind_at: a.remind_at,
            project: a.project,
            tags: a.tags,
            agent_policy: a.agent_policy,
            source: a.source,
            status: a.status.map(|s| match s {
                AgentStatus::Open => Status::Open,
                AgentStatus::AwaitingReview => Status::AwaitingReview,
            }),
            pr_url: a.pr_url,
            review_required: a.review_required,
            ticket: a.ticket.map(|t| Some(t).filter(|t| !t.trim().is_empty())),
            branch: a.branch.map(|b| Some(b).filter(|b| !b.trim().is_empty())),
            out_of_scope: a.out_of_scope,
        };
        run_texts(&parts, move |actor| {
            let (add, remove) = (add?, remove?);
            if !has_patch && add.is_empty() && remove.is_empty() {
                return Err(Error::Invalid("nothing to update".into()));
            }
            // Fields, then removals, then additions; an error leaves the earlier
            // steps applied. A proposal made along the way holds every change
            // proposed so far, so the last one is reported.
            let mut proposed = None;
            let mut task = None;
            let mut note = |o: EditOutcome| match o {
                EditOutcome::Applied(t) => task = Some(t),
                EditOutcome::Proposed(v) => proposed = Some(v),
            };
            if has_patch {
                note(svc.edit_task(actor, a.task_id, patch)?);
            }
            if !remove.is_empty() {
                note(svc.remove_blockers(actor, a.task_id, remove)?);
            }
            if !add.is_empty() {
                note(EditOutcome::Applied(
                    svc.add_blockers(actor, a.task_id, add)?,
                ));
            }
            match (proposed, task) {
                (Some(v), _) => outcome_texts(EditOutcome::Proposed(v)),
                (None, Some(t)) => outcome_texts(EditOutcome::Applied(t)),
                (None, None) => Err(Error::Invalid("nothing to update".into())),
            }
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
        description = "Mark a task done. On an agent-ok task you must hold an active claim; on a human-only task this proposes completion for the human to approve. If the task has review_required set or a linked PR, it moves to Awaiting review instead and the human (or the PR merge) closes it; the reply says which happened."
    )]
    async fn complete_task(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(a): Parameters<TaskIdArgs>,
    ) -> ToolResult {
        let svc = self.service.clone();
        run_texts(&parts, move |actor| {
            complete_texts(svc.complete_or_review(actor, a.task_id)?)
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
        description = "Propose (or replace) one of the task's scheduled checks: a task has at most one `ready` check (when it can be worked on) and one `done` check (when it is finished), and a proposal replaces only the check of its role, never the other one. `role` defaults to ready for notify_mode on_match_handoff and done otherwise; on_match_complete is for done checks. Use it when a task waits on something a command can test (CI status, PR merged, deploy reachable, file exists), so the human is notified instead of polling. Every proposal, with or without a command (a command-less check is a plain recurring reminder), waits for human approval in the app; nothing runs and commands never run until approved, and every proposal you make resets approval to pending. Set handoff_launcher (a name from list_launchers) to make it a hand-off check: once a human approves it, when the condition starts matching the task flips to agent-ok and the named launcher runs. Example, notify once PR 123's required CI checks pass: {\"task_id\": 42, \"check\": {\"command\": \"gh pr checks 123 --required\", \"working_dir\": \"/abs/path/to/repo\", \"schedule\": {\"type\": \"interval\", \"every_secs\": 600}, \"conditions\": [{\"type\": \"exit_code\", \"op\": \"eq\", \"value\": 0}], \"combinator\": \"all\", \"notify_mode\": \"on_match\", \"timeout_secs\": 60}}"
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
            let role = a
                .role
                .unwrap_or_else(|| CheckRole::default_for(check.notify_mode));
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
                        "base_branch": p.base_branch, "launchers": names,
                        "review_agent_work": p.review_agent_work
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
    instructions = "AuTo-DoTic is the human's to-do list. Record follow-ups you cannot finish with create_task; work on a task only after claim_task succeeds (agent-ok tasks only); never expect a proposed check command to run before a human approves it. When a follow-up can be verified by a command (CI, PR merged, deploy reachable, file exists), attach a check: create_task's check field, or propose_check later. It waits for human approval before it ever runs. On human-only tasks, update_task and complete_task create a proposal the human approves; tell the human it is pending, never that it is done. When you open a pull request for a task, link it with update_task's pr_url; completing a task with a linked PR (or review_required) moves it to Awaiting review for the human instead of done."
)]
impl ServerHandler for DoticTools {}
