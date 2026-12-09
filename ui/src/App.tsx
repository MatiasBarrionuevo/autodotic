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
import TaskList, { filterTasks, shownOrder, TAB_HINT, TABS, type PendingInfo, type Tab } from "./views/TaskList";
import "./styles.css";

const MOD = typeof navigator !== "undefined" && /mac/i.test(navigator.platform) ? "⌘" : "Ctrl";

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

  // Single-key shortcuts while not typing: N adds a task, ↑/↓ (or K/J) move
  // through the list. Cmd/Ctrl+Enter marks the open task done from anywhere.
  const keys = useRef({ view, tab, query, tasks, selectedId, jumpOpen });
  keys.current = { view, tab, query, tasks, selectedId, jumpOpen };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const k = keys.current;
      if (k.jumpOpen || k.view !== "tasks") return;
      const mac = /mac/i.test(navigator.platform);
      const mod = mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      if (mod && e.key === "Enter" && !e.altKey && !e.shiftKey) {
        const t = k.tasks.find((x) => x.id === k.selectedId);
        if (!t || t.status === "cancelled") return;
        e.preventDefault();
        void toggleDone(t);
        return;
      }
      const el = e.target as HTMLElement | null;
      if (e.metaKey || e.ctrlKey || e.altKey || el?.closest("input, textarea, select, [contenteditable]")) return;
      if (e.key === "n" || e.key === "N") {
        e.preventDefault();
        quickAddRef.current?.focus();
        return;
      }
      const down = e.key === "ArrowDown" || e.key === "j";
      const up = e.key === "ArrowUp" || e.key === "k";
      if (!down && !up) return;
      const order = shownOrder(k.tasks, k.tab, k.query);
      if (order.length === 0) return;
      e.preventDefault();
      const i = order.findIndex((t) => t.id === k.selectedId);
      const next = i === -1 ? (down ? 0 : order.length - 1) : Math.min(order.length - 1, Math.max(0, i + (down ? 1 : -1)));
      setSelectedId(order[next].id);
      document.querySelector(`[data-task-row="${order[next].id}"]`)?.scrollIntoView?.({ block: "nearest" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // toggleDone only reads state through its arguments and refresh.
    // eslint-disable-next-line react-hooks/exhaustive-deps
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
          className={`rail-item updates-item${unseenCount > 0 ? " has-updates" : ""}`}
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
        <dl className="shortcuts" aria-label="Keyboard shortcuts">
          <div><dt><kbd>N</kbd></dt><dd>New task</dd></div>
          <div><dt><kbd>↑</kbd><kbd>↓</kbd></dt><dd>Move</dd></div>
          <div><dt><kbd>{MOD}</kbd><kbd>↩</kbd></dt><dd>Mark done</dd></div>
          <div><dt><kbd>{MOD}</kbd><kbd>K</kbd></dt><dd>Jump to task</dd></div>
          <div><dt><kbd>Esc</kbd></dt><dd>Close task</dd></div>
        </dl>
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
              <header className="view-head with-search">
                <div className="view-head-row">
                  <h2>{searching ? "Search" : tab}</h2>
                  <SearchBox value={query} onChange={setQuery} />
                </div>
                <p className="view-hint">{searching ? "Every task, any status, by title or #id." : TAB_HINT[tab]}</p>
              </header>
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
