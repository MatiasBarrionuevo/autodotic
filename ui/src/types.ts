// Mirrors the serde JSON shapes of the Rust DTOs in src-tauri/src/commands.rs
// and dotic-core. Timestamps are RFC 3339 strings (chrono DateTime<Utc>).

export type Status = "open" | "in_progress" | "awaiting_review" | "done" | "cancelled";
export type AgentPolicy = "human_only" | "agent_ok";
/** serde external tagging: `"human"` or `{ "agent": "<name>" }`. */
export type Actor = "human" | "system" | { agent: string };

export interface SourceContext {
  repo_path: string | null;
  branch: string | null;
  session_url: string | null;
  note: string | null;
}

export interface Claim {
  agent: string;
  claimed_at: string;
  lease_expires_at: string;
}

export type HandoffState = "none" | "scheduled" | "fired" | "failed" | "incomplete";

export interface HandoffInfo {
  at: string | null;
  launcher_id: number | null;
  state: HandoffState;
  handed_off_at: string | null;
  /** Name of the project pinned when the hand-off was armed. */
  project: string | null;
}

export interface Task {
  id: number;
  title: string;
  notes: string;
  status: Status;
  agent_policy: AgentPolicy;
  due_at: string | null;
  remind_at: string | null;
  project: string | null;
  tags: string[];
  created_by: Actor;
  source: SourceContext | null;
  claim: Claim | null;
  handoff: HandoffInfo;
  /** Canonical PR URL, when a PR is linked. */
  pr_url: string | null;
  review_required: boolean;
  /** Ticket key such as `PDS-123`. */
  ticket: string | null;
  /** Git branch for the task's work. */
  branch: string | null;
  /** True while the branch follows the title, ticket and owner; false once written by hand. */
  branch_generated: boolean;
  /** What the task must not touch. */
  out_of_scope: string;
  /** When and by whom `pr_url` was last set (null without a link). */
  pr_linked_at: string | null;
  pr_linked_by: Actor | null;
  created_at: string;
  updated_at: string;
}

/** `Task` flattened plus `has_check` (TaskListItemDto): the list's ⏱ marker. */
export interface TaskListItem extends Task {
  has_check: boolean;
  blockers: BlockerView[];
  /** True while any blocker is uncleared. */
  blocked: boolean;
  pr: PrInfo | null;
}

export interface Comment {
  id: number;
  task_id: number;
  author: Actor;
  text: string;
  created_at: string;
}

export interface ActivityEntry {
  id: number;
  task_id: number | null;
  actor: Actor;
  action: string;
  before: unknown | null;
  after: unknown | null;
  at: string;
}

// ---- checks -------------------------------------------------------------

export type CmpOp = "eq" | "ne" | "gt" | "ge" | "lt" | "le";

export type Condition =
  | { type: "exit_code"; op: CmpOp; value: number }
  | { type: "contains"; text: string }
  | { type: "regex"; pattern: string }
  | { type: "number"; pattern: string; op: CmpOp; value: number };

export type Combinator = "all" | "any";
export type NotifyMode = "always" | "on_match" | "on_match_handoff" | "on_match_complete";
export type CheckRole = "ready" | "done";

export type Schedule =
  | { type: "once"; at: string }
  | { type: "interval"; every_secs: number }
  | { type: "cron"; expr: string };

export interface CheckDef {
  command: string | null;
  working_dir: string | null;
  schedule: Schedule;
  conditions: Condition[];
  combinator: Combinator;
  notify_mode: NotifyMode;
  timeout_secs: number;
  handoff_launcher_id?: number | null;
}

export type StopReason = "handed_off" | "cancelled";

export type ApprovalState = "pending" | "approved" | "rejected";

/** `Check` flattened, plus `current_hash` (CheckDto). */
export interface CheckDto {
  id: number;
  task_id: number;
  role: CheckRole;
  def: CheckDef;
  approval: ApprovalState;
  approved_hash: string | null;
  approved_at: string | null;
  proposed_by: Actor;
  paused: boolean;
  last_match: boolean | null;
  next_run_at: string | null;
  stopped_reason?: StopReason | null;
  current_hash: string;
}

