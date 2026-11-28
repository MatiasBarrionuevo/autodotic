import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "./api";
import App from "./App";
import TaskDetail from "./views/TaskDetail";
import type { Task, TaskDetailDto } from "./types";

vi.mock("./api", () => ({
  listTasks: vi.fn(),
  getTask: vi.fn(),
  createTask: vi.fn(),
  updateTask: vi.fn(),
  addComment: vi.fn(),
  listPendingChecks: vi.fn(),
  getSettings: vi.fn(),
  listTokens: vi.fn(),
  getCheckRuns: vi.fn(),
  onDataChanged: vi.fn(),
  onQuickAdd: vi.fn(),
  onOpenTask: vi.fn(),
}));

const mocked = vi.mocked(api);

const NOW = new Date("2026-11-28T10:00:00");
const endOfToday = new Date("2026-11-28T23:59:59");
const iso = (d: Date) => d.toISOString();

function task(over: Partial<Task> & { id: number; title: string }): Task {
  return {
    notes: "",
    status: "open",
    agent_policy: "human_only",
    due_at: null,
    remind_at: null,
    project: null,
    tags: [],
    created_by: "human",
    source: null,
    claim: null,
    created_at: iso(NOW),
    updated_at: iso(NOW),
    ...over,
  };
}

function detail(t: Task): TaskDetailDto {
  return { task: t, comments: [], activity: [], check: null };
}

const listeners: { dataChanged?: () => void } = {};

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
  listeners.dataChanged = undefined;
  mocked.listTasks.mockResolvedValue([]);
  mocked.listPendingChecks.mockResolvedValue([]);
  mocked.getTask.mockImplementation(async (id) =>
    detail(task({ id, title: `task ${id}` })),
  );
  mocked.onDataChanged.mockImplementation(async (cb) => {
    listeners.dataChanged = cb;
    return () => {};
  });
  mocked.onQuickAdd.mockResolvedValue(() => {});
  mocked.onOpenTask.mockResolvedValue(() => {});
});

describe("tasks UI", () => {
  it("quick_add_creates_task_and_clears_input", async () => {
    const user = userEvent.setup();
    mocked.createTask.mockResolvedValue(task({ id: 1, title: "Buy milk" }));
    render(<App />);

    const input = screen.getByLabelText("Quick add");
    await user.type(input, "Buy milk{Enter}");

    await waitFor(() =>
      expect(mocked.createTask).toHaveBeenCalledWith({ title: "Buy milk" }),
    );
    await waitFor(() => expect(input).toHaveValue(""));
  });

  it("today_tab_shows_only_due_today", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "due tonight", due_at: iso(endOfToday) }),
      task({ id: 2, title: "overdue", due_at: iso(new Date("2026-11-20T09:00:00")) }),
      task({ id: 3, title: "due tomorrow", due_at: iso(new Date("2026-11-29T00:00:01")) }),
      task({ id: 4, title: "no due date" }),
      task({
        id: 5,
        title: "done today",
        status: "done",
        due_at: iso(new Date("2026-11-28T08:00:00")),
      }),
    ]);
    render(<App />);
    await screen.findByText("due tomorrow");

    await user.click(screen.getByRole("tab", { name: "Today" }));

    expect(screen.getByText("due tonight")).toBeInTheDocument();
    expect(screen.getByText("overdue")).toBeInTheDocument();
    expect(screen.queryByText("due tomorrow")).not.toBeInTheDocument();
    expect(screen.queryByText("no due date")).not.toBeInTheDocument();
    expect(screen.queryByText("done today")).not.toBeInTheDocument();
  });

  it("policy_toggle_calls_update_task_with_agent_ok", async () => {
    const user = userEvent.setup();
    const t = task({ id: 7, title: "Review PR" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue({ ...t, agent_policy: "agent_ok" });
    render(<App />);

    await user.click(await screen.findByText("Review PR"));
    const pane = await screen.findByRole("region", { name: "Task detail" });
    await user.click(within(pane).getByRole("button", { name: "Toggle agent policy" }));

    await waitFor(() =>
      expect(mocked.updateTask).toHaveBeenCalledWith(7, { agent_policy: "agent_ok" }),
    );
  });

  it("refreshes_on_data_changed_event", async () => {
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "first" })]);
    render(<App />);
    await screen.findByText("first");
    await waitFor(() => expect(listeners.dataChanged).toBeDefined());

    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "first" }),
      task({ id: 2, title: "added by an agent" }),
    ]);
    await act(async () => listeners.dataChanged!());

    expect(await screen.findByText("added by an agent")).toBeInTheDocument();
  });
});

describe("TaskDetail", () => {
  it("date_field_blur_without_change_does_not_update", async () => {
    const user = userEvent.setup();
    const t = task({ id: 9, title: "Precise", due_at: "2026-12-01T10:15:42.123Z" });
    mocked.getTask.mockResolvedValue(detail(t));
    render(<TaskDetail taskId={9} version={0} />);

    const due = await screen.findByLabelText("Due");
    await user.click(due);
    await user.tab();

    expect(mocked.updateTask).not.toHaveBeenCalled();
  });

  it("comment_failure_is_shown", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 9, title: "x" })));
    mocked.addComment.mockRejectedValue("boom");
    render(<TaskDetail taskId={9} version={0} />);

    await user.type(await screen.findByLabelText("Add comment"), "hi{Enter}");

    expect(await screen.findByText("boom")).toBeInTheDocument();
  });
});

describe("App wiring", () => {
  it("switching_tasks_does_not_show_stale_fields", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "Alpha" }),
      task({ id: 2, title: "Beta" }),
    ]);
    mocked.getTask.mockImplementation(async (id) =>
      detail(task({ id, title: id === 1 ? "Alpha" : "Beta", notes: `notes of ${id}` })),
    );
    render(<App />);
    await user.click(await screen.findByText("Alpha"));
    const notes = await screen.findByLabelText("Notes");
    await user.type(notes, " DRAFT");
    await user.click(screen.getByText("Beta"));
    await waitFor(() => expect(screen.getByLabelText("Notes")).toHaveValue("notes of 2"));
    expect(screen.getByLabelText("Title")).toHaveValue("Beta");
    // the draft typed on task 1 is saved to task 1 only, never to task 2
    expect(mocked.updateTask.mock.calls.every(([id]) => id === 1)).toBe(true);
  });

  it("settings_and_approvals_views_render", async () => {
    const user = userEvent.setup();
    mocked.getSettings.mockResolvedValue({ mcp_port: 47821, launch_at_login: true });
    mocked.listTokens.mockResolvedValue([]);
    render(<App />);
    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(await screen.findByTestId("snippet")).toBeInTheDocument();
  });
});
