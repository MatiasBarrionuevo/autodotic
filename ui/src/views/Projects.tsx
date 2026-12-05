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

  // Which entry the right side shows: General, a project id, or a new project.
  const [picked, setPicked] = useState<"general" | number | null>(null);
  const list = projects ?? [];
  const selected: "general" | "new" | Project | null = creating
    ? "new"
    : picked === "general"
      ? "general"
      : (list.find((p) => p.id === picked) ?? list[0] ?? (projects ? "general" : null));
  const pick = (v: "general" | number) => {
    setCreating(null);
    setPicked(v);
  };
  const isCurrent = (v: "general" | number) =>
    !creating && (v === "general" ? selected === "general" : typeof selected === "object" && selected?.id === v);
  const launcherCount = (id: number | null) => launchers.filter((l) => l.project_id === id).length;
  const count = (n: number) => (n === 1 ? "1 launcher" : `${n} launchers`);

  return (
    <main className="settings-view projects-view">
      <header className="view-head">
        <h2>Projects</h2>
        <p className="view-hint">Where agents work on a project's tasks, and which launchers start them.</p>
      </header>
      {error && <p className="error">{error}</p>}

      <div className="projects-layout">
        <nav className="project-nav" aria-label="Projects">
          <ul>
            <li>
              <button className="project-nav-item" aria-current={isCurrent("general") ? "true" : undefined}
                onClick={() => pick("general")}>
                <span className="name">General</span>
                <span className="meta">{count(launcherCount(null))}, any task</span>
              </button>
            </li>
            {list.map((p) => (
              <li key={p.id}>
                <button className="project-nav-item" aria-current={isCurrent(p.id) ? "true" : undefined}
                  onClick={() => pick(p.id)}>
                  <span className="name">{p.name}</span>
                  <span className="meta">{p.repo_path ? "Repo" : "No repo"}, {count(launcherCount(p.id))}</span>
                </button>
              </li>
            ))}
          </ul>
          {unset.length > 0 && (
            <div className="unset-projects">
              <p className="nav-label">Used by tasks, not set up</p>
              <ul>
                {unset.map((n) => (
                  <li key={n}>
                    <span>{n}</span>{" "}
                    <button className="link" aria-label={`Set up ${n}`} onClick={() => setCreating({ name: n })}>Set up</button>
                  </li>
                ))}
              </ul>
            </div>
          )}
          <button className="add-chip add-project" onClick={() => setCreating({ name: "" })}>+ Add project</button>
        </nav>

        <div className="project-pane">
          {selected === "general" && (
            <section aria-label="General">
              <h3>General</h3>
              <p className="muted">Launchers not tied to a repo. Every task can use them, with or without a project.</p>
              <LauncherSettings projectId={null} projects={list} version={version}
                onChanged={changed} onOpenTask={onOpenTask} />
            </section>
          )}
          {selected === "new" && creating && (
            <section className="project-card" aria-label="New project">
              <h3>New project</h3>
              <ProjectEditor
                key={`new-${creating.name}`}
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
          {selected !== null && typeof selected === "object" && (
            <section key={selected.id} className="project-card" aria-label={`Project ${selected.name}`}>
              <h3>{selected.name}</h3>
              <ProjectEditor
                project={selected}
                launchers={launchers.filter((l) => l.project_id === selected.id)}
                onSaved={changed}
                onDeleted={() => {
                  setPicked(null);
                  changed();
                }}
              />
              <h4 className="pane-section">Launchers</h4>
              <p className="muted">
                Commands that start an agent on one of this project's tasks. General launchers are offered too.
              </p>
              <LauncherSettings projectId={selected.id} projectHasRepo={selected.repo_path !== null}
                projects={list.filter((o) => o.id !== selected.id)} version={version}
                onChanged={changed} onOpenTask={onOpenTask} />
            </section>
          )}
          {projects && list.length === 0 && selected === "general" && unset.length === 0 && (
            <p className="muted">No projects yet. Add one to give agents a repo to work in.</p>
          )}
        </div>
      </div>
    </main>
  );
}
