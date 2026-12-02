import { useState } from "react";
import * as api from "../api";
import type { LauncherDto, Project, ProjectInput } from "../types";
import ConfirmButton from "./ConfirmButton";

interface Props {
  /** null = a new project (named `initialName`). */
  project: Project | null;
  initialName?: string;
  /** The project's own launchers, for the default-launcher select. */
  launchers?: LauncherDto[];
  onSaved: () => void;
  onDeleted?: () => void;
  onCancel?: () => void;
}

function toInput(f: {
  name: string; repo: string; base: string; dirs: string; setup: string; timeout: string; def: string;
}): ProjectInput {
  const blank = (v: string) => (v.trim() === "" ? null : v.trim());
  return {
    name: f.name.trim(),
    repo_path: blank(f.repo),
    base_branch: blank(f.base),
    extra_dirs: f.dirs.split("\n").map((d) => d.trim()).filter((d) => d !== ""),
    setup_command: blank(f.setup),
    setup_timeout_secs: f.timeout.trim() === "" ? null : Number(f.timeout),
    default_launcher_id: f.def === "" ? null : Number(f.def),
  };
}

export default function ProjectEditor({ project, initialName = "", launchers = [], onSaved, onDeleted, onCancel }: Props) {
  const [name, setName] = useState(project?.name ?? initialName);
  const [repo, setRepo] = useState(project?.repo_path ?? "");
  const [base, setBase] = useState(project?.base_branch ?? "");
  const [dirs, setDirs] = useState((project?.extra_dirs ?? []).join("\n"));
  const [setup, setSetup] = useState(project?.setup_command ?? "");
  const [timeout, setTimeout_] = useState(project ? String(project.setup_timeout_secs) : "");
  const [def, setDef] = useState(project?.default_launcher_id != null ? String(project.default_launcher_id) : "");
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const timeoutBad = timeout.trim() !== "" && !(Number(timeout) > 0);
  const canSave = name.trim() !== "" && !timeoutBad;

  async function run(fn: () => Promise<unknown>, after: () => void, ok = false) {
    try {
      await fn();
      setError(null);
      setSaved(ok);
      after();
    } catch (e) {
      // validate_repo failures arrive as plain strings.
      setSaved(false);
      setError(String(e));
    }
  }

  return (
    <form
      className="project-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (!canSave) return;
        const input = toInput({ name, repo, base, dirs, setup, timeout, def });
        void run(
          () => (project ? api.updateProject(project.id, input) : api.createProject(input)),
          onSaved,
          true,
        );
      }}
    >
      <label>
        Project name
        <input aria-label="Project name" value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      <label>
        Repo path
        <input aria-label="Repo path" className="mono" placeholder="/absolute/path/to/repo (optional)"
          value={repo} onChange={(e) => setRepo(e.target.value)} />
      </label>
      <label>
        Base branch
        <input aria-label="Base branch" placeholder="remote default" value={base}
          onChange={(e) => setBase(e.target.value)} />
      </label>
      <label>
        Extra folders (one per line)
        <textarea aria-label="Extra folders" className="mono" rows={2} value={dirs}
          onChange={(e) => setDirs(e.target.value)} />
      </label>
      <label>
        Setup command
        <input aria-label="Setup command" className="mono" placeholder="e.g. pnpm install --frozen-lockfile"
          value={setup} onChange={(e) => setSetup(e.target.value)} />
      </label>
      <label>
        Setup timeout (seconds)
        <input aria-label="Setup timeout (seconds)" inputMode="numeric" placeholder="600" value={timeout}
          onChange={(e) => setTimeout_(e.target.value)} />
      </label>
      {project && (
        <label>
          Default launcher
          <select aria-label="Default launcher" value={def} onChange={(e) => setDef(e.target.value)}>
            <option value="">Use the app default</option>
            {launchers.map((l) => (
              <option key={l.id} value={l.id}>{l.name}</option>
            ))}
          </select>
        </label>
      )}
      {error && <p className="error">{error}</p>}
      {saved && <p role="status" className="muted">Saved.</p>}
      <div className="project-actions">
        <button type="submit" disabled={!canSave}>{project ? "Save project" : "Create project"}</button>
        {onCancel && <button type="button" onClick={onCancel}>Cancel</button>}
        {project && (
          <ConfirmButton
            label="Delete project"
            question={`Delete project "${project.name}" and its launchers? Its tasks keep the name.`}
            confirmLabel="Yes, delete"
            onConfirm={() => run(() => api.deleteProject(project.id), () => onDeleted?.())}
          />
        )}
      </div>
    </form>
  );
}
