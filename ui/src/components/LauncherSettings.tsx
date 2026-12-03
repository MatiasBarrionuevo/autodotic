import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { formatDateTime } from "../dates";
import type { LaunchRun, LauncherDto, LauncherInput, Project } from "../types";
import ConfirmButton from "./ConfirmButton";
import CommandText from "./hiddenChars";

/** Enabling a launcher whose command still holds this placeholder is refused by the backend. */
export const TEST_MARKER = "<your test command>";

interface Props {
  /** The project whose launchers this lists; null = General. */
  projectId: number | null;
  /** The project has a repo: launchers run in the task's workspace, so no working dir. */
  projectHasRepo?: boolean;
  /** Targets for "Copy to…" (the other projects; General is added when needed). */
  projects?: Project[];
  version: number;
  onChanged: () => void;
  onOpenTask?: (id: number) => void;
}

interface FormState {
  name: string;
  command: string;
  workingDir: string;
  timeout: string;
  enabled: boolean;
  needsRepo: boolean;
}

const EMPTY: FormState = { name: "", command: "", workingDir: "", timeout: "", enabled: true, needsRepo: false };

function toInput(f: FormState, projectId: number | null, hasRepo: boolean, keepDir: string | null): LauncherInput {
  return {
    project_id: projectId,
    needs_repo: f.needsRepo,
    name: f.name.trim(),
    command: f.command,
    working_dir: hasRepo ? keepDir : f.workingDir.trim() === "" ? null : f.workingDir.trim(),
    timeout_secs: f.timeout.trim() === "" ? null : Number(f.timeout),
    enabled: f.enabled,
  };
}

const markerHint = `Replace ${TEST_MARKER} with your real test command before enabling.`;

function runOutcome(r: LaunchRun): string {
  if (r.interrupted) return "interrupted";
  if (r.output === null) return "running";
  if (r.output.timed_out) return "timed out";
  return `exit ${r.output.exit_code ?? "?"}`;
}

function LauncherForm({
  initial,
  projectId,
  hasRepo,
  onSave,
  onCancel,
}: {
  initial: FormState;
  projectId: number | null;
  hasRepo: boolean;
  onSave: (input: LauncherInput) => Promise<void>;
  onCancel?: () => void;
}) {
  const [f, setF] = useState(initial);
  const set = (p: Partial<FormState>) => setF((s) => ({ ...s, ...p }));
  const missingId = !f.command.includes("{id}");
  const timeoutBad = f.timeout.trim() !== "" && !(Number(f.timeout) > 0);
  const canSave = f.name.trim() !== "" && !missingId && !timeoutBad;
  return (
    <form
      className="launcher-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (canSave) void onSave(toInput(f, projectId, hasRepo, initial.workingDir.trim() === "" ? null : initial.workingDir.trim()));
      }}
    >
      <input aria-label="Launcher name" placeholder="Name" value={f.name}
        onChange={(e) => set({ name: e.target.value })} />
      <textarea aria-label="Launcher command" className="mono" rows={3}
        placeholder="e.g. claude -p 'Work on AuTo-DoTic task {id}'" value={f.command}
        onChange={(e) => set({ command: e.target.value })} />
      {f.command !== "" && missingId && <p className="warning">Command must contain {"{id}"}</p>}
      {hasRepo ? (
        <p className="muted">Runs in the task's workspace</p>
      ) : (
        <input aria-label="Working directory" placeholder="Working directory (optional)"
          value={f.workingDir} onChange={(e) => set({ workingDir: e.target.value })} />
      )}
      <input aria-label="Timeout (seconds)" placeholder="Timeout in seconds (default 1800)"
        inputMode="numeric" value={f.timeout} onChange={(e) => set({ timeout: e.target.value })} />
      <label>
        <input type="checkbox" checked={f.needsRepo} onChange={(e) => set({ needsRepo: e.target.checked })} />
        Needs a repo
      </label>
      <label>
        <input type="checkbox" checked={f.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        Enabled
      </label>
      {f.enabled && f.command.includes(TEST_MARKER) && <p className="warning">{markerHint}</p>}
      <button type="submit" disabled={!canSave}>Save</button>
      {onCancel && <button type="button" onClick={onCancel}>Cancel</button>}
    </form>
  );
}

function RecentRuns({ launcherId, version }: { launcherId: number; version: number }) {
  const [runs, setRuns] = useState<LaunchRun[]>([]);
  useEffect(() => {
    let live = true;
    api.listLaunchRuns({ launcherId, limit: 5 })
      .then((r) => live && setRuns(r))
      .catch(() => live && setRuns([]));
    return () => {
      live = false;
    };
  }, [launcherId, version]);
  if (runs.length === 0) return null;
  return (
    <ul className="launch-runs muted">
      {runs.map((r) => (
        <li key={r.id}>
          {formatDateTime(r.started_at)} · task #{r.task_id} · {runOutcome(r)}
        </li>
      ))}
    </ul>
  );
}

