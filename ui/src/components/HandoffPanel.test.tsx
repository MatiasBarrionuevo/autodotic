import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkBlocker, mkCheck, mkLauncher, mkTask, NOW_ISO } from "../fixtures";
import type { LaunchRun, PrInfo } from "../types";
import HandoffPanel from "./HandoffPanel";

vi.mock("../api", () => ({
  handOffNow: vi.fn(),
  updateTask: vi.fn(),
  setHandoff: vi.fn(),
  cancelHandoff: vi.fn(),
  listLaunchRuns: vi.fn(),
  setCheck: vi.fn(),
}));
const mocked = vi.mocked(api);

const launchers = [
  mkLauncher({ id: 1, name: "claude", is_default: false }),
  mkLauncher({ id: 2, name: "codex", is_default: true }),
  mkLauncher({ id: 3, name: "old", enabled: false }),
];
const humanTask = mkTask({ id: 5, title: "t" });

beforeEach(() => {
  vi.resetAllMocks();
  mocked.listLaunchRuns.mockResolvedValue([]);
});

function run(over: Partial<LaunchRun> = {}): LaunchRun {
  return {
    id: 1,
    task_id: 5,
    launcher_id: 1,
    launcher_name: "claude",
    command: "claude {id}",
    trigger: "time",
    started_at: NOW_ISO,
    ended_at: NOW_ISO,
    output: { exit_code: 2, stdout: "out text", stderr: "boom", timed_out: false, truncated: false },
    session_id: null,
    workspace_id: null,
    interrupted: false,
    ...over,
  };
}

