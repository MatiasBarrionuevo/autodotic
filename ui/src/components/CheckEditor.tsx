import { useEffect, useState } from "react";
import * as api from "../api";
import { fromLocalInput, toLocalInput } from "../dates";
import type { CheckDef, CheckDto, CheckRole, CmpOp, Combinator, Condition, LauncherDto, NotifyMode } from "../types";
import { OP_LABEL } from "./checkText";
import CommandText, { hasHiddenChars } from "./hiddenChars";
import CheckTest from "./CheckTest";

interface Props {
  taskId: number;
  /** Which of the task's two checks this edits: Ready when / Done when. */
  role: CheckRole;
  /** Existing check to edit; null creates one. */
  check: CheckDto | null;
  /** Called after a successful save (human save = approved). */
  onSaved: () => void;
  onCancel?: () => void;
}

type SchedKind = "once" | "interval" | "cron";
const OPS = Object.keys(OP_LABEL) as CmpOp[];

const DEFAULT_DEF: CheckDef = {
  command: null,
  working_dir: null,
  schedule: { type: "interval", every_secs: 3600 },
  conditions: [],
  combinator: "all",
  notify_mode: "always",
  timeout_secs: 60,
};

/** An approved check that a hand-off (or its cancellation) stopped for good:
 * it won't run until edited or re-approved. */
export function isStopped(c: CheckDto): boolean {
  return c.approval === "approved" && !!c.stopped_reason;
}

export function chipLabel(c: CheckDto): string {
  if (c.paused) return "Paused";
  if (isStopped(c)) {
    return c.stopped_reason === "handed_off" ? "Stopped — handed off" : "Stopped — hand-off cancelled";
  }
  return { pending: "Pending approval", approved: "Approved", rejected: "Rejected" }[c.approval];
}

/** CSS class for the status chip. */
export function chipClass(c: CheckDto): string {
  if (c.paused) return "paused";
  if (isStopped(c)) return "stopped";
  return c.approval;
}

/** Client-side hint only; the server validates authoritatively. */
function regexHint(pattern: string): string | null {
  try {
    new RegExp(pattern);
    return null;
  } catch {
    return "this pattern does not compile as a JavaScript regex (the server may still accept it)";
  }
}

/**
 * Edits the check as it was when opened. If the check changes underneath
 * (e.g. an agent re-proposes), the form is not reset: a banner asks the
 * human to reload, and Save stays disabled until they do, so a save can never
 * approve a definition the human has not seen.
 */
export default function CheckEditor(props: Props) {
  const { check } = props;
  const [opened, setOpened] = useState<CheckDto | null>(check);
  const [generation, setGeneration] = useState(0);
  const stale = (check?.current_hash ?? null) !== (opened?.current_hash ?? null);
  return (
    <CheckForm
      key={generation}
      {...props}
      check={opened}
      stale={stale}
      onReload={() => {
        setOpened(check);
        setGeneration((g) => g + 1);
      }}
    />
  );
}

