import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "./api";
import Approvals from "./views/Approvals";
import Settings from "./views/Settings";
import QuickAdd from "./components/QuickAdd";
import type { Task, TaskListItem } from "./types";
import TaskDetail from "./views/TaskDetail";
import TaskList, { type Tab } from "./views/TaskList";
import "./styles.css";

type View = "tasks" | "approvals" | "settings";

export default function App() {
  const [view, setView] = useState<View>("tasks");
  const [tab, setTab] = useState<Tab>("Inbox");
  const [tasks, setTasks] = useState<TaskListItem[]>([]);
  const [pendingCount, setPendingCount] = useState(0);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [version, setVersion] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const quickAddRef = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    try {
      const [all, checks, proposals] = await Promise.all([
        api.listTasks(),
        api.listPendingChecks(),
        api.listOpenProposals(),
      ]);
      setTasks(all);
      // One task with a pending check and proposals counts once.
      setPendingCount(
        new Set([...checks.map((c) => c.task.id), ...proposals.map((p) => p.task.id)]).size,
      );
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
      api.onOpenTask((id) => {
        setView("tasks");
        setSelectedId(id);
      }),
    ];
    return () => {
      subs.forEach((s) => void s.then((unlisten) => unlisten()));
    };
  }, [refresh]);

  async function toggleDone(t: Task) {
    try {
      await api.updateTask(t.id, { status: t.status === "done" ? "open" : "done" });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="app">
      <header>
        <h1>AuTo-DoTic</h1>
        <nav>
          <button onClick={() => setView("tasks")}>Tasks</button>
          {pendingCount > 0 && (
            <button className="approve-badge" onClick={() => setView("approvals")}>
              ⚠ {pendingCount} to approve
            </button>
          )}
          <button onClick={() => setView("settings")}>Settings</button>
        </nav>
      </header>
      {error && <p className="error">{error}</p>}
      {view === "tasks" && (
        <main className="tasks-view">
          <QuickAdd ref={quickAddRef} onCreated={() => void refresh()} />
          <div className="panes">
            <TaskList
              tasks={tasks}
              tab={tab}
              onTab={setTab}
              selectedId={selectedId}
              onSelect={setSelectedId}
              onToggleDone={toggleDone}
            />
            {selectedId !== null && (
              <TaskDetail
                key={selectedId}
                taskId={selectedId}
                version={version}
                onDeleted={() => {
                  setSelectedId(null);
                  void refresh();
                }}
              />
            )}
          </div>
        </main>
      )}
      {view === "approvals" && (
        <Approvals
          version={version}
          onChanged={() => void refresh()}
          onOpenTask={(id) => {
            setSelectedId(id);
            setView("tasks");
          }}
        />
      )}
      {view === "settings" && (
        <Settings
          version={version}
          onChanged={() => void refresh()}
          onOpenTask={(id) => {
            setSelectedId(id);
            setView("tasks");
          }}
        />
      )}
    </div>
  );
}
