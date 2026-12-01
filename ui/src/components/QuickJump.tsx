import { useRef, useState } from "react";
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
  const inputRef = useRef<HTMLInputElement>(null);
  // The highlighted task's id, so a refresh that reorders results keeps it.
  const [activeId, setActiveId] = useState<number | null>(null);
  const all = searchTasks(tasks, query);
  const results = (all ?? []).slice(0, MAX);
  const found = results.findIndex((t) => t.id === activeId);
  const current = found === -1 ? 0 : found;
  const move = (delta: number) => {
    const i = Math.min(Math.max(current + delta, 0), results.length - 1);
    if (i >= 0) setActiveId(results[i].id);
  };

  const open = (id: number) => {
    onOpen(id);
    onClose();
  };

  return (
    <div className="quick-jump-backdrop" data-testid="quick-jump-backdrop"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div role="dialog" aria-modal="true" aria-label="Jump to task" className="quick-jump"
        // Focus never leaves the input, so Esc can't reach the app behind the popup.
        onMouseDown={(e) => { if (e.target !== inputRef.current) e.preventDefault(); }}
        onKeyDown={(e) => {
          if (e.key === "Tab") e.preventDefault();
          else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onClose(); }
        }}>
        <input
          autoFocus
          ref={inputRef}
          role="combobox"
          aria-label="Jump to task"
          aria-autocomplete="list"
          aria-expanded={results.length > 0}
          aria-controls={results.length > 0 ? "quick-jump-list" : undefined}
          aria-activedescendant={results.length ? `qj-${results[current].id}` : undefined}
          placeholder="Jump to task: title or #id…"
          spellCheck={false}
          value={query}
          onChange={(e) => { setQuery(e.target.value); setActiveId(null); }}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") { e.preventDefault(); move(1); }
            else if (e.key === "ArrowUp") { e.preventDefault(); move(-1); }
            // Enter that confirms IME composition (accents, CJK) isn't a pick.
            else if (e.key === "Enter" && (e.nativeEvent.isComposing || e.keyCode === 229)) return;
            else if (e.key === "Enter") { e.preventDefault(); if (results.length) open(results[current].id); }
          }}
        />
        {results.length > 0 && (
          <ul role="listbox" id="quick-jump-list" aria-label="Matching tasks">
            {results.map((t, i) => (
              <li key={t.id} id={`qj-${t.id}`} role="option" aria-selected={i === current}
                onMouseEnter={() => setActiveId(t.id)} onMouseDown={(e) => e.preventDefault()} onClick={() => open(t.id)}>
                <span className="task-id">#{t.id}</span>
                <span className="qj-title">{t.title}</span>
                <span className="qj-status">{STATUS_LABEL[t.status]}</span>
              </li>
            ))}
          </ul>
        )}
        {all !== null && all.length === 0 && (
          <p className="qj-empty" role="status">No tasks match “{query.trim()}”.</p>
        )}
      </div>
    </div>
  );
}
