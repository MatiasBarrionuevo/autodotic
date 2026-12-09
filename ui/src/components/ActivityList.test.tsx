import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ActivityEntry } from "../types";
import ActivityList, { actorName } from "./ActivityList";

const entry = (over: Partial<ActivityEntry>): ActivityEntry => ({
  id: 1, task_id: 7, actor: "system", action: "created", before: null, after: null, at: "2026-12-03T09:00:00Z", ...over,
});

describe("actorName", () => {
  it("names_each_kind_of_actor", () => {
    expect(actorName("human")).toBe("human");
    expect(actorName("system")).toBe("scheduler");
    expect(actorName({ agent: "claude-code" })).toBe("claude-code");
  });
});

describe("ActivityList", () => {
  it("shows_the_acknowledged_duplicate_ids", () => {
    render(<ActivityList entries={[entry({ actor: { agent: "cc" }, action: "duplicates_checked", after: { ids: [27, 37] } })]} />);
    expect(screen.getByText("checked similar tasks #27, #37")).toBeInTheDocument();
  });

  it("shows_the_branch_before_and_after", () => {
    render(
      <ActivityList
        entries={[
          entry({ id: 1, action: "branch_set", before: { branch: "me/old" }, after: { branch: "me/new" } }),
          entry({ id: 2, action: "branch_set", before: { branch: null }, after: { branch: "me/first" } }),
        ]}
      />,
    );
    expect(screen.getByText("branch me/old → me/new")).toBeInTheDocument();
    expect(screen.getByText("branch (none) → me/first")).toBeInTheDocument();
  });

  it("other_actions_show_their_name", () => {
    render(<ActivityList entries={[entry({ action: "updated" })]} />);
    expect(screen.getByText(/updated/)).toBeInTheDocument();
  });
});
