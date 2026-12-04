import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { formatDateTime } from "../dates";
import type { LaunchRun, Project, Task, TaskWorkspaceDto } from "../types";
import ConfirmButton from "./ConfirmButton";
import TranscriptView from "./TranscriptView";

interface Props {
  task: Task;
  projects: Project[];
  /** Opens the Projects view (for "not set up"). */
  onOpenProjects?: () => void;
  /** Changes whenever the task or its launches may have changed. */
  reloadKey?: number | string;
}

const RUN_LIMIT = 20;
const UNSAVED = "unsaved: ";
const UNCHECKED = "couldn't check for unsaved work";
const REPO_MISSING = "the project's repo folder is missing";
const REPO_MISSING_LABEL = "repo folder missing";

function outcome(r: LaunchRun): string {
  if (r.interrupted) return "interrupted";
  if (r.output === null) return "running";
  if (r.output.timed_out) return "timed out";
  return `exit ${r.output.exit_code ?? "?"}`;
}

const isRunning = (r: LaunchRun) => r.output === null && !r.interrupted;

/** Backend validation errors arrive as "invalid: <message>". */
const clean = (e: unknown) => String(e).replace(/^invalid: /, "");

/**
 * A reused worktree keeps the branch it was made on, while the launch
 * prompt says the agent is on the task's branch: say when they differ.
 */
function branchNote(w: TaskWorkspaceDto, task: Task): string | null {
  const fix = "remove it to start on the task's branch";
  if (w.branch === null) return `Detached worktree from before task branches; ${fix}`;
  if (task.branch && w.branch !== task.branch) return `On ${w.branch}, not the task's branch ${task.branch}; ${fix}`;
  return null;
}

