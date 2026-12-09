import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { mkTask } from "../fixtures";
import QuickJump from "./QuickJump";

const many = Array.from({ length: 10 }, (_, i) => mkTask({ id: i + 1, title: `task ${i + 1}` }));

describe("QuickJump", () => {
  it("limits_to_8_results", async () => {
    const user = userEvent.setup();
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "task");
    expect(screen.getAllByRole("option")).toHaveLength(8);
  });

  it("shows_nothing_for_an_empty_query", () => {
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={vi.fn()} />);
    expect(screen.queryAllByRole("option")).toHaveLength(0);
  });

  it("first_result_is_highlighted_and_shows_id_and_status", async () => {
    const user = userEvent.setup();
    const ts = [mkTask({ id: 17, title: "Ship v2", status: "done" })];
    render(<QuickJump tasks={ts} onOpen={vi.fn()} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "17");
    const opt = screen.getByRole("option");
    expect(opt).toHaveAttribute("aria-selected", "true");
    expect(within(opt).getByText("#17")).toBeInTheDocument();
    expect(within(opt).getByText("Done")).toBeInTheDocument();
  });

  it("arrow_keys_and_enter_open_the_highlighted_task", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    const onClose = vi.fn();
    render(<QuickJump tasks={many} onOpen={onOpen} onClose={onClose} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "task");
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowUp}{Enter}");
    expect(onOpen).toHaveBeenCalledWith(2);
    expect(onClose).toHaveBeenCalled();
  });

  it("arrow_keys_stay_within_the_list", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    render(<QuickJump tasks={many.slice(0, 2)} onOpen={onOpen} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "task");
    await user.keyboard("{ArrowUp}{ArrowDown}{ArrowDown}{ArrowDown}{Enter}");
    expect(onOpen).toHaveBeenCalledWith(2);
  });

  it("clicking_an_option_opens_it", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    render(<QuickJump tasks={many} onOpen={onOpen} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "task 3");
    await user.click(screen.getByRole("option"));
    expect(onOpen).toHaveBeenCalledWith(3);
  });

  it("enter_with_no_results_does_nothing", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    render(<QuickJump tasks={many} onOpen={onOpen} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "zzz{Enter}");
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("escape_closes", async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={onClose} />);
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalled();
  });

  it("backdrop_click_closes", () => {
    const onClose = vi.fn();
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={onClose} />);
    fireEvent.mouseDown(screen.getByTestId("quick-jump-backdrop"));
    expect(onClose).toHaveBeenCalled();
  });
});

describe("QuickJump highlight", () => {
  it("highlight_follows_the_task_when_results_reorder", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    const a = mkTask({ id: 1, title: "alpha" });
    const b = mkTask({ id: 2, title: "alpha two" });
    const { rerender } = render(<QuickJump tasks={[a, b]} onOpen={onOpen} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "alpha");
    await user.keyboard("{ArrowDown}");
    rerender(<QuickJump tasks={[b, a]} onOpen={onOpen} onClose={vi.fn()} />);
    await user.keyboard("{Enter}");
    expect(onOpen).toHaveBeenCalledWith(2);
  });
});

describe("QuickJump polish", () => {
  it("enter_while_composing_text_does_not_open", async () => {
    const user = userEvent.setup();
    const onOpen = vi.fn();
    render(<QuickJump tasks={many} onOpen={onOpen} onClose={vi.fn()} />);
    const input = screen.getByRole("combobox", { name: "Jump to task" });
    await user.type(input, "task");
    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    fireEvent.keyDown(input, { key: "Enter", keyCode: 229 });
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("combobox_attributes_match_the_list", async () => {
    const user = userEvent.setup();
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={vi.fn()} />);
    const input = screen.getByRole("combobox", { name: "Jump to task" });
    expect(input).toHaveAttribute("aria-autocomplete", "list");
    expect(input).not.toHaveAttribute("aria-controls");
    await user.type(input, "task");
    expect(input).toHaveAttribute("aria-controls", screen.getByRole("listbox").id);
  });

  it("no_match_message_is_announced", async () => {
    const user = userEvent.setup();
    render(<QuickJump tasks={many} onOpen={vi.fn()} onClose={vi.fn()} />);
    await user.type(screen.getByRole("combobox", { name: "Jump to task" }), "zzz");
    expect(screen.getByRole("status")).toHaveTextContent("No tasks match “zzz”.");
  });
});