export type ProposalField =
  | "title" | "notes" | "due_at" | "remind_at" | "project" | "tags" | "status"
  | "blockers_removed" | "pr_url" | "review_required" | "ticket" | "branch" | "out_of_scope";

export interface ProposalChange {
  base: unknown;
  value: unknown;
}

export interface ProposalDto {
  id: number;
  task_id: number;
  agent: string;
  changes: Partial<Record<ProposalField, ProposalChange>>;
  base_snapshot: Record<string, unknown>;
  version: number;
  state: "open" | "approved" | "rejected" | "withdrawn";
  reason: string | null;
  created_at: string;
  updated_at: string;
  decided_at: string | null;
  notified: boolean;
  stale_fields: ProposalField[];
}

export interface PendingProposalDto {
  task: Task;
  proposal: ProposalDto;
  has_check: boolean;
}

export interface ApproveAllResult {
  approved: number[];
  skipped: { id: number; reason: string }[];
}

export type BlockerKind = "task" | "pr";

export interface Blocker {
  id: number;
  task_id: number;
  kind: BlockerKind;
  /** Set when `kind` is `task`. */
  blocker_task_id: number | null;
  /** Canonical PR URL; set when `kind` is `pr`. */
  pr_url: string | null;
  added_by: Actor;
  added_at: string;
}

/** A blocker plus how to show it. */
export interface BlockerView {
  blocker: Blocker;
  /** `#30` or the short PR form `o/r#n`. */
  label: string;
  /** The blocker task's status, or the PR's state. */
  state: string;
  cleared: boolean;
}

export type PrState = "unknown" | "open" | "merged" | "closed";

/** A linked PR as last polled (`PullRequest`). */
export interface PrInfo {
  pr_url: string;
  state: PrState;
  is_draft: boolean | null;
  merged_at: string | null;
  last_checked_at: string | null;
  last_error: string | null;
  error_notified: boolean;
}

/** At most one check per role. */
export interface TaskChecks {
  ready: CheckDto | null;
  done: CheckDto | null;
}

export interface TaskDetailDto {
  task: Task;
  proposals?: ProposalDto[];
  comments: Comment[];
  activity: ActivityEntry[];
  checks: TaskChecks;
  blockers: BlockerView[];
  /** True while any blocker is uncleared. */
  blocked: boolean;
  pr: PrInfo | null;
}

export interface PendingCheckDto {
  task: Task;
  check: CheckDto;
}

export interface RunOutput {
  exit_code: number | null;
  stdout: string;
  stderr: string;
  timed_out: boolean;
  truncated: boolean;
}

/** What a "Test" of a check found; nothing is recorded. */
export interface TestOutcome {
  output: RunOutput;
  duration_ms: number;
  /** One result per condition, in order. */
  conditions: boolean[];
  matched: boolean;
}

export interface CheckRun {
  id: number;
  check_id: number;
  started_at: string;
  ended_at: string;
  output: RunOutput;
  matched: boolean;
  notified: boolean;
}

// ---- launchers ----------------------------------------------------------

export interface Launcher {
  id: number;
  name: string;
  command: string;
  working_dir: string | null;
  timeout_secs: number;
  is_default: boolean;
  enabled: boolean;
  /** null = General (usable by every task). */
  project_id: number | null;
  /** Refuse to launch a task whose project has no repo. */
  needs_repo: boolean;
  created_at: string;
  updated_at: string;
}

/** `Launcher` flattened plus the ids of tasks whose armed hand-off uses it. */
export interface LauncherDto extends Launcher {
  used_by: number[];
  /** The command can merge PRs. */
  can_merge_prs: boolean;
}

/** `timeout_secs` omitted/null = the backend default (1800 s). */
export interface LauncherInput {
  name: string;
  command: string;
  working_dir?: string | null;
  timeout_secs?: number | null;
  enabled: boolean;
  /** Fixed once created; use `copyLauncher` to move. */
  project_id?: number | null;
  needs_repo?: boolean;
}

