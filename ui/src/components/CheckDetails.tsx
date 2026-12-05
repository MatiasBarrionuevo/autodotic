import CommandText, { hasHiddenChars } from "./hiddenChars";
import { describeCondition, describeNotify, describeSchedule } from "./checkText";
import type { CheckDto, LauncherDto } from "../types";

/** True when a hand-off check's launcher is known (so its command is shown).
 * Always true for checks that don't hand off. */
export function handoffResolved(check: CheckDto, launchers: LauncherDto[] | null | undefined): boolean {
  const { def } = check;
  if (def.notify_mode !== "on_match_handoff") return true;
  return !!launchers?.some((l) => l.id === def.handoff_launcher_id);
}

/** Everything a check will do: shown wherever a human can approve it. */
export default function CheckDetails({
  check,
  commandTestId,
  launchers,
}: {
  check: CheckDto;
  commandTestId?: string;
  /** Needed to show what a hand-off check will launch. */
  /** null/undefined = not loaded (or failed to load), distinct from "not found". */
  launchers?: LauncherDto[] | null;
}) {
  const { def } = check;
  const handoffId = def.notify_mode === "on_match_handoff" ? (def.handoff_launcher_id ?? null) : null;
  const launcher = handoffId === null ? undefined : launchers?.find((l) => l.id === handoffId);
  return (
    <>
      {def.command === null ? (
        <p className="muted">
          {check.role === "ready" && def.notify_mode === "on_match_handoff"
            ? "No command: hands off as soon as nothing is blocking the task"
            : "Reminder only"}
        </p>
      ) : (
        <CommandText text={def.command} testId={commandTestId ?? "check-command"} />
      )}
      {def.notify_mode === "on_match_handoff" && (
        <>
          {launcher ? (
            <>
              <p>On match: hand off to {launcher.name}{launcher.enabled ? "" : " (disabled)"}</p>
              <CommandText text={launcher.command} testId="handoff-launcher-command" />
            </>
          ) : !launchers ? (
            <p className="warning">On match: hand off to an agent (launcher details unavailable)</p>
          ) : (
            <p className="warning">
              On match: hand off to launcher #{handoffId ?? "?"} (not found)
            </p>
          )}
        </>
      )}
      <dl>
        <dt>Working directory</dt>
        <dd>
          {def.working_dir === null ? (
            <em>default</em>
          ) : hasHiddenChars(def.working_dir) ? (
            <CommandText text={def.working_dir} testId="check-working-dir" what="Working directory" />
          ) : (
            def.working_dir
          )}
        </dd>
        <dt>Schedule</dt>
        <dd>{describeSchedule(def.schedule)}</dd>
        <dt>Conditions ({def.combinator === "all" ? "all must match" : "any may match"})</dt>
        <dd>
          {def.conditions.length === 0 ? (
            <em>none</em>
          ) : (
            <ul>
              {def.conditions.map((c, i) => <li key={i}>{describeCondition(c)}</li>)}
            </ul>
          )}
        </dd>
        <dt>Notifications</dt>
        <dd>{describeNotify(def.notify_mode)}</dd>
        <dt>Timeout</dt>
        <dd>{def.timeout_secs} s</dd>
      </dl>
    </>
  );
}
