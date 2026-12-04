import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkNotification } from "../fixtures";
import Activity from "./Activity";

vi.mock("../api", () => ({
  listNotifications: vi.fn(),
  markNotificationsSeen: vi.fn(),
}));
const mocked = vi.mocked(api);

beforeEach(() => {
  vi.resetAllMocks();
  mocked.markNotificationsSeen.mockResolvedValue(undefined);
});

describe("Activity", () => {
  it("lists_newest_first_with_markers", async () => {
    mocked.listNotifications.mockResolvedValue([
      mkNotification({ id: 3, level: "urgent", title: "#3 reminder", body: "call back" }),
      mkNotification({ id: 2, level: "normal", title: "#2 done", body: "by agent" }),
      mkNotification({ id: 1, level: "quiet", title: "#1 passed", body: "ok" }),
    ]);
    render(<Activity version={0} onOpenTask={() => {}} onSeen={() => {}} />);
    const rows = await screen.findAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual([
      expect.stringContaining("#3 reminder"),
      expect.stringContaining("#2 done"),
      expect.stringContaining("#1 passed"),
    ]);
    expect(rows[0]).toHaveTextContent("🔴");
    expect(rows[1]).toHaveTextContent("🔵");
    expect(rows[2]).not.toHaveTextContent(/🔴|🔵/);
    expect(rows[2].querySelector(".activity-dot.quiet")).not.toBeNull();
    expect(rows[0]).toHaveTextContent("call back");
  });

  it("shows_task_id_and_relative_time", async () => {
    mocked.listNotifications.mockResolvedValue([
      mkNotification({ id: 1, task_id: 42, title: "Approval needed: x", created_at: new Date(Date.now() - 5 * 60_000).toISOString() }),
    ]);
    render(<Activity version={0} onOpenTask={() => {}} onSeen={() => {}} />);
    const row = await screen.findByRole("listitem");
    expect(row.querySelector(".task-id")).toHaveTextContent("#42");
    expect(row).toHaveTextContent(/5 min ago/);
  });

  it("opening_marks_seen", async () => {
    mocked.listNotifications.mockResolvedValue([mkNotification({ id: 1 })]);
    const onSeen = vi.fn();
    render(<Activity version={0} onOpenTask={() => {}} onSeen={onSeen} />);
    await waitFor(() => expect(onSeen).toHaveBeenCalledTimes(1));
    expect(mocked.markNotificationsSeen).toHaveBeenCalledTimes(1);
    expect(mocked.markNotificationsSeen.mock.invocationCallOrder[0]).toBeLessThan(
      onSeen.mock.invocationCallOrder[0],
    );
    expect(screen.getByRole("listitem").firstElementChild).toHaveClass("unseen");
  });

  it("marks_again_when_unseen_row_arrives_while_open", async () => {
    mocked.listNotifications.mockResolvedValueOnce([mkNotification({ id: 1, seen: true })]);
    const onSeen = vi.fn();
    const { rerender } = render(<Activity version={0} onOpenTask={() => {}} onSeen={onSeen} />);
    await screen.findByRole("listitem");
    expect(mocked.markNotificationsSeen).not.toHaveBeenCalled();
    expect(onSeen).not.toHaveBeenCalled();

    mocked.listNotifications.mockResolvedValueOnce([
      mkNotification({ id: 2, seen: false }),
      mkNotification({ id: 1, seen: true }),
    ]);
    rerender(<Activity version={1} onOpenTask={() => {}} onSeen={onSeen} />);
    await waitFor(() => expect(onSeen).toHaveBeenCalledTimes(1));
    expect(mocked.markNotificationsSeen).toHaveBeenCalledTimes(1);

    // A reload with nothing unseen does not mark again.
    mocked.listNotifications.mockResolvedValueOnce([
      mkNotification({ id: 2, seen: true }),
      mkNotification({ id: 1, seen: true }),
    ]);
    rerender(<Activity version={2} onOpenTask={() => {}} onSeen={onSeen} />);
    await waitFor(() => expect(mocked.listNotifications).toHaveBeenCalledTimes(3));
    await screen.findAllByRole("listitem");
    expect(mocked.markNotificationsSeen).toHaveBeenCalledTimes(1);
    expect(onSeen).toHaveBeenCalledTimes(1);
  });

  it("row_opens_task", async () => {
    mocked.listNotifications.mockResolvedValue([
      mkNotification({ id: 1, task_id: 42, title: "#42 passed" }),
      mkNotification({ id: 2, task_id: null, title: "general" }),
    ]);
    const onOpenTask = vi.fn();
    render(<Activity version={0} onOpenTask={onOpenTask} onSeen={() => {}} />);
    await userEvent.setup().click(await screen.findByRole("button", { name: /#42 passed/ }));
    expect(onOpenTask).toHaveBeenCalledWith(42);
    expect(screen.queryByRole("button", { name: /general/ })).toBeNull();
  });

  it("empty_state", async () => {
    mocked.listNotifications.mockResolvedValue([]);
    render(<Activity version={0} onOpenTask={() => {}} onSeen={() => {}} />);
    expect(
      await screen.findByText("Nothing yet. Quiet notifications land here instead of popping up."),
    ).toBeInTheDocument();
  });
});
