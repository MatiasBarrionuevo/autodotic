import type {
  BlockerView,
  CheckDto,
  LaunchRun,
  LauncherDto,
  NotificationRecord,
  Project,
  ProposalDto,
  Task,
  TaskWorkspaceDto,
} from "./types";

export const NOW_ISO = "2026-11-28T10:00:00.000Z";

export function mkTask(over: Partial<Task> & { id: number; title: string }): Task {
  return {
    notes: "",
    status: "open",
    agent_policy: "human_only",
    due_at: null,
    remind_at: null,
    project: null,
    tags: [],
    created_by: "human",
    source: null,
    claim: null,
    handoff: { at: null, launcher_id: null, state: "none", handed_off_at: null, project: null },
    pr_url: null,
    review_required: false,
    ticket: null,
    branch: null,
    branch_generated: true,
    out_of_scope: "",
    pr_linked_at: null,
    pr_linked_by: null,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    ...over,
  };
}

export function mkCheck(over: Partial<CheckDto> = {}): CheckDto {
  return {
    id: 7,
    task_id: 1,
    role: "done",
    def: {
      command: "echo  hi\n  curl -s example.com | grep ok",
      working_dir: "/tmp/work",
      schedule: { type: "interval", every_secs: 300 },
      conditions: [{ type: "exit_code", op: "eq", value: 0 }],
      combinator: "all",
      notify_mode: "on_match",
      timeout_secs: 60,
    },
    approval: "pending",
    approved_hash: null,
    approved_at: null,
    proposed_by: { agent: "claude-code" },
    paused: false,
    last_match: null,
    next_run_at: null,
    current_hash: "hash-abc",
    ...over,
  };
}

export function mkLauncher(over: Partial<LauncherDto> = {}): LauncherDto {
  return {
    id: 1,
    name: "claude",
    command: "claude -p 'work on task {id}'",
    working_dir: null,
    timeout_secs: 1800,
    is_default: false,
    enabled: true,
    project_id: null,
    needs_repo: false,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    used_by: [],
    can_merge_prs: false,
    ...over,
  };
}

export function mkProposal(over: Partial<ProposalDto> = {}): ProposalDto {
  return {
    id: 1,
    task_id: 1,
    agent: "claude-code",
    changes: { status: { base: "open", value: "done" } },
    base_snapshot: {},
    version: 1,
    state: "open",
    reason: null,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    decided_at: null,
    notified: false,
    stale_fields: [],
    ...over,
  };
}

export function mkProject(over: Partial<Project> = {}): Project {
  return {
    id: 1,
    name: "My App",
    repo_path: "/Users/me/code/my-app",
    base_branch: "main",
    extra_dirs: [],
    setup_command: null,
    setup_timeout_secs: 600,
    default_launcher_id: null,
    review_agent_work: false,
    created_at: NOW_ISO,
    updated_at: NOW_ISO,
    ...over,
  };
}

export function mkWorkspace(over: Partial<TaskWorkspaceDto> = {}): TaskWorkspaceDto {
  return {
    id: 1,
    task_id: 1,
    project_id: 1,
    repo_path: "/Users/me/code/my-app",
    path: "/Users/me/.auto-dotic/worktrees/my-app-1/task-1",
    base_ref: "origin/main",
    setup_ok: true,
    created_at: NOW_ISO,
    removed_at: null,
    keep_reason: null,
    unsaved: null,
    branch: null,
    ...over,
  };
}

export function mkLaunchRun(over: Partial<LaunchRun> = {}): LaunchRun {
  return {
    id: 1,
    task_id: 1,
    launcher_id: 1,
    launcher_name: "claude",
    command: "claude -p 'work on task 1'",
    trigger: "manual",
    started_at: NOW_ISO,
    ended_at: NOW_ISO,
    output: null,
    interrupted: false,
    session_id: null,
    workspace_id: null,
    ...over,
  };
}

/** A task blocker (`#30`) or, with `pr`, a PR blocker. */
export function mkBlocker(over: { task?: number; pr?: string; state?: string; cleared?: boolean; label?: string } = {}): BlockerView {
  const pr = over.pr ?? null;
  const taskId = over.task ?? 30;
  const short = pr ? pr.replace(/^https:\/\/github\.com\/([^/]+)\/([^/]+)\/pull\/(\d+)$/, "$1/$2#$3") : `#${taskId}`;
  return {
    blocker: {
      id: pr ? 2 : 1,
      task_id: 1,
      kind: pr ? "pr" : "task",
      blocker_task_id: pr ? null : taskId,
      pr_url: pr,
      added_by: "human",
      added_at: NOW_ISO,
    },
    label: over.label ?? short,
    state: over.state ?? (pr ? "open" : "in_progress"),
    cleared: over.cleared ?? false,
  };
}

export function mkNotification(over: Partial<NotificationRecord> & { id: number }): NotificationRecord {
  return {
    task_id: null,
    kind: "check_ok",
    level: "quiet",
    title: `#${over.id} check passed`,
    body: "",
    created_at: NOW_ISO,
    seen: false,
    ...over,
  };
}
