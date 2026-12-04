import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as api from "./api";
import Activity from "./views/Activity";
import Approvals from "./views/Approvals";
import Projects from "./views/Projects";
import Settings from "./views/Settings";
import QuickAdd from "./components/QuickAdd";
import QuickJump from "./components/QuickJump";
import SearchBox from "./components/SearchBox";
import { isSearchQuery, searchTasks } from "./search";
import type { PendingCheckDto, PendingProposalDto, SimilarTask, Task, TaskListItem } from "./types";
import TaskDetail from "./views/TaskDetail";
import TaskList, { filterTasks, TAB_HINT, TABS, type PendingInfo, type Tab } from "./views/TaskList";
import "./styles.css";

type View = "tasks" | "approvals" | "activity" | "projects" | "settings";

/** Per task: which agents propose how many changes, and whether a check awaits approval. */
function pendingByTask(checks: PendingCheckDto[], proposals: PendingProposalDto[]): Map<number, PendingInfo> {
  const m = new Map<number, PendingInfo>();
  const get = (id: number) => {
    if (!m.has(id)) m.set(id, { edits: [], checkPending: false });
    return m.get(id)!;
  };
  for (const c of checks) get(c.task.id).checkPending = true;
  for (const p of proposals) {
    get(p.task.id).edits.push({ agent: p.proposal.agent, changes: Object.keys(p.proposal.changes).length });
  }
  return m;
}

