import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "../api";
import type { TranscriptEntry } from "../types";
import TranscriptView from "./TranscriptView";

vi.mock("../api", () => ({ readTranscript: vi.fn() }));
const mocked = vi.mocked(api);

beforeEach(() => vi.resetAllMocks());

describe("TranscriptView", () => {
  it("transcript_missing_message", async () => {
    mocked.readTranscript.mockResolvedValue(null);
    render(<TranscriptView runId={3} onClose={() => {}} />);
    expect(await screen.findByText("Transcript no longer available")).toBeInTheDocument();
    expect(mocked.readTranscript).toHaveBeenCalledWith(3);
  });

  it("transcript_collapses_tool_calls", async () => {
    const entries: TranscriptEntry[] = [
      { kind: "user", text: "fix the login" },
      { kind: "assistant", text: "On it." },
      { kind: "tool_call", name: "Bash", summary: "cargo test", input: { command: "cargo test --all" } },
      { kind: "tool_result", text: "all 12 passed", is_error: false },
    ];
    mocked.readTranscript.mockResolvedValue(entries);
    render(<TranscriptView runId={3} onClose={() => {}} />);
    expect(await screen.findByText("fix the login")).toBeInTheDocument();
    expect(screen.getByText("On it.")).toBeInTheDocument();
    expect(screen.getByText(/Bash/)).toBeInTheDocument();
    expect(screen.getByText(/cargo test$/)).toBeInTheDocument();
    expect(screen.queryByText("all 12 passed")).not.toBeInTheDocument();
    expect(screen.queryByText(/--all/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /Bash/ }));
    expect(screen.getByText(/--all/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: /Tool result/ }));
    expect(screen.getByText("all 12 passed")).toBeInTheDocument();
  });

  it("shows only the last 200 entries until Show earlier", async () => {
    const entries: TranscriptEntry[] = Array.from({ length: 250 }, (_, i) => ({
      kind: "assistant" as const, text: `msg ${i}`,
    }));
    mocked.readTranscript.mockResolvedValue(entries);
    render(<TranscriptView runId={3} onClose={() => {}} />);
    expect(await screen.findByText("msg 249")).toBeInTheDocument();
    expect(screen.getByText("msg 50")).toBeInTheDocument();
    expect(screen.queryByText("msg 49")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Show earlier" }));
    expect(screen.getByText("msg 0")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Show earlier" })).not.toBeInTheDocument();
  });

  it("closes on Esc and on Close", async () => {
    mocked.readTranscript.mockResolvedValue([]);
    const onClose = vi.fn();
    render(<TranscriptView runId={3} onClose={onClose} />);
    await screen.findByRole("dialog");
    await userEvent.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(2));
  });

  it("shows a read failure", async () => {
    mocked.readTranscript.mockRejectedValue("boom");
    render(<TranscriptView runId={3} onClose={() => {}} />);
    expect(await screen.findByText("boom")).toBeInTheDocument();
  });
});
