import { useEffect, useRef, useState } from "react";
import * as api from "../api";
import { formatDateTime, fromLocalInput } from "../dates";
import type { CheckDto, LaunchRun, LauncherDto, Task } from "../types";

interface Props {
  task: Task;
  check: CheckDto | null;
  launchers: LauncherDto[];
  /** Called after a successful change so the parent reloads. */
  onChanged?: () => void;
}

const NO_LAUNCHER = "Add a launcher in Settings";

function outcome(r: LaunchRun): string {
  if (r.interrupted) return "interrupted";
  if (r.output === null) return "running";
  if (r.output.timed_out) return "timed out";
  return `exit ${r.output.exit_code ?? "?"}`;
}

/** A hand-off is armed for a check when it names a launcher, hasn't stopped
 * and hasn't been rejected. */
function armedCheckLauncher(check: CheckDto | null): number | null {
  if (!check || check.def.notify_mode !== "on_match_handoff") return null;
  const id = check.def.handoff_launcher_id;
  if (id == null || check.stopped_reason || check.approval === "rejected") return null;
  return id;
}

export default function HandoffPanel({ task, check, launchers, onChanged }: Props) {
  const enabled = launchers.filter((l) => l.enabled);
  const hasLaunchers = enabled.length > 0;
  const defaultId = (enabled.find((l) => l.is_default) ?? enabled[0])?.id;
  const nameOf = (id: number | null) =>
    id === null ? "unknown launcher" : (launchers.find((l) => l.id === id)?.name ?? `launcher #${id}`);

  const [error, setError] = useState<string | null>(null);
  const [launchAgent, setLaunchAgent] = useState(true);
  const [flipLauncher, setFlipLauncher] = useState<string>("");
  const [atLauncher, setAtLauncher] = useState<string>("");
  const [hint, setHint] = useState<string | null>(null);
  const atRef = useRef<HTMLInputElement>(null);
  const [lastRun, setLastRun] = useState<LaunchRun | null>(null);

  const state = task.handoff.state;
  // A done or cancelled task can't be armed, flipped or launched again.
  const live = task.status === "open" || task.status === "in_progress";
  const wantsRun = state === "fired" || state === "failed" || state === "incomplete";
  useEffect(() => {
    if (!wantsRun) {
      setLastRun(null);
      return;
    }
    let live = true;
    api.listLaunchRuns({ taskId: task.id, limit: 1 })
      .then((r) => live && setLastRun(r[0] ?? null))
      .catch(() => live && setLastRun(null));
    return () => {
      live = false;
    };
  }, [wantsRun, task.id, state, task.handoff.handed_off_at]);

  async function act(fn: () => Promise<unknown>) {
    try {
      await fn();
      setError(null);
      onChanged?.();
    } catch (e) {
      setError(String(e));
    }
  }

  const flipId = flipLauncher || (defaultId === undefined ? "" : String(defaultId));
  const atId = atLauncher || (defaultId === undefined ? "" : String(defaultId));
  const willLaunch = launchAgent && hasLaunchers;
  const armedCheckId = armedCheckLauncher(check);

  function saveAt() {
    const el = atRef.current;
    if (!el) return;
    if (el.validity?.badInput) {
      setHint("Enter both a date and a time.");
      return;
    }
    const at = fromLocalInput(el.value);
    if (!at) {
      setHint("Pick a date and time.");
      return;
    }
    setHint(null);
    void act(() => api.setHandoff(task.id, at, atId === "" ? null : Number(atId)));
  }

  const picker = (label: string, value: string, set: (v: string) => void) => (
    <select aria-label={label} value={value} disabled={!hasLaunchers}
      onChange={(e) => set(e.target.value)}>
      {enabled.map((l) => (
        <option key={l.id} value={l.id}>{l.name}</option>
      ))}
    </select>
  );

  return (
    <div className="handoff-panel">
      <h3>Hand off to an agent</h3>
      <p className="panel-hint">
        Makes the task Agent-ok and starts an agent with one of your launchers, now or at a set time.
      </p>
      {error && <p className="error">{error}</p>}
      {!hasLaunchers && <p className="muted">{NO_LAUNCHER}</p>}

      {live && task.agent_policy === "human_only" && (
        <div className="handoff-row handoff-flip">
          <span className="row-label">Now</span>
          <label className="inline">
            <input type="checkbox" checked={willLaunch} disabled={!hasLaunchers}
              onChange={(e) => setLaunchAgent(e.target.checked)} />
            launch agent
          </label>{" "}
          {willLaunch && picker("Launcher for agent-ok", flipId, setFlipLauncher)}{" "}
          <button
            onClick={() =>
              void act(() =>
                willLaunch
                  ? api.handOffNow(task.id, Number(flipId))
                  : api.updateTask(task.id, { agent_policy: "agent_ok" }),
              )
            }
          >
            Make agent-ok
          </button>
        </div>
      )}

      {!live ? null : state === "scheduled" ? (
        <p className="handoff-status">
          Hands off at {task.handoff.at ? formatDateTime(task.handoff.at) : "?"} to{" "}
          <strong>{nameOf(task.handoff.launcher_id)}</strong>{" "}
          <button onClick={() => void act(() => api.cancelHandoff(task.id))}>Cancel hand-off</button>
        </p>
      ) : (
        <div className="handoff-row handoff-at">
          <span className="row-label">Later</span>
          <label className="inline">
            <span className="sr-only">Hand off at</span>
            <input ref={atRef} type="datetime-local" disabled={!hasLaunchers}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  saveAt();
                }
              }} />
          </label>{" "}
          {picker("Launcher for hand-off", atId, setAtLauncher)}{" "}
          <button disabled={!hasLaunchers} onClick={saveAt}>Save hand-off</button>
          {hint && <span className="error"> {hint}</span>}
        </div>
      )}

      {live && armedCheckId !== null && (
        <p>
          {check?.approval === "pending"
            ? `⏳ hand-off proposed — awaiting your approval (${nameOf(armedCheckId)})`
            : check?.paused
              ? `⏸ hand-off paused (${nameOf(armedCheckId)})`
              : `⏳ hands off when check matches (${nameOf(armedCheckId)})`}{" "}
          <button onClick={() => void act(() => api.cancelHandoff(task.id))}>Cancel hand-off</button>
        </p>
      )}

      {wantsRun && (
        <div className="handoff-last">
          <p>
            {state === "fired" && "Handed off"}
            {state === "failed" && "Launch failed"}
            {state === "incomplete" && "Agent finished without completing the task"}
            {task.handoff.handed_off_at && ` · ${formatDateTime(task.handoff.handed_off_at)}`}
            {lastRun && ` · ${lastRun.launcher_name} · ${outcome(lastRun)}`}
          </p>
          {lastRun?.output && (lastRun.output.stdout || lastRun.output.stderr) && (
            <details>
              <summary>Output</summary>
              {lastRun.output.stdout && <pre className="mono">{lastRun.output.stdout}</pre>}
              {lastRun.output.stderr && <pre className="mono">{lastRun.output.stderr}</pre>}
            </details>
          )}
          {live && (state === "failed" || state === "incomplete") && (
            <button
              onClick={() => void act(() => api.handOffNow(task.id, task.handoff.launcher_id))}
            >
              Launch again
            </button>
          )}
        </div>
      )}
    </div>
  );
}