export default function App() {
  const [view, setView] = useState<View>("tasks");
  const [tab, setTab] = useState<Tab>("Open");
  const [tasks, setTasks] = useState<TaskListItem[]>([]);
  const [pending, setPending] = useState<Map<number, PendingInfo>>(new Map());
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [unseenCount, setUnseenCount] = useState(0);
  const [version, setVersion] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [added, setAdded] = useState<Task | null>(null);
  const [similar, setSimilar] = useState<SimilarTask[]>([]);
  // Only the latest quick add's lookup may set `similar`.
  const similarSeq = useRef(0);
  async function lookupSimilar(t: Task | undefined) {
    const seq = ++similarSeq.current;
    setSimilar([]);
    if (!t) return;
    try {
      const list = (await api.similarTasks(t.id)) ?? [];
      if (seq === similarSeq.current) setSimilar(list);
    } catch {
      // A failed lookup shows nothing.
    }
  }
  const [query, setQuery] = useState("");
  const [jumpOpen, setJumpOpen] = useState(false);
  const quickAddRef = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    try {
      const [all, checks, proposals, unseen] = await Promise.all([
        api.listTasks(),
        api.listPendingChecks(),
        api.listOpenProposals(),
        api.unseenNotificationCount().catch((e) => {
          console.error("unseen_notification_count failed", e);
          return 0;
        }),
      ]);
      setTasks(all);
      setUnseenCount(unseen ?? 0);
      setPending(pendingByTask(checks, proposals));
      setVersion((v) => v + 1);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    const subs = [
      api.onDataChanged(() => void refresh()),
      api.onQuickAdd(() => {
        setView("tasks");
        quickAddRef.current?.focus();
      }),
      api.onOpenActivity(() => {
        setQuery("");
        setView("activity");
      }),
      api.onOpenTask((id) => {
        setView("tasks");
        setSelectedId(id);
      }),
    ];
    return () => {
      subs.forEach((s) => void s.then((unlisten) => unlisten()));
    };
  }, [refresh]);

  // Esc closes the open task (unless the user is typing in a field).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      if (e.key !== "Escape" || el?.closest("input, textarea, select")) return;
      setSelectedId(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Cmd/Ctrl+K opens quick jump from anywhere in the app, even while typing.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Cmd on macOS, Ctrl elsewhere; e.code so non-Latin layouts work too.
      const mod = /mac/i.test(navigator.platform) ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      const isK = e.code === "KeyK" || e.key.toLowerCase() === "k";
      if (mod && isK && !e.altKey && !e.shiftKey) {
        e.preventDefault();
        setJumpOpen(true);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  async function toggleDone(t: Task) {
    try {
      await api.updateTask(t.id, { status: t.status === "done" ? "open" : "done" });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  }

  const counts = useMemo(() => {
    const now = new Date();
    return Object.fromEntries(TABS.map((t) => [t, filterTasks(tasks, t, now).length])) as Record<Tab, number>;
  }, [tasks]);
  // One task with a pending check and proposals counts once.
  const approvalCount = pending.size;

  const openTask = (id: number) => {
    setSelectedId(id);
    setView("tasks");
  };
  const searching = isSearchQuery(query);
  const addedVisible = added && (searching ? searchTasks(tasks, query)! : filterTasks(tasks, tab)).some((t) => t.id === added.id);

  return (
    <div className="app">
      <aside className="rail">
        <h1 className="brand">AuTo-DoTic</h1>
        <button
          className={`rail-item approvals-item${approvalCount > 0 ? " has-pending" : ""}`}
          aria-current={view === "approvals" ? "page" : undefined}
          onClick={() => { setQuery(""); setView("approvals"); }}
        >
          <span>Approvals</span>
          <span className="rail-count" aria-label={`${approvalCount} waiting`}>{approvalCount || ""}</span>
        </button>
        <button
          className={`rail-item approvals-item${unseenCount > 0 ? " has-pending" : ""}`}
          aria-current={view === "activity" ? "page" : undefined}
          onClick={() => { setQuery(""); setView("activity"); }}
        >
          <span>Activity</span>
          <span className="rail-count" aria-label={`${unseenCount} unseen`}>{unseenCount || ""}</span>
        </button>
        <div role="tablist" aria-label="Task views" aria-orientation="vertical" className="rail-group">
          {TABS.map((name) => {
            const active = view === "tasks" && name === tab;
            return (
              <button
                key={name}
                role="tab"
                aria-selected={active}
                className="rail-item"
                onClick={() => {
                  setTab(name);
                  setQuery("");
                  setView("tasks");
                }}
              >
                <span>{name}</span>
                <span className="rail-count" aria-hidden="true">{counts[name] || ""}</span>
              </button>
            );
          })}
        </div>
        <div className="legend" aria-label="Row edge legend">
          <p><span className="swatch human-only" aria-hidden="true" />Human-only</p>
          <p><span className="swatch agent-ok" aria-hidden="true" />Agent-ok</p>
        </div>
        <button
          className="rail-item settings-item"
          aria-current={view === "projects" ? "page" : undefined}
          onClick={() => { setQuery(""); setView("projects"); }}
        >
          Projects
        </button>
        <button
          className="rail-item settings-item"
          aria-current={view === "settings" ? "page" : undefined}
          onClick={() => { setQuery(""); setView("settings"); }}
        >
          Settings
        </button>
      </aside>

      <div className="stage">
        {error && <p className="error banner" role="alert">{error}</p>}
        {view === "tasks" && (
          <main className={selectedId === null ? "tasks-view" : "tasks-view has-detail"}>
            <div className="list-pane">
              <header className="view-head">
                <h2>{searching ? "Search" : tab}</h2>
                {!searching && <p className="view-hint">{TAB_HINT[tab]}</p>}
              </header>
              <SearchBox value={query} onChange={setQuery} />
              <QuickAdd ref={quickAddRef} onCreated={(t) => {
                setAdded(t ?? null);
                void lookupSimilar(t);
                void refresh();
              }} />
              {added && (
                <p className="added" role="status">
                  Added “{added.title}”{addedVisible ? "." : " to Open."}{" "}
                  <button className="link" onClick={() => openTask(added.id)}>Open it</button>{" "}
                  <button className="link quiet" aria-label="Dismiss" onClick={() => { similarSeq.current++; setSimilar([]); setAdded(null); }}>Dismiss</button>
                  {similar.length > 0 && (
                    <span className="similar">
                      {" "}Similar:{" "}
                      {similar.slice(0, 3).map((s) => (
                        <button type="button" key={s.id} className="link" onClick={() => openTask(s.id)}>
                          #{s.id} {s.title}
                        </button>
                      ))}
                    </span>
                  )}
                </p>
              )}
              <TaskList
                tasks={tasks}
                tab={tab}
                query={query}
                pending={pending}
                selectedId={selectedId}
                onSelect={setSelectedId}
                onToggleDone={toggleDone}
              />
            </div>
            {selectedId !== null && (
              <TaskDetail
                key={selectedId}
                taskId={selectedId}
                version={version}
                tasks={tasks}
                onClose={() => setSelectedId(null)}
                onChanged={() => void refresh()}
                onOpenProjects={() => setView("projects")}
                onDeleted={() => {
                  setSelectedId(null);
                  void refresh();
                }}
              />
            )}
          </main>
        )}
        {view === "approvals" && (
          <Approvals version={version} onChanged={() => void refresh()} onOpenTask={openTask} />
        )}
        {view === "activity" && (
          <Activity version={version} onOpenTask={openTask} onSeen={() => void refresh()} />
        )}
        {view === "settings" && (
          <Settings version={version} onChanged={() => void refresh()} onOpenProjects={() => setView("projects")} />
        )}
        {view === "projects" && (
          <Projects version={version} onChanged={() => void refresh()} onOpenTask={openTask} />
        )}
        {jumpOpen && <QuickJump tasks={tasks} onOpen={openTask} onClose={() => setJumpOpen(false)} />}
      </div>
    </div>
  );
}
