import { endOfLocalDay, formatDateTime } from "../dates";
import OriginBadge from "../components/OriginBadge";
import PolicyBadge from "../components/PolicyBadge";
import type { Task } from "../types";

export const TABS = ["Inbox", "Today", "Agent-ok", "In progress", "Done"] as const;
export type Tab = (typeof TABS)[number];

const isActive = (t: Task) => t.status !== "done" && t.status !== "cancelled";

export function filterTasks(tasks: Task[], tab: Tab, now: Date = new Date()): Task[] {
  switch (tab) {
    case "Inbox":
      return tasks.filter((t) => t.status === "open");
    case "Today": {
      const end = endOfLocalDay(now).getTime();
      return tasks.filter((t) => isActive(t) && t.due_at !== null && new Date(t.due_at).getTime() <= end);
    }
    case "Agent-ok":
      return tasks.filter((t) => isActive(t) && t.agent_policy === "agent_ok");
    case "In progress":
      return tasks.filter((t) => t.status === "in_progress");
    case "Done":
      return tasks.filter((t) => t.status === "done");
  }
}

interface Props {
  tasks: Task[];
  tab: Tab;
  onTab: (tab: Tab) => void;
  selectedId: number | null;
  onSelect: (id: number) => void;
  onToggleDone: (task: Task) => void;
  /** Ids of tasks known to carry a check (shown with a ⏱ marker). */
  checkTaskIds: ReadonlySet<number>;
}

export default function TaskList({
  tasks,
  tab,
  onTab,
  selectedId,
  onSelect,
  onToggleDone,
  checkTaskIds,
}: Props) {
  const visible = filterTasks(tasks, tab);
  return (
    <div className="task-list">
      <div role="tablist" className="tabs">
        {TABS.map((name) => (
          <button
            key={name}
            role="tab"
            aria-selected={name === tab}
            className={name === tab ? "active" : ""}
            onClick={() => onTab(name)}
          >
            {name}
          </button>
        ))}
      </div>
      {visible.length === 0 ? (
        <p className="muted empty">Nothing here.</p>
      ) : (
        <ul>
          {visible.map((t) => (
            <li key={t.id} className={t.id === selectedId ? "row selected" : "row"}>
              <input
                type="checkbox"
                aria-label={`Mark "${t.title}" done`}
                checked={t.status === "done"}
                onChange={() => onToggleDone(t)}
              />
              <button className="title" onClick={() => onSelect(t.id)}>
                {t.title}
              </button>
              {t.due_at && <span className="due">{formatDateTime(t.due_at)}</span>}
              <PolicyBadge policy={t.agent_policy} />
              <OriginBadge actor={t.created_by} />
              {checkTaskIds.has(t.id) && (
                <span className="check-marker" title="Has a check">
                  ⏱
                </span>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
