import { formatDateTime } from "../dates";
import type { ActivityEntry, Actor } from "../types";

/** "system" is the app itself (its scheduler), never a person or an agent. */
export const actorName = (a: Actor) =>
  a === "human" ? "human" : a === "system" ? "scheduler" : a.agent;

export default function ActivityList({ entries }: { entries: ActivityEntry[] }) {
  if (entries.length === 0) return <p className="muted">No history yet.</p>;
  return (
    <ul className="activity">
      {entries.map((e) => (
        <li key={e.id}>
          <span className="muted">{formatDateTime(e.at)}</span> {actorName(e.actor)}{" "}
          {e.action}
        </li>
      ))}
    </ul>
  );
}
