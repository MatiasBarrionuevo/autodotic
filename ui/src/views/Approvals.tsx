import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "../api";
import { actorName } from "../components/ActivityList";
import CheckEditor from "../components/CheckEditor";
import CheckTest from "../components/CheckTest";
import CheckDetails, { handoffResolved } from "../components/CheckDetails";
import ProposalCard from "../components/ProposalCard";
import type { LauncherDto, PendingCheckDto, PendingProposalDto } from "../types";

interface Props {
  /** Bumped by the parent when data changed elsewhere. */
  version: number;
  onOpenTask: (id: number) => void;
  /** Called after any mutation so the parent refreshes badges/lists. */
  onChanged: () => void;
}

export default function Approvals({ version, onOpenTask, onChanged }: Props) {
  const [items, setItems] = useState<PendingCheckDto[] | null>(null);
  const [proposals, setProposals] = useState<PendingProposalDto[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Set when approveAll itself triggers the parent's refresh, so the resulting
  // reload doesn't immediately clear the "Skipped" notice it just produced.
  const ownChange = useRef(false);
  const [editing, setEditing] = useState<number | null>(null);
  const [launchers, setLaunchers] = useState<LauncherDto[] | null>(null);

  const load = useCallback(async () => {
    try {
      const [pending, props, ls] = await Promise.all([
        api.listPendingChecks(),
        api.listOpenProposals(),
        api.listLaunchers().catch((e) => {
          setError(String(e));
          return null;
        }),
      ]);
      setLaunchers(ls);
      setItems(pending);
      setProposals(props);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    if (ownChange.current) ownChange.current = false;
    else setNotice(null);
    void load();
  }, [load, version]);

  async function act(fn: () => Promise<unknown>) {
    if (busy) return;
    setBusy(true);
    setNotice(null);
    try {
      await fn();
      setError(null);
      await load();
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function approveAll(group: PendingProposalDto[]) {
    if (busy) return;
    const batch: [number, number][] = group
      .filter((p) => p.proposal.stale_fields.length === 0)
      .map((p) => [p.proposal.id, p.proposal.version]);
    setBusy(true);
    try {
      const r = await api.approveAllProposals(batch);
      setError(null);
      const titles = new Map(group.map((p) => [p.proposal.id, p.task.title]));
      setNotice(
        r.skipped.length
          ? r.skipped
              .map((s) => `Skipped "${titles.get(s.id) ?? `#${s.id}`}": ${s.reason}`)
              .join("; ")
          : null,
      );
      await load();
      ownChange.current = true;
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  const byAgent = new Map<string, PendingProposalDto[]>();
  for (const p of proposals) {
    byAgent.set(p.proposal.agent, [...(byAgent.get(p.proposal.agent) ?? []), p]);
  }
  const empty = items && items.length === 0 && proposals.length === 0;

  return (
    <main className="approvals-view">
      <header className="view-head">
        <h2>Approvals</h2>
        <p className="view-hint">Changes agents asked for. Nothing here takes effect until you approve it.</p>
      </header>
      {error && <p className="error">{error}</p>}
      {notice && <p className="hint" role="status">{notice}</p>}
      {empty && <p className="empty">You're all caught up. Agent requests will show up here.</p>}
      {proposals.length > 0 && (
        <section aria-label="Proposed edits">
          <h3 className="section-title">Proposed edits</h3>
          <p className="panel-hint">Edits to tasks that only you can change. Approving applies them as if you made them.</p>
          {[...byAgent.entries()].map(([agent, group]) => {
            const n = group.filter((p) => p.proposal.stale_fields.length === 0).length;
            return (
              <div key={agent} role="group" aria-label={`Proposals from ${agent}`} className="agent-group">
                <h4 className="agent-group-head">
                  <span>From <span className="agent-name">{agent}</span></span>
                  <button disabled={n === 0 || busy} onClick={() => void approveAll(group)}>
                    Approve all ({n})
                  </button>
                </h4>
                {group.map(({ task, proposal, has_check }) => (
                  <ProposalCard
                    key={proposal.id}
                    task={task}
                    proposal={proposal}
                    hasCheck={has_check}
                    disabled={busy}
                    onOpenTask={onOpenTask}
                    onApprove={(id, v) => void act(() => api.approveProposal(id, v))}
                    onReject={(id) => void act(() => api.rejectProposal(id))}
                  />
                ))}
              </div>
            );
          })}
        </section>
      )}
      {items && items.length > 0 && (
        <>
          <h3 className="section-title">Checks to approve</h3>
          <p className="panel-hint">Commands an agent wants to run on a schedule. They never run until you approve this exact command.</p>
        </>
      )}
      {items?.map(({ task, check }) => (
        <article key={check.id} className="approval-card">
          <h3>
            <button className="link" onClick={() => onOpenTask(task.id)}>{task.title}</button>
          </h3>
          <p className="muted">
            <span className="role-chip">{check.role === "ready" ? "Ready check" : "Done check"}</span>
            {" · "}Proposed by <span className="agent-name">{actorName(check.proposed_by)}</span>
          </p>
          {editing === check.id ? (
            <CheckEditor
              taskId={task.id}
              role={check.role}
              check={check}
              onSaved={() => {
                setEditing(null);
                void load();
                onChanged();
              }}
              onCancel={() => setEditing(null)}
            />
          ) : (
            <>
              <CheckDetails check={check} launchers={launchers} />
              {/* The hash is that of the exact check object rendered above. */}
              <div className="actions">
              <button
                className="primary"
                disabled={!handoffResolved(check, launchers)}
                onClick={() => void act(() => api.approveCheck(check.id, check.current_hash))}
              >
                Approve
              </button>
              <button onClick={() => setEditing(check.id)}>Edit</button>
              <button onClick={() => void act(() => api.rejectCheck(check.id))}>Reject</button>
              </div>
              <CheckTest role={check.role} def={check.def} />
            </>
          )}
        </article>
      ))}
    </main>
  );
}
