import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkTask, mkWorkspace } from "../fixtures";
import type { Task, TaskDetailDto } from "../types";
import TaskDetail from "./TaskDetail";

vi.mock("../api", () => ({
  getTask: vi.fn(),
  updateTask: vi.fn(),
  listLaunchers: vi.fn(),
  listProjects: vi.fn(),
  getSettings: vi.fn(),
  taskWorkspaces: vi.fn(),
  listLaunchRuns: vi.fn(),
  getCheckRuns: vi.fn(),
}));
const mocked = vi.mocked(api);

const detail = (task: Task): TaskDetailDto => ({
  task,
  comments: [],
  activity: [],
  checks: { ready: null, done: null },
  blockers: [],
  blocked: false,
  pr: null,
});

function setup(task: Task, owner = "mbarrionuevo") {
  mocked.getTask.mockResolvedValue(detail(task));
  mocked.getSettings.mockResolvedValue({ mcp_port: 1, launch_at_login: false, pr_poll_minutes: 60, branch_owner: owner, notification_levels: {} });
  render(<TaskDetail taskId={task.id} version={0} />);
}

/** Ticket and branch are hidden until they have a value or are asked for. */
async function revealTicket() {
  await userEvent.click(await screen.findByRole("button", { name: "+ Ticket and branch" }));
}

beforeEach(() => {
  vi.resetAllMocks();
  mocked.listLaunchers.mockResolvedValue([]);
  mocked.listProjects.mockResolvedValue([]);
  mocked.taskWorkspaces.mockResolvedValue([]);
  mocked.listLaunchRuns.mockResolvedValue([]);
  mocked.updateTask.mockResolvedValue(mkTask({ id: 3, title: "x" }));
});

describe("TaskDetail agent fields", () => {
  it("empty_optional_fields_wait_behind_add_buttons", async () => {
    setup(mkTask({ id: 3, title: "Book dentist" }));
    await screen.findByLabelText("Notes");
    expect(screen.queryByLabelText("Ticket")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Out of scope")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "+ Out of scope" }));
    expect(screen.getByLabelText("Out of scope")).toHaveFocus();
    expect(screen.queryByRole("button", { name: "+ Out of scope" })).not.toBeInTheDocument();
  });

  it("empty_branch_shows_the_generated_name_as_placeholder", async () => {
    setup(mkTask({ id: 3, title: "PDS-1: Fix login error", ticket: "PDS-1" }));
    const input = await screen.findByLabelText("Branch");
    await waitFor(() => expect(input).toHaveAttribute("placeholder", "mbarrionuevo/pds-1_fix-login-error"));
  });

  it("without_an_owner_the_placeholder_points_to_settings", async () => {
    setup(mkTask({ id: 3, title: "Fix" }), "");
    await revealTicket();
    expect(await screen.findByText("Set your branch prefix in Settings to name branches.")).toBeInTheDocument();
  });

  it("saves_a_typed_ticket", async () => {
    const user = userEvent.setup();
    setup(mkTask({ id: 3, title: "Fix" }));
    await revealTicket();
    const input = await screen.findByLabelText("Ticket");
    await user.type(input, "pds-9");
    await user.tab();
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(3, { ticket: "pds-9" }));
  });

  it("clearing_the_ticket_sends_null", async () => {
    const user = userEvent.setup();
    setup(mkTask({ id: 3, title: "Fix", ticket: "PDS-1" }));
    await user.clear(await screen.findByLabelText("Ticket"));
    await user.tab();
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(3, { ticket: null }));
  });

  it("a_generated_branch_shows_as_the_value_and_clearing_sends_null", async () => {
    const user = userEvent.setup();
    setup(mkTask({ id: 3, title: "Fix", branch: "mbarrionuevo/fix", branch_generated: true }));
    const input = await screen.findByLabelText("Branch");
    expect(input).toHaveValue("mbarrionuevo/fix");
    await user.clear(input);
    await user.tab();
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(3, { branch: null }));
  });

  it("saves_a_written_branch", async () => {
    const user = userEvent.setup();
    setup(mkTask({ id: 3, title: "Fix" }));
    await revealTicket();
    await user.type(await screen.findByLabelText("Branch"), "mbarrionuevo/my-branch");
    await user.tab();
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(3, { branch: "mbarrionuevo/my-branch" }));
  });

  it("locked_branch_is_read_only_with_a_note", async () => {
    mocked.taskWorkspaces.mockResolvedValue([mkWorkspace({ task_id: 3, branch: "me/fix" })]);
    setup(mkTask({ id: 3, title: "Fix", branch: "me/fix" }));
    expect(await screen.findByText("In use by the workspace, so it can't change now.")).toBeInTheDocument();
    expect(screen.getByLabelText("Branch")).toHaveAttribute("readonly");
  });

  it("a_branch_save_error_shows_inline", async () => {
    const user = userEvent.setup();
    mocked.updateTask.mockRejectedValue("invalid: Set your branch prefix in Settings first.");
    setup(mkTask({ id: 3, title: "Fix" }));
    await revealTicket();
    const input = await screen.findByLabelText("Branch");
    await user.type(input, "x/y");
    await user.tab();
    expect(await screen.findByText("Set your branch prefix in Settings first.")).toBeInTheDocument();
    expect(input).toHaveValue("x/y");
  });

  it("out_of_scope_renders_under_notes_and_saves", async () => {
    const user = userEvent.setup();
    setup(mkTask({ id: 3, title: "Fix", out_of_scope: "billing" }));
    const box = await screen.findByLabelText("Out of scope");
    expect(box).toHaveValue("billing");
    const notes = screen.getByLabelText("Notes");
    expect(notes.compareDocumentPosition(box) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await user.type(box, " and auth");
    await user.tab();
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(3, { out_of_scope: "billing and auth" }));
  });
});
