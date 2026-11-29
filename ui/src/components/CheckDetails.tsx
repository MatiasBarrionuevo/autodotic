import CommandText from "./hiddenChars";
import { describeCondition, describeNotify, describeSchedule } from "./checkText";
import type { CheckDto } from "../types";

/** Everything a check will do: shown wherever a human can approve it. */
export default function CheckDetails({ check, commandTestId }: { check: CheckDto; commandTestId?: string }) {
  const { def } = check;
  return (
    <>
      {def.command === null ? (
        <p className="muted">No command (reminder only)</p>
      ) : (
        <CommandText text={def.command} testId={commandTestId ?? "check-command"} />
      )}
      <dl>
        <dt>Working directory</dt>
        <dd>{def.working_dir ?? <em>default</em>}</dd>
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
