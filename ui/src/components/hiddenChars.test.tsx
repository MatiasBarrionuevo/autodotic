import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import CommandText, { hasHiddenChars, visibleSegments } from "./hiddenChars";

describe("hidden characters", () => {
  it("flags_control_bidi_and_zero_width_code_points", () => {
    for (const cp of [0x00, 0x07, 0x1b, 0x1f, 0x7f, 0x200b, 0x200f, 0x202a, 0x202e, 0x2066, 0x2069, 0xfeff]) {
      expect(hasHiddenChars(`echo ${String.fromCodePoint(cp)}hi`), cp.toString(16)).toBe(true);
    }
  });

  it("allows_newline_tab_and_ordinary_unicode", () => {
    expect(hasHiddenChars("echo hi\n\tcurl -s example.com | grep 'ok' # café ✓")).toBe(false);
    expect(hasHiddenChars("a‐b⁰")).toBe(false); // just outside the ranges
  });

  it("segments_mark_each_hidden_char_by_code_point", () => {
    expect(visibleSegments("rm‮fdp.exe")).toEqual([
      { text: "rm", hidden: false },
      { text: "⟦U+202E⟧", hidden: true },
      { text: "fdp.exe", hidden: false },
    ]);
    expect(visibleSegments("a\u0000")).toEqual([
      { text: "a", hidden: false },
      { text: "⟦U+0000⟧", hidden: true },
    ]);
  });

  it("command_text_renders_markers_and_warning", () => {
    render(<CommandText text={"echo ok‮ # evil"} testId="cmd" />);
    const pre = screen.getByTestId("cmd");
    expect(pre.tagName).toBe("PRE");
    expect(pre.textContent).toBe("echo ok⟦U+202E⟧ # evil");
    expect(pre.querySelector("mark")?.textContent).toBe("⟦U+202E⟧");
    expect(screen.getByRole("alert")).toHaveTextContent("Command contains hidden characters");
  });

  it("command_text_is_verbatim_without_warning_when_clean", () => {
    const cmd = "echo  hi\n  curl -s example.com";
    render(<CommandText text={cmd} testId="cmd" />);
    expect(screen.getByTestId("cmd").textContent).toBe(cmd);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
