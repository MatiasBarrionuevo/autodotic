import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import NotificationLevels from "./NotificationLevels";

describe("NotificationLevels", () => {
  it("renders_all_kinds_grouped", () => {
    render(<NotificationLevels value={{}} onChange={() => {}} />);
    expect(screen.getAllByRole("combobox")).toHaveLength(19);
    expect(screen.getAllByRole("heading")).toHaveLength(5);
    expect(screen.getByRole("combobox", { name: "Launch failed" })).toHaveValue("urgent");
  });

  it("choosing_default_removes_override", async () => {
    const onChange = vi.fn();
    render(<NotificationLevels value={{ launch_failed: "quiet" }} onChange={onChange} />);
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Launch failed" }), "urgent");
    expect(onChange).toHaveBeenCalledWith({});
  });

  it("choosing_other_level_stores_override", async () => {
    const onChange = vi.fn();
    render(<NotificationLevels value={{}} onChange={onChange} />);
    await userEvent.selectOptions(screen.getByRole("combobox", { name: "Launch failed" }), "off");
    expect(onChange).toHaveBeenCalledWith({ launch_failed: "off" });
  });

  it("shows_default_hint_when_overridden", () => {
    render(<NotificationLevels value={{ launch_failed: "quiet" }} onChange={() => {}} />);
    expect(screen.getAllByText("default: Urgent")).toHaveLength(1);
  });

  it("off_row_shows_visible_warning", () => {
    render(<NotificationLevels value={{ launch_failed: "off" }} onChange={() => {}} />);
    expect(screen.getAllByText("Not shown and not kept in Activity.")).toHaveLength(1);
  });

  it("non_off_row_has_no_warning", () => {
    render(<NotificationLevels value={{ launch_failed: "quiet" }} onChange={() => {}} />);
    expect(screen.queryByText("Not shown and not kept in Activity.")).toBeNull();
  });

  it("invalid_stored_value_is_treated_as_default", () => {
    // check_alert defaults to Normal.
    render(<NotificationLevels value={{ check_alert: "loud" as never }} onChange={() => {}} />);
    expect(screen.getByRole("combobox", { name: "Check matched, failed or timed out" })).toHaveValue("normal");
    expect(screen.queryByText(/default:/)).toBeNull();
  });

  it("reset_clears", async () => {
    const onChange = vi.fn();
    render(<NotificationLevels value={{ launch_failed: "quiet" }} onChange={onChange} />);
    await userEvent.click(screen.getByRole("button", { name: "Reset to defaults" }));
    expect(onChange).toHaveBeenCalledWith({});
  });
});
