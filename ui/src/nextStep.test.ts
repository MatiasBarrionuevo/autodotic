import { describe, expect, it } from "vitest";
import { mkBlocker, mkCheck, mkProposal, mkTask } from "./fixtures";
import { nextStep } from "./nextStep";
import type { Task, TaskDetailDto } from "./types";

const now = new Date("2026-11-28T10:00:00");
const d = (task: Task, over: Partial<TaskDetailDto> = {}): TaskDetailDto => ({
  task, comments: [], activity: [], checks: { ready: null, done: null }, blockers: [], blocked: false, pr: null, ...over,
});

describe("nextStep", () => {
  it("a plain open task has nothing to say", () => {
    expect(nextStep(d(mkTask({ id: 1, title: "t" })), [], now)).toBeNull();
  });

  it("proposals come first and are your move", () => {
    const s = nextStep(d(mkTask({ id: 1, title: "t" }), { proposals: [mkProposal({ agent: "codex" })] }), [], now);
    expect(s).toEqual({ tone: "you", text: "Your move: approve or reject the changes codex proposes above." });
  });

  it("a pending check is your move", () => {
    const s = nextStep(d(mkTask({ id: 1, title: "t" }), { checks: { ready: mkCheck({ role: "ready" }), done: null } }), [], now);
    expect(s?.tone).toBe("you");
    expect(s?.text).toMatch(/proposed a ready check/);
  });

  it("review with a draft PR says the task closes on merge", () => {
    const task = mkTask({ id: 1, title: "t", status: "awaiting_review", pr_url: "https://github.com/o/r/pull/2" });
    const pr = { pr_url: task.pr_url!, state: "open" as const, is_draft: true, merged_at: null, last_checked_at: null, last_error: null, error_notified: false };
    expect(nextStep(d(task, { pr }), [], now)?.text).toBe("Your review: PR o/r#2 is a draft. The task closes when it merges.");
  });

  it("blocked names what it waits on", () => {
    const s = nextStep(d(mkTask({ id: 1, title: "t" }), { blocked: true, blockers: [mkBlocker({ task: 30, label: "#30", state: "in_progress" })] }), [], now);
    expect(s?.tone).toBe("wait");
    expect(s?.text).toMatch(/^Waiting on #30/);
  });

  it("overdue is late", () => {
    const s = nextStep(d(mkTask({ id: 1, title: "t", due_at: new Date("2026-11-27T09:00:00").toISOString() })), [], now);
    expect(s?.tone).toBe("late");
    expect(s?.text).toMatch(/^Overdue since yesterday/);
  });

  it("done and cancelled are quiet", () => {
    expect(nextStep(d(mkTask({ id: 1, title: "t", status: "done" })), [], now)?.tone).toBe("done");
    expect(nextStep(d(mkTask({ id: 1, title: "t", status: "cancelled" })), [], now)?.text).toMatch(/Reopen/);
  });
});
