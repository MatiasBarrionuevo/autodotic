import { describe, expect, it } from "vitest";
import { actorName } from "./ActivityList";

describe("actorName", () => {
  it("names_each_kind_of_actor", () => {
    expect(actorName("human")).toBe("human");
    expect(actorName("system")).toBe("scheduler");
    expect(actorName({ agent: "claude-code" })).toBe("claude-code");
  });
});
