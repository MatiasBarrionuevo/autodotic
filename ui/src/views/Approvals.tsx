import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { actorName } from "../components/ActivityList";
import CheckEditor from "../components/CheckEditor";
import CheckDetails, { handoffResolved } from "../components/CheckDetails";
import type { LauncherDto, PendingCheckDto } from "../types";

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
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);

  const load = useCallback(async () => {
    try {
      const [pending, ls] = await Promise.all([
        api.listPendingChecks(),
        api.listLaunchers().catch((e) => {
          setError(String(e));
          return null;
        }),
      ]);
      setLaunchers(ls);
      setItems(pending);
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
              <CheckDetails check={check} launchers={launchers} />
              {/* The hash is that of the exact check object rendered above. */}
              <button
                disabled={!handoffResolved(check, launchers)}
                onClick={() => void act(() => api.approveCheck(check.id, check.current_hash))}
              >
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
