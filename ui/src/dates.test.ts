import { describe, expect, it } from "vitest";
import { dayOffset, formatRelative, formatShort, isOverdue } from "./dates";

const now = new Date("2026-11-28T10:00:00");
const at = (s: string) => new Date(s).toISOString();

describe("dates", () => {
  it("day_offset_counts_local_days", () => {
    expect(dayOffset(at("2026-11-28T23:59:00"), now)).toBe(0);
    expect(dayOffset(at("2026-11-29T00:01:00"), now)).toBe(1);
    expect(dayOffset(at("2026-11-27T09:00:00"), now)).toBe(-1);
  });

  it("short_labels_are_relative_near_today", () => {
    expect(formatShort(at("2026-11-28T17:00:00"), now)).toMatch(/^Today /);
    expect(formatShort(at("2026-11-29T09:00:00"), now)).toMatch(/^Tomorrow /);
    expect(formatShort(at("2026-11-27T09:00:00"), now)).toMatch(/^Yesterday /);
    expect(formatShort(at("2027-01-15T09:00:00"), now)).toMatch(/2027/);
  });

  it("relative_spans", () => {
    expect(formatRelative(at("2026-11-28T11:30:00"), now)).toBe("in 1 h 30 min");
    expect(formatRelative(at("2026-11-28T09:55:00"), now)).toBe("5 min ago");
  });

  it("overdue_is_strictly_past", () => {
    expect(isOverdue(at("2026-11-28T09:59:00"), now)).toBe(true);
    expect(isOverdue(at("2026-11-28T10:01:00"), now)).toBe(false);
    expect(isOverdue(null, now)).toBe(false);
  });
});
