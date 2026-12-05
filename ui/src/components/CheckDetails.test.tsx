import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { mkCheck } from "../fixtures";
import CheckDetails from "./CheckDetails";

describe("CheckDetails", () => {
  it("working_dir_hidden_chars_are_marked", () => {
    const base = mkCheck();
    render(<CheckDetails check={mkCheck({ def: { ...base.def, working_dir: "/tmp/‮work" } })} />);
    const dir = screen.getByTestId("check-working-dir");
    expect(dir.textContent).toContain("⟦U+202E⟧");
    expect(screen.getByText("Working directory contains hidden characters")).toBeInTheDocument();
  });

  it("plain_working_dir_shown_as_is", () => {
    render(<CheckDetails check={mkCheck()} />);
    expect(screen.getByText("/tmp/work")).toBeInTheDocument();
    expect(screen.queryByTestId("check-working-dir")).toBeNull();
  });
});
