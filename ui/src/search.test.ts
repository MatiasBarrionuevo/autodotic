import { describe, expect, it } from "vitest";
import { mkTask } from "./fixtures";
import { searchTasks } from "./search";

const ts = [
  mkTask({ id: 1, title: "Fix login" }),
  mkTask({ id: 5, title: "Ticket 17 follow-up" }),
  mkTask({ id: 9, title: "Call (mom) *today*" }),
  mkTask({ id: 17, title: "Ship v2" }),
  mkTask({ id: 171, title: "Bump to 1.7" }),
];
const ids = (q: string) => searchTasks(ts, q)?.map((t) => t.id);

describe("searchTasks", () => {
  it("returns null for an empty query", () => {
    expect(searchTasks(ts, "")).toBeNull();
    expect(searchTasks(ts, "   ")).toBeNull();
    expect(searchTasks(ts, "#")).toBeNull();
    expect(searchTasks(ts, " # ")).toBeNull();
  });
  it("ranks the exact id first, then title matches", () => {
    expect(ids("17")).toEqual([17, 5]);
    expect(ids("#17")).toEqual([17, 5]);
    expect(ids(" #17 ")).toEqual([17, 5]);
  });
  it("ignores leading zeros in an id", () => {
    expect(ids("#017")?.[0]).toBe(17);
  });
  it("matches titles case-insensitively", () => {
    expect(ids("LOGIN")).toEqual([1]);
  });
  it("treats regex characters literally", () => {
    expect(ids("(mom) *")).toEqual([9]);
    expect(ids(".")).toEqual([171]);
  });
  it("returns an empty list when nothing matches", () => {
    expect(ids("nothing")).toEqual([]);
    expect(ids("#999")).toEqual([]);
  });
});
