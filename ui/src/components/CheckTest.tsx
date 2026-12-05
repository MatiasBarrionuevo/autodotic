import { useEffect, useRef, useState } from "react";
import * as api from "../api";
import type { CheckDef, CheckRole, TestOutcome } from "../types";
import ConfirmButton from "./ConfirmButton";
import { describeCondition } from "./checkText";
import { hasHiddenChars } from "./hiddenChars";

interface Props {
  role: CheckRole;
  /** The definition to run; a string is the form's validation error. */
  def: CheckDef | string;
}

interface Tested {
  outcome: TestOutcome;
  /** The definition that ran, to spot later form edits. */
  key: string;
  def: CheckDef;
}

function exitText(o: TestOutcome["output"]): string {
  if (o.timed_out) return "Timed out";
  if (o.exit_code === null) return "Didn't start";
  return `Exit code ${o.exit_code}`;
}

/**
 * "Test": runs the definition once and shows what a real run would decide.
 * Nothing is saved, recorded, notified, handed off or completed.
 */
export default function CheckTest({ role, def }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [tested, setTested] = useState<Tested | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const noCommand = typeof def !== "string" && def.command === null;
  const hiddenCommand = typeof def !== "string" && def.command !== null && hasHiddenChars(def.command);
  const hiddenDir = typeof def !== "string" && def.working_dir !== null && hasHiddenChars(def.working_dir);
  const hidden = hiddenCommand || hiddenDir;
  const currentKey = typeof def === "string" ? null : JSON.stringify(def);

  async function run() {
    if (typeof def === "string") {
      setError(def);
      return;
    }
    const ran = def;
    setBusy(true);
    setError(null);
    try {
      const outcome = await api.testCheck(role, ran);
      if (!mounted.current) return;
      setTested({ outcome, key: JSON.stringify(ran), def: ran });
    } catch (e) {
      if (!mounted.current) return;
      setError(String(e));
    } finally {
      if (mounted.current) setBusy(false);
    }
  }

  const label = busy ? "Testing…" : "Test";
  const disabled = busy || noCommand;
  return (
    <div className="check-test">
      {hidden && !busy ? (
        <ConfirmButton
          label="Test"
          question={
            hiddenCommand
              ? "Run this command with hidden characters?"
              : "Run this check? Its working directory has hidden characters."
          }
          confirmLabel="Run it"
          disabled={disabled}
          onConfirm={run}
        />
      ) : (
        <button type="button" disabled={disabled} onClick={() => void run()}>
          {label}
        </button>
      )}
      {noCommand && <span className="muted"> Nothing to test: this check has no command.</span>}
      {error && <p className="error">{error}</p>}
      {tested && (
        <section className="test-result" role="region" aria-label="Test result">
          {currentKey !== tested.key && (
            <p className="warning">Out of date — the form changed since this test.</p>
          )}
          <p>
            <strong className={tested.outcome.matched ? "ok" : "bad"}>
              {tested.outcome.matched ? "Would match" : "Wouldn't match"}
            </strong>
            {" · "}
            {exitText(tested.outcome.output)}
            {" · "}
            {(tested.outcome.duration_ms / 1000).toFixed(1)} s
          </p>
          {tested.def.conditions.length > 0 && (
            <ul className="test-conditions">
              {tested.def.conditions.map((c, i) => (
                <li key={i}>
                  {tested.outcome.conditions[i] ? "✓" : "✗"} {describeCondition(c)}
                </li>
              ))}
            </ul>
          )}
          {tested.outcome.output.stdout && <pre className="mono">{tested.outcome.output.stdout}</pre>}
          {tested.outcome.output.stderr && <pre className="mono stderr">{tested.outcome.output.stderr}</pre>}
          {tested.outcome.output.truncated && <p className="muted">Output truncated</p>}
        </section>
      )}
    </div>
  );
}
