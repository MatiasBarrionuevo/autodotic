import { describe, expect, it } from "vitest";
import { NOTIFY_KINDS } from "./notifyKinds";

describe("NOTIFY_KINDS", () => {
  it("defaults_match_constraints_table", () => {
    expect(NOTIFY_KINDS.map((k) => [k.key, k.def])).toEqual([
      ["reminder", "urgent"], ["due_passed", "urgent"],
      ["check_approval", "normal"], ["edit_approval", "normal"],
      ["check_alert", "normal"], ["check_ok", "quiet"], ["done_by_check", "quiet"],
      ["handed_off", "quiet"], ["agent_completed", "normal"], ["agent_incomplete", "normal"],
      ["launch_failed", "urgent"], ["workspace_kept", "normal"],
      ["unblocked", "normal"], ["blocker_abandoned", "normal"], ["ready_for_review", "normal"],
      ["pr_merged", "quiet"], ["pr_closed", "normal"], ["pr_needs_look", "normal"], ["pr_check_failed", "quiet"],
    ]);
  });
});
