// Typed wrappers over the Tauri commands and events. Tauri maps snake_case
// Rust argument names to camelCase on the JS side.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  CheckDef,
  CheckDto,
  CheckRun,
  CreatedTokenDto,
  NewTask,
  Settings,
  TokenDto,
  PendingCheckDto,
  Task,
  TaskDetailDto,
  TaskFilter,
  TaskListItem,
  TaskPatch,
  Comment,
} from "./types";

export const EVENTS = {
  dataChanged: "data-changed",
  openTask: "open-task",
  quickAdd: "quick-add",
} as const;

export const listTasks = (filter?: TaskFilter) =>
  invoke<TaskListItem[]>("list_tasks", { filter: filter ?? null });
export const getTask = (id: number) => invoke<TaskDetailDto>("get_task", { id });
export const createTask = (input: NewTask) => invoke<Task>("create_task", { input });
export const updateTask = (id: number, patch: TaskPatch) =>
  invoke<Task>("update_task", { id, patch });
export const deleteTask = (id: number) => invoke<void>("delete_task", { id });
export const addComment = (id: number, text: string) =>
  invoke<Comment>("add_comment", { id, text });
export const listPendingChecks = () => invoke<PendingCheckDto[]>("list_pending_checks");

export const setCheck = (taskId: number, def: CheckDef) =>
  invoke<CheckDto>("set_check", { taskId, def });
export const approveCheck = (id: number, expectedHash: string) =>
  invoke<CheckDto>("approve_check", { id, expectedHash });
export const rejectCheck = (id: number) => invoke<CheckDto>("reject_check", { id });
export const deleteCheck = (id: number) => invoke<void>("delete_check", { id });
export const runNow = (id: number) => invoke<void>("run_now", { id });
export const getCheckRuns = (id: number, limit: number) =>
  invoke<CheckRun[]>("get_check_runs", { id, limit });
export const listTokens = () => invoke<TokenDto[]>("list_tokens");
export const createToken = (name: string) => invoke<CreatedTokenDto>("create_token", { name });
export const revokeToken = (id: number) => invoke<void>("revoke_token", { id });
export const deleteToken = (id: number) => invoke<void>("delete_token", { id });
export const testNotification = () => invoke<void>("test_notification");
export const getSettings = () => invoke<Settings>("get_settings");
export const setSettings = (settings: Settings) => invoke<void>("set_settings", { settings });

type Unlisten = () => void;

export const onDataChanged = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.dataChanged, () => cb());
export const onQuickAdd = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.quickAdd, () => cb());
export const onOpenTask = (cb: (id: number) => void): Promise<Unlisten> =>
  listen<number>(EVENTS.openTask, (e) => cb(e.payload));
