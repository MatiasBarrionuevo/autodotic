import { useCallback, useEffect, useRef, useState } from "react";
import { STATUS_LABEL } from "../status";
import * as api from "../api";
import ActivityList, { actorName } from "../components/ActivityList";
import BlockersEditor from "../components/BlockersEditor";
import CheckEditor, { chipClass, chipLabel, isStopped } from "../components/CheckEditor";
import CheckDetails, { handoffResolved } from "../components/CheckDetails";
import CheckTest from "../components/CheckTest";
import ConfirmButton from "../components/ConfirmButton";
import CheckRuns from "../components/CheckRuns";
import AgentWorkPanel from "../components/AgentWorkPanel";
import HandoffPanel from "../components/HandoffPanel";
import ProposalCard from "../components/ProposalCard";
import { shortPr } from "../pr";
import { generate } from "../branch";
import { nextStep } from "../nextStep";
import { formatDateTime, formatRelative, formatShort, fromLocalInput, toLocalInput } from "../dates";
import type { AgentPolicy, CheckDto, CheckRole, LauncherDto, PrInfo, Project, Task, TaskDetailDto, TaskPatch, TaskWorkspaceDto } from "../types";

interface Props {
  taskId: number;
  /** Bumped by the parent whenever data changed elsewhere; reloads the detail. */
  version: number;
  /** Called after the task was deleted (the parent clears the selection). */
  onDeleted?: () => void;
  /** Closes the detail pane. */
  onClose?: () => void;
  /** Called after this pane changed the task, so lists and counts refresh. */
  onChanged?: () => void;
  /** Opens the Projects view. */
  onOpenProjects?: () => void;
  /** All tasks, for picking a blocker (the list the quick-jump searches). */
  tasks?: Task[];
}

const parseTags = (s: string) =>
  s.split(",").map((t) => t.trim()).filter(Boolean);

