import { render, screen, waitFor, within } from "@testing-library/react";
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
    // One project is shown at a time; the list picks which.
    await screen.findByDisplayValue("London");
    const nav = screen.getByRole("navigation", { name: "Projects" });
    const names = within(nav).getAllByRole("button").map((b) => b.querySelector(".name")?.textContent ?? b.textContent);
    expect(names).toEqual(["General", "London", "auto-dotic", "+ Add project"]);
    expect(screen.queryByDisplayValue("auto-dotic")).not.toBeInTheDocument();
    await userEvent.click(within(nav).getByRole("button", { name: /auto-dotic/ }));
    expect(await screen.findByDisplayValue("auto-dotic")).toBeInTheDocument();
    expect(screen.queryByDisplayValue("London")).not.toBeInTheDocument();
    await userEvent.click(within(nav).getByRole("button", { name: /General/ }));
    expect(screen.getByRole("heading", { name: "General" })).toBeInTheDocument();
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

  it("keeps the Saved. notice and shows the saved values after the reload", async () => {
    const launcher = mkLauncher({ id: 5, name: "code (London)", project_id: 1 });
    mocked.listLaunchers.mockResolvedValue([launcher]);
    const saved = mkProject({
      id: 1, name: "London", repo_path: "/Users/me/code/my-app", default_launcher_id: 5,
      updated_at: "2026-12-02T10:00:00Z",
    });
    mocked.updateProject.mockImplementation(async () => {
      mocked.listProjects.mockResolvedValue([saved]);
      return saved;
    });
    render(<Projects version={0} onChanged={() => {}} />);
    const select = await screen.findByLabelText("Default launcher");
    await screen.findByRole("option", { name: "code (London)" });
    await userEvent.selectOptions(select, "5");
    await userEvent.click(screen.getByRole("button", { name: "Save project" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    await waitFor(() => expect(mocked.listProjects).toHaveBeenCalledTimes(2));
    expect(screen.getByText("Saved.")).toBeInTheDocument();
    expect((screen.getByLabelText("Default launcher") as HTMLSelectElement).value).toBe("5");
  });

  it("a reload updates an untouched form but never clobbers unsaved edits", async () => {
    const { rerender } = render(<Projects version={0} onChanged={() => {}} />);
    await screen.findByDisplayValue("/Users/me/code/my-app");
    mocked.listProjects.mockResolvedValue([
      mkProject({ id: 1, name: "London", repo_path: "/elsewhere", updated_at: "2026-12-02T10:00:00Z" }),
    ]);
    rerender(<Projects version={1} onChanged={() => {}} />);
    await screen.findByDisplayValue("/elsewhere");
    await userEvent.type(screen.getByLabelText("Setup command"), "make");
    mocked.listProjects.mockResolvedValue([
      mkProject({ id: 1, name: "London", repo_path: "/third", updated_at: "2026-12-02T11:00:00Z" }),
    ]);
    rerender(<Projects version={2} onChanged={() => {}} />);
    await waitFor(() => expect(mocked.listProjects).toHaveBeenCalledTimes(3));
    expect(screen.getByLabelText("Setup command")).toHaveValue("make");
    expect(screen.getByLabelText("Repo path")).toHaveValue("/elsewhere");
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

  it("project_review_default_saves", async () => {
    mocked.updateProject.mockResolvedValue(mkProject({ id: 1, name: "London", review_agent_work: true }));
    render(<Projects version={0} onChanged={() => {}} />);
    const box = await screen.findByRole("checkbox", { name: "Review agent work by default" });
    expect(box).not.toBeChecked();
    await userEvent.click(box);
    await userEvent.click(screen.getByRole("button", { name: "Save project" }));
    expect(mocked.updateProject).toHaveBeenCalledWith(1, expect.objectContaining({ review_agent_work: true }));
  });

  it("new_project_review_follows_repo_until_touched", async () => {
    mocked.unconfiguredProjects.mockResolvedValue(["Paris"]);
    mocked.createProject.mockResolvedValue(mkProject({ id: 2, name: "Paris" }));
    render(<Projects version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("button", { name: "Set up Paris" }));
    const card = screen.getByRole("region", { name: "New project" });
    const box = within(card).getByRole("checkbox", { name: "Review agent work by default" });
    expect(box).not.toBeChecked();
    await userEvent.type(within(card).getByLabelText("Repo path"), "/r");
    expect(box).toBeChecked();
    await userEvent.clear(within(card).getByLabelText("Repo path"));
    expect(box).not.toBeChecked();
    await userEvent.type(within(card).getByLabelText("Repo path"), "/r");
    // Untouched: nothing is sent, the backend defaults it from the repo.
    await userEvent.click(within(card).getByRole("button", { name: "Create project" }));
    expect(mocked.createProject).toHaveBeenCalledTimes(1);
    expect(mocked.createProject.mock.calls[0][0]).not.toHaveProperty("review_agent_work");
  });

  it("new_project_review_touched_is_sent", async () => {
    mocked.unconfiguredProjects.mockResolvedValue(["Paris"]);
    mocked.createProject.mockResolvedValue(mkProject({ id: 2, name: "Paris" }));
    render(<Projects version={0} onChanged={() => {}} />);
    await userEvent.click(await screen.findByRole("button", { name: "Set up Paris" }));
    const card = screen.getByRole("region", { name: "New project" });
    await userEvent.type(within(card).getByLabelText("Repo path"), "/r");
    const box = within(card).getByRole("checkbox", { name: "Review agent work by default" });
    await userEvent.click(box);
    expect(box).not.toBeChecked();
    // Once touched it no longer follows the repo path.
    await userEvent.type(within(card).getByLabelText("Repo path"), "x");
    expect(box).not.toBeChecked();
    await userEvent.click(within(card).getByRole("button", { name: "Create project" }));
    expect(mocked.createProject).toHaveBeenCalledWith(expect.objectContaining({ review_agent_work: false }));
  });
});
