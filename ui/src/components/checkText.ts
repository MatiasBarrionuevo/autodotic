import type { CheckDef, CmpOp, Condition, Schedule } from "../types";
import { formatDateTime } from "../dates";

export const OP_LABEL: Record<CmpOp, string> = {
  eq: "=",
  ne: "≠",
  gt: ">",
  ge: "≥",
  lt: "<",
  le: "≤",
};

export function describeSchedule(s: Schedule): string {
  switch (s.type) {
    case "once":
      return `Once at ${formatDateTime(s.at)}`;
    case "interval": {
      if (s.every_secs % 3600 === 0) return `Every ${s.every_secs / 3600} h`;
      if (s.every_secs % 60 === 0) return `Every ${s.every_secs / 60} min`;
      return `Every ${s.every_secs} s`;
    }
    case "cron":
      return `Cron: ${s.expr}`;
  }
}

export function describeCondition(c: Condition): string {
  switch (c.type) {
    case "exit_code":
      return `exit code ${OP_LABEL[c.op]} ${c.value}`;
    case "contains":
      return `output contains "${c.text}"`;
    case "regex":
      return `output matches /${c.pattern}/`;
    case "number":
      return `number matching /${c.pattern}/ ${OP_LABEL[c.op]} ${c.value}`;
  }
}

export const describeNotify = (m: CheckDef["notify_mode"]) =>
  m === "always"
    ? "Notify on every run"
    : m === "on_match"
      ? "Notify when conditions match"
      : m === "on_match_complete"
        ? "Notify when conditions match, then mark the task done"
        : "Notify when conditions match, then hand off to an agent";
