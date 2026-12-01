import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "../api";
import ActivityList, { actorName } from "../components/ActivityList";
import CheckEditor, { chipClass, chipLabel, isStopped } from "../components/CheckEditor";
import CheckDetails, { handoffResolved } from "../components/CheckDetails";
import ConfirmButton from "../components/ConfirmButton";
import CheckRuns from "../components/CheckRuns";
import HandoffPanel from "../components/HandoffPanel";
import OriginBadge from "../components/OriginBadge";
import ProposalCard from "../components/ProposalCard";
import PolicyBadge from "../components/PolicyBadge";
import { formatDateTime, fromLocalInput, toLocalInput } from "../dates";
import type { LauncherDto, Task, TaskDetailDto, TaskPatch } from "../types";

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
  const [running, setRunning] = useState(false);
  const [runsVersion, setRunsVersion] = useState(0);
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);
  // A proposal approve/reject is in flight (guards double clicks).
  const [busy, setBusy] = useState(false);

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

  useEffect(() => {
    let live = true;
    api.listLaunchers()
      .then((l) => live && setLaunchers(l))
      .catch(() => live && setLaunchers(null));
    return () => {
      live = false;
    };
  }, [version]);

  async function save(patch: TaskPatch) {
    try {
      await api.updateTask(taskId, patch);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  async function deleteTask() {
    try {
      await api.deleteTask(taskId);
      onDeleted?.();
    } catch (e) {
      setError(String(e));
    }
  }

  async function checkAction(fn: () => Promise<unknown>) {
    try {
      await fn();
      setError(null);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  async function proposalAction(fn: () => Promise<unknown>) {
    if (busy) return;
    setBusy(true);
    try {
      await checkAction(fn);
    } finally {
      setBusy(false);
    }
  }

  async function runNow(checkId: number) {
    setRunning(true);
    try {
      await api.runNow(checkId);
      setError(null);
      setRunsVersion((v) => v + 1);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  }

  async function removeCheck(checkId: number) {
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
  const proposals = detail.proposals ?? [];
  const byAgent = new Map<string, number>();
  for (const p of proposals) byAgent.set(p.agent, (byAgent.get(p.agent) ?? 0) + Object.keys(p.changes).length);
  return (
    <section aria-label="Task detail" className="detail">
      {error && <p className="error">{error}</p>}
      {proposals.length > 0 && (
        <div className="proposal-banner">
          {[...byAgent.entries()].map(([agent, n]) => (
            <p key={agent} className="hint">
              <strong>{agent}</strong> proposes {n} {n === 1 ? "change" : "changes"}
            </p>
          ))}
          {proposals.map((p) => (
            <ProposalCard
              key={p.id}
              task={task}
              proposal={p}
              hasCheck={check !== null}
              disabled={busy}
              onApprove={(id, v) => void proposalAction(() => api.approveProposal(id, v))}
              onReject={(id) => void proposalAction(() => api.rejectProposal(id))}
            />
          ))}
        </div>
      )}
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
        <ConfirmButton
          className="danger"
          label="Delete task"
          question="Delete this task? This cannot be undone."
          confirmLabel="Yes, delete"
          onConfirm={deleteTask}
        />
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
      <HandoffPanel task={task} check={check} launchers={launchers ?? []} onChanged={() => void load()} />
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
                <span className={`chip ${chipClass(check)}`}>{chipLabel(check)}</span>{" "}
                {check.def.command === null && "Reminder only"}
              </p>
              <CheckDetails check={check} launchers={launchers} commandTestId="check-summary-command" />
              <div className="actions">
                {check.approval !== "approved" && (
                  // The hash is that of the exact check rendered above.
                  <button
                    disabled={!handoffResolved(check, launchers)}
                    onClick={() => void checkAction(() => api.approveCheck(check.id, check.current_hash))}
                  >
                    Approve
                  </button>
                )}
                {check.approval === "pending" && (
                  <button onClick={() => void checkAction(() => api.rejectCheck(check.id))}>Reject</button>
                )}
                {check.approval === "approved" && !check.paused && !isStopped(check) && (
                  <button disabled={running} onClick={() => void runNow(check.id)}>
                    {running ? "Running…" : "Run now"}
                  </button>
                )}
              </div>
            </>
          )}
          <div className="actions">
            <button onClick={() => setEditingCheck(true)}>{check ? "Edit check" : "Add check"}</button>
            {check && (
              <ConfirmButton
                className="danger"
                label="Remove check"
                question="Remove this check and its run history?"
                confirmLabel="Yes, remove"
                onConfirm={() => removeCheck(check.id)}
              />
            )}
          </div>
        </>
      )}
      {check && <CheckRuns checkId={check.id} version={version + runsVersion} />}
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

/**
 * Date fields save explicitly (Save button or Enter) and read the input itself
 * at that moment. WebKit, which the macOS app runs on, doesn't reliably report
 * edits to date fields as input/change/blur events, so nothing here depends on
 * them: the input is uncontrolled and Save is always visible.
 */
function DateField({ label, iso, onCommit }: { label: string; iso: string | null; onCommit: (v: string | null) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  const [hint, setHint] = useState<string | null>(null);
  const save = () => {
    const el = ref.current;
    if (!el) return;
    if (el.validity?.badInput) {
      setHint("Enter both a date and a time.");
      return;
    }
    setHint(null);
    // Same minute-precision rendering as the stored value: unchanged → no write.
    if (el.value === toLocalInput(iso)) return;
    onCommit(fromLocalInput(el.value));
  };
  return (
    <div className="date-field">
      <label>
        {label}
        <input
          ref={ref}
          type="datetime-local"
          defaultValue={toLocalInput(iso)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              save();
            }
          }}
        />
      </label>
      <button aria-label={`Save ${label}`} onClick={save}>Save</button>
      {iso && (
        <button aria-label={`Clear ${label}`} onClick={() => onCommit(null)}>Clear</button>
      )}
      {hint && <span className="error">{hint}</span>}
    </div>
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
