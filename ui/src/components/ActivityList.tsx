import { formatDateTime } from "../dates";
import type { ActivityEntry, Actor } from "../types";

/** "system" is the app itself (its scheduler), never a person or an agent. */
export const actorName = (a: Actor) =>
  a === "human" ? "human" : a === "system" ? "scheduler" : a.agent;

const field = (v: unknown, key: string): unknown =>
  v !== null && typeof v === "object" ? (v as Record<string, unknown>)[key] : undefined;

/** The action, with what it changed for the entries whose name alone says little. */
export function activityText(e: ActivityEntry): string {
  if (e.action === "duplicates_checked") {
    const ids = field(e.after, "ids");
    const list = Array.isArray(ids) ? ids.map((id) => `#${id}`).join(", ") : "";
    return list ? `checked similar tasks ${list}` : "checked similar tasks";
  }
  if (e.action === "branch_set") {
    const name = (v: unknown) => (typeof v === "string" && v !== "" ? v : "(none)");
    return `branch ${name(field(e.before, "branch"))} → ${name(field(e.after, "branch"))}`;
  }
  return e.action;
}

export default function ActivityList({ entries }: { entries: ActivityEntry[] }) {
  if (entries.length === 0) return <p className="muted">No history yet.</p>;
  return (
    <ul className="activity">
      {entries.map((e) => (
        <li key={e.id}>
          <span className="muted">{formatDateTime(e.at)}</span> {actorName(e.actor)}{" "}
          <span>{activityText(e)}</span>
        </li>
      ))}
    </ul>
  );
}
