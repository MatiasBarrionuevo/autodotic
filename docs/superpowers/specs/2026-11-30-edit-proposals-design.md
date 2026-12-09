# AuTo-DoTic — Agents propose edits on human-only tasks

Date: 2026-11-30 · Status: implemented · Owner: Matias · Size: project
Branch: `feat/v1`. Touches `dotic-core` (perms, service, store, new migration 006, MCP tools), Tauri commands, and the UI (Approvals view, task detail, badge).

## 1. Intent

Matias worked on a task together with Claude. Claude created it through MCP, so it was forced to human-only. When the work was finished, Claude could neither write the result into the notes nor mark the task done. Related tasks from the same session were stuck the same way. Today any edit by an agent on a human-only task fails with "task is human-only", and the agent gives up.

The fix: on a human-only task, an agent's normal edit calls (`update_task`, `complete_task`) don't fail. They become a **proposal** that waits for Matias to approve it. Human-only keeps its meaning: nothing an agent does changes the task without Matias saying yes.

## 2. Goals, non-goals, anti-goals

**Goals**
- An agent that edits or completes a human-only task through the tools it already uses gets its change queued, and is told clearly that it is pending.
- Matias reviews each proposal as a single diff (original → final) and approves or rejects it in one click, or approves everything from one agent at once.
- Several changes in a row from the same agent on the same task appear as one proposal.

**Non-goals**
- Task dependencies (parent / blocked-by links). The app has none. "Related tasks" are handled by grouping proposals per agent and offering Approve all.
- Editing a proposal before approving it. Matias rejects it, or approves it and then edits the task.
- Any change to agent-ok tasks. The claim rules stay as they are.
- A separate `propose_edit` tool.

**Anti-goals (failure even if it works)**
- A proposal that changes the task without explicit human approval.
- Approving something different from what was on screen. This happens if the agent changes the proposal between render and click, or Matias edits the task in the meantime.
- An agent reporting "done" when the change is only pending.
- A notification for every small agent edit.

## 3. Constraints
- All existing rules hold (see `perms.rs`, project design doc). Agents still can never cancel, delete, loosen the policy, approve, or manage tokens or launchers.
- Agent-created tasks stay human-only.
- Approval applies the change **as the human**. The usual update side effects therefore run as today: claim clearing, `sync_check_pause`, `disarm_time_on_finish`.
- MCP rejects unknown arguments. Schema changes are limited to the new `withdraw_proposal` tool and an optional `status` argument on `update_task` that accepts only `"open"` (6.1).

## 4. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| A | New `propose_edit` tool | Explicit, but agents try `update_task` first, hit the error, and stop. That is exactly the failure Matias hit. |
| **B (chosen)** | `update_task` / `complete_task` on a human-only task store a pending proposal instead of failing | The agent's normal path works. Reuses the pending-approval pattern from checks. The reply must say "pending" very clearly. |
| C | Multi-task change sets approved as a unit | Fits related tasks, but needs partial approval and conflict handling across tasks, and leans on dependencies the app doesn't have. |

Matias chose B, plus **Approve all** per agent in the Approvals view, which covers most of what C would give.

## 5. Decisions made with Matias
- Approval flow for agent edits on human-only tasks; Matias is fine confirming every change.
- Approach B with Approve all.
- One open proposal per (task, agent); successive changes merge into it.
- Proposable fields: **title, notes, due_at, remind_at, project, tags, status → done, status → open** (reopen).
- **Not** proposable: cancel, delete, switching to agent-ok (hand-offs cover that).

## 6. Design

