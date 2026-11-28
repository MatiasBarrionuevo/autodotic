// Typed wrappers over the Tauri commands and events. Tauri maps snake_case
// Rust argument names to camelCase on the JS side.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  NewTask,
  PendingCheckDto,
  Task,
  TaskDetailDto,
  TaskFilter,
  TaskPatch,
  Comment,
} from "./types";

export const EVENTS = {
  dataChanged: "data-changed",
  openTask: "open-task",
  quickAdd: "quick-add",
} as const;

export const listTasks = (filter?: TaskFilter) =>
  invoke<Task[]>("list_tasks", { filter: filter ?? null });
export const getTask = (id: number) => invoke<TaskDetailDto>("get_task", { id });
export const createTask = (input: NewTask) => invoke<Task>("create_task", { input });
export const updateTask = (id: number, patch: TaskPatch) =>
  invoke<Task>("update_task", { id, patch });
export const addComment = (id: number, text: string) =>
  invoke<Comment>("add_comment", { id, text });
export const listPendingChecks = () => invoke<PendingCheckDto[]>("list_pending_checks");

type Unlisten = () => void;

export const onDataChanged = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.dataChanged, () => cb());
export const onQuickAdd = (cb: () => void): Promise<Unlisten> =>
  listen(EVENTS.quickAdd, () => cb());
export const onOpenTask = (cb: (id: number) => void): Promise<Unlisten> =>
  listen<number>(EVENTS.openTask, (e) => cb(e.payload));
