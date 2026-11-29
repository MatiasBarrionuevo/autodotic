import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "../api";
import ActivityList, { actorName } from "../components/ActivityList";
import CheckEditor, { chipLabel } from "../components/CheckEditor";
import CheckRuns from "../components/CheckRuns";
import CommandText from "../components/hiddenChars";
import OriginBadge from "../components/OriginBadge";
import PolicyBadge from "../components/PolicyBadge";
import { formatDateTime, fromLocalInput, toLocalInput } from "../dates";
import type { Task, TaskDetailDto, TaskPatch } from "../types";

interface Props {
  taskId: number;
  /** Bumped by the parent whenever data changed elsewhere; reloads the detail. */
  version: number;
  /** Called after the task was deleted (the parent clears the selection). */
  onDeleted?: () => void;
}

const parseTags = (s: string) =>
  s.split(",").map((t) => t.trim()).filter(Boolean);

export default function TaskDetail({ taskId, version, onDeleted }: Props) {
  const [detail, setDetail] = useState<TaskDetailDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editingCheck, setEditingCheck] = useState(false);

  // Only the most recent load may touch state, so a slow response for a
  // previously selected task can't render under the current selection.
  const loadSeq = useRef(0);
  const load = useCallback(async () => {
    const seq = ++loadSeq.current;
    try {
      const d = await api.getTask(taskId);
      if (seq !== loadSeq.current) return;
      setDetail(d);
      setError(null);
    } catch (e) {
      if (seq === loadSeq.current) setError(String(e));
    }
  }, [taskId]);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function save(patch: TaskPatch) {
    try {
      await api.updateTask(taskId, patch);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  async function deleteTask() {
    if (!window.confirm("Delete this task? This cannot be undone.")) return;
    try {
      await api.deleteTask(taskId);
      onDeleted?.();
    } catch (e) {
      setError(String(e));
    }
  }

  async function removeCheck(checkId: number) {
    if (!window.confirm("Remove this check and its run history?")) return;
    try {
      await api.deleteCheck(checkId);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  if (error && !detail) return <section aria-label="Task detail" className="detail"><p className="error">{error}</p></section>;
  if (!detail) return <section aria-label="Task detail" className="detail" />;

  const { task, comments, activity, check } = detail;
  return (
    <section aria-label="Task detail" className="detail">
      {error && <p className="error">{error}</p>}
      {/* key remounts the fields when the stored value changes underneath */}
      <TextField key={`title-${task.updated_at}`} label="Title" value={task.title}
        onCommit={(v) => v.trim() && v !== task.title && save({ title: v.trim() })} />
      <div className="meta">
        <PolicyBadge policy={task.agent_policy} onToggle={(agent_policy) => save({ agent_policy })} />
        <OriginBadge actor={task.created_by} />
        {check && (
          <span className={`badge check ${check.approval}`}>⏱ check: {check.approval}</span>
        )}
      </div>
      <div className="actions">
        {task.status === "cancelled" ? (
          <button onClick={() => void save({ status: "open" })}>Reopen task</button>
        ) : (
          <button onClick={() => void save({ status: "cancelled" })}>Cancel task</button>
        )}
        <button className="danger" onClick={() => void deleteTask()}>Delete task</button>
      </div>
      <label>
        Notes
        <textarea key={`notes-${task.updated_at}`} defaultValue={task.notes}
          onBlur={(e) => e.target.value !== task.notes && save({ notes: e.target.value })} />
      </label>
      <DateField key={`due-${task.updated_at}`} label="Due" iso={task.due_at}
        onCommit={(due_at) => save({ due_at })} />
      <DateField key={`remind-${task.updated_at}`} label="Remind" iso={task.remind_at}
        onCommit={(remind_at) => save({ remind_at })} />
      <TextField key={`project-${task.updated_at}`} label="Project" value={task.project ?? ""}
        onCommit={(v) => v.trim() !== (task.project ?? "") && save({ project: v.trim() || null })} />
      <TextField key={`tags-${task.updated_at}`} label="Tags (comma separated)" value={task.tags.join(", ")}
        onCommit={(v) => v !== task.tags.join(", ") && save({ tags: parseTags(v) })} />
      <Source task={task} />
      {task.claim && (
        <p>
          Claimed by <strong>{task.claim.agent}</strong>, lease expires{" "}
          {formatDateTime(task.claim.lease_expires_at)}
        </p>
      )}
      <h3>Check</h3>
      {editingCheck ? (
        // Not keyed by hash: a change underneath must not silently swap the
        // form's contents; CheckEditor flags it and blocks Save instead.
        <CheckEditor
          taskId={taskId}
          check={check}
          onSaved={() => { setEditingCheck(false); void load(); }}
          onCancel={() => setEditingCheck(false)}
        />
      ) : (
        <>
          {check && (
            <>
              <p className="muted">
                <span className={`chip ${check.paused ? "paused" : check.approval}`}>{chipLabel(check)}</span>{" "}
                {check.def.command === null && "Reminder only"}
              </p>
              {check.def.command !== null && (
                <CommandText text={check.def.command} testId="check-summary-command" />
              )}
            </>
          )}
          <div className="actions">
            <button onClick={() => setEditingCheck(true)}>{check ? "Edit check" : "Add check"}</button>
            {check && (
              <button className="danger" onClick={() => void removeCheck(check.id)}>Remove check</button>
            )}
          </div>
        </>
      )}
      {check && <CheckRuns checkId={check.id} version={version} />}
      <h3>Comments</h3>
      <ul className="comments">
        {comments.map((c) => (
          <li key={c.id}>
            <strong>{actorName(c.author)}</strong>{" "}
            <span className="muted">{formatDateTime(c.created_at)}</span>
            <div>{c.text}</div>
          </li>
        ))}
      </ul>
      <CommentForm onAdd={async (text) => { await api.addComment(taskId, text); await load(); }} />
      <h3>History</h3>
      <ActivityList entries={activity} />
    </section>
  );
}

function TextField({ label, value, onCommit }: { label: string; value: string; onCommit: (v: string) => void }) {
  return (
    <label>
      {label}
      <input defaultValue={value} onBlur={(e) => onCommit(e.target.value)} />
    </label>
  );
}

function DateField({ label, iso, onCommit }: { label: string; iso: string | null; onCommit: (v: string | null) => void }) {
  return (
    <label>
      {label}
      <input
        type="datetime-local"
        defaultValue={toLocalInput(iso)}
        onBlur={(e) => {
          // The input has minute precision; compare against the same
          // rendering of the stored value so a bare focus+blur never rewrites
          // a timestamp that has seconds. A half-typed date reads as "" with
          // badInput set: ignore it rather than clearing the stored date. A
          // fully emptied, valid field is an explicit clear.
          if (e.target.validity?.badInput) return;
          if (e.target.value === toLocalInput(iso)) return;
          onCommit(fromLocalInput(e.target.value));
        }}
      />
    </label>
  );
}

function Source({ task }: { task: Task }) {
  const s = task.source;
  if (!s || !(s.repo_path || s.branch || s.session_url || s.note)) return null;
  return (
    <dl className="source">
      <dt>Source</dt>
      <dd>
        {[s.repo_path, s.branch && `branch ${s.branch}`, s.session_url, s.note]
          .filter(Boolean)
          .join(" · ")}
      </dd>
    </dl>
  );
}

function CommentForm({ onAdd }: { onAdd: (text: string) => Promise<void> }) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      onSubmit={async (e) => {
        e.preventDefault();
        if (!text.trim()) return;
        try {
          await onAdd(text.trim());
          setText("");
          setError(null);
        } catch (err) {
          setError(String(err));
        }
      }}
    >
      <input aria-label="Add comment" placeholder="Add a comment…" value={text}
        onChange={(e) => setText(e.target.value)} />
      {error && <p className="error">{error}</p>}
    </form>
  );
}
