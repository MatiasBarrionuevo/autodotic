import { useState } from "react";
import * as api from "../api";
import { searchTasks } from "../search";
import { STATUS_LABEL } from "../status";
import type { BlockerView, Task } from "../types";

const MAX_PICKS = 5;

/** What the backend takes to remove a blocker: `#id`, or the canonical PR URL. */
function refOf(b: BlockerView): string {
  const { blocker } = b;
  return blocker.kind === "task" ? `#${blocker.blocker_task_id}` : (blocker.pr_url ?? b.label);
}

/** Blocker states come as raw task statuses (`in_progress`) or PR states (`open`). */
export function stateLabel(state: string): string {
  return (STATUS_LABEL as Record<string, string>)[state]?.toLowerCase() ?? state.replace(/_/g, " ");
}

/**
 * The blockers of a task: what must clear before it is ready. The input takes
 * `#id` or any PR form; a number-only entry offers matching tasks to pick.
 */
export default function BlockersEditor({ taskId, blockers, tasks, onChanged, disabled }: {
  taskId: number;
  blockers: BlockerView[];
  /** Same list the quick-jump searches. */
  tasks: Task[];
  onChanged: () => void;
  disabled?: boolean;
}) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const q = text.trim();
  const numeric = /^#?\d+$/.test(q);
  const picks = numeric
    ? (searchTasks(tasks.filter((t) => t.id !== taskId), q) ?? []).slice(0, MAX_PICKS)
    : [];

  async function run(fn: () => Promise<unknown>): Promise<boolean> {
    if (busy) return false;
    setBusy(true);
    try {
      await fn();
      setError(null);
      onChanged();
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function add(ref: string) {
    if (await run(() => api.addBlockers(taskId, [ref]))) setText("");
  }

  // A bare number with no pick is a task id.
  const typed = numeric ? `#${q.replace(/^#/, "")}` : q;

  return (
    <div className="blockers">
      {blockers.length > 0 && (
        <ul className="blocker-list">
          {blockers.map((b) => (
            <li key={b.blocker.id} className={b.cleared ? "blocker cleared" : "blocker"}>
              <span className="blocker-label">{b.label}</span>{" "}
              <span className="muted">{stateLabel(b.state)}</span>
              {b.cleared && <> <span className="cleared-mark" title="Cleared">✓</span></>}{" "}
              <button className="icon" aria-label={`Remove blocker ${b.label}`} disabled={disabled || busy}
                onClick={() => void run(() => api.removeBlockers(taskId, [refOf(b)]))}>
                ×
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="blocker-add"
        onSubmit={(e) => {
          e.preventDefault();
          if (q) void add(typed);
        }}
      >
        <input aria-label="Add blocker" placeholder="#id or a PR (owner/repo#123 or a link)" spellCheck={false}
          value={text} disabled={disabled} onChange={(e) => setText(e.target.value)} />{" "}
        <button type="submit" disabled={disabled || busy || !q}>Add blocker</button>
      </form>
      {picks.length > 0 && (
        <ul className="blocker-picks" aria-label="Matching tasks">
          {picks.map((t) => (
            <li key={t.id}>
              <button type="button" className="link" disabled={busy} onClick={() => void add(`#${t.id}`)}>
                #{t.id} {t.title} <span className="muted">({stateLabel(t.status)})</span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {error && <p className="error" role="alert">{error}</p>}
    </div>
  );
}
