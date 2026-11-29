import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { actorName } from "../components/ActivityList";
import CheckEditor from "../components/CheckEditor";
import CommandText from "../components/hiddenChars";
import { describeCondition, describeNotify, describeSchedule } from "../components/checkText";
import type { PendingCheckDto } from "../types";

interface Props {
  /** Bumped by the parent when data changed elsewhere. */
  version: number;
  onOpenTask: (id: number) => void;
  /** Called after any mutation so the parent refreshes badges/lists. */
  onChanged: () => void;
}

export default function Approvals({ version, onOpenTask, onChanged }: Props) {
  const [items, setItems] = useState<PendingCheckDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<number | null>(null);

  const load = useCallback(async () => {
    try {
      setItems(await api.listPendingChecks());
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function act(fn: () => Promise<unknown>) {
    try {
      await fn();
      setError(null);
      await load();
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <main className="approvals-view">
      <h2>Approvals</h2>
      {error && <p className="error">{error}</p>}
      {items && items.length === 0 && <p className="muted">Nothing waiting for approval.</p>}
      {items?.map(({ task, check }) => (
        <article key={check.id} className="approval-card">
          <h3>
            <button className="link" onClick={() => onOpenTask(task.id)}>{task.title}</button>
          </h3>
          <p>Proposed by <strong>{actorName(check.proposed_by)}</strong></p>
          {editing === check.id ? (
            <CheckEditor
              taskId={task.id}
              check={check}
              onSaved={() => {
                setEditing(null);
                void load();
                onChanged();
              }}
              onCancel={() => setEditing(null)}
            />
          ) : (
            <>
              {check.def.command === null ? (
                <p className="muted">No command (reminder only)</p>
              ) : (
                <CommandText text={check.def.command} testId="check-command" />
              )}
              <dl>
                <dt>Working directory</dt>
                <dd>{check.def.working_dir ?? <em>default</em>}</dd>
                <dt>Schedule</dt>
                <dd>{describeSchedule(check.def.schedule)}</dd>
                <dt>Conditions ({check.def.combinator === "all" ? "all must match" : "any may match"})</dt>
                <dd>
                  {check.def.conditions.length === 0 ? (
                    <em>none</em>
                  ) : (
                    <ul>
                      {check.def.conditions.map((c, i) => <li key={i}>{describeCondition(c)}</li>)}
                    </ul>
                  )}
                </dd>
                <dt>Notifications</dt>
                <dd>{describeNotify(check.def.notify_mode)}</dd>
                <dt>Timeout</dt>
                <dd>{check.def.timeout_secs} s</dd>
              </dl>
              {/* The hash is that of the exact check object rendered above. */}
              <button onClick={() => void act(() => api.approveCheck(check.id, check.current_hash))}>
                Approve
              </button>
              <button onClick={() => setEditing(check.id)}>Edit</button>
              <button onClick={() => void act(() => api.rejectCheck(check.id))}>Reject</button>
            </>
          )}
        </article>
      ))}
    </main>
  );
}
