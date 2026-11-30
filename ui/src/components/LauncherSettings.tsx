import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import { formatDateTime } from "../dates";
import type { LaunchRun, LauncherDto, LauncherInput } from "../types";
import ConfirmButton from "./ConfirmButton";
import CommandText from "./hiddenChars";

interface Props {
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
}

const EMPTY: FormState = { name: "", command: "", workingDir: "", timeout: "", enabled: true };

function toInput(f: FormState): LauncherInput {
  return {
    name: f.name.trim(),
    command: f.command,
    working_dir: f.workingDir.trim() === "" ? null : f.workingDir.trim(),
    timeout_secs: f.timeout.trim() === "" ? null : Number(f.timeout),
    enabled: f.enabled,
  };
}

function runOutcome(r: LaunchRun): string {
  if (r.interrupted) return "interrupted";
  if (r.output === null) return "running";
  if (r.output.timed_out) return "timed out";
  return `exit ${r.output.exit_code ?? "?"}`;
}

function LauncherForm({
  initial,
  onSave,
  onCancel,
}: {
  initial: FormState;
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
        if (canSave) void onSave(toInput(f));
      }}
    >
      <input aria-label="Launcher name" placeholder="Name" value={f.name}
        onChange={(e) => set({ name: e.target.value })} />
      <textarea aria-label="Launcher command" className="mono" rows={3}
        placeholder="e.g. claude -p 'Work on AuTo-DoTic task {id}'" value={f.command}
        onChange={(e) => set({ command: e.target.value })} />
      {f.command !== "" && missingId && <p className="warning">Command must contain {"{id}"}</p>}
      <input aria-label="Working directory" placeholder="Working directory (optional)"
        value={f.workingDir} onChange={(e) => set({ workingDir: e.target.value })} />
      <input aria-label="Timeout (seconds)" placeholder="Timeout in seconds (default 1800)"
        inputMode="numeric" value={f.timeout} onChange={(e) => set({ timeout: e.target.value })} />
      <label>
        <input type="checkbox" checked={f.enabled} onChange={(e) => set({ enabled: e.target.checked })} />
        Enabled
      </label>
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

export default function LauncherSettings({ version, onChanged, onOpenTask }: Props) {
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<number | null>(null);
  const [adding, setAdding] = useState(false);

  const load = useCallback(async () => {
    try {
      setLaunchers(await api.listLaunchers());
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  async function act(fn: () => Promise<unknown>): Promise<boolean> {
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
                }}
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
                  {l.working_dir && <span className="mono">{l.working_dir}</span>}
                  {l.working_dir && " · "}timeout {l.timeout_secs}s
                </p>
                <label>
                  <input type="radio" name="default-launcher" aria-label="Default"
                    checked={l.is_default}
                    onChange={() => void act(() => api.setDefaultLauncher(l.id))} />
                  Default
                </label>{" "}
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
                        }),
                      )
                    } />
                  Enabled
                </label>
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
