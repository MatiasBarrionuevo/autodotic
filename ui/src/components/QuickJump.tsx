import { useState } from "react";
import { searchTasks } from "../search";
import { STATUS_LABEL } from "../status";
import type { Task } from "../types";

const MAX = 8;

/** Cmd/Ctrl+K popup: type a title or #id, Enter opens the highlighted task. */
export default function QuickJump({ tasks, onOpen, onClose }: {
  tasks: Task[];
  onOpen: (id: number) => void;
  onClose: () => void;
}) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const results = (searchTasks(tasks, query) ?? []).slice(0, MAX);
  const current = Math.min(active, Math.max(results.length - 1, 0));

  const open = (id: number) => {
    onOpen(id);
    onClose();
  };

  return (
    <div className="quick-jump-backdrop" data-testid="quick-jump-backdrop"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div role="dialog" aria-modal="true" aria-label="Jump to task" className="quick-jump">
        <input
          autoFocus
          role="combobox"
          aria-label="Jump to task"
          aria-expanded={results.length > 0}
          aria-controls="quick-jump-list"
          aria-activedescendant={results.length ? `qj-${results[current].id}` : undefined}
          placeholder="Jump to task: title or #id…"
          spellCheck={false}
          value={query}
          onChange={(e) => { setQuery(e.target.value); setActive(0); }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") { e.preventDefault(); setActive(Math.min(current + 1, results.length - 1)); }
            else if (e.key === "ArrowUp") { e.preventDefault(); setActive(Math.max(current - 1, 0)); }
            else if (e.key === "Enter") { e.preventDefault(); if (results.length) open(results[current].id); }
            else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
          }}
        />
        {results.length > 0 && (
          <ul role="listbox" id="quick-jump-list" aria-label="Matching tasks">
            {results.map((t, i) => (
              <li key={t.id} id={`qj-${t.id}`} role="option" aria-selected={i === current}
                onMouseEnter={() => setActive(i)} onMouseDown={(e) => e.preventDefault()} onClick={() => open(t.id)}>
                <span className="task-id">#{t.id}</span>
                <span className="qj-title">{t.title}</span>
                <span className="qj-status">{STATUS_LABEL[t.status]}</span>
              </li>
            ))}
          </ul>
        )}
        {query.trim() !== "" && searchTasks(tasks, query)?.length === 0 && (
          <p className="qj-empty">No tasks match “{query.trim()}”.</p>
        )}
      </div>
    </div>
  );
}
