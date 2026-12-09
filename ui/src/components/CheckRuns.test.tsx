import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import CheckRuns from "./CheckRuns";

vi.mock("../api", () => ({ getCheckRuns: vi.fn() }));
const mocked = vi.mocked(api);
beforeEach(() => vi.resetAllMocks());

describe("CheckRuns", () => {
  it("loads_last_20_runs_and_output_is_collapsed", async () => {
    mocked.getCheckRuns.mockResolvedValue([
      {
        id: 1, check_id: 7, started_at: "2026-11-28T10:00:00Z", ended_at: "2026-11-28T10:00:01Z",
        output: { exit_code: 2, stdout: "out-text", stderr: "err-text", timed_out: false, truncated: false },
        matched: true, notified: true,
      },
    ]);
    const { container } = render(<CheckRuns checkId={7} version={0} />);
    expect(await screen.findByText(/exit 2/)).toBeInTheDocument();
    expect(mocked.getCheckRuns).toHaveBeenCalledWith(7, 20);
    expect(container.querySelector("details")).not.toHaveAttribute("open");
    expect(screen.getByText("out-text")).toBeInTheDocument();
    expect(screen.getByText("err-text")).toBeInTheDocument();
  });
});
