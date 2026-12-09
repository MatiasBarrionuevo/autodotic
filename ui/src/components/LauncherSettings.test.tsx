import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkLauncher, mkProject } from "../fixtures";
import LauncherSettings from "./LauncherSettings";

vi.mock("../api", () => ({
  listLaunchers: vi.fn(),
  createLauncher: vi.fn(),
  updateLauncher: vi.fn(),
  deleteLauncher: vi.fn(),
  setDefaultLauncher: vi.fn(),
  listLaunchRuns: vi.fn(),
  copyLauncher: vi.fn(),
}));
const mocked = vi.mocked(api);

beforeEach(() => {
  vi.resetAllMocks();
  mocked.listLaunchRuns.mockResolvedValue([]);
});

describe("LauncherSettings", () => {
  it("shows each launcher's full command and used-by tasks", async () => {
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 1, name: "claude", command: "claude -p 'task {id}'", used_by: [4, 9], working_dir: "/work" }),
    ]);
    const onOpenTask = vi.fn();
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} onOpenTask={onOpenTask} />);
    expect(await screen.findByText("claude -p 'task {id}'")).toBeInTheDocument();
    expect(screen.getByText("/work")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "#9" }));
    expect(onOpenTask).toHaveBeenCalledWith(9);
    expect(screen.getByRole("button", { name: "#4" })).toBeInTheDocument();
  });

  it("disables Save until the command contains {id}", async () => {
    mocked.listLaunchers.mockResolvedValue([]);
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} />);
    await screen.findByText(/No launchers/);
    await userEvent.click(screen.getByRole("button", { name: "Add launcher" }));
    await userEvent.type(screen.getByLabelText("Launcher name"), "codex");
    await userEvent.type(screen.getByLabelText("Launcher command"), "codex run");
    expect(screen.getByText("Command must contain {id}")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
    await userEvent.type(screen.getByLabelText("Launcher command"), " {{id}");
    expect(screen.queryByText("Command must contain {id}")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  });

  it("shows the backend error when disabling a launcher in use", async () => {
    mocked.listLaunchers.mockResolvedValue([mkLauncher({ id: 3, used_by: [5] })]);
    mocked.updateLauncher.mockRejectedValue("launcher is used by an armed hand-off");
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("checkbox", { name: "Enabled" }));
    expect(await screen.findByText(/used by an armed hand-off/)).toBeInTheDocument();
    expect(mocked.updateLauncher).toHaveBeenCalledWith(
      3,
      expect.objectContaining({ enabled: false }),
    );
  });

  it("sets a launcher as default", async () => {
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 1, is_default: true }),
      mkLauncher({ id: 2, name: "codex" }),
    ]);
    mocked.setDefaultLauncher.mockResolvedValue(mkLauncher({ id: 2, is_default: true }));
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} />);
    const row = (await screen.findByText("codex")).closest("li")!;
    await userEvent.click(within(row).getByRole("radio", { name: "Default" }));
    expect(mocked.setDefaultLauncher).toHaveBeenCalledWith(2);
  });

  it("only lists launchers of its own project", async () => {
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 1, name: "general-one", project_id: null }),
      mkLauncher({ id: 2, name: "london-one", project_id: 5 }),
    ]);
    render(<LauncherSettings projectId={5} version={0} onChanged={() => {}} />);
    expect(await screen.findByText("london-one")).toBeInTheDocument();
    expect(screen.queryByText("general-one")).not.toBeInTheDocument();
  });

  it("creates a launcher in its project with needs_repo", async () => {
    mocked.listLaunchers.mockResolvedValue([]);
    mocked.createLauncher.mockResolvedValue(mkLauncher());
    render(<LauncherSettings projectId={5} projectHasRepo version={0} onChanged={() => {}} />);
    await screen.findByText(/No launchers/);
    await userEvent.click(screen.getByRole("button", { name: "Add launcher" }));
    await userEvent.type(screen.getByLabelText("Launcher name"), "code");
    await userEvent.type(screen.getByLabelText("Launcher command"), "claude {{id}");
    await userEvent.click(screen.getByLabelText("Needs a repo"));
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(mocked.createLauncher).toHaveBeenCalledWith(
      expect.objectContaining({ project_id: 5, needs_repo: true, working_dir: null }),
    );
  });

  it("hints and shows the refusal for the test-command marker", async () => {
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 3, enabled: false, command: "claude {id} <your test command>" }),
    ]);
    mocked.updateLauncher.mockRejectedValue("replace <your test command> with the real test command before enabling this launcher");
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} />);
    expect(await screen.findByText(/Replace .* before enabling/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("checkbox", { name: "Enabled" }));
    expect(await screen.findByText(/with the real test command/)).toBeInTheDocument();
  });

  it("copies a launcher to another project", async () => {
    mocked.listLaunchers.mockResolvedValue([mkLauncher({ id: 3, name: "code", project_id: 5 })]);
    mocked.copyLauncher.mockResolvedValue(mkLauncher({ id: 4 }));
    render(
      <LauncherSettings projectId={5} version={0} onChanged={() => {}}
        projects={[mkProject({ id: 5, name: "London" }), mkProject({ id: 6, name: "Paris" })]} />,
    );
    await userEvent.selectOptions(await screen.findByLabelText("Copy to…"), "General");
    expect(mocked.copyLauncher).toHaveBeenCalledWith(3, null);
  });

  it("launcher_merge_warning_shown", async () => {
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 1, name: "merger", can_merge_prs: true }),
      mkLauncher({ id: 2, name: "plain", can_merge_prs: false }),
    ]);
    render(<LauncherSettings projectId={null} version={0} onChanged={() => {}} />);
    const warn = await screen.findAllByText("This launcher can merge PRs; a merge closes tasks that need your review.");
    expect(warn).toHaveLength(1);
    expect(warn[0].closest("li")).toHaveTextContent("merger");
  });
});