describe("HandoffPanel", () => {
  it("flipping with 'launch agent' checked calls handOffNow with the default launcher", async () => {
    mocked.handOffNow.mockResolvedValue(humanTask);
    render(<HandoffPanel task={humanTask} check={null} launchers={launchers} />);
    expect(screen.getByRole("checkbox", { name: "launch agent" })).toBeChecked();
    expect(screen.getByLabelText("Launcher for agent-ok")).toHaveValue("2");
    await userEvent.click(screen.getByRole("button", { name: "Make agent-ok" }));
    await waitFor(() => expect(mocked.handOffNow).toHaveBeenCalledWith(5, 2));
    expect(mocked.updateTask).not.toHaveBeenCalled();
  });

  it("flipping with it unchecked only updates the policy", async () => {
    mocked.updateTask.mockResolvedValue(humanTask);
    render(<HandoffPanel task={humanTask} check={null} launchers={launchers} />);
    await userEvent.click(screen.getByRole("checkbox", { name: "launch agent" }));
    await userEvent.click(screen.getByRole("button", { name: "Make agent-ok" }));
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(5, { agent_policy: "agent_ok" }));
    expect(mocked.handOffNow).not.toHaveBeenCalled();
  });

  it("schedules a hand-off reading the date input on Save", async () => {
    mocked.setHandoff.mockResolvedValue(humanTask);
    render(<HandoffPanel task={humanTask} check={null} launchers={launchers} />);
    const input = screen.getByLabelText("Hand off at");
    // uncontrolled: set the DOM value directly, no change event needed
    (input as HTMLInputElement).value = "2026-12-01T09:30";
    await userEvent.selectOptions(screen.getByLabelText("Launcher for hand-off"), "1");
    await userEvent.click(screen.getByRole("button", { name: "Save hand-off" }));
    await waitFor(() => expect(mocked.setHandoff).toHaveBeenCalled());
    const [id, at, lid] = mocked.setHandoff.mock.calls[0];
    expect(id).toBe(5);
    expect(at).toBe(new Date("2026-12-01T09:30").toISOString());
    expect(lid).toBe(1);
  });

  it("shows the scheduled time and launcher with Cancel hand-off", async () => {
    mocked.cancelHandoff.mockResolvedValue(humanTask);
    const t = mkTask({
      id: 5, title: "t",
      handoff: { at: NOW_ISO, launcher_id: 1, state: "scheduled", handed_off_at: null, project: null },
    });
    render(<HandoffPanel task={t} check={null} launchers={launchers} />);
    expect(screen.getByText("claude", { selector: "strong" })).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Cancel hand-off" }));
    await waitFor(() => expect(mocked.cancelHandoff).toHaveBeenCalledWith(5));
  });

  it("shows Cancel hand-off for an armed check hand-off and calls cancelHandoff", async () => {
    mocked.cancelHandoff.mockResolvedValue(humanTask);
    const check = mkCheck({
      approval: "approved",
      def: { ...mkCheck().def, notify_mode: "on_match_handoff", handoff_launcher_id: 2 },
    });
    render(<HandoffPanel task={humanTask} check={check} launchers={launchers} />);
    expect(screen.getByText("Hands off when the ready check matches (codex)")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Cancel hand-off" }));
    await waitFor(() => expect(mocked.cancelHandoff).toHaveBeenCalledWith(5));
  });

  it("labels a pending hand-off check as awaiting approval, still cancellable", () => {
    const check = mkCheck({
      approval: "pending",
      def: { ...mkCheck().def, notify_mode: "on_match_handoff", handoff_launcher_id: 2 },
    });
    render(<HandoffPanel task={humanTask} check={check} launchers={launchers} />);
    expect(screen.getByText("Hand-off proposed, waiting for your approval (codex)")).toBeInTheDocument();
    expect(screen.queryByText(/Hands off when the ready check matches/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel hand-off" })).toBeInTheDocument();
  });

  it("does not treat a launcher id on a non-hand-off check as armed", () => {
    const check = mkCheck({
      approval: "approved",
      def: { ...mkCheck().def, notify_mode: "on_match", handoff_launcher_id: 2 },
    });
    render(<HandoffPanel task={humanTask} check={check} launchers={launchers} />);
    expect(screen.queryByRole("button", { name: "Cancel hand-off" })).not.toBeInTheDocument();
  });

  it("does not show a check hand-off as armed once stopped or rejected", () => {
    const def = { ...mkCheck().def, notify_mode: "on_match_handoff" as const, handoff_launcher_id: 2 };
    const { unmount } = render(
      <HandoffPanel task={humanTask} launchers={launchers}
        check={mkCheck({ approval: "approved", def, stopped_reason: "handed_off" })} />,
    );
    expect(screen.queryByText(/Hands off when the ready check matches/)).not.toBeInTheDocument();
    unmount();
    render(<HandoffPanel task={humanTask} launchers={launchers} check={mkCheck({ approval: "rejected", def })} />);
    expect(screen.queryByText(/Hands off when the ready check matches/)).not.toBeInTheDocument();
  });

  it("shows Launch again after a failed launch", async () => {
    mocked.listLaunchRuns.mockResolvedValue([run()]);
    mocked.handOffNow.mockResolvedValue(humanTask);
    const t = mkTask({
      id: 5, title: "t", agent_policy: "agent_ok",
      handoff: { at: null, launcher_id: 1, state: "failed", handed_off_at: NOW_ISO, project: null },
    });
    render(<HandoffPanel task={t} check={null} launchers={launchers} />);
    expect(screen.getByText(/Launch failed/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Launch again" }));
    await waitFor(() => expect(mocked.handOffNow).toHaveBeenCalledWith(5, 1));
  });

  it("shows the backend refusal for Launch again inline, without falling back", async () => {
    mocked.listLaunchRuns.mockResolvedValue([run({ interrupted: true, output: null })]);
    mocked.handOffNow.mockRejectedValue("launcher is disabled");
    const t = mkTask({
      id: 5, title: "t", agent_policy: "agent_ok",
      handoff: { at: null, launcher_id: 3, state: "incomplete", handed_off_at: NOW_ISO, project: null },
    });
    render(<HandoffPanel task={t} check={null} launchers={launchers} />);
    await userEvent.click(screen.getByRole("button", { name: "Launch again" }));
    expect(await screen.findByText("launcher is disabled")).toBeInTheDocument();
    expect(mocked.handOffNow).toHaveBeenCalledTimes(1);
    expect(mocked.handOffNow).toHaveBeenCalledWith(5, 3);
  });

  it("does not offer Launch again after a successful hand-off", async () => {
    mocked.listLaunchRuns.mockResolvedValue([run({ output: { exit_code: 0, stdout: "", stderr: "", timed_out: false, truncated: false } })]);
    const t = mkTask({
      id: 5, title: "t", agent_policy: "agent_ok",
      handoff: { at: null, launcher_id: 1, state: "fired", handed_off_at: NOW_ISO, project: null },
    });
    render(<HandoffPanel task={t} check={null} launchers={launchers} />);
    expect(screen.getByText(/Handed off/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Launch again" })).not.toBeInTheDocument();
  });

  it("without an enabled launcher it says where to set one up instead of showing dead controls", async () => {
    const onOpenProjects = vi.fn();
    render(<HandoffPanel task={humanTask} check={null} launchers={[mkLauncher({ enabled: false })]}
      projectName="london" onOpenProjects={onOpenProjects} />);
    expect(screen.getByText(/No launcher is set up for/)).toHaveTextContent("No launcher is set up for london or for General yet.");
    expect(screen.queryByLabelText("Hand off at")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Launcher for hand-off")).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox", { name: "launch agent" })).not.toBeInTheDocument();
    // Making it agent-ok still works without a launcher.
    expect(screen.getByRole("button", { name: "Make agent-ok" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Set one up in Projects" }));
    expect(onOpenProjects).toHaveBeenCalled();
  });

  it("an agent-ok task can start an agent now", async () => {
    mocked.handOffNow.mockResolvedValue(humanTask);
    render(<HandoffPanel task={{ ...humanTask, agent_policy: "agent_ok" }} check={null} launchers={launchers} />);
    await userEvent.click(screen.getByRole("button", { name: "Start agent" }));
    // codex is the default launcher.
    await waitFor(() => expect(mocked.handOffNow).toHaveBeenCalledWith(5, 2));
  });

  it("lists only enabled launchers", () => {
    render(<HandoffPanel task={humanTask} check={null} launchers={launchers} />);
    const sel = screen.getByLabelText("Launcher for hand-off");
    expect(within(sel).queryByText("old")).not.toBeInTheDocument();
    expect(within(sel).getByText("claude")).toBeInTheDocument();
  });

  it("handoff_panel_offers_project_and_general_launchers_only", () => {
    const scoped = [
      mkLauncher({ id: 1, name: "general", project_id: null }),
      mkLauncher({ id: 2, name: "london-code", project_id: 10 }),
      mkLauncher({ id: 3, name: "paris-code", project_id: 11 }),
    ];
    const { unmount } = render(<HandoffPanel task={humanTask} check={null} launchers={scoped} projectId={10} />);
    const sel = screen.getByLabelText("Launcher for hand-off");
    expect(within(sel).getByText("general")).toBeInTheDocument();
    expect(within(sel).getByText("london-code")).toBeInTheDocument();
    expect(within(sel).queryByText("paris-code")).not.toBeInTheDocument();
    unmount();
    render(<HandoffPanel task={humanTask} check={null} launchers={scoped} projectId={null} />);
    const sel2 = screen.getByLabelText("Launcher for hand-off");
    expect(within(sel2).getByText("general")).toBeInTheDocument();
    expect(within(sel2).queryByText("london-code")).not.toBeInTheDocument();
  });

  it("does not show a last-run line (the Agent work panel lists runs)", () => {
    const t = mkTask({
      id: 5, title: "t", agent_policy: "agent_ok",
      handoff: { at: null, launcher_id: 1, state: "failed", handed_off_at: NOW_ISO, project: null },
    });
    render(<HandoffPanel task={t} check={null} launchers={launchers} />);
    expect(screen.getByRole("button", { name: "Launch again" })).toBeInTheDocument();
    expect(mocked.listLaunchRuns).not.toHaveBeenCalled();
    expect(screen.queryByText(/exit 2/)).not.toBeInTheDocument();
  });

  it("hides arming, flip and Launch again on a finished task", async () => {
    mocked.listLaunchRuns.mockResolvedValue([run()]);
    for (const status of ["done", "cancelled"] as const) {
      const t = mkTask({
        id: 5, title: "t", status,
        handoff: { at: null, launcher_id: 1, state: "failed", handed_off_at: NOW_ISO, project: null },
      });
      const def = { ...mkCheck().def, notify_mode: "on_match_handoff" as const, handoff_launcher_id: 2 };
      const { unmount } = render(
        <HandoffPanel task={t} launchers={launchers}
          check={mkCheck({ approval: "approved", paused: true, def })} />,
      );
      expect(screen.queryByRole("button", { name: "Launch again" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Make agent-ok" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Save hand-off" })).not.toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Cancel hand-off" })).not.toBeInTheDocument();
      unmount();
    }
  });

  describe("when ready", () => {
    const prUrl = "https://github.com/o/r/pull/2173";
    const blockers = [mkBlocker({ task: 30, state: "in_progress" }), mkBlocker({ pr: prUrl, state: "open" })];

    it("when_ready_creates_ready_check", async () => {
      mocked.setCheck.mockResolvedValue(mkCheck());
      const onChanged = vi.fn();
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers} blockers={blockers} onChanged={onChanged} />);
      expect(screen.getByLabelText("Launcher for when ready")).toHaveValue("2");
      await userEvent.selectOptions(screen.getByLabelText("Launcher for when ready"), "1");
      await userEvent.click(screen.getByRole("button", { name: "Hand off when ready" }));
      await waitFor(() => expect(mocked.setCheck).toHaveBeenCalled());
      const [id, role, def] = mocked.setCheck.mock.calls[0];
      expect([id, role]).toEqual([5, "ready"]);
      expect(def.command).toBeNull();
      expect(def.notify_mode).toBe("on_match_handoff");
      expect(def.handoff_launcher_id).toBe(1);
      expect(onChanged).toHaveBeenCalled();
    });

    it("shows what it is waiting on, with when the PR was last checked", () => {
      const checkedAt = new Date(Date.now() - 12 * 60_000).toISOString();
      const pr: PrInfo = {
        pr_url: prUrl, state: "open", is_draft: false, merged_at: null,
        last_checked_at: checkedAt, last_error: null, error_notified: false,
      };
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers} blockers={blockers} pr={pr} />);
      expect(
        screen.getByText("Waiting on #30 (in progress), PR o/r#2173 (open, checked 12 min ago)"),
      ).toBeInTheDocument();
    });

    it("leaves cleared blockers out of the status line", () => {
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers}
        blockers={[mkBlocker({ task: 31, state: "done", cleared: true }), mkBlocker({ task: 30 })]} />);
      expect(screen.getByText("Waiting on #30 (in progress)")).toBeInTheDocument();
    });

    it("when_ready_disabled_without_blockers", () => {
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers} blockers={[]} />);
      expect(screen.queryByRole("button", { name: "Hand off when ready" })).not.toBeInTheDocument();
      expect(screen.getByText("Add a blocker or a ready check above first, or hand off now.")).toBeInTheDocument();
    });

    it("with a ready command it needs no blockers, and edits the check's launcher", async () => {
      const ready = mkCheck({
        role: "ready", approval: "approved",
        def: { ...mkCheck().def, notify_mode: "on_match_handoff", handoff_launcher_id: 1 },
      });
      mocked.setCheck.mockResolvedValue(ready);
      render(<HandoffPanel task={humanTask} check={ready} launchers={launchers} blockers={[]} />);
      expect(screen.getByText(/When ready \(blockers cleared and every 5 min, exit code = 0 matches\)/)).toBeInTheDocument();
      expect(screen.getByLabelText("Launcher for when ready")).toHaveValue("1");
      await userEvent.selectOptions(screen.getByLabelText("Launcher for when ready"), "2");
      await userEvent.click(screen.getByRole("button", { name: "Change launcher" }));
      await waitFor(() => expect(mocked.setCheck).toHaveBeenCalledWith(5, "ready", { ...ready.def, handoff_launcher_id: 2 }));
    });

    it("hand_off_now_blocked_confirms", async () => {
      mocked.handOffNow.mockResolvedValue(humanTask);
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers} blockers={blockers} />);
      await userEvent.click(screen.getByRole("button", { name: "Make agent-ok" }));
      expect(mocked.handOffNow).not.toHaveBeenCalled();
      expect(screen.getByText(/Blocked by #30, PR o\/r#2173/)).toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Yes, hand off" }));
      await waitFor(() => expect(mocked.handOffNow).toHaveBeenCalledWith(5, 2));
    });

    it("hand off now on a task whose blockers all cleared does not confirm", async () => {
      mocked.handOffNow.mockResolvedValue(humanTask);
      render(<HandoffPanel task={humanTask} check={null} launchers={launchers}
        blockers={[mkBlocker({ task: 31, state: "done", cleared: true })]} />);
      await userEvent.click(screen.getByRole("button", { name: "Make agent-ok" }));
      await waitFor(() => expect(mocked.handOffNow).toHaveBeenCalledWith(5, 2));
    });
  });
});
