import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkLauncher } from "../fixtures";
import LauncherSettings from "./LauncherSettings";

vi.mock("../api", () => ({
  listLaunchers: vi.fn(),
  createLauncher: vi.fn(),
  updateLauncher: vi.fn(),
  deleteLauncher: vi.fn(),
  setDefaultLauncher: vi.fn(),
  listLaunchRuns: vi.fn(),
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
    render(<LauncherSettings version={0} onChanged={() => {}} onOpenTask={onOpenTask} />);
    expect(await screen.findByText("claude -p 'task {id}'")).toBeInTheDocument();
    expect(screen.getByText("/work")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "#9" }));
    expect(onOpenTask).toHaveBeenCalledWith(9);
    expect(screen.getByRole("button", { name: "#4" })).toBeInTheDocument();
  });

  it("disables Save until the command contains {id}", async () => {
    mocked.listLaunchers.mockResolvedValue([]);
    render(<LauncherSettings version={0} onChanged={() => {}} />);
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
    render(<LauncherSettings version={0} onChanged={() => {}} />);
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
    render(<LauncherSettings version={0} onChanged={() => {}} />);
    const row = (await screen.findByText("codex")).closest("li")!;
    await userEvent.click(within(row).getByRole("radio", { name: "Default" }));
    expect(mocked.setDefaultLauncher).toHaveBeenCalledWith(2);
  });
});