### 6.1 When a call becomes a proposal
For an agent caller:
- **Human-only task, status open / in_progress / done:** field edits from `update_task` and `complete_task` are turned into a proposal instead of being authorized as edits.
  - `source` and `agent_policy: human_only` in the same `update_task` call keep their current direct behaviour (already allowed). They are applied immediately in the same transaction, and only the remaining fields go into the proposal.
  - `complete_task` proposes `status: done`. On a done task it is a no-op error ("already done").
  - Reopen: `update_task` gains an optional `status` argument that accepts only `"open"`. It is valid only as a proposal on a done human-only task. Anywhere else it fails with a clear message: on agent-ok tasks status still goes through claim/release/complete. *(Builder's call, see §9.)*
- **Cancelled human-only task:** rejected as today ("task is cancelled"). Agents can't reopen a cancelled task.
- **Agent-ok task:** unchanged. A claim is required, edits apply directly, and there are no proposals.
- The due-date rule for agents (`authorize_due_change`: only earlier, only on tasks with a check) does **not** apply to proposals, because the human applies the change. The approval card shows the side effects instead (6.5).

### 6.2 Merging
One open proposal per (task_id, agent). Each new call:
- For each field in the call: if the field isn't in the proposal yet, record `base` = the task's current value and `value` = the new value. If it is already there, replace `value` and keep `base`.
- If `value == base` after merging, drop the field. If no fields are left, the proposal closes as `withdrawn` (logged).
- Bump the proposal's `version`, but only if its changes or snapshot actually changed (an identical retry keeps the version the human is looking at).
- **Stale rebase:** if a field in the call is stale (the task's current value ≠ `base`), its `base` is reset to the current value. The agent has evidently seen the current task. Stale fields not in the call stay stale.

Different agents have separate proposals. "Agent" means the token name (`Actor::Agent`). Several sessions sharing one token therefore merge into one proposal. Because `get_task` shows each session the shared draft, a later session builds on it rather than blindly overwriting it.

**Re-proposing after a rejection:** if a call would open a proposal whose values exactly equal the caller's most recently rejected proposal on that task, it fails with "You proposed exactly this and it was rejected at …; add a comment instead." Different values open a new proposal normally.

### 6.3 Staleness
A proposal is **stale** if any proposable field of the task (title, notes, due_at, remind_at, project, tags, status) has changed since the proposal was last opened or rebased. This covers fields the proposal doesn't touch, so that approving agent A's proposal makes agent B's proposal on the same task stale: Matias reviewed B against a task that no longer exists. To implement this, the proposal stores a snapshot of all proposable fields (`base_snapshot`), alongside the per-field `base` used for the diff. Staleness is computed on read, not stored. A stale proposal can't be approved, only rejected, or the agent can rebase it with its next call: a call on a stale proposal rebases the fields it contains (per-field `base` and snapshot) and refreshes the snapshot of the fields the proposal does not hold; stale fields the proposal holds but the call doesn't touch keep their old `base` and snapshot value and stay stale (6.2). A fired reminder clears `remind_at` as the system, not the human: open proposals that don't hold `remind_at` follow the cleared value and don't go stale; proposals that hold it do. The UI shows which fields changed underneath.

**Proposals close when the task leaves their scope** (`rejected`, with a reason; logged):
- task cancelled → `task_cancelled`
- task becomes agent-ok, through a human policy change or a fired hand-off → `task_agent_ok`. The agent can then claim the task and edit it directly, and an old proposal can never be approved on top of those direct edits.
- task deleted → removed by cascade.

### 6.4 Approve / reject / withdraw
- `approve_proposal(id, version)`, human only. Fails if `version` ≠ the current version (the agent changed it since render) or the proposal is stale. Otherwise it applies the values through `update_task` as `Actor::Human` in one transaction, marks the proposal `approved`, and logs it. A stored value that no longer parses as its field's type fails the approval (fail closed) and leaves the proposal open.
- `reject_proposal(id)`, human only.
- `approve_all(agent, versions: [(id, version)])`, human only. It approves each proposal independently, each in its own transaction. Stale or version-mismatched ones are skipped and returned to the UI as "skipped: changed since you looked".
- `withdraw_proposal(task_id)`, new MCP tool. The agent withdraws its own open proposal on that task.

### 6.5 What Matias sees
- **Approvals view:** a new "Proposed edits" section next to pending checks. Proposals are grouped by agent; each group header has **Approve all (n)**. Each card shows the task title (links to the task), agent, change count, age, and a per-field diff. Notes are shown as a text diff, not just before/after. Date fields show their side effects where relevant: "check now stops at …", "reminder fires at …", "time hand-off at … is past due time". Stale cards show which field changed and only offer Reject.
- **Task detail:** a banner when there are open proposals ("Claude proposes 3 changes"), with the same diff and actions.
- **Badge:** the Approvals count is distinct tasks with anything waiting (a pending check and/or open proposals). One task with a check and two proposals counts as 1.
- **Notifications:** "Approval needed" fires when a proposal **opens**, not on merges. It uses the existing rule that more than 3 at once become one summary.

```
Proposed edits
── Claude ─────────────────────────────── [Approve all (2)]
#42  Fix login redirect          3 changes · 2 min ago
  title   "Fix login bug" → "Fix login redirect"
  notes   + "Root cause: stale cookie path. Fixed in a1b2c3."
  status  open → done
                                      [Approve] [Reject]
#43  Update auth docs            1 change · 1 min ago
  status  open → done                 [Approve] [Reject]
```

### 6.6 What the agent sees
- `update_task` / `complete_task` on a human-only task return the merged proposal and a plain first line: `"Pending human approval — NOT applied yet. Proposal #N now contains: …"`. Tool descriptions say so up front: *"On a human-only task this creates or updates a proposal the human must approve; nothing changes until then."*
- `get_task` includes `pending_proposal`, the caller's own open proposal on that task (fields, values, version, stale fields), so follow-up edits build on its draft. It does not include other agents' proposals. It also includes `last_decided_proposal`, the caller's most recent approved or rejected proposal on the task (state, decided_at, values), so the agent knows a rejection happened.
- Activity (compact `changes` diffs) gains `proposal_opened`, `proposal_updated`, `proposal_approved`, `proposal_rejected`, `proposal_withdrawn`. The task's `updated` entry after an approval is by `human`, with the proposer recorded on the `proposal_approved` entry.
- Server instructions get one line: on human-only tasks, edits and completion become proposals.

### 6.7 Data
Migration `006_edit_proposals.sql`:

```sql
CREATE TABLE edit_proposals (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  agent       TEXT NOT NULL,
  changes     TEXT NOT NULL,   -- JSON: { field: { base, value } }
  base_snapshot TEXT NOT NULL, -- JSON: all proposable fields at open/rebase
  notified    INTEGER NOT NULL DEFAULT 0,
  version     INTEGER NOT NULL DEFAULT 1,
  state       TEXT NOT NULL,   -- open | approved | rejected | withdrawn
  reason      TEXT,            -- e.g. task_cancelled
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  decided_at  TEXT
);
CREATE UNIQUE INDEX idx_proposals_open ON edit_proposals(task_id, agent) WHERE state = 'open';
```

Permissions: add `Action::ProposeEdit` (agents: allowed on human-only tasks not cancelled), plus `ApproveProposal` / `RejectProposal` (human only). `WithdrawProposal` is allowed for the proposing agent.

## 7. Testing
- perms: the ProposeEdit matrix (human-only vs agent-ok, cancelled, done).
- service: merge rules (new field, replace, revert-to-base drops a field, empty closes), stale detection and rebase, version mismatch on approve, approve side effects (done → claim cleared, check paused, time hand-off disarmed), approve_all skipping, task cancel closes proposals, deletion cascade.
- MCP: `update_task` / `complete_task` return the pending text; `get_task` shows only the caller's own proposal; `withdraw_proposal`; unknown args still rejected; mixed `source` + `notes` call.
- UI: grouping and Approve all, stale card has no Approve, banner in task detail, badge count.

## 8. Left to the builder
Exact JSON shapes and naming, text-diff rendering for notes, Tauri command signatures, and styling consistent with the existing approval cards.

## 9. Calls made after review (Claude's, for Matias to check)
1. **Reopen** is done through an optional `status: "open"` argument on `update_task`, rather than a new tool or dropping reopen.
2. **Task becomes agent-ok** (by a human, or by a fired hand-off): open proposals close with reason `task_agent_ok`.
3. **Agent identity = token name.** Sessions sharing a token share one proposal; `get_task` shows them the shared draft.
4. **Identical re-proposal after a rejection is refused** with a "comment instead" message. `get_task` shows the last decision.
5. **Staleness covers all proposable fields**, not just the proposal's own. Approving one agent's proposal makes the others on that task stale.
6. **The badge counts tasks**, not proposals.
