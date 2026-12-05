// Typed wrappers over the Tauri commands and events. Tauri maps snake_case
// Rust argument names to camelCase on the JS side.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  CheckDef,
  TestOutcome,
  CheckRole,
  CheckDto,
  CheckRun,
  CreatedTokenDto,
  LaunchRun,
  LauncherDto,
  LauncherInput,
  NewTask,
  Project,
  ProjectInput,
  TaskWorkspaceDto,
  TranscriptEntry,
  Settings,
  SimilarTask,
  TokenDto,
  PendingCheckDto,
  PendingProposalDto,
  ApproveAllResult,
  Task,
  TaskDetailDto,
  TaskFilter,
  TaskListItem,
  TaskPatch,
  Comment,
  NotificationRecord,
} from "./types";

export const EVENTS = {
  dataChanged: "data-changed",
  openTask: "open-task",
  quickAdd: "quick-add",
  openActivity: "open-activity",
} as const;

export const listTasks = (filter?: TaskFilter) =>
  invoke<TaskListItem[]>("list_tasks", { filter: filter ?? null });
export const getTask = (id: number) => invoke<TaskDetailDto>("get_task", { id });
export const createTask = (input: NewTask) => invoke<Task>("create_task", { input });
export const updateTask = (id: number, patch: TaskPatch) =>
  invoke<Task>("update_task", { id, patch });
export const similarTasks = (taskId: number) => invoke<SimilarTask[]>("similar_tasks", { taskId });
export const deleteTask = (id: number) => invoke<void>("delete_task", { id });
export const addComment = (id: number, text: string) =>
  invoke<Comment>("add_comment", { id, text });
export const listPendingChecks = () => invoke<PendingCheckDto[]>("list_pending_checks");

export const listOpenProposals = () => invoke<PendingProposalDto[]>("list_open_proposals");
export const approveProposal = (id: number, version: number) =>
  invoke<Task>("approve_proposal", { id, version });
export const rejectProposal = (id: number) => invoke<void>("reject_proposal", { id });
export const approveAllProposals = (items: [number, number][]) =>
  invoke<ApproveAllResult>("approve_all_proposals", { items });

export const setCheck = (taskId: number, role: CheckRole, def: CheckDef) =>
  invoke<CheckDto>("set_check", { taskId, role, def });
/** Each ref is `#30`/`30` (a task) or any PR reference form. */
export const addBlockers = (taskId: number, refs: string[]) =>
  invoke<Task>("add_blockers", { taskId, refs });
export const removeBlockers = (taskId: number, refs: string[]) =>
  invoke<Task>("remove_blockers", { taskId, refs });
/** Polls the PR on the next tick, outside the interval. */
export const checkPrNow = (url: string) => invoke<void>("check_pr_now", { url });
export const approveCheck = (id: number, expectedHash: string) =>
  invoke<CheckDto>("approve_check", { id, expectedHash });
export const rejectCheck = (id: number) => invoke<CheckDto>("reject_check", { id });
export const deleteCheck = (id: number) => invoke<void>("delete_check", { id });
export const runNow = (id: number) => invoke<void>("run_now", { id });
/** Runs a definition without saving or recording anything. */
export const testCheck = (role: CheckRole, def: CheckDef) => invoke<TestOutcome>("test_check", { role, def });
export const getCheckRuns = (id: number, limit: number) =>
  invoke<CheckRun[]>("get_check_runs", { id, limit });
export const listLaunchers = () => invoke<LauncherDto[]>("list_launchers");
export const createLauncher = (input: LauncherInput) =>
  invoke<LauncherDto>("create_launcher", { input });
export const updateLauncher = (id: number, input: LauncherInput) =>
  invoke<LauncherDto>("update_launcher", { id, input });
export const deleteLauncher = (id: number) => invoke<void>("delete_launcher", { id });
export const setDefaultLauncher = (id: number) =>
  invoke<LauncherDto>("set_default_launcher", { id });
export const setHandoff = (taskId: number, at: string, launcherId?: number | null) =>
  invoke<Task>("set_handoff", { taskId, at, launcherId: launcherId ?? null });
export const cancelHandoff = (taskId: number) => invoke<Task>("cancel_handoff", { taskId });
export const handOffNow = (taskId: number, launcherId?: number | null) =>
  invoke<Task>("hand_off_now", { taskId, launcherId: launcherId ?? null });
/** Exactly one of `taskId` / `launcherId`. */
export const listLaunchRuns = (args: { taskId?: number; launcherId?: number; limit: number }) =>
  invoke<LaunchRun[]>("list_launch_runs", {
    taskId: args.taskId ?? null,
    launcherId: args.launcherId ?? null,
    limit: args.limit,
  });
export const listProjects = () => invoke<Project[]>("list_projects");
export const createProject = (input: ProjectInput) =>
  invoke<Project>("create_project", { input });
export const updateProject = (id: number, input: ProjectInput) =>
  invoke<Project>("update_project", { id, input });
export const deleteProject = (id: number) => invoke<void>("delete_project", { id });
export const unconfiguredProjects = () => invoke<string[]>("unconfigured_projects");
/** Copies a launcher into a project (`null` = General). */
export const copyLauncher = (id: number, toProject: number | null) =>
  invoke<LauncherDto>("copy_launcher", { id, toProject });
export const taskWorkspaces = (taskId: number) =>
  invoke<TaskWorkspaceDto[]>("task_workspaces", { taskId });
/** Rejects with `unsaved: <reason>` when work would be lost and `force` is false. */
export const removeWorkspace = (id: number, force: boolean) =>
  invoke<void>("remove_workspace", { id, force });
export const openWorkspace = (id: number) => invoke<void>("open_workspace", { id });
/** `null` when the run has no session or its transcript file is gone. */
export const readTranscript = (runId: number) =>
  invoke<TranscriptEntry[] | null>("read_transcript", { runId });
export const continueSession = (runId: number) => invoke<void>("continue_session", { runId });
export const listTokens = () => invoke<TokenDto[]>("list_tokens");
export const createToken = (name: string) => invoke<CreatedTokenDto>("create_token", { name });
export const revokeToken = (id: number) => invoke<void>("revoke_token", { id });
export const deleteToken = (id: number) => invoke<void>("delete_token", { id });
export const testNotification = (level: "urgent" | "normal") =>
  invoke<void>("test_notification", { level });
export const listNotifications = () => invoke<NotificationRecord[]>("list_notifications");
export const unseenNotificationCount = () => invoke<number>("unseen_notification_count");
export const markNotificationsSeen = () => invoke<void>("mark_notifications_seen");

export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) => invoke<void>("set_settings", { settings });

type Unlisten = () => void;

export const onDataChanged = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.dataChanged, () => cb());
export const onQuickAdd = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.quickAdd, () => cb());
export const onOpenTask = (cb: (id: number) => void): Promise<Unlisten> =>
  listen<number>(EVENTS.openTask, (e) => cb(e.payload));
export const onOpenActivity = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.openActivity, () => cb());
