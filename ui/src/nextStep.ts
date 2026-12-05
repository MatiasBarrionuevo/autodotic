import { stateLabel } from "./components/BlockersEditor";
import { formatDateTime, formatRelative, formatShort, isOverdue } from "./dates";
import { shortPr } from "./pr";
import type { LauncherDto, TaskDetailDto } from "./types";

/** Whose move it is: you (amber), an agent (violet), nobody yet (neutral), or late (red). */
export type Tone = "you" | "agent" | "wait" | "late" | "done";

export interface NextStep {
  tone: Tone;
  text: string;
}

const lower = (s: string) => s.replace(/^(Today|Tomorrow|Yesterday)/, (m) => m.toLowerCase());

/**
 * One sentence saying where the task stands and what happens next, most
 * pressing first. Null when there is nothing worth saying (a plain open task).
 */
export function nextStep(d: TaskDetailDto, launchers: LauncherDto[] | null, now: Date = new Date()): NextStep | null {
  const { task, checks } = d;
  const proposals = d.proposals ?? [];
  const launcherName = (id: number | null | undefined) =>
    id == null ? "an agent" : (launchers?.find((l) => l.id === id)?.name ?? `launcher #${id}`);

  if (task.status === "cancelled") return { tone: "done", text: "Cancelled. Reopen it to work on it again." };
  if (task.status === "done") return { tone: "done", text: "Done." };

  if (proposals.length > 0) {
    const agents = [...new Set(proposals.map((p) => p.agent))].join(" and ");
    return { tone: "you", text: `Your move: approve or reject the changes ${agents} proposes above.` };
  }
  const pendingCheck = [checks.ready, checks.done].find((c) => c?.approval === "pending");
  if (pendingCheck) {
    const who = typeof pendingCheck.proposed_by === "object" ? pendingCheck.proposed_by.agent : "Someone";
    return { tone: "you", text: `Your move: ${who} proposed a ${pendingCheck.role} check. Approve or reject it under Automation.` };
  }

  if (task.status === "awaiting_review") {
    if (task.pr_url && d.pr) {
      const pr = shortPr(task.pr_url);
      if (d.pr.state === "merged") return { tone: "you", text: `Your review: PR ${pr} is merged. Mark the task done.` };
      if (d.pr.state === "closed") return { tone: "you", text: `Your review: PR ${pr} was closed without merging.` };
      const draft = d.pr.is_draft ? "a draft" : "open";
      return { tone: "you", text: `Your review: PR ${pr} is ${draft}. The task closes when it merges.` };
    }
    return { tone: "you", text: "Your review: an agent finished. Mark it done, or send it back to open." };
  }

  const waiting = d.blockers.filter((b) => !b.cleared);
  if (waiting.length > 0) {
    const on = waiting
      .map((b) => (b.blocker.kind === "task" ? `${b.label} (${stateLabel(b.state)})` : `PR ${b.label} (${stateLabel(b.state)})`))
      .join(", ");
    return { tone: "wait", text: `Waiting on ${on}.` };
  }

  if (task.claim) {
    return {
      tone: "agent",
      text: `${task.claim.agent} is working on it. Its claim ends ${formatRelative(task.claim.lease_expires_at, now)} (${formatDateTime(task.claim.lease_expires_at)}).`,
    };
  }
  if (task.handoff.state === "failed") {
    return { tone: "late", text: "The last agent launch failed. Launch again under Automation." };
  }
  if (task.handoff.state === "incomplete") {
    return { tone: "you", text: "The agent stopped without finishing. Read its launch under Automation." };
  }
  if (task.handoff.state === "scheduled" && task.handoff.at) {
    return { tone: "agent", text: `Hands off to ${launcherName(task.handoff.launcher_id)} ${lower(formatShort(task.handoff.at, now))}.` };
  }
  const ready = checks.ready;
  if (ready && ready.def.notify_mode === "on_match_handoff" && ready.approval === "approved" && !ready.stopped_reason) {
    return { tone: "agent", text: `Hands off to ${launcherName(ready.def.handoff_launcher_id)} when its ready check matches.` };
  }
  if (task.due_at && isOverdue(task.due_at, now)) {
    return { tone: "late", text: `Overdue since ${lower(formatShort(task.due_at, now))}.` };
  }
  if (task.agent_policy === "agent_ok") return { tone: "agent", text: "Open to agents: any agent can claim it." };
  return null;
}
