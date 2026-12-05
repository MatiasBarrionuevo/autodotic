import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import type { CheckDef, TestOutcome } from "../types";
import CheckTest from "./CheckTest";
import { describeCondition } from "./checkText";

vi.mock("../api", () => ({ testCheck: vi.fn() }));
const mocked = vi.mocked(api);

const def: CheckDef = {
  command: "make check",
  working_dir: null,
  schedule: { type: "interval", every_secs: 300 },
  conditions: [
    { type: "exit_code", op: "eq", value: 0 },
    { type: "contains", text: "failed" },
  ],
  combinator: "any",
  notify_mode: "always",
  timeout_secs: 60,
};

function outcome(over: Partial<TestOutcome> = {}, out: Partial<TestOutcome["output"]> = {}): TestOutcome {
  return {
    output: { exit_code: 0, stdout: "ok", stderr: "", timed_out: false, truncated: false, ...out },
    duration_ms: 1200,
    conditions: [true, false],
    matched: true,
    ...over,
  };
}

beforeEach(() => vi.resetAllMocks());

describe("CheckTest", () => {
  it("shows_result", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockResolvedValue(outcome());
    render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    const panel = await screen.findByRole("region", { name: "Test result" });
    expect(mocked.testCheck).toHaveBeenCalledWith("done", def);
    expect(panel).toHaveTextContent("Would match");
    expect(panel).toHaveTextContent("Exit code 0");
    expect(panel).toHaveTextContent("1.2 s");
    expect(panel).toHaveTextContent(`✓ ${describeCondition(def.conditions[0])}`);
    expect(panel).toHaveTextContent(`✗ ${describeCondition(def.conditions[1])}`);
    expect(panel).toHaveTextContent("ok");
  });

  it("shows_no_match_timeout_no_start_and_truncation", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockResolvedValueOnce(outcome({ matched: false }, { exit_code: null, timed_out: true }));
    render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    let panel = await screen.findByRole("region", { name: "Test result" });
    expect(panel).toHaveTextContent("Wouldn't match");
    expect(panel).toHaveTextContent("Timed out");

    mocked.testCheck.mockResolvedValueOnce(outcome({}, { exit_code: null, timed_out: false, truncated: true }));
    await user.click(screen.getByRole("button", { name: "Test" }));
    await waitFor(() => expect(screen.getByRole("region", { name: "Test result" })).toHaveTextContent("Didn't start"));
    panel = screen.getByRole("region", { name: "Test result" });
    expect(panel).toHaveTextContent("Output truncated");
  });

  it("string_def_shows_error", async () => {
    const user = userEvent.setup();
    render(<CheckTest role="done" def="bad regex" />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(screen.getByText("bad regex")).toBeInTheDocument();
    expect(mocked.testCheck).not.toHaveBeenCalled();
  });

  it("shows_server_error", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockRejectedValue("bad regex \"(\"");
    render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(await screen.findByText(/bad regex/)).toBeInTheDocument();
  });

  it("no_command_disabled", () => {
    render(<CheckTest role="done" def={{ ...def, command: null }} />);
    expect(screen.getByRole("button", { name: "Test" })).toBeDisabled();
    expect(screen.getByText("Nothing to test: this check has no command.")).toBeInTheDocument();
  });

  it("hidden_chars_confirm", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockResolvedValue(outcome());
    render(<CheckTest role="done" def={{ ...def, command: "echo​ hi" }} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(screen.getByText("Run this command with hidden characters?")).toBeInTheDocument();
    expect(mocked.testCheck).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Run it" }));
    await waitFor(() => expect(mocked.testCheck).toHaveBeenCalled());
  });

  it("hidden_chars_in_working_dir_confirm", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockResolvedValue(outcome());
    render(<CheckTest role="done" def={{ ...def, working_dir: "/tmp/\u200bx" }} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    expect(screen.getByText("Run this check? Its working directory has hidden characters.")).toBeInTheDocument();
    expect(mocked.testCheck).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Run it" }));
    await waitFor(() => expect(mocked.testCheck).toHaveBeenCalled());
  });

  it("disabled_while_running", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockReturnValue(new Promise(() => {}));
    render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    const b = screen.getByRole("button", { name: "Testing…" });
    expect(b).toBeDisabled();
  });

  it("marks_out_of_date", async () => {
    const user = userEvent.setup();
    mocked.testCheck.mockResolvedValue(outcome());
    const { rerender } = render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    await screen.findByRole("region", { name: "Test result" });
    expect(screen.queryByText(/Out of date/)).toBeNull();
    rerender(<CheckTest role="done" def={{ ...def, command: "make other" }} />);
    expect(screen.getByText("Out of date — the form changed since this test.")).toBeInTheDocument();
  });

  it("ignores_result_after_unmount", async () => {
    const user = userEvent.setup();
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    let resolve: (o: TestOutcome) => void = () => {};
    mocked.testCheck.mockReturnValue(new Promise((r) => { resolve = r; }));
    const { unmount } = render(<CheckTest role="done" def={def} />);
    await user.click(screen.getByRole("button", { name: "Test" }));
    unmount();
    await act(async () => resolve(outcome()));
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });
});
