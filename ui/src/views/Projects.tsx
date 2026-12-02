import { useCallback, useEffect, useState } from "react";
import * as api from "../api";
import LauncherSettings from "../components/LauncherSettings";
import ProjectEditor from "../components/ProjectEditor";
import type { LauncherDto, Project } from "../types";

interface Props {
  version: number;
  onChanged: () => void;
  onOpenTask?: (id: number) => void;
}

export default function Projects({ version, onChanged, onOpenTask }: Props) {
  const [projects, setProjects] = useState<Project[] | null>(null);
  const [unset, setUnset] = useState<string[]>([]);
  const [launchers, setLaunchers] = useState<LauncherDto[]>([]);
  // A new project being set up; name is prefilled from a "not set up" entry.
  const [creating, setCreating] = useState<{ name: string } | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const [p, u, l] = await Promise.all([
        api.listProjects(),
        api.unconfiguredProjects(),
        api.listLaunchers(),
      ]);
      setProjects(p);
      setUnset(u);
      setLaunchers(l);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load, version]);

  const changed = () => {
    void load();
    onChanged();
  };

  return (
    <main className="settings-view projects-view">
      <header className="view-head">
        <h2>Projects</h2>
        <p className="view-hint">Repos, workspaces and the launchers agents are handed tasks with.</p>
      </header>
      {error && <p className="error">{error}</p>}

      <h3>General</h3>
      <p className="muted">Launchers not tied to a repo. Every task can use them.</p>
      <LauncherSettings projectId={null} projects={projects ?? []} version={version}
        onChanged={onChanged} onOpenTask={onOpenTask} />

      {(projects ?? []).map((p) => (
        <section key={p.id} className="project-card" aria-label={`Project ${p.name}`}>
          <h3>{p.name}</h3>
          <ProjectEditor
            key={`${p.id}-${p.updated_at}`}
            project={p}
            launchers={launchers.filter((l) => l.project_id === p.id)}
            onSaved={changed}
            onDeleted={changed}
          />
          <h4>Launchers</h4>
          <LauncherSettings projectId={p.id} projectHasRepo={p.repo_path !== null}
            projects={(projects ?? []).filter((o) => o.id !== p.id)} version={version}
            onChanged={changed} onOpenTask={onOpenTask} />
        </section>
      ))}

      {creating && (
        <section className="project-card" aria-label="New project">
          <h3>New project</h3>
          <ProjectEditor
            project={null}
            initialName={creating.name}
            onSaved={() => {
              setCreating(null);
              changed();
            }}
            onCancel={() => setCreating(null)}
          />
        </section>
      )}

      <h3>Not set up</h3>
      {unset.length === 0 ? (
        <p className="muted">Every project name used by a task has a project.</p>
      ) : (
        <ul className="unset-projects">
          {unset.map((n) => (
            <li key={n}>
              <span>{n}</span>{" "}
              <button aria-label={`Set up ${n}`} onClick={() => setCreating({ name: n })}>Set up</button>
            </li>
          ))}
        </ul>
      )}
      {!creating && <button onClick={() => setCreating({ name: "" })}>Add project</button>}
    </main>
  );
}
