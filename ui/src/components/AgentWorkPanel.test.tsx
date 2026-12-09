import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkLaunchRun, mkProject, mkTask, mkWorkspace } from "../fixtures";
import AgentWorkPanel from "./AgentWorkPanel";

vi.mock("../api", () => ({
  taskWorkspaces: vi.fn(),
  listLaunchRuns: vi.fn(),
  removeWorkspace: vi.fn(),
  openWorkspace: vi.fn(),
  readTranscript: vi.fn(),
  continueSession: vi.fn(),
}));
const mocked = vi.mocked(api);

const project = mkProject({ id: 1, name: "London", repo_path: "/w/london", base_branch: "main" });
const task = mkTask({ id: 7, title: "t", project: "London" });
const finished = { exit_code: 0, stdout: "", stderr: "", timed_out: false, truncated: false };

beforeEach(() => {
  vi.resetAllMocks();
  mocked.taskWorkspaces.mockResolvedValue([]);
  mocked.listLaunchRuns.mockResolvedValue([]);
});

const renderPanel = (t = task, projects = [project], onOpenProjects = vi.fn()) =>
  render(<AgentWorkPanel task={t} projects={projects} onOpenProjects={onOpenProjects} reloadKey={0} />);

describe("AgentWorkPanel", () => {
  it("hidden_when_empty", async () => {
    const { container } = renderPanel(mkTask({ id: 7, title: "t" }), []);
    await waitFor(() => expect(mocked.listLaunchRuns).toHaveBeenCalled());
    expect(container).toBeEmptyDOMElement();
  });

  it("shows_source_fields", async () => {
    const t = mkTask({
      id: 7, title: "t",
      source: { repo_path: "~/work/london", branch: "PDS-1194", session_url: "https://s/1", note: "split from #31" },
    });
    renderPanel(t, []);
    expect(await screen.findByText("Agent work")).toBeInTheDocument();
    expect(screen.getByText("~/work/london")).toBeInTheDocument();
    expect(screen.getByText("PDS-1194")).toBeInTheDocument();
    expect(screen.getByText("https://s/1")).toBeInTheDocument();
    expect(screen.getByText("split from #31")).toBeInTheDocument();
  });

  it("shows the project and repo, or not set up with a link to Projects", async () => {
    const { unmount } = renderPanel();
    expect(await screen.findByText(/London/)).toBeInTheDocument();
    expect(screen.getByText(/\/w\/london/)).toBeInTheDocument();
    expect(screen.getByText(/main/)).toBeInTheDocument();
    unmount();
    const open = vi.fn();
    renderPanel(mkTask({ id: 7, title: "t", project: "Ghost" }), [project], open);
    expect(await screen.findByText(/not set up/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Set up in Projects" }));
    expect(open).toHaveBeenCalled();
  });

  it("Open reveals the workspace and shows a keep reason", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7, keep_reason: "2 unpushed commits" })]);
    renderPanel();
    expect(await screen.findByText(/2 unpushed commits/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(mocked.openWorkspace).toHaveBeenCalledWith(4);
  });

  it("labels a keep reason as kept and live unsaved work as unsaved", async () => {
    mocked.taskWorkspaces.mockResolvedValue([
      mkWorkspace({ id: 4, task_id: 7, keep_reason: "2 unpushed commits", unsaved: "2 unpushed commits" }),
      mkWorkspace({ id: 5, task_id: 7, path: "/wt/other", unsaved: "uncommitted changes" }),
    ]);
    renderPanel();
    expect(await screen.findByText("kept: 2 unpushed commits")).toBeInTheDocument();
    expect(screen.queryByText("unsaved: 2 unpushed commits")).not.toBeInTheDocument();
    expect(screen.getByText("unsaved: uncommitted changes")).toBeInTheDocument();
    expect(screen.queryByText("kept: uncommitted changes")).not.toBeInTheDocument();
  });

  it("continue_hidden_when_task_done", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.listLaunchRuns.mockResolvedValue([mkLaunchRun({ id: 9, task_id: 7, session_id: "s", workspace_id: 4, output: finished })]);
    renderPanel(mkTask({ id: 7, title: "t", status: "done", project: "London" }));
    expect(await screen.findByRole("button", { name: "Read" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Continue in Terminal" })).not.toBeInTheDocument();
  });

  it("continue_hidden_without_workspace", async () => {
    mocked.listLaunchRuns.mockResolvedValue([mkLaunchRun({ id: 9, task_id: 7, session_id: "s", workspace_id: 4, output: finished })]);
    renderPanel();
    expect(await screen.findByRole("button", { name: "Read" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Continue in Terminal" })).not.toBeInTheDocument();
  });

  it("Continue in Terminal calls continueSession for an open task with a live workspace", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.listLaunchRuns.mockResolvedValue([mkLaunchRun({ id: 9, task_id: 7, session_id: "s", workspace_id: 4, output: finished })]);
    mocked.continueSession.mockResolvedValue(undefined);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Continue in Terminal" }));
    expect(mocked.continueSession).toHaveBeenCalledWith(9);
  });

  it("continue_disabled_while_running", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.listLaunchRuns.mockResolvedValue([
      mkLaunchRun({ id: 9, task_id: 7, session_id: "s", workspace_id: 4, output: finished }),
      mkLaunchRun({ id: 10, task_id: 7, workspace_id: 4, output: null, ended_at: null }),
    ]);
    renderPanel();
    expect(await screen.findByRole("button", { name: "Continue in Terminal" })).toBeDisabled();
  });

  it("says when a launch has no session", async () => {
    mocked.listLaunchRuns.mockResolvedValue([mkLaunchRun({ id: 9, task_id: 7, output: finished })]);
    renderPanel();
    expect(await screen.findByText("no session recorded for this launch")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Read" })).not.toBeInTheDocument();
  });

  it("read_opens_transcript_and_esc_closes", async () => {
    mocked.listLaunchRuns.mockResolvedValue([mkLaunchRun({ id: 9, task_id: 7, session_id: "s", output: finished })]);
    mocked.readTranscript.mockResolvedValue([{ kind: "assistant", text: "hello there" }]);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Read" }));
    expect(await screen.findByText("hello there")).toBeInTheDocument();
    expect(mocked.readTranscript).toHaveBeenCalledWith(9);
    await userEvent.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("remove_anyway_after_unsaved_error", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.removeWorkspace.mockRejectedValueOnce("unsaved: 2 unpushed commits").mockResolvedValue(undefined);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Remove" }));
    await waitFor(() => expect(mocked.removeWorkspace).toHaveBeenCalledWith(4, false));
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway (2 unpushed commits)" }));
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway" }));
    await waitFor(() => expect(mocked.removeWorkspace).toHaveBeenLastCalledWith(4, true));
  });

  it("offers a forced remove when the unsaved check itself failed, with an invalid: prefix", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.removeWorkspace.mockRejectedValueOnce("invalid: couldn't check for unsaved work: git exploded").mockResolvedValue(undefined);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Remove" }));
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway (couldn't check for unsaved work)" }));
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway" }));
    await waitFor(() => expect(mocked.removeWorkspace).toHaveBeenLastCalledWith(4, true));
  });

  it("offers a forced remove when the project's repo folder is missing", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.removeWorkspace.mockRejectedValueOnce("the project's repo folder is missing: /w/london").mockResolvedValue(undefined);
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Remove" }));
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway (repo folder missing)" }));
    expect(screen.getByText(/repo folder is missing, so unsaved work can't be checked/)).toBeInTheDocument();
    await userEvent.click(await screen.findByRole("button", { name: "Remove anyway" }));
    await waitFor(() => expect(mocked.removeWorkspace).toHaveBeenLastCalledWith(4, true));
  });

  it("shows other remove errors inline without the invalid: prefix", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 4, task_id: 7 })]);
    mocked.removeWorkspace.mockRejectedValue("invalid: a launch is still running for #7");
    renderPanel();
    await userEvent.click(await screen.findByRole("button", { name: "Remove" }));
    expect(await screen.findByText("a launch is still running for #7")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Remove anyway/ })).not.toBeInTheDocument();
  });

  it("shows_the_workspace_branch", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 3, task_id: 7, branch: "me/PDS-1_fix-login" })]);
    renderPanel();
    expect(await screen.findByText("me/PDS-1_fix-login")).toBeInTheDocument();
    expect(screen.queryByText(/remove it to start on the task's branch/)).not.toBeInTheDocument();
  });

  it("notes_a_detached_workspace_from_before_task_branches", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 3, task_id: 7, branch: null })]);
    renderPanel(mkTask({ id: 7, title: "t", project: "London", branch: "me/fix-login" }));
    expect(
      await screen.findByText("Detached worktree from before task branches; remove it to start on the task's branch"),
    ).toBeInTheDocument();
  });

  it("notes_a_workspace_on_another_branch_than_the_task", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 3, task_id: 7, branch: "me/old-name" })]);
    renderPanel(mkTask({ id: 7, title: "t", project: "London", branch: "me/new-name" }));
    expect(
      await screen.findByText("On me/old-name, not the task's branch me/new-name; remove it to start on the task's branch"),
    ).toBeInTheDocument();
  });

  it("no_note_when_the_workspace_is_on_the_task_branch", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ id: 3, task_id: 7, branch: "me/fix-login" })]);
    renderPanel(mkTask({ id: 7, title: "t", project: "London", branch: "me/fix-login" }));
    expect(await screen.findByText("me/fix-login")).toBeInTheDocument();
    expect(screen.queryByText(/remove it to start on the task's branch/)).not.toBeInTheDocument();
  });
});
