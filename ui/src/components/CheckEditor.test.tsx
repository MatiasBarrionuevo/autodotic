import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import { mkCheck } from "../fixtures";
import CheckEditor from "./CheckEditor";

vi.mock("../api", () => ({ setCheck: vi.fn(), runNow: vi.fn() }));
const mocked = vi.mocked(api);

beforeEach(() => vi.resetAllMocks());

describe("CheckEditor", () => {
  it("rejects_interval_below_60s_without_calling_server", async () => {
    const user = userEvent.setup();
    render(<CheckEditor taskId={1} check={mkCheck()} onSaved={() => {}} />);
    const every = screen.getByLabelText("Every (minutes)");
    await user.clear(every);
    await user.type(every, "0.5");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByText(/at least 60 seconds/)).toBeInTheDocument();
    expect(mocked.setCheck).not.toHaveBeenCalled();
  });

  it("rejects_timeout_out_of_range", async () => {
    const user = userEvent.setup();
    render(<CheckEditor taskId={1} check={mkCheck()} onSaved={() => {}} />);
    const t = screen.getByLabelText("Timeout (seconds)");
    await user.clear(t);
    await user.type(t, "4000");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getByText(/between 1 and 3600/)).toBeInTheDocument();
    expect(mocked.setCheck).not.toHaveBeenCalled();
  });

  it("empty_command_saves_as_null_reminder", async () => {
    const user = userEvent.setup();
    mocked.setCheck.mockResolvedValue(mkCheck());
    render(<CheckEditor taskId={1} check={mkCheck()} onSaved={() => {}} />);
    await user.clear(screen.getByLabelText("Command"));
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(mocked.setCheck).toHaveBeenCalled());
    expect(mocked.setCheck.mock.calls[0][1].command).toBeNull();
  });

  it("server_invalid_error_shown_inline", async () => {
    const user = userEvent.setup();
    mocked.setCheck.mockRejectedValue("invalid: bad regex");
    render(<CheckEditor taskId={1} check={mkCheck()} onSaved={() => {}} />);
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText(/bad regex/)).toBeInTheDocument();
  });

  it("builds_a_regex_condition_and_cron_schedule", async () => {
    const user = userEvent.setup();
    mocked.setCheck.mockResolvedValue(mkCheck());
    render(<CheckEditor taskId={2} check={null} onSaved={() => {}} />);
    await user.selectOptions(screen.getByLabelText("Schedule"), "cron");
    await user.type(screen.getByLabelText("Cron expression"), "0 9 * * *");
    await user.click(screen.getByRole("button", { name: "Add condition" }));
    await user.selectOptions(screen.getByLabelText("Condition 1 type"), "regex");
    await user.type(screen.getByLabelText("Condition 1 pattern"), "ok+");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(mocked.setCheck).toHaveBeenCalled());
    const [id, def] = mocked.setCheck.mock.calls[0];
    expect(id).toBe(2);
    expect(def.schedule).toEqual({ type: "cron", expr: "0 9 * * *" });
    expect(def.conditions).toEqual([{ type: "regex", pattern: "ok+" }]);
  });

  it("shows_state_chip_and_run_now", async () => {
    const user = userEvent.setup();
    mocked.runNow.mockResolvedValue();
    render(<CheckEditor taskId={1} check={mkCheck({ approval: "approved" })} onSaved={() => {}} />);
    expect(screen.getByText("Approved")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Run now" }));
    expect(mocked.runNow).toHaveBeenCalledWith(7);
  });

  it("paused_chip_wins", () => {
    render(<CheckEditor taskId={1} check={mkCheck({ approval: "approved", paused: true })} onSaved={() => {}} />);
    expect(screen.getByText("Paused")).toBeInTheDocument();
  });
});