export default function TaskDetail({ taskId, version, onDeleted, onClose, onChanged, onOpenProjects, tasks = [] }: Props) {
  const [detail, setDetail] = useState<TaskDetailDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);
  const [projects, setProjects] = useState<Project[]>([]);
  // The branch prefix (for the placeholder preview) and whether a live
  // workspace holds the branch.
  const [owner, setOwner] = useState("");
  const [workspaces, setWorkspaces] = useState<TaskWorkspaceDto[]>([]);
  // A proposal approve/reject is in flight (guards double clicks).
  const [busy, setBusy] = useState(false);
  // Optional fields the user asked to see while still empty.
  const [shown, setShown] = useState<Set<OptionalField>>(new Set());
  // Automation starts open when the task has any; then it follows the user.
  const [autoOpen, setAutoOpen] = useState<boolean | null>(null);

  // Only the most recent load may touch state, so a slow response for a
  // previously selected task can't render under the current selection.
  const loadSeq = useRef(0);
  const load = useCallback(async () => {
    const seq = ++loadSeq.current;
    try {
      const d = await api.getTask(taskId);
      if (seq !== loadSeq.current) return;
      setDetail(d);
      setError(null);
    } catch (e) {
      if (seq === loadSeq.current) setError(String(e));
    }
  }, [taskId]);

  useEffect(() => {
    void load();
  }, [load, version]);

  useEffect(() => {
    let live = true;
    api.listLaunchers()
      .then((l) => live && setLaunchers(l))
      .catch(() => live && setLaunchers(null));
    return () => {
      live = false;
    };
  }, [version]);

  useEffect(() => {
    let live = true;
    api.listProjects()
      .then((p) => live && setProjects(p))
      .catch(() => live && setProjects([]));
    return () => {
      live = false;
    };
  }, [version]);

  useEffect(() => {
    let live = true;
    api.getSettings()
      .then((s) => live && setOwner(s.branch_owner ?? ""))
      .catch(() => live && setOwner(""));
    return () => {
      live = false;
    };
  }, [version]);

  const updatedAt = detail?.task.updated_at;
  useEffect(() => {
    let live = true;
    api.taskWorkspaces(taskId)
      .then((w) => live && setWorkspaces(w.filter((x) => x.removed_at === null)))
      .catch(() => live && setWorkspaces([]));
    return () => {
      live = false;
    };
  }, [taskId, version, updatedAt]);

  /** Saves one field; resolves to the error to show next to it, or null. */
  async function saveField(patch: TaskPatch): Promise<string | null> {
    try {
      await api.updateTask(taskId, patch);
      await load();
      onChanged?.();
      return null;
    } catch (e) {
      return String(e).replace(/^invalid: /, "");
    }
  }

  async function save(patch: TaskPatch) {
    try {
      await api.updateTask(taskId, patch);
      await load();
      onChanged?.();
    } catch (e) {
      setError(String(e));
    }
  }

  async function deleteTask() {
    try {
      await api.deleteTask(taskId);
      onDeleted?.();
    } catch (e) {
      setError(String(e));
    }
  }

  async function checkAction(fn: () => Promise<unknown>) {
    try {
      await fn();
      setError(null);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  async function proposalAction(fn: () => Promise<unknown>) {
    if (busy) return;
    setBusy(true);
    try {
      await checkAction(fn);
    } finally {
      setBusy(false);
    }
  }

  async function checkPr(url: string) {
    try {
      await api.checkPrNow(url);
      setError(null);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  if (error && !detail) return <section aria-label="Task detail" className="detail"><p className="error">{error}</p></section>;
  if (!detail) return <section aria-label="Task detail" className="detail" />;

  const { task, comments, activity } = detail;
  const { ready, done } = detail.checks;
  const proposals = detail.proposals ?? [];
  const byAgent = new Map<string, number>();
  for (const p of proposals) byAgent.set(p.agent, (byAgent.get(p.agent) ?? 0) + Object.keys(p.changes).length);
  const live = task.status === "open" || task.status === "in_progress";
  const active = live || task.status === "awaiting_review";
  // While an active task is held, the core pauses both its checks.
  const inReview = task.status === "awaiting_review";
  const checksPaused = !active
    ? null
    : inReview
      ? "Paused while the task is awaiting review"
      : detail.blocked
        ? "Paused while the task is blocked"
        : null;
  // A command-less "When ready" check waiting for blockers isn't paused:
  // waiting is what it does (the Hand off panel says on what).
  const whenReady = ready !== null && ready.def.command === null && ready.def.notify_mode === "on_match_handoff";
  const readyPaused = whenReady && !inReview ? null : checksPaused;
  const autoOpenNow = autoOpen ?? hasAutomation(detail, workspaces.length > 0);
  const step = nextStep(detail, launchers);
  const projectRow = task.project ? projects.find((p) => p.name === task.project) : undefined;
  const reveal = (f: OptionalField) => setShown((s) => new Set(s).add(f));
  const visible = (f: OptionalField) => shown.has(f) || hasValue(task, f);
  const hidden = OPTIONAL_FIELDS.filter((f) => !visible(f));
  const autoSummary = automationSummary(detail, workspaces.length > 0);
  return (
    <section aria-label="Task detail" className="detail">
      <div className="detail-top">
        <span className="task-id">#{task.id}</span>
        <span className="muted">
          {task.created_by === "human" ? "Added by you" : <>Added by <span className="agent-name">{actorName(task.created_by)}</span></>}
          {" "}{formatShort(task.created_at)}
        </span>
        {onClose && (
          <button className="icon close" aria-label="Close task" title="Close (Esc)" onClick={onClose}>×</button>
        )}
      </div>
      {error && <p className="error" role="alert">{error}</p>}

      {/* key remounts the fields when the stored value changes underneath */}
      <label className="title-input">
        <span className="sr-only">Title</span>
        <textarea key={`title-${task.updated_at}`} defaultValue={task.title} rows={1} spellCheck={false}
          ref={autoGrow} onInput={(e) => autoGrow(e.currentTarget)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              e.currentTarget.blur();
            }
          }}
          onBlur={(e) => {
            const v = e.target.value.replace(/\s*\n\s*/g, " ");
            if (v.trim() && v !== task.title) void save({ title: v.trim() });
          }} />
      </label>

      {step && (
        <p className={`next-step ${step.tone}`} role="status" aria-label="Next step">{step.text}</p>
      )}

      {proposals.length > 0 && (
        <div className="proposal-banner">
          {[...byAgent.entries()].map(([agent, n]) => (
            <p key={agent} className="banner-title">
              <strong>{agent}</strong> proposes {n} {n === 1 ? "change" : "changes"}. Nothing changes until you approve.
            </p>
          ))}
          {proposals.map((p) => (
            <ProposalCard
              key={p.id}
              task={task}
              proposal={p}
              hasCheck={ready !== null || done !== null}
              disabled={busy}
              onApprove={(id, v) => void proposalAction(() => api.approveProposal(id, v))}
              onReject={(id) => void proposalAction(() => api.rejectProposal(id))}
            />
          ))}
        </div>
      )}

      <div className="lifecycle">
        <StatusSteps status={task.status} />
        {task.status !== "cancelled" && (
          <div className="primary-actions">
            {task.status === "done" ? (
              <button onClick={() => void save({ status: "open" })}>Mark not done</button>
            ) : (
              <button className="primary" onClick={() => void save({ status: "done" })}>Mark done</button>
            )}
            {live && <button onClick={() => void save({ status: "awaiting_review" })}>Send to review</button>}
            {task.status === "awaiting_review" && (
              <button onClick={() => void save({ status: "open" })}>Back to open</button>
            )}
            <label className="review-toggle" title="When an agent finishes, the task waits in Review for you instead of closing.">
              <input type="checkbox" checked={task.review_required} disabled={!active}
                onChange={(e) => void save({ review_required: e.target.checked })} />
              Review before done
            </label>
          </div>
        )}
      </div>

      <PolicyControl policy={task.agent_policy} disabled={!live}
        disabledReason={live ? null : `Fixed while the task is ${STATUS_LABEL[task.status].toLowerCase()}.`}
        onChange={(agent_policy) => save({ agent_policy })} />

      <div className="fields">
        <label className="notes-field">
          <span>Notes</span>
          <textarea key={`notes-${task.updated_at}`} defaultValue={task.notes} placeholder="Add notes"
            onBlur={(e) => e.target.value !== task.notes && save({ notes: e.target.value })} />
        </label>
        <DateField key={`due-${task.updated_at}`} label="Due" iso={task.due_at}
          onCommit={(due_at) => save({ due_at })} />
        <DateField key={`remind-${task.updated_at}`} label="Remind" iso={task.remind_at}
          onCommit={(remind_at) => save({ remind_at })} />
        {visible("project") && (
          <TextField key={`project-${task.updated_at}`} label="Project" value={task.project ?? ""}
            autoFocus={shown.has("project") && !task.project}
            onCommit={(v) => v.trim() !== (task.project ?? "") && save({ project: v.trim() || null })} />
        )}
        {visible("pr") && (
          <PrField key={`pr-${task.updated_at}`} url={task.pr_url} pr={detail.pr}
            autoFocus={shown.has("pr") && !task.pr_url}
            onCommit={(pr_url) => save({ pr_url })} onCheck={(u) => void checkPr(u)} />
        )}
        {visible("ticket") && (
          <>
            <ErrorField key={`ticket-${task.updated_at}`} label="Ticket" value={task.ticket ?? ""}
              placeholder="PDS-123" autoFocus={shown.has("ticket") && !task.ticket && !task.branch}
              onCommit={(v) => {
                const t = v.trim();
                return t === (task.ticket ?? "") ? null : saveField({ ticket: t || null });
              }} />
            {/* The key includes the lock so the field remounts (read-only, with its note) when a workspace appears or goes. */}
            <ErrorField key={`branch-${task.updated_at}-${workspaces.length > 0}`} label="Branch" value={task.branch ?? ""}
              readOnly={workspaces.length > 0}
              note={workspaces.length > 0
                ? "In use by the workspace, so it can't change now."
                : !owner
                  ? "Set your branch prefix in Settings to name branches."
                  : task.branch === null || task.branch_generated
                    ? "Named from the ticket and title. Type to name it yourself."
                    : undefined}
              placeholder={owner ? generate(owner, task.ticket, task.title, task.id) : ""}
              onCommit={(v) => {
                const b = v.trim();
                return b === (task.branch ?? "") ? null : saveField({ branch: b || null });
              }} />
          </>
        )}
        {visible("tags") && (
          <TextField key={`tags-${task.updated_at}`} label="Tags (comma separated)" value={task.tags.join(", ")}
            autoFocus={shown.has("tags") && task.tags.length === 0}
            onCommit={(v) => v !== task.tags.join(", ") && save({ tags: parseTags(v) })} />
        )}
        {visible("out_of_scope") && (
          <label className="notes-field">
            <span>Out of scope</span>
            <textarea key={`oos-${task.updated_at}`} defaultValue={task.out_of_scope}
              placeholder="What an agent must not touch" autoFocus={shown.has("out_of_scope") && !task.out_of_scope}
              onBlur={(e) => e.target.value !== task.out_of_scope && save({ out_of_scope: e.target.value })} />
          </label>
        )}
        {hidden.length > 0 && (
          <div className="add-fields" role="group" aria-label="Add a field">
            {hidden.map((f) => (
              <button key={f} type="button" className="add-chip" onClick={() => reveal(f)}>
                + {FIELD_LABEL[f]}
              </button>
            ))}
          </div>
        )}
      </div>

      <details className="panel automation" open={autoOpenNow}
        onToggle={(e) => setAutoOpen((e.currentTarget as HTMLDetailsElement).open)}>
        <summary>
          <h3>Automation</h3>
          <span className="auto-summary">{autoSummary}</span>
        </summary>
        <p className="panel-hint">
          Lets an agent pick the task up once it's ready, and closes it when a check passes. Each step is optional.
        </p>
        <ol className="auto-steps">
          <li>
            <section aria-labelledby={`ready-h-${taskId}`}>
              <header className="panel-head">
                <h4 id={`ready-h-${taskId}`}>Ready when</h4>
                {detail.blocked && <span className="chip blocked">Blocked</span>}
              </header>
              <p className="panel-hint">Tasks and PRs that must finish first, and an optional check.</p>
              <BlockersEditor taskId={taskId} blockers={detail.blockers} tasks={tasks}
                disabled={!active} onChanged={() => { void load(); onChanged?.(); }} />
              <CheckSection role="ready" taskId={taskId} check={ready} launchers={launchers} version={version}
                paused={readyPaused} onChanged={load} onError={setError} />
            </section>
          </li>
          <li>
            <section aria-labelledby={`handoff-h-${taskId}`}>
              <header className="panel-head"><h4 id={`handoff-h-${taskId}`}>Hand off to an agent</h4></header>
              <p className="panel-hint">Makes the task Agent-ok and starts an agent with one of the project's launchers.</p>
              <HandoffPanel task={task} check={ready} blockers={detail.blockers} pr={detail.pr} launchers={launchers ?? []}
                projectId={projectRow?.id ?? null} projectName={task.project}
                onOpenProjects={onOpenProjects} onChanged={() => void load()} />
            </section>
          </li>
          <li>
            <section aria-labelledby={`done-h-${taskId}`}>
              <header className="panel-head"><h4 id={`done-h-${taskId}`}>Done when</h4></header>
              <p className="panel-hint">A command on a schedule that notifies you or completes the task when its output matches.</p>
              <CheckSection role="done" taskId={taskId} check={done} launchers={launchers} version={version}
                paused={checksPaused} onChanged={load} onError={setError} />
            </section>
          </li>
        </ol>
        <AgentWorkPanel task={task} projects={projects} onOpenProjects={onOpenProjects}
          reloadKey={`${version}|${task.updated_at}|${task.status}|${task.handoff.state}|${task.handoff.handed_off_at}`} />
      </details>

      <section className="panel" aria-labelledby={`comments-h-${taskId}`}>
        <h3 id={`comments-h-${taskId}`}>Comments</h3>
        {comments.length > 0 && (
          <ul className="comments">
            {comments.map((c) => (
              <li key={c.id}>
                <span className={c.author === "human" ? "who" : "who agent-name"}>{actorName(c.author)}</span>{" "}
                <span className="muted">{formatDateTime(c.created_at)}</span>
                <div className="comment-text">{c.text}</div>
              </li>
            ))}
          </ul>
        )}
        <CommentForm onAdd={async (text) => { await api.addComment(taskId, text); await load(); }} />
      </section>

      <details className="panel history">
        <summary><h3>History</h3></summary>
        <ActivityList entries={activity} />
      </details>

      <div className="danger-zone">
        {task.status === "cancelled" ? (
          <button onClick={() => void save({ status: "open" })}>Reopen task</button>
        ) : (
          <button onClick={() => void save({ status: "cancelled" })}>Cancel task</button>
        )}
        <ConfirmButton
          className="danger"
          label="Delete task"
          question="Delete this task? This cannot be undone."
          confirmLabel="Yes, delete"
          onConfirm={deleteTask}
        />
      </div>
    </section>
  );
}

/** Fields shown only once they have a value or the user asks for them. */
type OptionalField = "project" | "pr" | "ticket" | "tags" | "out_of_scope";
const OPTIONAL_FIELDS: OptionalField[] = ["project", "pr", "ticket", "tags", "out_of_scope"];
const FIELD_LABEL: Record<OptionalField, string> = {
  project: "Project",
  pr: "PR",
  ticket: "Ticket and branch",
  tags: "Tags",
  out_of_scope: "Out of scope",
};

function hasValue(t: Task, f: OptionalField): boolean {
  switch (f) {
    case "project": return !!t.project;
    case "pr": return !!t.pr_url;
    case "ticket": return !!t.ticket || !!t.branch;
    case "tags": return t.tags.length > 0;
    case "out_of_scope": return t.out_of_scope.trim() !== "";
  }
}

/** True when the task has any automation worth showing open. */
function hasAutomation(d: TaskDetailDto, liveWorkspace: boolean): boolean {
  const t = d.task;
  return d.blockers.length > 0 || d.checks.ready !== null || d.checks.done !== null
    || t.handoff.state !== "none" || t.claim !== null || liveWorkspace;
}

/** One line for the collapsed Automation header. */
function automationSummary(d: TaskDetailDto, liveWorkspace: boolean): string {
  const parts: string[] = [];
  const waiting = d.blockers.filter((b) => !b.cleared);
  if (waiting.length > 0) parts.push(`Blocked by ${waiting.map((b) => (b.blocker.kind === "pr" ? `PR ${b.label}` : b.label)).join(", ")}`);
  const r = d.checks.ready;
  if (r) parts.push(r.approval === "pending" ? "Ready check to approve" : "Ready check");
  if (d.task.handoff.state === "scheduled") parts.push("Hand-off scheduled");
  if (d.task.handoff.state === "failed") parts.push("Launch failed");
  const dn = d.checks.done;
  if (dn) parts.push(dn.approval === "pending" ? "Done check to approve" : "Done check");
  if (liveWorkspace) parts.push("Workspace");
  return parts.length > 0 ? parts.join(", ") : "Not set up";
}

const STEPS: { status: Task["status"]; label: string }[] = [
  { status: "open", label: "Open" },
  { status: "in_progress", label: "In progress" },
  { status: "awaiting_review", label: "Review" },
  { status: "done", label: "Done" },
];

/** Where the task is in its life, left to right. Cancelled sits outside the line. */
function StatusSteps({ status }: { status: Task["status"] }) {
  if (status === "cancelled") {
    return <p className="status-steps cancelled"><span className="step current">Cancelled</span></p>;
  }
  const at = STEPS.findIndex((s) => s.status === status);
  return (
    <ol className="status-steps" aria-label="Status">
      {STEPS.map((s, i) => (
        <li key={s.status} className={`step${i < at ? " past" : ""}${i === at ? " current" : ""}`}
          aria-current={i === at ? "step" : undefined}>
          {s.label}
        </li>
      ))}
    </ol>
  );
}

const ROLE_NAME: Record<CheckRole, string> = { ready: "ready", done: "done" };

/** One role's check: its summary, approval, run history and editor.
 * `paused` says why the check is paused while the task is held, if it is. */
function CheckSection({ role, taskId, check, launchers, version, paused, onChanged, onError }: {
  role: CheckRole;
  taskId: number;
  check: CheckDto | null;
  launchers: LauncherDto[] | null;
  version: number;
  paused: string | null;
  onChanged: () => Promise<void>;
  onError: (e: string | null) => void;
}) {
  const [editing, setEditing] = useState(false);
  const [running, setRunning] = useState(false);
  const [runsVersion, setRunsVersion] = useState(0);
  const name = ROLE_NAME[role];

  async function act(fn: () => Promise<unknown>) {
    try {
      await fn();
      onError(null);
      await onChanged();
    } catch (e) {
      onError(String(e));
    }
  }

  async function runNow(checkId: number) {
    setRunning(true);
    try {
      await api.runNow(checkId);
      onError(null);
      setRunsVersion((v) => v + 1);
      await onChanged();
    } catch (e) {
      onError(String(e));
    } finally {
      setRunning(false);
    }
  }

  return (
    <div className="check-section" aria-label={`${name} check`} role="group">
      {check && <p><span className={`chip ${chipClass(check)}`}>{chipLabel(check)}</span></p>}
      {editing ? (
        // Not keyed by hash: a change underneath must not silently swap the
        // form's contents; CheckEditor flags it and blocks Save instead.
        <CheckEditor
          taskId={taskId}
          role={role}
          check={check}
          onSaved={() => { setEditing(false); void onChanged(); }}
          onCancel={() => setEditing(false)}
        />
      ) : (
        <>
          {check && (
            <>
              <CheckDetails check={check} launchers={launchers} commandTestId="check-summary-command" />
              {paused && <p className="muted">{paused}</p>}
              <div className="actions">
                {check.approval !== "approved" && (
                  // The hash is that of the exact check rendered above.
                  <button
                    className="primary"
                    disabled={!handoffResolved(check, launchers)}
                    onClick={() => void act(() => api.approveCheck(check.id, check.current_hash))}
                  >
                    Approve
                  </button>
                )}
                {check.approval === "pending" && (
                  <button onClick={() => void act(() => api.rejectCheck(check.id))}>Reject</button>
                )}
                {check.approval === "approved" && !check.paused && !isStopped(check) && check.def.command !== null && (
                  <button disabled={running || paused !== null} title={paused ?? undefined}
                    onClick={() => void runNow(check.id)}>
                    {running ? "Running…" : "Run now"}
                  </button>
                )}
              </div>
              {check.approval !== "approved" && <CheckTest role={check.role} def={check.def} />}
            </>
          )}
          <div className="actions">
            <button onClick={() => setEditing(true)}>{check ? `Edit ${name} check` : `Add ${name} check`}</button>
            {check && (
              <ConfirmButton
                className="danger"
                label={`Remove ${name} check`}
                question="Remove this check and its run history?"
                confirmLabel="Yes, remove"
                onConfirm={() => act(() => api.deleteCheck(check.id))}
              />
            )}
          </div>
        </>
      )}
      {check && check.def.command !== null && <CheckRuns checkId={check.id} version={version + runsVersion} />}
    </div>
  );
}

const POLICY_HINT: Record<AgentPolicy, string> = {
  human_only: "Only you can change or complete it. Agents can propose edits for you to approve.",
  agent_ok: "Agents can claim it, work on it and mark it done.",
};

/** Who may act on the task. Two radio buttons so the current choice is always visible. */
function PolicyControl({ policy, disabled, disabledReason, onChange }: {
  policy: AgentPolicy;
  disabled?: boolean;
  disabledReason?: string | null;
  onChange: (p: AgentPolicy) => void;
}) {
  const opt = (value: AgentPolicy, label: string) => (
    <button
      type="button"
      role="radio"
      aria-checked={policy === value}
      disabled={disabled}
      className={`seg ${value}`}
      onClick={() => policy !== value && onChange(value)}
    >
      {label}
    </button>
  );
  return (
    <div className="policy">
      <div className="policy-row">
        <span className="field-label" id="policy-label">Who can work on it</span>
        <div className="segmented" role="radiogroup" aria-labelledby="policy-label">
          {opt("human_only", "Human-only")}
          {opt("agent_ok", "Agent-ok")}
        </div>
      </div>
      <p className="policy-hint">{POLICY_HINT[policy]}{disabledReason ? ` ${disabledReason}` : ""}</p>
    </div>
  );
}

/** Grows a textarea to fit its content (the title wraps instead of being cut off). */
function autoGrow(el: HTMLTextAreaElement | null) {
  if (!el) return;
  el.style.height = "auto";
  el.style.height = `${el.scrollHeight}px`;
}

function PrField({ url, pr, onCommit, onCheck, autoFocus }: {
  autoFocus?: boolean;
  url: string | null;
  pr: PrInfo | null;
  onCommit: (v: string | null) => void;
  onCheck: (url: string) => void;
}) {
  const state = pr ? (pr.state === "open" && pr.is_draft ? "draft" : pr.state) : null;
  return (
    <div className="pr-field">
      <label>
        <span>PR</span>
        <input defaultValue={url ?? ""} placeholder="owner/repo#123 or a GitHub PR link" spellCheck={false} autoFocus={autoFocus}
          onBlur={(e) => {
            const v = e.target.value.trim();
            if (v !== (url ?? "")) onCommit(v || null);
          }}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
      </label>
      {url && (
        <div className="pr-meta">
          <span className="muted">{shortPr(url)}</span>
          {state && <span className={`chip pr-${state}`}>{state}</span>}
          <span className="muted">
            {pr?.last_checked_at ? `checked ${formatRelative(pr.last_checked_at)}` : "not checked yet"}
          </span>
          <button onClick={() => onCheck(url)}>Check now</button>
          {pr?.last_error && <span className="error">Can't check: {pr.last_error.split("\n")[0]}</span>}
        </div>
      )}
    </div>
  );
}

function TextField({ label, value, onCommit, autoFocus }: {
  label: string;
  value: string;
  onCommit: (v: string) => void;
  autoFocus?: boolean;
}) {
  return (
    <label>
      <span>{label}</span>
      <input defaultValue={value} autoFocus={autoFocus} onBlur={(e) => onCommit(e.target.value)}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
    </label>
  );
}

/**
 * A text field whose save can fail: the error shows under it and the typed
 * text stays. `onCommit` resolves to the error message, or null. Uncontrolled,
 * like the date fields. Read-only with a `note` while something holds the value.
 */
function ErrorField({ label, value, placeholder, readOnly, note, onCommit, autoFocus }: {
  autoFocus?: boolean;
  label: string;
  value: string;
  placeholder?: string;
  readOnly?: boolean;
  note?: string;
  onCommit: (v: string) => Promise<string | null> | null;
}) {
  const [err, setErr] = useState<string | null>(null);
  const commit = async (v: string) => {
    const r = await onCommit(v);
    setErr(r);
  };
  return (
    <div className="error-field">
      <label>
        <span>{label}</span>
        <input defaultValue={value} placeholder={placeholder} readOnly={readOnly} spellCheck={false} autoFocus={autoFocus}
          onBlur={(e) => !readOnly && void commit(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
      </label>
      {note && <span className="muted">{note}</span>}
      {err && <p className="error" role="alert">{err}</p>}
    </div>
  );
}

/**
 * Date fields save explicitly (Save button or Enter) and read the input itself
 * at that moment. WebKit, which the macOS app runs on, doesn't reliably report
 * edits to date fields as input/change/blur events, so nothing here depends on
 * them: the input is uncontrolled and Save is always visible.
 */
function DateField({ label, iso, onCommit }: { label: string; iso: string | null; onCommit: (v: string | null) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  const [hint, setHint] = useState<string | null>(null);
  const save = () => {
    const el = ref.current;
    if (!el) return;
    if (el.validity?.badInput) {
      setHint("Enter both a date and a time.");
      return;
    }
    setHint(null);
    // Same minute-precision rendering as the stored value: unchanged → no write.
    if (el.value === toLocalInput(iso)) return;
    onCommit(fromLocalInput(el.value));
  };
  return (
    <div className="date-field">
      <label>
        {label}
        <input
          ref={ref}
          type="datetime-local"
          defaultValue={toLocalInput(iso)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              save();
            }
          }}
        />
      </label>
      <button aria-label={`Save ${label}`} onClick={save}>Save</button>
      {iso && (
        <button aria-label={`Clear ${label}`} onClick={() => onCommit(null)}>Clear</button>
      )}
      {hint && <span className="error">{hint}</span>}
      {!iso && <div className="presets" role="group" aria-label={`${label} presets`}>
        {datePresets().map((p) => (
          <button key={p.label} type="button" className="preset" aria-label={`${label} ${p.label}`}
            onClick={() => {
              if (ref.current) ref.current.value = toLocalInput(p.at.toISOString());
              setHint(null);
              onCommit(p.at.toISOString());
            }}>
            {p.label}
          </button>
        ))}
      </div>}
    </div>
  );
}

/** One-click times for date fields: later today, tomorrow morning, next Monday morning. */
export function datePresets(now: Date = new Date()): { label: string; at: Date }[] {
  const at = (days: number, hour: number) => {
    const d = new Date(now);
    d.setDate(d.getDate() + days);
    d.setHours(hour, 0, 0, 0);
    return d;
  };
  const hour = (d: Date) => d.toLocaleTimeString(undefined, { hour: "numeric" });
  const out: { label: string; at: Date }[] = [];
  const push = (day: string, d: Date) => out.push({ label: `${day} ${hour(d)}`, at: d });
  if (now.getHours() < 17) push("Today", at(0, 17));
  push("Tomorrow", at(1, 9));
  const toMonday = ((8 - now.getDay()) % 7) || 7;
  if (toMonday > 1) push("Monday", at(toMonday, 9));
  return out;
}

function CommentForm({ onAdd }: { onAdd: (text: string) => Promise<void> }) {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      onSubmit={async (e) => {
        e.preventDefault();
        if (!text.trim()) return;
        try {
          await onAdd(text.trim());
          setText("");
          setError(null);
        } catch (err) {
          setError(String(err));
        }
      }}
    >
      <input aria-label="Add comment" placeholder="Write a comment and press Enter" value={text}
        onChange={(e) => setText(e.target.value)} />
      {error && <p className="error">{error}</p>}
    </form>
  );
}
