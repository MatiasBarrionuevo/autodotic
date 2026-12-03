import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkTask } from "../fixtures";
import QuickAdd from "./QuickAdd";

vi.mock("../api", () => ({ createTask: vi.fn(), similarTasks: vi.fn() }));
const mocked = vi.mocked(api);

beforeEach(() => {
  vi.resetAllMocks();
  mocked.createTask.mockResolvedValue(mkTask({ id: 40, title: "Fix login" }));
});

describe("QuickAdd", () => {
  it("shows_a_similar_task_and_opens_it", async () => {
    const user = userEvent.setup();
    const onOpenTask = vi.fn();
    mocked.similarTasks.mockResolvedValue([
      { id: 27, title: "Fix login on Safari", status: "open", project: null, ticket: null },
    ]);
    render(<QuickAdd onOpenTask={onOpenTask} />);
    await user.type(screen.getByLabelText("Quick add"), "Fix login{Enter}");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalledWith(40));
    await user.click(await screen.findByRole("button", { name: "#27 Fix login on Safari" }));
    expect(screen.getByText(/Similar:/)).toBeInTheDocument();
    expect(onOpenTask).toHaveBeenCalledWith(27);
  });

  it("shows_nothing_when_no_task_is_similar", async () => {
    const user = userEvent.setup();
    mocked.similarTasks.mockResolvedValue([]);
    render(<QuickAdd />);
    await user.type(screen.getByLabelText("Quick add"), "Fix login{Enter}");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalled());
    expect(screen.queryByText(/Similar:/)).not.toBeInTheDocument();
  });

  it("a_failed_lookup_shows_nothing", async () => {
    const user = userEvent.setup();
    mocked.similarTasks.mockRejectedValue("boom");
    render(<QuickAdd />);
    await user.type(screen.getByLabelText("Quick add"), "Fix login{Enter}");
    await waitFor(() => expect(mocked.similarTasks).toHaveBeenCalled());
    expect(screen.queryByText(/Similar:/)).not.toBeInTheDocument();
    expect(screen.queryByText(/boom/)).not.toBeInTheDocument();
  });
});
