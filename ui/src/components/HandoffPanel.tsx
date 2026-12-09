import { useRef, useState } from "react";
import * as api from "../api";
import { formatDateTime, formatRelative, fromLocalInput } from "../dates";
import type { BlockerView, CheckDef, CheckDto, LauncherDto, PrInfo, Task } from "../types";
import { describeCondition, describeSchedule } from "./checkText";
import { stateLabel } from "./BlockersEditor";
import ConfirmButton from "./ConfirmButton";

interface Props {
  task: Task;
  /** The task's ready check (role `ready`), if any. */
  check: CheckDto | null;
  /** The task's blockers; the "When ready" row waits on the uncleared ones. */
  blockers?: BlockerView[];
  /** The task's linked PR, for "checked N min ago" on a PR blocker. */
  pr?: PrInfo | null;
  launchers: LauncherDto[];
  /** The task's project; its launchers and the General ones are offered. */
  projectId?: number | null;
  /** The task's project name, to say where its launchers are set up. */
  projectName?: string | null;
  /** Opens the Projects view, where launchers are set up. */
  onOpenProjects?: () => void;
  /** Called after a successful change so the parent reloads. */
  onChanged?: () => void;
}

const NOTHING_TO_WAIT_FOR = "Add a blocker or a ready check above first, or hand off now.";

/** `#30 (in progress)` or `PR o/r#2173 (open, checked 12 min ago)`. */
function waitingOn(b: BlockerView, pr: PrInfo | null): string {
  if (b.blocker.kind === "task") return `${b.label} (${stateLabel(b.state)})`;
  const own = pr && pr.pr_url === b.blocker.pr_url ? pr : null;
  const checked = own?.last_checked_at ? `, checked ${formatRelative(own.last_checked_at)}` : "";
  return `PR ${b.label} (${stateLabel(b.state)}${checked})`;
}

/** What a ready check with a command waits for, besides the blockers. */
function checkSummary(def: CheckDef): string {
  const conds = def.conditions.map(describeCondition).join(def.combinator === "all" ? " and " : " or ");
  return [describeSchedule(def.schedule).replace(/^Every/, "every"), conds].filter(Boolean).join(", ");
}

/** A hand-off is armed for a check when it names a launcher, hasn't stopped
 * and hasn't been rejected. */
function armedCheckLauncher(check: CheckDto | null): number | null {
  if (!check || check.def.notify_mode !== "on_match_handoff") return null;
  const id = check.def.handoff_launcher_id;
  if (id == null || check.stopped_reason || check.approval === "rejected") return null;
  return id;
}

