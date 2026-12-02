import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkLauncher, mkProject } from "../fixtures";
import Projects from "./Projects";

vi.mock("../api", () => ({
  listProjects: vi.fn(),
  createProject: vi.fn(),
  updateProject: vi.fn(),
  deleteProject: vi.fn(),
  unconfiguredProjects: vi.fn(),
  copyLauncher: vi.fn(),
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
  mocked.listProjects.mockResolvedValue([mkProject({ id: 1, name: "London" })]);
  mocked.unconfiguredProjects.mockResolvedValue([]);
  mocked.listLaunchers.mockResolvedValue([]);
  mocked.listLaunchRuns.mockResolvedValue([]);
});

describe("Projects", () => {
  it("shows_general_then_projects", async () => {
    mocked.listProjects.mockResolvedValue([
      mkProject({ id: 1, name: "London" }),
      mkProject({ id: 2, name: "auto-dotic" }),
    ]);
    render(<Projects version={0} onChanged={() => {}} />);
    await screen.findByDisplayValue("London");
    const heads = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(heads).toEqual(["General", "London", "auto-dotic", "Not set up"]);
  });

  it("set_up_prefills_name", async () => {
    mocked.unconfiguredProjects.mockResolvedValue(["Atlas"]);
    render(<Projects version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("button", { name: "Set up Atlas" }));
    expect(screen.getAllByLabelText("Project name").some((i) => (i as HTMLInputElement).value === "Atlas")).toBe(true);
  });

  it("save_shows_validate_error", async () => {
    mocked.updateProject.mockRejectedValue("/nope is not inside a git repository");
    render(<Projects version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("button", { name: "Save project" }));
    expect(await screen.findByText(/not inside a git repository/)).toBeInTheDocument();
  });

  it("rename_calls_update", async () => {
    mocked.updateProject.mockResolvedValue(mkProject({ id: 1, name: "Paris" }));
    const onChanged = vi.fn();
    render(<Projects version={0} onChanged={onChanged} />);
    const name = await screen.findByDisplayValue("London");
    await userEvent.clear(name);
    await userEvent.type(name, "Paris");
    await userEvent.click(screen.getByRole("button", { name: "Save project" }));
    expect(mocked.updateProject).toHaveBeenCalledWith(
      1,
      expect.objectContaining({ name: "Paris", repo_path: "/Users/me/code/my-app", extra_dirs: [] }),
    );
    await screen.findByText("Saved.");
    expect(onChanged).toHaveBeenCalled();
  });

  it("launcher_copy_to_project", async () => {
    mocked.listProjects.mockResolvedValue([
      mkProject({ id: 1, name: "London" }),
      mkProject({ id: 2, name: "Paris" }),
    ]);
    mocked.listLaunchers.mockResolvedValue([
      mkLauncher({ id: 7, name: "code", project_id: 1 }),
    ]);
    mocked.copyLauncher.mockResolvedValue(mkLauncher({ id: 8, name: "code (2)", project_id: 2, enabled: false }));
    render(<Projects version={0} onChanged={() => {}} />);
    const row = (await screen.findByText("code", { selector: "strong" })).closest("li")!;
    await userEvent.selectOptions(within(row).getByLabelText("Copy to…"), "Paris");
    expect(mocked.copyLauncher).toHaveBeenCalledWith(7, 2);
  });

  it("working_dir_hidden_for_repo_project", async () => {
    mocked.listLaunchers.mockResolvedValue([mkLauncher({ id: 7, name: "code", project_id: 1 })]);
    render(<Projects version={0} onChanged={() => {}} />);
    await screen.findByText("code");
    const card = screen.getByRole("region", { name: "Project London" });
    await userEvent.click(within(card).getByRole("button", { name: "Add launcher" }));
    expect(screen.getByText("Runs in the task's workspace")).toBeInTheDocument();
    expect(screen.queryByLabelText("Working directory")).not.toBeInTheDocument();
  });

  it("delete_uses_inline_confirm", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    mocked.deleteProject.mockResolvedValue();
    render(<Projects version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("button", { name: "Delete project" }));
    expect(mocked.deleteProject).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Yes, delete" }));
    expect(mocked.deleteProject).toHaveBeenCalledWith(1);
    expect(confirm).not.toHaveBeenCalled();
  });
});