export default function LauncherSettings({
  projectId, projectHasRepo = false, projects = [], version, onChanged, onOpenTask,
}: Props) {
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const [adding, setAdding] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const all = await api.listLaunchers();
      setLaunchers(all.filter((l) => l.project_id === projectId));
    } catch (e) {
      setError(String(e));
    }
  }, [projectId]);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function act(fn: () => Promise<unknown>): Promise<boolean> {
    setNotice(null);
    try {
      await fn();
      setError(null);
      await load();
      onChanged();
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    }
  }

  return (
    <section className="launchers">
      {error && <p className="error">{error}</p>}
      {notice && <p role="status" className="muted">{notice}</p>}
      {launchers && launchers.length === 0 && <p className="muted">No launchers yet.</p>}
      <ul className="launcher-list">
        {(launchers ?? []).map((l) => (
          <li key={l.id}>
            {editing === l.id ? (
              <LauncherForm
                initial={{
                  name: l.name,
                  command: l.command,
                  workingDir: l.working_dir ?? "",
                  timeout: String(l.timeout_secs),
                  enabled: l.enabled,
                  needsRepo: l.needs_repo,
                }}
                projectId={projectId}
                hasRepo={projectHasRepo}
                onCancel={() => setEditing(null)}
                onSave={async (input) => {
                  if (await act(() => api.updateLauncher(l.id, input))) setEditing(null);
                }}
              />
            ) : (
              <>
                <strong>{l.name}</strong>
                {!l.enabled && <span className="muted"> (disabled)</span>}
                <CommandText text={l.command} />
                <p className="muted">
                  {!projectHasRepo && l.working_dir && <span className="mono">{l.working_dir}</span>}
                  {!projectHasRepo && l.working_dir && " · "}
                  {l.needs_repo && "needs a repo · "}timeout {l.timeout_secs}s
                </p>
                {projectId === null && (
                  <>
                    <label>
                      <input type="radio" name="default-launcher" aria-label="Default"
                        checked={l.is_default}
                        onChange={() => void act(() => api.setDefaultLauncher(l.id))} />
                      Default
                    </label>{" "}
                  </>
                )}
                <label>
                  <input type="checkbox" aria-label="Enabled" checked={l.enabled}
                    onChange={(e) =>
                      void act(() =>
                        api.updateLauncher(l.id, {
                          name: l.name,
                          command: l.command,
                          working_dir: l.working_dir,
                          timeout_secs: l.timeout_secs,
                          enabled: e.target.checked,
                          project_id: l.project_id,
                          needs_repo: l.needs_repo,
                        }),
                      )
                    } />
                  Enabled
                </label>
                {l.can_merge_prs && (
                  <p className="warning">This launcher can merge PRs; a merge closes tasks that need your review.</p>
                )}
                {!l.enabled && l.command.includes(TEST_MARKER) && <p className="warning">{markerHint}</p>}
                {l.used_by.length > 0 && (
                  <p>
                    used by{" "}
                    {l.used_by.map((id) => (
                      <button key={id} className="link" onClick={() => onOpenTask?.(id)}>
                        #{id}
                      </button>
                    ))}
                  </p>
                )}
                <RecentRuns launcherId={l.id} version={version} />
                <select aria-label="Copy to…" value=""
                  onChange={async (e) => {
                    const v = e.target.value;
                    if (v === "") return;
                    const to = v === "general" ? null : Number(v);
                    const target = to === null ? "General" : projects.find((p) => p.id === to)?.name ?? "project";
                    if (await act(() => api.copyLauncher(l.id, to))) {
                      setNotice(`Copied "${l.name}" to ${target} (disabled until you enable it).`);
                    }
                  }}>
                  <option value="">Copy to…</option>
                  {projectId !== null && <option value="general">General</option>}
                  {projects.filter((p) => p.id !== projectId).map((p) => (
                    <option key={p.id} value={p.id}>{p.name}</option>
                  ))}
                </select>{" "}
                <button onClick={() => setEditing(l.id)}>Edit</button>
                <ConfirmButton
                  label="Delete"
                  question={`Delete launcher "${l.name}"?`}
                  confirmLabel="Yes, delete"
                  onConfirm={() => void act(() => api.deleteLauncher(l.id))}
                />
              </>
            )}
          </li>
        ))}
      </ul>
      {adding ? (
        <LauncherForm
          initial={EMPTY}
          projectId={projectId}
          hasRepo={projectHasRepo}
          onCancel={() => setAdding(false)}
          onSave={async (input) => {
            if (await act(() => api.createLauncher(input))) setAdding(false);
          }}
        />
      ) : (
        <button onClick={() => setAdding(true)}>Add launcher</button>
      )}
    </section>
  );
}