export type LaunchTrigger = "manual" | "time" | "check_match";

export interface LaunchRun {
  id: number;
  task_id: number;
  launcher_id: number | null;
  launcher_name: string;
  command: string;
  trigger: LaunchTrigger;
  started_at: string;
  ended_at: string | null;
  output: RunOutput | null;
  interrupted: boolean;
  /** Claude session id, when the launcher command uses `{session_id}`. */
  session_id: string | null;
  workspace_id: number | null;
}

export interface TokenDto {
  id: number;
  name: string;
  created_at: string;
  last_used_at: string | null;
  revoked: boolean;
}

export interface CreatedTokenDto {
  token: TokenDto;
  plaintext: string;
}

export type Level = "urgent" | "normal" | "quiet" | "off";

export interface NotificationRecord {
  id: number;
  task_id: number | null;
  kind: string;
  level: Level;
  title: string;
  body: string;
  /** RFC3339, UTC. */
  created_at: string;
  seen: boolean;
}

export interface Settings {
  mcp_port: number;
  launch_at_login: boolean;
  /** Minutes between polls of linked PRs (5 to 1440). */
  pr_poll_minutes: number;
  /** Branch prefix: `[a-z0-9][a-z0-9._-]*`, or empty when unset. */
  branch_owner: string;
  /** Per-kind overrides only; a missing key means the kind's default. */
  notification_levels: Record<string, Level>;
}

// ---- command inputs -----------------------------------------------------

export interface TaskFilter {
  status?: Status[];
  policy?: AgentPolicy;
  project?: string;
  claimed_by?: string;
  due_before?: string;
}

export interface NewTask {
  title: string;
  notes?: string;
  due_at?: string | null;
  remind_at?: string | null;
  project?: string | null;
  tags?: string[];
  source?: SourceContext | null;
  agent_policy?: AgentPolicy | null;
  review_required?: boolean | null;
  ticket?: string | null;
  branch?: string | null;
  out_of_scope?: string;
}

/** Omitted = unchanged; `null` on a nullable field = clear it. */
export interface TaskPatch {
  title?: string;
  notes?: string;
  due_at?: string | null;
  remind_at?: string | null;
  project?: string | null;
  tags?: string[];
  agent_policy?: AgentPolicy;
  source?: SourceContext;
  status?: Status;
  /** Any PR reference form; `null` unlinks. */
  pr_url?: string | null;
  review_required?: boolean;
  /** `null` clears. */
  ticket?: string | null;
  /** `null` clears (the branch is generated again). */
  branch?: string | null;
  out_of_scope?: string;
}

/** A possible duplicate of a task (`similar_tasks`). */
export interface SimilarTask {
  id: number;
  title: string;
  status: Status;
  project: string | null;
  ticket: string | null;
}

export interface Project {
  id: number;
  name: string;
  repo_path: string | null;
  base_branch: string | null;
  extra_dirs: string[];
  setup_command: string | null;
  setup_timeout_secs: number;
  default_launcher_id: number | null;
  review_agent_work: boolean;
  created_at: string;
  updated_at: string;
}

/** `setup_timeout_secs` omitted/null = the backend default (600 s). */
export interface ProjectInput {
  name: string;
  repo_path?: string | null;
  base_branch?: string | null;
  extra_dirs?: string[];
  setup_command?: string | null;
  setup_timeout_secs?: number | null;
  default_launcher_id?: number | null;
  review_agent_work?: boolean | null;
}

/** A task's live worktree; `unsaved` is why removing it would lose work. */
export interface TaskWorkspaceDto {
  id: number;
  task_id: number;
  project_id: number | null;
  repo_path: string;
  path: string;
  base_ref: string;
  setup_ok: boolean;
  created_at: string;
  removed_at: string | null;
  keep_reason: string | null;
  unsaved: string | null;
  branch: string | null;
}

export type TranscriptEntry =
  | { kind: "user"; text: string }
  | { kind: "assistant"; text: string }
  | { kind: "tool_call"; name: string; summary: string; input: unknown }
  | { kind: "tool_result"; text: string; is_error: boolean };