function CheckForm({
  taskId,
  role,
  check,
  onSaved,
  onCancel,
  stale,
  onReload,
}: Props & { stale: boolean; onReload: () => void }) {
  const def = check?.def ?? DEFAULT_DEF;
  const [command, setCommand] = useState(def.command ?? "");
  const [dir, setDir] = useState(def.working_dir ?? "");
  const [kind, setKind] = useState<SchedKind>(def.schedule.type);
  const [onceAt, setOnceAt] = useState(
    def.schedule.type === "once" ? toLocalInput(def.schedule.at) : "",
  );
  const [everyMin, setEveryMin] = useState(
    String(def.schedule.type === "interval" ? def.schedule.every_secs / 60 : 60),
  );
  const [cron, setCron] = useState(def.schedule.type === "cron" ? def.schedule.expr : "");
  const [conds, setConds] = useState<Condition[]>(def.conditions);
  const [comb, setComb] = useState<Combinator>(def.combinator);
  const [notify, setNotify] = useState<NotifyMode>(def.notify_mode);
  const [launcherId, setLauncherId] = useState<string>(
    def.handoff_launcher_id == null ? "" : String(def.handoff_launcher_id),
  );
  const [launchers, setLaunchers] = useState<LauncherDto[]>([]);
  const [timeout, setTimeoutSecs] = useState(String(def.timeout_secs));
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    api.listLaunchers()
      .then((l) => live && setLaunchers(l))
      .catch(() => live && setLaunchers([]));
    return () => {
      live = false;
    };
  }, []);
  // Enabled launchers only; the one already stored stays listed so an edit
  // never silently swaps it (the backend refuses it if it became unusable).
  const choices = launchers.filter(
    (l) => l.enabled || String(l.id) === String(def.handoff_launcher_id ?? ""),
  );

  const setCond = (i: number, c: Condition) => setConds(conds.map((x, j) => (j === i ? c : x)));

  // Only a ready check that hands off may go without a command: it just waits
  // for the blockers to clear, so its schedule and conditions don't apply.
  const commandless = role === "ready" && notify === "on_match_handoff" && command.trim() === "";

  function build(): CheckDef | string {
    if (command.trim() === "" && notify === "on_match_complete") {
      return "Only \"Complete the task\" needs a command to verify it.";
    }
    let schedule: CheckDef["schedule"];
    if (commandless) {
      schedule = DEFAULT_DEF.schedule;
    } else if (kind === "interval") {
      const secs = Math.round(Number(everyMin) * 60);
      if (!Number.isFinite(secs) || secs < 60) return "Interval must be at least 60 seconds.";
      schedule = { type: "interval", every_secs: secs };
    } else if (kind === "once") {
      // The input only holds minutes: if it still shows the original time,
      // keep the original instant (seconds included) rather than truncating it.
      const original = def.schedule.type === "once" ? def.schedule.at : null;
      const at =
        original && onceAt === toLocalInput(original) ? original : fromLocalInput(onceAt);
      if (!at) return "Pick a date and time for the one-off run.";
      schedule = { type: "once", at };
    } else {
      if (!cron.trim()) return "Enter a cron expression.";
      schedule = { type: "cron", expr: cron.trim() };
    }
    const t = Number(timeout);
    if (!Number.isInteger(t) || t < 1 || t > 3600) return "Timeout must be between 1 and 3600 seconds.";
    for (const c of commandless ? [] : conds) {
      if (c.type === "exit_code" || c.type === "number") {
        if (!Number.isFinite(c.value)) return "Condition values must be numbers.";
      }
    }
    if (notify === "on_match_handoff" && launcherId === "") {
      return "Choose a launcher to hand off to.";
    }
    return {
      command: command.trim() === "" ? null : command,
      working_dir: dir.trim() === "" ? null : dir.trim(),
      schedule,
      conditions: commandless ? [] : conds,
      combinator: commandless ? "all" : comb,
      notify_mode: notify,
      timeout_secs: t,
      ...(notify === "on_match_handoff" ? { handoff_launcher_id: Number(launcherId) } : {}),
    };
  }

  async function save() {
    if (stale) return;
    const built = build();
    if (typeof built === "string") {
      setError(built);
      return;
    }
    setBusy(true);
    try {
      await api.setCheck(taskId, role, built);
      setError(null);
      onSaved();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function runNow() {
    if (!check) return;
    try {
      await api.runNow(check.id);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <form
      className="check-editor"
      aria-label="Check editor"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      {stale && (
        <p className="warning" role="status">
          This check changed since you opened it — reload to review{" "}
          <button type="button" onClick={onReload}>Reload</button>
        </p>
      )}
      {check && (
        <p>
          <span className={`chip ${chipClass(check)}`}>{chipLabel(check)}</span>{" "}
          <button type="button" onClick={() => void runNow()}>Run now</button>
        </p>
      )}
      <label>
        {role === "ready"
          ? "Command (optional; leave empty for a plain recurring reminder, or to hand off as soon as nothing is blocking)"
          : "Command (optional; leave empty for a plain recurring reminder)"}
        <textarea aria-label="Command" className="mono" rows={Math.max(3, command.split("\n").length)}
          value={command} onChange={(e) => setCommand(e.target.value)} spellCheck={false} />
      </label>
      {hasHiddenChars(command) && <CommandText text={command} />}
      {!commandless && (<>
      <label>
        Working directory
        <input value={dir} onChange={(e) => setDir(e.target.value)} />
      </label>
      {hasHiddenChars(dir) && <CommandText text={dir} testId="editor-working-dir" what="Working directory" />}
      <label>
        Schedule
        <select value={kind} onChange={(e) => setKind(e.target.value as SchedKind)}>
          <option value="once">Once</option>
          <option value="interval">Every N minutes</option>
          <option value="cron">Cron</option>
        </select>
      </label>
      {kind === "interval" && (
        <label>
          Every (minutes)
          <input value={everyMin} inputMode="decimal" onChange={(e) => setEveryMin(e.target.value)} />
        </label>
      )}
      {kind === "once" && (
        <label>
          At
          <input type="datetime-local" value={onceAt} onChange={(e) => setOnceAt(e.target.value)} />
        </label>
      )}
      {kind === "cron" && (
        <label>
          Cron expression
          <input value={cron} onChange={(e) => setCron(e.target.value)} />
        </label>
      )}
      <fieldset>
        <legend>Conditions</legend>
        <label>
          Match
          <select value={comb} onChange={(e) => setComb(e.target.value as Combinator)}>
            <option value="all">All</option>
            <option value="any">Any</option>
          </select>
        </label>
        {conds.map((c, i) => {
          const n = i + 1;
          return (
            <div key={i} className="condition">
              <select aria-label={`Condition ${n} type`} value={c.type}
                onChange={(e) => setCond(i, blank(e.target.value as Condition["type"]))}>
                <option value="exit_code">Exit code</option>
                <option value="contains">Output contains</option>
                <option value="regex">Output matches regex</option>
                <option value="number">Number in output</option>
              </select>
              {c.type === "contains" && (
                <input aria-label={`Condition ${n} text`} value={c.text}
                  onChange={(e) => setCond(i, { ...c, text: e.target.value })} />
              )}
              {(c.type === "regex" || c.type === "number") && (
                <input aria-label={`Condition ${n} pattern`} value={c.pattern}
                  onChange={(e) => setCond(i, { ...c, pattern: e.target.value })} />
              )}
              {(c.type === "exit_code" || c.type === "number") && (
                <>
                  <select aria-label={`Condition ${n} operator`} value={c.op}
                    onChange={(e) => setCond(i, { ...c, op: e.target.value as CmpOp })}>
                    {OPS.map((o) => <option key={o} value={o}>{OP_LABEL[o]}</option>)}
                  </select>
                  <input aria-label={`Condition ${n} value`} type="number" value={c.value}
                    onChange={(e) => setCond(i, { ...c, value: e.target.valueAsNumber })} />
                </>
              )}
              <button type="button" onClick={() => setConds(conds.filter((_, j) => j !== i))}>
                Remove condition {n}
              </button>
              {(c.type === "regex" || c.type === "number") && regexHint(c.pattern) && (
                <span className="hint">{regexHint(c.pattern)}</span>
              )}
            </div>
          );
        })}
        <button type="button" onClick={() => setConds([...conds, blank("exit_code")])}>
          Add condition
        </button>
      </fieldset>
      </>)}
      <fieldset>
        <legend>Notify</legend>
        <label>
          <input type="radio" name="notify-mode" checked={notify === "always"}
            onChange={() => setNotify("always")} />
          Every run
        </label>
        <label>
          <input type="radio" name="notify-mode" checked={notify === "on_match"}
            onChange={() => setNotify("on_match")} />
          When conditions match
        </label>
        {role === "done" && (
          <label>
            <input type="radio" name="notify-mode" checked={notify === "on_match_complete"}
              onChange={() => setNotify("on_match_complete")} />
            Complete the task
          </label>
        )}
        {role === "ready" && (
          <label>
            <input type="radio" name="notify-mode" checked={notify === "on_match_handoff"}
              onChange={() => setNotify("on_match_handoff")} />
            On match → hand off to
          </label>
        )}{" "}
        {role === "ready" && notify === "on_match_handoff" && (
          <select aria-label="Hand-off launcher" value={launcherId}
            onChange={(e) => setLauncherId(e.target.value)}>
            <option value="">Choose a launcher…</option>
            {choices.map((l) => (
              <option key={l.id} value={l.id}>{l.name}{l.enabled ? "" : " (disabled)"}</option>
            ))}
          </select>
        )}
      </fieldset>
      {!commandless && (
        <label>
          Timeout (seconds)
          <input value={timeout} inputMode="numeric" onChange={(e) => setTimeoutSecs(e.target.value)} />
        </label>
      )}
      {error && <p className="error" role="alert">{error}</p>}
      <button type="submit" disabled={busy || stale}>Save</button>
      {onCancel && <button type="button" onClick={onCancel}>Cancel</button>}
      {/* Runs the form as it is now, unsaved; changes nothing. */}
      <CheckTest role={role} def={build()} />
    </form>
  );
}

function blank(type: Condition["type"]): Condition {
  switch (type) {
    case "exit_code":
      return { type, op: "eq", value: 0 };
    case "contains":
      return { type, text: "" };
    case "regex":
      return { type, pattern: "" };
    case "number":
      return { type, pattern: "", op: "gt", value: 0 };
  }
}
