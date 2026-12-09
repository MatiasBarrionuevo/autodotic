import { useEffect, useState } from "react";
import * as api from "../api";
import { formatDateTime } from "../dates";
import type { CheckRun } from "../types";

export default function CheckRuns({ checkId, version }: { checkId: number; version: number }) {
  const [runs, setRuns] = useState<CheckRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [manual, setManual] = useState(0);

  useEffect(() => {
    let live = true;
    api
      .getCheckRuns(checkId, 20)
      .then((r) => live && (setRuns(r), setError(null)))
      .catch((e) => live && setError(String(e)));
    return () => {
      live = false;
    };
  }, [checkId, version, manual]);

  return (
    <div className="check-runs">
      <h4>
        Recent runs{" "}
        <button className="link" onClick={() => setManual((n) => n + 1)}>Refresh runs</button>
      </h4>
      {error && <p className="error">{error}</p>}
      {runs && runs.length === 0 && <p className="muted">No runs yet.</p>}
      <ul>
        {runs?.map((r) => {
          const o = r.output;
          const exit = o.timed_out ? "timed out" : `exit ${o.exit_code ?? "?"}`;
          return (
            <li key={r.id}>
              <details>
                <summary>
                  {formatDateTime(r.started_at)} · {exit} · {r.matched ? "matched" : "no match"}
                </summary>
                {o.truncated && <p className="muted">(output truncated)</p>}
                <h5>stdout</h5>
                <pre className="output">{o.stdout}</pre>
                <h5>stderr</h5>
                <pre className="output">{o.stderr}</pre>
              </details>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
