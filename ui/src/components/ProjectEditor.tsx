import { useEffect, useRef, useState } from "react";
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
  name: string; repo: string; base: string; dirs: string; setup: string; timeout: string; def: string; review: boolean | null;
}): ProjectInput {
  const blank = (v: string) => (v.trim() === "" ? null : v.trim());
  const input: ProjectInput = {
    name: f.name.trim(),
    repo_path: blank(f.repo),
    base_branch: blank(f.base),
    extra_dirs: f.dirs.split("\n").map((d) => d.trim()).filter((d) => d !== ""),
    setup_command: blank(f.setup),
    setup_timeout_secs: f.timeout.trim() === "" ? null : Number(f.timeout),
    default_launcher_id: f.def === "" ? null : Number(f.def),
  };
  // Untouched on a new project: the backend defaults it (on with a repo).
  if (f.review !== null) input.review_agent_work = f.review;
  return input;
}

export default function ProjectEditor({ project, initialName = "", launchers = [], onSaved, onDeleted, onCancel }: Props) {
  const [name, setName] = useState(project?.name ?? initialName);
  const [repo, setRepo] = useState(project?.repo_path ?? "");
  const [base, setBase] = useState(project?.base_branch ?? "");
  const [dirs, setDirs] = useState((project?.extra_dirs ?? []).join("\n"));
  const [setup, setSetup] = useState(project?.setup_command ?? "");
  const [timeout, setTimeout_] = useState(project ? String(project.setup_timeout_secs) : "");
  const [def, setDef] = useState(project?.default_launcher_id != null ? String(project.default_launcher_id) : "");
  // null = a new project's untouched box, which follows "has a repo path".
  const [review, setReview] = useState<boolean | null>(project?.review_agent_work ?? null);
  const reviewShown = review ?? repo.trim() !== "";
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  // Unsaved edits: a reload of the project must never overwrite them.
  const dirty = useRef(false);

  // The editor stays mounted across reloads; an untouched form follows the
  // project as stored (e.g. the canonical repo path after a save).
  useEffect(() => {
    if (!project || dirty.current) return;
    setName(project.name);
    setRepo(project.repo_path ?? "");
    setBase(project.base_branch ?? "");
    setDirs(project.extra_dirs.join("\n"));
    setSetup(project.setup_command ?? "");
    setTimeout_(String(project.setup_timeout_secs));
    setDef(project.default_launcher_id != null ? String(project.default_launcher_id) : "");
    setReview(project.review_agent_work);
  }, [project]);

  /** Wraps a field setter: editing marks the form dirty and clears "Saved.". */
  const edit = (set: (v: string) => void) => (v: string) => {
    dirty.current = true;
    setSaved(false);
    set(v);
  };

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
        const input = toInput({ name, repo, base, dirs, setup, timeout, def, review });
        void run(
          () => (project ? api.updateProject(project.id, input) : api.createProject(input)),
          () => {
            dirty.current = false;
            onSaved();
          },
          true,
        );
      }}
    >
      <label>
        Project name
        <input aria-label="Project name" value={name} onChange={(e) => edit(setName)(e.target.value)} />
        <span className="field-hint">The same text as the Project field on tasks.</span>
      </label>
      <fieldset>
        <legend>Repository</legend>
        <p className="field-hint">Optional. With a repo, each hand-off works in its own worktree, never in your checkout.</p>
        <label>
          Repo path
          <input aria-label="Repo path" className="mono" placeholder="/absolute/path/to/repo (optional)"
            value={repo} onChange={(e) => edit(setRepo)(e.target.value)} />
        </label>
        <label>
          Base branch
          <input aria-label="Base branch" placeholder="remote default" value={base}
            onChange={(e) => edit(setBase)(e.target.value)} />
        </label>
        <label>
          Extra folders (one per line)
          <textarea aria-label="Extra folders" className="mono" rows={2} value={dirs}
            onChange={(e) => edit(setDirs)(e.target.value)} />
          <span className="field-hint">Passed to the agent with --add-dir, for example a shared node_modules.</span>
        </label>
      </fieldset>
      <fieldset>
        <legend>Workspace setup</legend>
        <p className="field-hint">Runs once in each new worktree before the agent starts.</p>
        <div className="field-pair">
          <label className="grow">
            Setup command
            <input aria-label="Setup command" className="mono" placeholder="e.g. pnpm install --frozen-lockfile"
              value={setup} onChange={(e) => edit(setSetup)(e.target.value)} />
          </label>
          <label className="narrow">
            Setup timeout (seconds)
            <input aria-label="Setup timeout (seconds)" inputMode="numeric" placeholder="600" value={timeout}
              onChange={(e) => edit(setTimeout_)(e.target.value)} />
          </label>
        </div>
      </fieldset>
      <fieldset>
        <legend>Agents</legend>
        {project && (
          <label>
            Default launcher
            <select aria-label="Default launcher" value={def} onChange={(e) => edit(setDef)(e.target.value)}>
              <option value="">Use the app default</option>
              {launchers.map((l) => (
                <option key={l.id} value={l.id}>{l.name}</option>
              ))}
            </select>
            <span className="field-hint">Preselected when you hand off one of this project's tasks.</span>
          </label>
        )}
        <label className="check-row">
          <input type="checkbox" checked={reviewShown} onChange={(e) => {
            dirty.current = true;
            setSaved(false);
            setReview(e.target.checked);
          }} />
          Review agent work by default
        </label>
        <p className="field-hint">New tasks in this project start with "Review before done" on.</p>
      </fieldset>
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