export default function AgentWorkPanel({ task, projects, onOpenProjects, reloadKey }: Props) {
  const [workspaces, setWorkspaces] = useState<TaskWorkspaceDto[]>([]);
  const [runs, setRuns] = useState<LaunchRun[]>([]);
  const [error, setError] = useState<string | null>(null);
  // Workspace id -> the reason a plain Remove was refused (offers a forced one).
  const [forceReason, setForceReason] = useState<Record<number, string>>({});
  const [reading, setReading] = useState<number | null>(null);

  const load = useCallback(async () => {
    const [w, r] = await Promise.all([
      api.taskWorkspaces(task.id).catch(() => [] as TaskWorkspaceDto[]),
      api.listLaunchRuns({ taskId: task.id, limit: RUN_LIMIT }).catch(() => [] as LaunchRun[]),
    ]);
    return { w: w.filter((x) => x.removed_at === null), r };
  }, [task.id]);

  useEffect(() => {
    let live = true;
    void load().then(({ w, r }) => {
      if (!live) return;
      setWorkspaces(w);
      setRuns(r);
    });
    return () => {
      live = false;
    };
  }, [load, reloadKey]);

  async function reload() {
    const { w, r } = await load();
    setWorkspaces(w);
    setRuns(r);
  }

  async function remove(id: number, force: boolean) {
    try {
      await api.removeWorkspace(id, force);
      setError(null);
      setForceReason(({ [id]: _gone, ...rest }) => rest);
      await reload();
    } catch (e) {
      const msg = clean(e);
      if (!force && msg.startsWith(UNSAVED)) {
        setForceReason((m) => ({ ...m, [id]: msg.slice(UNSAVED.length) }));
        setError(null);
      } else if (!force && msg.startsWith(UNCHECKED)) {
        setForceReason((m) => ({ ...m, [id]: UNCHECKED }));
        setError(null);
      } else if (!force && msg.startsWith(REPO_MISSING)) {
        setForceReason((m) => ({ ...m, [id]: REPO_MISSING_LABEL }));
        setError(null);
      } else {
        setError(msg);
      }
    }
  }

  async function act(fn: () => Promise<unknown>) {
    try {
      await fn();
      setError(null);
    } catch (e) {
      setError(clean(e));
    }
  }

  const s = task.source;
  const hasSource = !!s && !!(s.repo_path || s.branch || s.session_url || s.note);
  const project = task.project ? (projects.find((p) => p.name === task.project) ?? null) : null;
  const hasProject = !!task.project;
  if (!hasSource && !hasProject && workspaces.length === 0 && runs.length === 0) {
    return null;
  }

  const open = task.status === "open" || task.status === "in_progress";
  const anyRunning = runs.some(isRunning);
  const liveWorkspaceIds = new Set(workspaces.map((w) => w.id));

  return (
    <section className="panel agent-work" aria-label="Agent work">
      <header className="panel-head"><h3>Agent work</h3></header>
      {error && <p className="error">{error}</p>}
      <dl>
        {hasSource && s && (
          <>
            <dt>Came from</dt>
            <dd>
              {s.repo_path && <div className="mono">{s.repo_path}</div>}
              {s.branch && <div className="mono">{s.branch}</div>}
              {s.session_url && <div>{s.session_url}</div>}
              {s.note && <div>{s.note}</div>}
            </dd>
          </>
        )}
        {hasProject && (
          <>
            <dt>Project</dt>
            <dd>
              {project ? (
                <>
                  <strong>{project.name}</strong>{" "}
                  <span className="muted">
                    {project.repo_path
                      ? <>repo <span className="mono">{project.repo_path}</span>{project.base_branch && <>, base <span className="mono">{project.base_branch}</span></>}</>
                      : "no repo set"}
                  </span>
                </>
              ) : (
                <>
                  <strong>{task.project}</strong>{" "}
                  <span className="muted">not set up</span>{" "}
                  <button onClick={() => onOpenProjects?.()}>Set up in Projects</button>
                </>
              )}
            </dd>
          </>
        )}
        {workspaces.length > 0 && (
          <>
            <dt>Workspace</dt>
            <dd>
              {workspaces.map((w) => (
                <div key={w.id} className="aw-workspace">
                  <span className="mono">{w.path}</span>{" "}
                  {w.branch && <span className="mono aw-branch">{w.branch}</span>}{" "}
                  <button onClick={() => void act(() => api.openWorkspace(w.id))}>Open</button>{" "}
                  {forceReason[w.id] !== undefined ? (
                    <ConfirmButton
                      className="danger"
                      label={`Remove anyway (${forceReason[w.id]})`}
                      question={
                        forceReason[w.id] === UNCHECKED
                          ? "Unsaved work could not be checked, so it may be lost. Remove it anyway?"
                          : forceReason[w.id] === REPO_MISSING_LABEL
                            ? "The project's repo folder is missing, so unsaved work can't be checked and the workspace folder will be deleted. Remove it anyway?"
                            : `Unsaved work will be lost (${forceReason[w.id]}). Remove it anyway?`
                      }
                      confirmLabel="Remove anyway"
                      onConfirm={() => remove(w.id, true)}
                    />
                  ) : (
                    <button onClick={() => void remove(w.id, false)}>Remove</button>
                  )}
                  {branchNote(w, task) && <div className="aw-kept">{branchNote(w, task)}</div>}
                  {w.keep_reason && <div className="aw-kept">kept: {w.keep_reason}</div>}
                  {w.unsaved && w.unsaved !== w.keep_reason && (
                    <div className="aw-kept">unsaved: {w.unsaved}</div>
                  )}
                </div>
              ))}
            </dd>
          </>
        )}
      </dl>
      {runs.length > 0 && (
        <div className="aw-launches">
          <span className="field-label">Launches</span>
          <ul>
            {runs.map((r) => (
              <li key={r.id}>
                <div className="aw-run">
                  <span>
                    #{r.id} {r.launcher_name} · {r.trigger} · {formatDateTime(r.started_at)} · {outcome(r)}
                  </span>
                  {r.session_id ? (
                    <button onClick={() => setReading(r.id)}>Read</button>
                  ) : (
                    <span className="muted">no session recorded for this launch</span>
                  )}
                  {r.session_id && open && r.workspace_id !== null && liveWorkspaceIds.has(r.workspace_id) && (
                    <button disabled={anyRunning} onClick={() => void act(() => api.continueSession(r.id))}>
                      Continue in Terminal
                    </button>
                  )}
                </div>
                {r.output && (r.output.stdout || r.output.stderr) && (
                  <details>
                    <summary>Output</summary>
                    {r.output.stdout && <pre className="mono">{r.output.stdout}</pre>}
                    {r.output.stderr && <pre className="mono">{r.output.stderr}</pre>}
                  </details>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      {reading !== null && <TranscriptView runId={reading} onClose={() => setReading(null)} />}
    </section>
  );
}
