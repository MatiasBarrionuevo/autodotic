import { forwardRef, useState } from "react";
import * as api from "../api";
import type { SimilarTask, Task } from "../types";

/** Creates a task from a title; the input is cleared once it is saved. */
const QuickAdd = forwardRef<HTMLInputElement, { onCreated?: (task: Task) => void; onOpenTask?: (id: number) => void }>(
  function QuickAdd({ onCreated, onOpenTask }, ref) {
    const [title, setTitle] = useState("");
    const [error, setError] = useState<string | null>(null);
    const [similar, setSimilar] = useState<SimilarTask[]>([]);

    async function submit(e: React.FormEvent) {
      e.preventDefault();
      const trimmed = title.trim();
      if (!trimmed) return;
      try {
        const created = await api.createTask({ title: trimmed });
        setTitle("");
        setError(null);
        onCreated?.(created);
        // A lookup that fails just shows nothing.
        setSimilar([]);
        try {
          setSimilar((await api.similarTasks(created.id)) ?? []);
        } catch {
          setSimilar([]);
        }
      } catch (err) {
        setError(String(err));
      }
    }

    return (
      <form className="quick-add" onSubmit={submit}>
        <span className="plus" aria-hidden="true">+</span>
        <input
          ref={ref}
          aria-label="Quick add"
          placeholder="Add a task and press Enter"
          value={title}
          onChange={(e) => { setTitle(e.target.value); setSimilar([]); }}
        />
        {error && <span className="error">{error}</span>}
        {similar.length > 0 && (
          <span className="similar muted">
            Similar:{" "}
            {similar.map((t) => (
              <button type="button" key={t.id} className="link" onClick={() => onOpenTask?.(t.id)}>
                #{t.id} {t.title}
              </button>
            ))}
          </span>
        )}
      </form>
    );
  },
);

export default QuickAdd;