export default function HandoffPanel({
  task, check, blockers = [], pr = null, launchers, projectId = null, projectName = null, onOpenProjects, onChanged,
}: Props) {
  const enabled = launchers.filter(
    (l) => l.enabled && (l.project_id === null || l.project_id === projectId),
  );
  const hasLaunchers = enabled.length > 0;
  const defaultId = (enabled.find((l) => l.is_default) ?? enabled[0])?.id;
  const nameOf = (id: number | null) =>
    id === null ? "unknown launcher" : (launchers.find((l) => l.id === id)?.name ?? `launcher #${id}`);

  const [error, setError] = useState<string | null>(null);
  const [launchAgent, setLaunchAgent] = useState(true);
  const [flipLauncher, setFlipLauncher] = useState<string>("");
  const [atLauncher, setAtLauncher] = useState<string>("");
  const [readyLauncher, setReadyLauncher] = useState<string>("");
  const [hint, setHint] = useState<string | null>(null);
  const atRef = useRef<HTMLInputElement>(null);

  const state = task.handoff.state;
  // A done or cancelled task can't be armed, flipped or launched again.
  const live = task.status === "open" || task.status === "in_progress";
  const wantsRun = state === "fired" || state === "failed" || state === "incomplete";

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

  const waiting = blockers.filter((b) => !b.cleared);
  const blockedBy = waiting.map((b) => (b.blocker.kind === "task" ? b.label : `PR ${b.label}`)).join(", ");
  const hasReadyCommand = check?.def.command != null;
  const nothingToWait = waiting.length === 0 && blockers.length === 0 && !hasReadyCommand;
  const readyDefault = armedCheckId !== null && enabled.some((l) => l.id === armedCheckId)
    ? String(armedCheckId)
    : defaultId === undefined ? "" : String(defaultId);
  const readyId = readyLauncher || readyDefault;
  const readyLabel = check
    ? hasReadyCommand
      ? `When ready (blockers cleared and ${checkSummary(check.def)} matches)`
      : "When ready (hand off as soon as nothing is blocking)"
    : "When ready";

  function saveReady() {
    // Edits the existing ready check's launcher, or creates a command-less one.
    // Human-set, so the backend approves it as set and pins the project.
    const base: CheckDef = check?.def ?? {
      command: null,
      working_dir: null,
      schedule: { type: "interval", every_secs: 3600 },
      conditions: [],
      combinator: "all",
      notify_mode: "on_match_handoff",
      timeout_secs: 60,
    };
    void act(() =>
      api.setCheck(task.id, "ready", { ...base, notify_mode: "on_match_handoff", handoff_launcher_id: Number(readyId) }),
    );
  }

  /** Hand off now; a blocked task asks first, naming what it is still waiting on. */
  const confirmable = (label: string, run: () => Promise<unknown>) =>
    waiting.length > 0 ? (
      <ConfirmButton
        label={label}
        question={`Blocked by ${blockedBy}. Hand off now anyway?`}
        confirmLabel="Yes, hand off"
        onConfirm={() => act(run)}
      />
    ) : (
      <button onClick={() => void act(run)}>{label}</button>
    );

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
    <select aria-label={label} value={value}
      onChange={(e) => set(e.target.value)}>
      {enabled.map((l) => (
        <option key={l.id} value={l.id}>{l.name}</option>
      ))}
    </select>
  );

  const inReview = task.status === "awaiting_review";
  return (
    <div className="handoff-panel">
      {error && <p className="error">{error}</p>}
      {!hasLaunchers && live && (
        <p className="handoff-empty">
          {projectName
            ? <>No launcher is set up for <strong>{projectName}</strong> or for General yet.</>
            : <>No General launcher is set up yet. Tasks without a project can only use General launchers.</>}{" "}
          {onOpenProjects && <button className="link" onClick={onOpenProjects}>Set one up in Projects</button>}
        </p>
      )}
      {inReview && <p className="muted">Hand-offs wait while the task is awaiting review.</p>}
      {!live && !inReview && <p className="muted">Nothing to hand off: the task is {task.status === "done" ? "done" : "cancelled"}.</p>}

      {live && hasLaunchers && task.agent_policy === "human_only" && (
        <div className="handoff-row handoff-flip">
          <span className="row-label">Now</span>
          <label className="inline">
            <input type="checkbox" checked={willLaunch}
              onChange={(e) => setLaunchAgent(e.target.checked)} />
            launch agent
          </label>{" "}
          {willLaunch && picker("Launcher for agent-ok", flipId, setFlipLauncher)}{" "}
          {willLaunch
            ? confirmable("Make agent-ok", () => api.handOffNow(task.id, Number(flipId)))
            : <button onClick={() => void act(() => api.updateTask(task.id, { agent_policy: "agent_ok" }))}>
                Make agent-ok
              </button>}
        </div>
      )}
      {live && !hasLaunchers && task.agent_policy === "human_only" && (
        <div className="handoff-row handoff-flip">
          <span className="row-label">Now</span>
          <button onClick={() => void act(() => api.updateTask(task.id, { agent_policy: "agent_ok" }))}>
            Make agent-ok
          </button>
          <span className="muted">Agents you start yourself can then claim it.</span>
        </div>
      )}
      {live && hasLaunchers && task.agent_policy === "agent_ok" && !task.claim && !wantsRun && (
        <div className="handoff-row handoff-start">
          <span className="row-label">Now</span>
          {picker("Launcher to start now", flipId, setFlipLauncher)}{" "}
          {confirmable("Start agent", () => api.handOffNow(task.id, Number(flipId)))}
        </div>
      )}

      {!live || !hasLaunchers ? null : state === "scheduled" ? (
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
            <input ref={atRef} type="datetime-local"
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  saveAt();
                }
              }} />
          </label>{" "}
          {picker("Launcher for hand-off", atId, setAtLauncher)}{" "}
          <button onClick={saveAt}>Save hand-off</button>
          {hint && <span className="error"> {hint}</span>}
        </div>
      )}

      {live && hasLaunchers && (
        <div className="handoff-row handoff-ready">
          <span className="row-label">{readyLabel}</span>{" "}
          {nothingToWait ? (
            <span className="muted">{NOTHING_TO_WAIT_FOR}</span>
          ) : (
            <>
              <select aria-label="Launcher for when ready" value={readyId} onChange={(e) => setReadyLauncher(e.target.value)}>
                {enabled.map((l) => (
                  <option key={l.id} value={l.id}>{l.name}</option>
                ))}
              </select>{" "}
              <button disabled={readyId === ""} onClick={saveReady}>
                {armedCheckId !== null ? "Change launcher" : "Hand off when ready"}
              </button>
            </>
          )}
          {waiting.length > 0 && (
            <p className="handoff-waiting">
              Waiting on {waiting.map((b) => waitingOn(b, pr)).join(", ")}
            </p>
          )}
        </div>
      )}

      {live && armedCheckId !== null && (
        <p>
          {check?.approval === "pending"
            ? `Hand-off proposed, waiting for your approval (${nameOf(armedCheckId)})`
            : check?.paused
              ? `Hand-off paused (${nameOf(armedCheckId)})`
              : `Hands off when the ready check matches (${nameOf(armedCheckId)})`}{" "}
          <button onClick={() => void act(() => api.cancelHandoff(task.id))}>Cancel hand-off</button>
        </p>
      )}

      {wantsRun && (
        <div className="handoff-last">
          <p>
            {state === "fired" && "Handed off"}
            {state === "failed" && "Launch failed"}
            {state === "incomplete" && "Agent finished without completing the task"}
            {task.handoff.handed_off_at && `, ${formatDateTime(task.handoff.handed_off_at)}`}
          </p>
          {live && (state === "failed" || state === "incomplete") && (
            confirmable("Launch again", () => api.handOffNow(task.id, task.handoff.launcher_id))
          )}
        </div>
      )}
    </div>
  );
}
