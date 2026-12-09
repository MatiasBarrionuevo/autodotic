import { useEffect, useRef, useState } from "react";
import * as api from "../api";
import type { TranscriptEntry } from "../types";

const PAGE = 200;

/** Read-only overlay with a saved agent session. Esc or Close dismisses it. */
export default function TranscriptView({ runId, onClose }: { runId: number; onClose: () => void }) {
  const [entries, setEntries] = useState<TranscriptEntry[] | null | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);
  const [shown, setShown] = useState(PAGE);
  const closeRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    let live = true;
    api.readTranscript(runId)
      .then((e) => live && setEntries(e))
      .catch((e) => live && setError(String(e)));
    return () => {
      live = false;
    };
  }, [runId]);

  useEffect(() => {
    closeRef.current?.focus();
    // Window-level so Esc works wherever focus is, and never reaches the app behind.
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);

  const start = entries ? Math.max(entries.length - shown, 0) : 0;

  return (
    <div className="transcript-backdrop" data-testid="transcript-backdrop"
      onMouseDown={(e) => { if (e.target === e.currentTarget) onClose(); }}>
      <div role="dialog" aria-modal="true" aria-label="Session transcript" className="transcript">
        <header className="transcript-head">
          <h3>Session transcript</h3>
          <button ref={closeRef} onClick={onClose}>Close</button>
        </header>
        <div className="transcript-body">
          {error && <p className="error">{error}</p>}
          {!error && entries === undefined && <p className="muted">Loading…</p>}
          {entries === null && <p className="muted">Transcript no longer available</p>}
          {entries && entries.length === 0 && <p className="muted">The transcript is empty.</p>}
          {entries && start > 0 && (
            <button onClick={() => setShown((n) => n + PAGE)}>Show earlier</button>
          )}
          {entries?.slice(start).map((e, i) => <Entry key={start + i} entry={e} />)}
        </div>
      </div>
    </div>
  );
}

function Entry({ entry }: { entry: TranscriptEntry }) {
  const [open, setOpen] = useState(false);
  if (entry.kind === "user") return <p className="tx-user">{entry.text}</p>;
  if (entry.kind === "assistant") return <p className="tx-assistant">{entry.text}</p>;
  const isCall = entry.kind === "tool_call";
  const label = isCall ? `Tool ${entry.name}` : entry.is_error ? "Tool result (error)" : "Tool result";
  const summary = isCall ? entry.summary : `${entry.text.split("\n").length} line(s)`;
  const body = isCall ? JSON.stringify(entry.input, null, 2) : entry.text;
  return (
    <div className={`tx-tool${!isCall && entry.is_error ? " tx-error" : ""}`}>
      <button className="tx-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span className="mono">{label}</span> <span className="muted">{summary}</span>
      </button>
      {open && <pre className="mono">{body}</pre>}
    </div>
  );
}
