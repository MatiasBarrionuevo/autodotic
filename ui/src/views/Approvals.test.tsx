import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkCheck, mkLauncher, mkProposal, mkTask } from "../fixtures";
import Approvals from "./Approvals";

vi.mock("../api", () => ({
  listPendingChecks: vi.fn(),
  listOpenProposals: vi.fn(),
  approveProposal: vi.fn(),
  rejectProposal: vi.fn(),
  approveAllProposals: vi.fn(),
  approveCheck: vi.fn(),
  rejectCheck: vi.fn(),
  setCheck: vi.fn(),
  listLaunchers: vi.fn(),
  testCheck: vi.fn(),
}));
const mocked = vi.mocked(api);

const check = mkCheck();
const t = mkTask({ id: 1, title: "Watch the deploy" });

beforeEach(() => {
  vi.resetAllMocks();
  mocked.listLaunchers.mockResolvedValue([]);
  mocked.listPendingChecks.mockResolvedValue([{ task: t, check }]);
  mocked.listOpenProposals.mockResolvedValue([]);
});

describe("Approvals", () => {
  it("test_next_to_approve", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockReturnValue(new Promise(() => {}));
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await screen.findByTestId("check-command");
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(mocked.testCheck).toHaveBeenCalledWith(check.role, check.def);
    expect(mocked.approveCheck).not.toHaveBeenCalled();
  });

  it("approvals_shows_exact_command_and_proposer", async () => {
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    const cmd = await screen.findByTestId("check-command");
    expect(cmd.textContent).toBe(check.def.command);
    expect(cmd.tagName).toBe("PRE");
    expect(screen.getByText(/claude-code/)).toBeInTheDocument();
    expect(screen.getByText("/tmp/work")).toBeInTheDocument();
    expect(screen.getByText("Every 5 min")).toBeInTheDocument();
    expect(screen.getByText(/exit code = 0/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Watch the deploy" })).toBeInTheDocument();
  });

  it("approve_button_calls_approve_check", async () => {
    const user = userEvent.setup();
    mocked.approveCheck.mockResolvedValue(check);
    const onChanged = vi.fn();
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={onChanged} />);
    await user.click(await screen.findByRole("button", { name: "Approve" }));
    await waitFor(() => expect(mocked.approveCheck).toHaveBeenCalledWith(7, "hash-abc"));
    expect(onChanged).toHaveBeenCalled();
  });

  it("approve_passes_displayed_hash", async () => {
    const user = userEvent.setup();
    mocked.approveCheck.mockResolvedValue(check);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Approve" }));
    // the hash of the check object that was rendered, not one fetched later
    expect(mocked.approveCheck).toHaveBeenCalledTimes(1);
    expect(mocked.approveCheck.mock.calls[0]).toEqual([check.id, check.current_hash]);
  });

  it("approve_error_is_shown", async () => {
    const user = userEvent.setup();
    mocked.approveCheck.mockRejectedValue("definition changed since it was displayed");
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Approve" }));
    expect(await screen.findByText(/definition changed/)).toBeInTheDocument();
  });

  it("reject_button_calls_reject_check", async () => {
    const user = userEvent.setup();
    mocked.rejectCheck.mockResolvedValue(check);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Reject" }));
    await waitFor(() => expect(mocked.rejectCheck).toHaveBeenCalledWith(7));
  });

  it("edit_saves_via_set_check", async () => {
    const user = userEvent.setup();
    mocked.setCheck.mockResolvedValue(check);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Edit" }));
    const card = screen.getByRole("article");
    expect(within(card).getByLabelText("Command")).toHaveValue(check.def.command);
    await user.click(within(card).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(mocked.setCheck).toHaveBeenCalledWith(1, "done", check.def));
  });

  it("task_link_opens_task", async () => {
    const user = userEvent.setup();
    const onOpenTask = vi.fn();
    render(<Approvals version={0} onOpenTask={onOpenTask} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Watch the deploy" }));
    expect(onOpenTask).toHaveBeenCalledWith(1);
  });

  it("hidden_characters_in_command_are_shown_and_flagged", async () => {
    const sneaky = mkCheck({ def: { ...check.def, command: "echo safe\u202E; rm -rf ~" } });
    mocked.listPendingChecks.mockResolvedValue([{ task: t, check: sneaky }]);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    const cmd = await screen.findByTestId("check-command");
    expect(cmd.textContent).toBe("echo safe⟦U+202E⟧; rm -rf ~");
    expect(screen.getByRole("alert")).toHaveTextContent("Command contains hidden characters");
  });

  it("shows the hand-off launcher command next to the check command", async () => {
    const hc = mkCheck({
      def: { ...check.def, notify_mode: "on_match_handoff", handoff_launcher_id: 4 },
    });
    mocked.listPendingChecks.mockResolvedValue([{ task: t, check: hc }]);
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 4, name: "codex", command: "codex exec 'task {id}'" }),
    ]);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    expect(await screen.findByText("On match: hand off to codex")).toBeInTheDocument();
    const launcherCmd = await screen.findByTestId("handoff-launcher-command");
    expect(launcherCmd.textContent).toBe("codex exec 'task {id}'");
    expect(screen.getByTestId("check-command").textContent).toBe(hc.def.command);
  });

  it("flags a hand-off check whose launcher no longer exists", async () => {
    const hc = mkCheck({
      def: { ...check.def, notify_mode: "on_match_handoff", handoff_launcher_id: 9 },
    });
    mocked.listPendingChecks.mockResolvedValue([{ task: t, check: hc }]);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    expect(await screen.findByText(/launcher #9 \(not found\)/)).toBeInTheDocument();
  });

  it("disables Approve for a hand-off check while launcher details are unavailable", async () => {
    const hc = mkCheck({
      def: { ...check.def, notify_mode: "on_match_handoff", handoff_launcher_id: 4 },
    });
    mocked.listPendingChecks.mockResolvedValue([{ task: t, check: hc }]);
    mocked.listLaunchers.mockRejectedValue("db locked");
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    expect(await screen.findByText(/launcher details unavailable/)).toBeInTheDocument();
    expect(screen.queryByText(/not found/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
  });

  it("still lets a plain check be approved when launchers fail to load", async () => {
    mocked.listLaunchers.mockRejectedValue("db locked");
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    expect(await screen.findByRole("button", { name: "Approve" })).toBeEnabled();
  });

  it("groups_by_agent_and_approve_all_sends_non_stale", async () => {
    const user = userEvent.setup();
    const t2 = mkTask({ id: 2, title: "Update auth docs" });
    const t3 = mkTask({ id: 3, title: "Stale one" });
    const t4 = mkTask({ id: 4, title: "Other agent task" });
    mocked.listPendingChecks.mockResolvedValue([]);
    mocked.listOpenProposals.mockResolvedValue([
      { task: t, has_check: false, proposal: mkProposal({ id: 10, task_id: 1, version: 2 }) },
      { task: t2, has_check: false, proposal: mkProposal({ id: 11, task_id: 2, version: 5 }) },
      { task: t3, has_check: false,
        proposal: mkProposal({ id: 12, task_id: 3, stale_fields: ["notes"] }) },
      { task: t4, has_check: false,
        proposal: mkProposal({ id: 13, task_id: 4, agent: "codex" }) },
    ]);
    mocked.approveAllProposals.mockResolvedValue({
      approved: [10],
      skipped: [{ id: 11, reason: "changed since you looked" }],
    });
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    const group = await screen.findByRole("group", { name: "Proposals from claude-code" });
    expect(screen.getByRole("group", { name: "Proposals from codex" })).toBeInTheDocument();
    await user.click(within(group).getByRole("button", { name: "Approve all (2)" }));
    await waitFor(() =>
      expect(mocked.approveAllProposals).toHaveBeenCalledWith([[10, 2], [11, 5]]),
    );
    expect(await screen.findByText(/changed since you looked/)).toBeInTheDocument();
  });

  it("proposal_reject_needs_confirmation", async () => {
    const user = userEvent.setup();
    mocked.listPendingChecks.mockResolvedValue([]);
    mocked.listOpenProposals.mockResolvedValue([
      { task: t, has_check: false, proposal: mkProposal({ id: 10 }) },
    ]);
    mocked.rejectProposal.mockResolvedValue(undefined);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Reject" }));
    expect(mocked.rejectProposal).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Yes, reject" }));
    await waitFor(() => expect(mocked.rejectProposal).toHaveBeenCalledWith(10));
  });

  it("skipped_notice_clears_on_next_action_and_buttons_disable_while_busy", async () => {
    const user = userEvent.setup();
    mocked.listPendingChecks.mockResolvedValue([]);
    mocked.listOpenProposals.mockResolvedValue([
      { task: t, has_check: false, proposal: mkProposal({ id: 10 }) },
    ]);
    mocked.approveAllProposals.mockResolvedValue({
      approved: [], skipped: [{ id: 10, reason: "changed since you looked" }],
    });
    let release!: () => void;
    mocked.approveProposal.mockReturnValue(
      new Promise((r) => { release = () => r(t); }),
    );
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    await user.click(await screen.findByRole("button", { name: "Approve all (1)" }));
    expect(await screen.findByText(/changed since you looked/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    expect(screen.queryByText(/changed since you looked/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Approve all (1)" })).toBeDisabled();
    release();
    await waitFor(() => expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled());
    expect(mocked.approveProposal).toHaveBeenCalledTimes(1);
  });

  it("approvals_lifecycle_labels", async () => {
    const ready = mkCheck({ id: 8, role: "ready" });
    const done = mkCheck({ id: 9, role: "done" });
    mocked.listPendingChecks.mockResolvedValue([{ task: t, check: ready }, { task: t, check: done }]);
    mocked.listOpenProposals.mockResolvedValue([
      {
        task: t, has_check: false,
        proposal: mkProposal({
          changes: {
            blockers_removed: { base: null, value: ["#30", "https://github.com/o/r/pull/2173"] },
            pr_url: { base: null, value: "https://github.com/o/r/pull/2173" },
            review_required: { base: true, value: false },
            status: { base: "open", value: "awaiting_review" },
          },
        }),
      },
    ]);
    render(<Approvals version={0} onOpenTask={() => {}} onChanged={() => {}} />);
    expect(await screen.findByText("Remove blocker #30")).toBeInTheDocument();
    expect(screen.getByText("Remove blocker o/r#2173")).toBeInTheDocument();
    expect(screen.getByText("PR → o/r#2173")).toBeInTheDocument();
    expect(screen.getByText("Turn off review")).toBeInTheDocument();
    expect(screen.getByText("Awaiting review")).toBeInTheDocument();
    expect(screen.getByText("Ready check")).toBeInTheDocument();
    expect(screen.getByText("Done check")).toBeInTheDocument();
  });
});
