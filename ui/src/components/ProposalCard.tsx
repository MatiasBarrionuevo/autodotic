import { formatDateTime } from "../dates";
import { shortPr } from "../pr";
import { STATUS_LABEL } from "../status";
import type { ProposalDto, ProposalField, Task } from "../types";
import ConfirmButton from "./ConfirmButton";

interface Props {
  task: Task;
  proposal: ProposalDto;
  hasCheck: boolean;
  /** Receives the proposal id and the version that was rendered. */
  onApprove: (id: number, version: number) => void;
  onReject: (id: number) => void;
  /** Disables Approve/Reject while an action is in flight. */
  disabled?: boolean;
  /** When given, the task title is a link (Approvals view). */
  onOpenTask?: (id: number) => void;
}

const FIELD_ORDER: ProposalField[] = [
  "title", "notes", "due_at", "remind_at", "project", "tags", "status",
  "blockers_removed", "pr_url", "review_required", "ticket", "branch", "out_of_scope",
];

const LABELS: Record<ProposalField, string> = {
  title: "title",
  notes: "notes",
  due_at: "due",
  remind_at: "remind",
  project: "project",
  tags: "tags",
  status: "status",
  blockers_removed: "blockers",
  pr_url: "PR",
  review_required: "review",
  ticket: "Ticket",
  branch: "Branch",
  out_of_scope: "Out of scope",
};

/** A blocker ref (`#30` or a PR URL) as shown on a row. */
const refLabel = (r: unknown) => shortPr(String(r));

/**
 * Fields that read as an action rather than a before/after pair, rendered from
 * the value alone (a `blockers_removed` base is null).
 */
function actionLines(f: ProposalField, v: unknown): string[] | null {
  if (f === "blockers_removed") {
    return (Array.isArray(v) ? v : []).map((r) => `Remove blocker ${refLabel(r)}`);
  }
  if (f === "pr_url") return [v === null || v === undefined || v === "" ? "PR → (none)" : `PR → ${shortPr(String(v))}`];
  if (f === "review_required") return [v ? "Turn on review" : "Turn off review"];
  return null;
}

type DiffLine = { kind: " " | "+" | "-"; text: string };

/** Line diff via longest common subsequence. */
export function lineDiff(before: string, after: string): DiffLine[] {
  const a = before === "" ? [] : before.split("\n");
  const b = after === "" ? [] : after.split("\n");
  const lcs: number[][] = Array.from({ length: a.length + 1 }, () => new Array(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lcs[i][j] = a[i] === b[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      out.push({ kind: " ", text: a[i] });
      i++;
      j++;
    } else if (lcs[i + 1][j] >= lcs[i][j + 1]) {
      out.push({ kind: "-", text: a[i++] });
    } else {
      out.push({ kind: "+", text: b[j++] });
    }
  }
  while (i < a.length) out.push({ kind: "-", text: a[i++] });
  while (j < b.length) out.push({ kind: "+", text: b[j++] });
  return out;
}

const STATUS_WORD: Record<string, string> = STATUS_LABEL;

const isDate = (f: ProposalField) => f === "due_at" || f === "remind_at";

function show(field: ProposalField, v: unknown): string {
  if (v === null || v === undefined || v === "") return "(none)";
  if (isDate(field)) return formatDateTime(String(v));
  if (field === "status") return STATUS_WORD[String(v)] ?? String(v);
  if (field === "tags") return Array.isArray(v) && v.length ? v.join(", ") : "(none)";
  return String(v);
}

export function timeAgo(iso: string, now: number = Date.now()): string {
  const mins = Math.max(0, Math.floor((now - new Date(iso).getTime()) / 60000));
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins} min ago`;
  const h = Math.floor(mins / 60);
  if (h < 24) return `${h} h ago`;
  return `${Math.floor(h / 24)} d ago`;
}

function hints(task: Task, proposal: ProposalDto, hasCheck: boolean): string[] {
  const out: string[] = [];
  const due = proposal.changes.due_at?.value;
  const remind = proposal.changes.remind_at?.value;
  if (typeof due === "string" && hasCheck) {
    out.push(`Check now stops at ${formatDateTime(due)}`);
  }
  if (typeof remind === "string") {
    out.push(`Reminder fires at ${formatDateTime(remind)}`);
  }
  const handoffAt = task.handoff.at;
  if (typeof due === "string" && task.handoff.state === "scheduled" && handoffAt && new Date(handoffAt) > new Date(due)) {
    out.push(`Time hand-off at ${formatDateTime(handoffAt)} is after the new due time`);
  }
  return out;
}

export default function ProposalCard({ task, proposal, hasCheck, onApprove, onReject, onOpenTask, disabled }: Props) {
  const fields = FIELD_ORDER.filter((f) => proposal.changes[f]);
  const stale = proposal.stale_fields;
  const n = fields.length;
  return (
    <article className="approval-card proposal-card">
      {onOpenTask ? (
        <h3 className="card-title">
          <button className="link" onClick={() => onOpenTask(task.id)}>{task.title}</button>{" "}
          <span className="muted card-meta">
            {n} {n === 1 ? "change" : "changes"}, {timeAgo(proposal.updated_at)}
          </span>
        </h3>
      ) : (
        <p className="muted card-meta">
          {n} {n === 1 ? "change" : "changes"}, proposed {timeAgo(proposal.updated_at)}
        </p>
      )}
      <dl className="proposal-fields">
        {fields.map((f) => {
          const c = proposal.changes[f]!;
          const lines = actionLines(f, c.value);
          return (
            <div key={f} className="proposal-field" data-field={f}>
              <dt>{LABELS[f]}</dt>
              <dd>
                {lines ? (
                  lines.map((l) => <div key={l} className="diff-add">{l}</div>)
                ) : f === "notes" || f === "out_of_scope" ? (
                  <pre className="diff">
                    {lineDiff(String(c.base ?? ""), String(c.value ?? "")).map((l, i) => (
                      <div key={i} className={`diff-${l.kind === "+" ? "add" : l.kind === "-" ? "del" : "same"}`}>
                        {l.kind} {l.text}
                      </div>
                    ))}
                  </pre>
                ) : (
                  <>
                    <span className="diff-del">{show(f, c.base)}</span>
                    <span className="arrow" aria-hidden="true"> → </span>
                    <span className="diff-add">{show(f, c.value)}</span>
                  </>
                )}
              </dd>
            </div>
          );
        })}
      </dl>
      {hints(task, proposal, hasCheck).map((h) => (
        <p key={h} className="hint">{h}</p>
      ))}
      {stale.length > 0 && (
        <p className="hint" role="alert">Changed since proposed: {stale.map((f) => LABELS[f]).join(", ")}</p>
      )}
      <div className="actions">
        {stale.length === 0 && (
          <button className="primary" disabled={disabled} onClick={() => onApprove(proposal.id, proposal.version)}>Approve</button>
        )}
        <ConfirmButton
          disabled={disabled}
          label="Reject"
          question="Reject this proposal?"
          confirmLabel="Yes, reject"
          onConfirm={() => onReject(proposal.id)}
        />
      </div>
    </article>
  );
}
