import { endOfLocalDay, formatDateTime, formatRelative, formatShort, isOverdue } from "../dates";
import { searchTasks } from "../search";
import { shortPr } from "../pr";
import { STATUS_LABEL } from "../status";
import type { Task, TaskListItem } from "../types";

export const TABS = ["Open", "Today", "In progress", "Review", "Agent-ok", "Done", "Cancelled"] as const;
export type Tab = (typeof TABS)[number];

/** One line under each view's title: what the list is showing. */
export const TAB_HINT: Record<Tab, string> = {
  Open: "Everything not done or cancelled.",
  Today: "Due by the end of today, including overdue.",
  "In progress": "Tasks someone is working on right now.",
  Review: "Waiting on you or on a PR merge",
  "Agent-ok": "Open tasks agents are allowed to pick up.",
  Done: "Finished tasks.",
  Cancelled: "Tasks you dropped. Open one to reopen it.",
};

const EMPTY: Record<Tab, string> = {
  Open: "Nothing open. Add a task above.",
  Today: "Nothing due today.",
  "In progress": "No one is working on a task right now.",
  Review: "Nothing is waiting for review.",
  "Agent-ok": "No tasks are open to agents. Open a task and set it to Agent-ok.",
  Done: "Nothing finished yet.",
  Cancelled: "Nothing cancelled.",
};

/** What is waiting for a human decision on a task. */
export interface PendingInfo {
  edits: { agent: string; changes: number }[];
  checkPending: boolean;
}

const isActive = (t: Task) => t.status !== "done" && t.status !== "cancelled";

export function filterTasks<T extends Task>(tasks: T[], tab: Tab, now: Date = new Date()): T[] {
  switch (tab) {
    case "Open":
      return tasks.filter(isActive);
    case "Today": {
      const end = endOfLocalDay(now).getTime();
      return tasks.filter((t) => isActive(t) && t.due_at !== null && new Date(t.due_at).getTime() <= end);
    }
    case "Agent-ok":
      return tasks.filter((t) => isActive(t) && t.agent_policy === "agent_ok");
    case "In progress":
      return tasks.filter((t) => t.status === "in_progress");
    case "Review":
      return tasks.filter((t) => t.status === "awaiting_review");
    case "Done":
      return tasks.filter((t) => t.status === "done");
    case "Cancelled":
      return tasks.filter((t) => t.status === "cancelled");
  }
}

type Group = { name: string; items: TaskListItem[] };

/** Active views are grouped by when they are due; earliest first. */
function groupByDue(tasks: TaskListItem[], now: Date): Group[] {
  const end = endOfLocalDay(now).getTime();
  const at = (t: TaskListItem) => new Date(t.due_at!).getTime();
  const dated = tasks.filter((t) => t.due_at !== null).sort((a, b) => at(a) - at(b));
  const groups: Group[] = [
    { name: "Overdue", items: dated.filter((t) => isOverdue(t.due_at, now)) },
    { name: "Due today", items: dated.filter((t) => !isOverdue(t.due_at, now) && at(t) <= end) },
    { name: "Upcoming", items: dated.filter((t) => at(t) > end) },
    { name: "No due date", items: tasks.filter((t) => t.due_at === null) },
  ];
  return groups.filter((g) => g.items.length > 0);
}

/** Tasks in the order the list shows them (for ↑/↓). */
export function shownOrder(tasks: TaskListItem[], tab: Tab, query: string, now: Date = new Date()): TaskListItem[] {
  const results = searchTasks(tasks, query);
  if (results !== null) return results;
  const visible = filterTasks(tasks, tab, now);
  if (tab === "Done" || tab === "Cancelled") return visible;
  return groupByDue(visible, now).flatMap((g) => g.items);
}

interface Props {
  tasks: TaskListItem[];
  tab: Tab;
  pending: Map<number, PendingInfo>;
  selectedId: number | null;
  onSelect: (id: number) => void;
  onToggleDone: (task: Task) => void;
  /** Non-empty: show matches from all tasks instead of the tab. */
  query?: string;
  now?: Date;
}

