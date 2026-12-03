import type { Task } from "./types";

/** Human label for each task status. */
export const STATUS_LABEL: Record<Task["status"], string> = {
  open: "Open",
  in_progress: "In progress",
  awaiting_review: "Awaiting review",
  done: "Done",
  cancelled: "Cancelled",
};
