import type { Actor } from "../types";
import { actorName } from "./ActivityList";

/** Shows who created the task; renders nothing for human-created tasks. */
export default function OriginBadge({ actor }: { actor: Actor }) {
  if (actor === "human") return null;
  return <span className="badge origin">by {actorName(actor)}</span>;
}
