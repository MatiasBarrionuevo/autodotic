import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkBlocker, mkTask } from "../fixtures";
import BlockersEditor from "./BlockersEditor";

vi.mock("../api", () => ({ addBlockers: vi.fn(), removeBlockers: vi.fn() }));
const mocked = vi.mocked(api);

const tasks = [
  mkTask({ id: 1, title: "This one" }),
  mkTask({ id: 17, title: "Ship the parser" }),
  mkTask({ id: 30, title: "Write the docs" }),
];

beforeEach(() => {
  vi.resetAllMocks();
});

describe("BlockersEditor", () => {
  it("blockers_add_task_via_search", async () => {
    const user = userEvent.setup();
    mocked.addBlockers.mockResolvedValue(tasks[0]);
    const onChanged = vi.fn();
    render(<BlockersEditor taskId={1} blockers={[]} tasks={tasks} onChanged={onChanged} />);
    await user.type(screen.getByLabelText("Add blocker"), "17");
    // a number-only entry offers matching tasks to pick from (not the task itself)
    await user.click(await screen.findByRole("button", { name: /#17 Ship the parser/ }));
    await waitFor(() => expect(mocked.addBlockers).toHaveBeenCalledWith(1, ["#17"]));
    expect(onChanged).toHaveBeenCalled();
    expect(screen.getByLabelText("Add blocker")).toHaveValue("");
  });

  it("a bare number with no pick is a task id", async () => {
    const user = userEvent.setup();
    mocked.addBlockers.mockResolvedValue(tasks[0]);
    render(<BlockersEditor taskId={1} blockers={[]} tasks={tasks} onChanged={() => {}} />);
    await user.type(screen.getByLabelText("Add blocker"), "99");
    await user.click(screen.getByRole("button", { name: "Add blocker" }));
    await waitFor(() => expect(mocked.addBlockers).toHaveBeenCalledWith(1, ["#99"]));
  });

  it("blockers_add_pr", async () => {
    const user = userEvent.setup();
    mocked.addBlockers.mockResolvedValue(tasks[0]);
    render(<BlockersEditor taskId={1} blockers={[]} tasks={tasks} onChanged={() => {}} />);
    await user.type(screen.getByLabelText("Add blocker"), "o/r#2173{Enter}");
    await waitFor(() => expect(mocked.addBlockers).toHaveBeenCalledWith(1, ["o/r#2173"]));
  });

  it("shows the server error when adding fails", async () => {
    const user = userEvent.setup();
    mocked.addBlockers.mockRejectedValue("a task can't block itself");
    render(<BlockersEditor taskId={1} blockers={[]} tasks={tasks} onChanged={() => {}} />);
    await user.type(screen.getByLabelText("Add blocker"), "#1{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("a task can't block itself");
  });

  it("blockers_remove", async () => {
    const user = userEvent.setup();
    mocked.removeBlockers.mockResolvedValue(tasks[0]);
    const onChanged = vi.fn();
    const pr = "https://github.com/o/r/pull/2173";
    render(
      <BlockersEditor taskId={1} tasks={tasks} onChanged={onChanged}
        blockers={[mkBlocker({ task: 30, state: "in_progress" }), mkBlocker({ pr, state: "open" }),
          mkBlocker({ task: 31, state: "done", cleared: true })]} />,
    );
    expect(screen.getByText("#30")).toBeInTheDocument();
    expect(screen.getByText("in progress")).toBeInTheDocument();
    expect(screen.getByText("o/r#2173")).toBeInTheDocument();
    expect(screen.getAllByText("✓")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "Remove blocker #30" }));
    await waitFor(() => expect(mocked.removeBlockers).toHaveBeenCalledWith(1, ["#30"]));
    expect(onChanged).toHaveBeenCalled();
    // PR blockers are removed by their canonical URL
    await user.click(screen.getByRole("button", { name: "Remove blocker o/r#2173" }));
    await waitFor(() => expect(mocked.removeBlockers).toHaveBeenCalledWith(1, [pr]));
  });
});
