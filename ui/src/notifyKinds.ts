import type { Level } from "./types";

export const LEVEL_MARKER = { urgent: "🔴", normal: "🔵" };

export interface NotifyKind {
  key: string;
  label: string;
  group: string;
  example: string;
  def: Level;
}

/** Mirrors the backend kind table, in the same order. */
export const NOTIFY_KINDS: NotifyKind[] = [
  { key: "reminder", label: "Reminder", group: "Tasks", example: "⏰ reminder", def: "urgent" },
  { key: "due_passed", label: "Due date passed", group: "Tasks", example: "📅 due (and · check stopped, never matched)", def: "urgent" },
  { key: "check_approval", label: "Check needs approval", group: "Approvals", example: "Approval needed: … / X proposed: …", def: "normal" },
  { key: "edit_approval", label: "Edit needs approval", group: "Approvals", example: "X proposes N changes", def: "normal" },
  { key: "check_alert", label: "Check matched, failed or timed out", group: "Checks", example: "⚠ condition matched: …, ⚠ check failed to run, ⚠ check timed out", def: "normal" },
  { key: "check_ok", label: "Check passed or recovered", group: "Checks", example: "✓ check passed, ✓ recovered", def: "quiet" },
  { key: "done_by_check", label: "Task done by its check", group: "Checks", example: "#n done (check matched)", def: "quiet" },
  { key: "handed_off", label: "Handed off to an agent", group: "Agents", example: "🤖 Handed #n to an agent (launcher)", def: "quiet" },
  { key: "agent_completed", label: "Agent completed the task", group: "Agents", example: "✅ #n completed by an agent", def: "normal" },
  { key: "agent_incomplete", label: "Agent finished without completing", group: "Agents", example: "🤖 Agent finished without completing #n", def: "normal" },
  { key: "launch_failed", label: "Launch failed", group: "Agents", example: "⚠️ Launch failed for #n: …", def: "urgent" },
  { key: "workspace_kept", label: "Workspace kept", group: "Agents", example: "Kept workspace for #n: …", def: "normal" },
  { key: "unblocked", label: "Unblocked", group: "Lifecycle", example: "#n is unblocked", def: "normal" },
  { key: "blocker_abandoned", label: "Blocker cancelled or PR closed unmerged", group: "Lifecycle", example: "#n's blocker #m was cancelled", def: "normal" },
  { key: "ready_for_review", label: "Ready for your review", group: "Lifecycle", example: "#n is ready for your review", def: "normal" },
  { key: "pr_merged", label: "PR merged (task done)", group: "Lifecycle", example: "PR merged → done", def: "quiet" },
  { key: "pr_closed", label: "PR closed (task back to Open)", group: "Lifecycle", example: "PR closed → open", def: "normal" },
  { key: "pr_needs_look", label: "PR needs a look", group: "Lifecycle", example: "merged before it was linked…, merged but the task is still …", def: "normal" },
  { key: "pr_check_failed", label: "Can't check PR", group: "Lifecycle", example: "Can't check PR …: …", def: "quiet" },
];