export default function TaskList({ tasks, tab, pending, selectedId, onSelect, onToggleDone, query = "", now = new Date() }: Props) {
  const results = searchTasks(tasks, query);
  if (results !== null) {
    if (results.length === 0) return <p className="empty" role="status">No tasks match “{query.trim()}”.</p>;
    return (
      <div className="task-list">
        <section aria-label="Search results" className="group">
          <ul>
            {results.map((t) => (
              <Row key={t.id} task={t} pending={pending.get(t.id)} selected={t.id === selectedId}
                onSelect={onSelect} onToggleDone={onToggleDone} now={now} showStatus />
            ))}
          </ul>
        </section>
      </div>
    );
  }
  const visible = filterTasks(tasks, tab, now);
  const grouped = tab !== "Done" && tab !== "Cancelled";
  const groups: Group[] = grouped ? groupByDue(visible, now) : [{ name: "", items: visible }];

  if (visible.length === 0) return <p className="empty">{EMPTY[tab]}</p>;
  return (
    <div className="task-list">
      {groups.map((g) => (
        <section key={g.name} aria-label={g.name || tab} className={g.name === "Overdue" ? "group overdue" : "group"}>
          {g.name && (
            <h3 className="group-title">
              {g.name} <span className="count">{g.items.length}</span>
            </h3>
          )}
          <ul>
            {g.items.map((t) => (
              <Row key={t.id} task={t} pending={pending.get(t.id)} selected={t.id === selectedId}
                onSelect={onSelect} onToggleDone={onToggleDone} now={now} />
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

function Row({ task: t, pending, selected, onSelect, onToggleDone, now, showStatus = false }: {
  task: TaskListItem;
  pending: PendingInfo | undefined;
  selected: boolean;
  onSelect: (id: number) => void;
  onToggleDone: (task: Task) => void;
  now: Date;
  showStatus?: boolean;
}) {
  const done = t.status === "done";
  const overdue = isActive(t) && isOverdue(t.due_at, now);
  const notes: React.ReactNode[] = [];
  if (showStatus) notes.push(<span key="st" className="status-note">{STATUS_LABEL[t.status]}</span>);
  for (const e of pending?.edits ?? []) {
    notes.push(
      <span key={`p-${e.agent}`} className="needs-you">
        {e.agent} proposes {e.changes} {e.changes === 1 ? "change" : "changes"}
      </span>,
    );
  }
  if (pending?.checkPending) notes.push(<span key="cp" className="needs-you">Check waiting for approval</span>);
  if (t.blocked) {
    const by = t.blockers
      .filter((b) => !b.cleared)
      .map((b) => (b.blocker.kind === "pr" ? `PR ${b.label}` : b.label));
    notes.push(<span key="bl" className="agent">{by.length > 0 ? `Blocked by ${by.join(", ")}` : "Blocked"}</span>);
  }
  if (t.pr_url) {
    const st = t.pr ? (t.pr.state === "open" && t.pr.is_draft ? "draft" : t.pr.state) : "unknown";
    const pr = `PR ${shortPr(t.pr_url)}${st !== "unknown" ? ` (${st})` : ""}`;
    notes.push(
      t.status === "awaiting_review"
        ? <span key="rv" className="needs-you">Ready for your review, {pr}</span>
        : <span key="pr">{pr}</span>,
    );
    if (t.pr?.last_error) notes.push(<span key="pre" className="pr-error">PR check failing</span>);
  } else if (t.status === "awaiting_review") {
    notes.push(<span key="rv" className="needs-you">Ready for your review</span>);
  }
  if (t.claim) {
    notes.push(
      <span key="claim" className="agent">
        {t.claim.agent} is working on it, claim ends {formatRelative(t.claim.lease_expires_at, now)}
      </span>,
    );
  } else if (t.status === "in_progress" && !showStatus) {
    notes.push(<span key="ip">In progress</span>);
  }
  if (t.handoff.state === "scheduled" && t.handoff.at) {
    notes.push(<span key="ho" className="agent">Hands off to an agent {formatShort(t.handoff.at, now).replace(/^(Today|Tomorrow|Yesterday)/, (m) => m.toLowerCase())}</span>);
  }
  const tags = [t.ticket, t.project].filter(Boolean) as string[];
  if (tags.length > 0) {
    notes.push(
      <span key="tags" className="row-tags">
        {tags.map((x) => <span key={x} className="tag">{x}</span>)}
      </span>,
    );
  }

  const cls = ["row", t.agent_policy === "agent_ok" ? "agent-ok" : "human-only", selected && "selected", done && "done"]
    .filter(Boolean)
    .join(" ");
  return (
    <li className={cls} data-task-row={t.id}>
      <input
        type="checkbox"
        className="done-box"
        aria-label={`Mark "${t.title}" done`}
        checked={done}
        disabled={t.status === "cancelled"}
        onChange={() => onToggleDone(t)}
      />
      <button className="row-main" aria-current={selected || undefined} onClick={() => onSelect(t.id)}>
        <span className="row-head">
          <span className="task-id">#{t.id}</span>
          <span className="title">{t.title}</span>
        </span>
        {notes.length > 0 && <span className="row-notes">{notes}</span>}
      </button>
      {t.due_at && (
        <time className={overdue ? "due overdue" : "due"} dateTime={t.due_at} title={`Due ${formatDateTime(t.due_at)}`}>
          {formatShort(t.due_at, now)}
        </time>
      )}
    </li>
  );
}
