import { forwardRef, useState } from "react";
import * as api from "../api";
import type { Task } from "../types";

/** Creates a task from a title; the input is cleared once it is saved. */
const QuickAdd = forwardRef<HTMLInputElement, { onCreated?: (task: Task) => void }>(
  function QuickAdd({ onCreated }, ref) {
    const [title, setTitle] = useState("");
    const [error, setError] = useState<string | null>(null);

    async function submit(e: React.FormEvent) {
      e.preventDefault();
      const trimmed = title.trim();
      if (!trimmed) return;
      try {
        const created = await api.createTask({ title: trimmed });
        setTitle("");
        setError(null);
        onCreated?.(created);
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
          onChange={(e) => setTitle(e.target.value)}
        />
        {error && <span className="error">{error}</span>}
      </form>
    );
  },
);

export default QuickAdd;
