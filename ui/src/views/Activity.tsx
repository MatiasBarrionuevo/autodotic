import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "../api";
import { formatRelative } from "../dates";
import { LEVEL_MARKER } from "../notifyKinds";
import type { NotificationRecord } from "../types";

interface Props {
  version: number;
  onOpenTask: (id: number) => void;
  onSeen: () => void;
}

export default function Activity({ version, onOpenTask, onSeen }: Props) {
  const [items, setItems] = useState<NotificationRecord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Rows that were unseen when shown stay bold until the view is left.
  const unseen = useRef(new Set<number>());

  const load = useCallback(async () => {
    try {
      const list = (await api.listNotifications()) ?? [];
      for (const n of list) if (!n.seen) unseen.current.add(n.id);
      setItems(list);
      setError(null);
      // Mark on every load that shows an unseen row, including ones that arrive
      // while the view is open; a load with none leaves the count alone.
      if (list.some((n) => !n.seen)) {
        await api.markNotificationsSeen();
        onSeen();
      }
    } catch (e) {
      setError(String(e));
    }
  }, [onSeen]);

  useEffect(() => {
    void load();
    // Reload on data changes only; `load` identity may change with onSeen.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version]);

  return (
    <main className="activity-view">
      <header className="view-head">
        <h2>Activity</h2>
        <p className="view-hint">Recent notifications, including the quiet ones.</p>
      </header>
      {error && <p className="error">{error}</p>}
      {items && items.length === 0 && (
        <p className="empty">Nothing yet. Quiet notifications land here instead of popping up.</p>
      )}
      {items && items.length > 0 && (
        <ul className="activity-list">
          {items.map((n) => {
            const marker =
              n.level === "urgent" || n.level === "normal" ? (
                <span className="activity-marker" aria-hidden="true">{LEVEL_MARKER[n.level]}</span>
              ) : (
                <span className="activity-dot quiet" aria-hidden="true" />
              );
            const content = (
              <>
                {marker}
                <span className="activity-text">
                  <span className="activity-title">
                    {n.task_id !== null && <span className="task-id muted">#{n.task_id} </span>}
                    {n.title}
                  </span>
                  {n.body && <span className="activity-body">{n.body}</span>}
                </span>
                <time className="activity-time" dateTime={n.created_at}>{formatRelative(n.created_at)}</time>
              </>
            );
            const cls = `activity-row${unseen.current.has(n.id) ? " unseen" : ""}`;
            return (
              <li key={n.id}>
                {n.task_id !== null ? (
                  <button className={cls} onClick={() => onOpenTask(n.task_id!)}>{content}</button>
                ) : (
                  <div className={cls}>{content}</div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </main>
  );
}
