import type { Actor } from "../types";

/** Shows who created the task; renders nothing for human-created tasks. */
export default function OriginBadge({ actor }: { actor: Actor }) {
  if (actor === "human") return null;
  return <span className="badge origin">by {actor.agent}</span>;
}
