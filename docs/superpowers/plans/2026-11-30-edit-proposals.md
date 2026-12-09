# Edit Proposals Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On a human-only task, an agent's `update_task` / `complete_task` produces a pending proposal (one per task+agent, merged) that Matias approves or rejects in the app, instead of an error.

**Architecture:** A pure `proposals` module holds the model and the merge/staleness rules. `store/proposals.rs` persists it (migration 006). `service/proposals.rs` handles authorization, logging, approve/reject/withdraw/approve-all and the close-on-scope-change hook, and applies approved changes through the existing update path as `Actor::Human`. The MCP tools route agent edits through the service's `edit_task` / `complete_or_propose`. The UI adds a "Proposed edits" section to Approvals and a banner in task detail.

**Tech Stack:** Rust (dotic-core, rusqlite, rmcp, serde/schemars), Tauri 2 commands, React/TS + vitest.

**Spec:** `docs/superpowers/specs/2026-11-30-edit-proposals-design.md`

## Global Constraints
- Agents never apply an edit to a human-only task; only a human approval does, and it applies as `Actor::Human`.
- Proposable fields: title, notes, due_at, remind_at, project, tags, status→done, status→open (reopen, done tasks only). Not proposable: cancel, delete, agent_policy→agent_ok.
- One open proposal per (task_id, agent); agent = token name.
- Agent reply text starts exactly with `Pending human approval — NOT applied yet.`
- Identical re-proposal refusal message: `You proposed exactly this and it was rejected at {rfc3339}; add a comment instead.`
- Close reasons: `task_cancelled`, `task_agent_ok`.
- Activity actions: `proposal_opened`, `proposal_updated`, `proposal_approved`, `proposal_rejected`, `proposal_withdrawn`. before/after = proposal JSON.
- MCP still rejects unknown args; schema changes are only `withdraw_proposal` and `update_task.status` (accepts only `"open"`).
- Agent-ok tasks: behaviour unchanged (claim rules, `authorize_due_change`).
- Matias's Mac has no Rust: run Rust builds and tests in a Linux clone (`cargo test -p dotic-core`, `cargo test -p` for src-tauri), and UI tests with `cd ui && pnpm test`. Leave the `minimumReleaseAgeExclude` lines in pnpm-workspace.yaml out of commits.

## Review Focus
1. **Agent changes the proposal while Matias is looking at it.** Approve with an old version must fail and leave the task untouched. Test: `approve_with_old_version_fails` (Task 3).
2. **A reminder fires while a remind_at proposal is pending.** The scheduler clears remind_at, so the proposal must show as stale and can't be approved. Test: `fired_reminder_makes_proposal_stale` (Task 3).
3. **An agent sends `complete_task` and then notes edits in separate calls.** This must produce one proposal with both changes, and only one notification. Test: `successive_calls_merge_and_notify_once` (Task 3).
4. **A mixed `update_task` with `source` plus `notes` on a human-only task.** The source applies now and the notes are proposed, in one transaction. Test: `mixed_source_and_notes` (Task 3).
5. **Approve all where one proposal went stale between render and click.** The others are approved, the stale one is returned as skipped, and nothing half-applies. Test: `approve_all_skips_stale` (Task 3).

---

### Task 1: Proposal model and pure rules

**Files:**
- Create: `crates/dotic-core/src/proposals.rs`
- Modify: `crates/dotic-core/src/lib.rs` (add `pub mod proposals;`)
- Test: `crates/dotic-core/tests/proposals_rules.rs`

**Interfaces:**
- Produces:
  - `enum ProposalState { Open, Approved, Rejected, Withdrawn }`, serde snake_case.
  - `enum ProposalField { Title, Notes, DueAt, RemindAt, Project, Tags, Status }`, serde snake_case, `Ord` (used as a BTreeMap key).
  - `struct ProposableFields { title: String, notes: String, due_at: Option<DateTime<Utc>>, remind_at: Option<DateTime<Utc>>, project: Option<String>, tags: Vec<String>, status: Status }` with `fn of(t: &Task) -> Self` and `fn get(&self, f: ProposalField) -> serde_json::Value`.
  - `struct FieldChange { base: serde_json::Value, value: serde_json::Value }`.
  - `struct Proposal { id: i64, task_id: i64, agent: String, changes: BTreeMap<ProposalField, FieldChange>, base_snapshot: ProposableFields, version: i64, state: ProposalState, reason: Option<String>, created_at, updated_at: DateTime<Utc>, decided_at: Option<DateTime<Utc>>, notified: bool }`. Serialize/Deserialize.
  - `fn requested_changes(patch: &TaskPatch) -> BTreeMap<ProposalField, serde_json::Value>`: proposable fields only. It ignores `source` and `agent_policy`. `status` is included as its JSON value.
  - `fn stale_fields(p: &Proposal, current: &ProposableFields) -> Vec<ProposalField>`: every proposable field where `current.get(f) != p.base_snapshot.get(f)`.
  - `fn merge(p: &mut Proposal, current: &ProposableFields, req: BTreeMap<ProposalField, serde_json::Value>)`, in this order: (1) if stale, set `base_snapshot = current.clone()` and every existing change's `base = current.get(f)`; (2) for each requested field, insert with `base = current.get(f)` or replace `value` (keeping `base`); (3) drop changes where `value == base`; (4) `version += 1`. The caller sets timestamps.
  - `fn to_patch(p: &Proposal) -> TaskPatch`: values back into patch fields (`due_at`/`remind_at`/`project` as `Some(Option<_>)`).
  - `fn same_values(a: &Proposal, b: &Proposal) -> bool`: compares the `value`s per field only.

- [ ] **Step 1: Write failing tests** in `tests/proposals_rules.rs`:
  - `merge_new_field_records_base`: base = current title, value = new.
  - `merge_same_field_keeps_base_replaces_value`.
  - `merge_back_to_base_drops_field`: changes become empty.
  - `stale_when_untouched_field_changes`: the proposal only has notes, the current title differs from the snapshot, so the result is `[Title]`.
  - `merge_rebases_stale_snapshot`: after merge, `stale_fields(...)` is empty and existing bases equal current values.
  - `to_patch_roundtrip`: `requested_changes(to_patch(p))` equals the values.
  - `requested_changes_ignores_source_and_policy`.
- [ ] **Step 2:** Run `cargo test -p dotic-core --test proposals_rules`. Expected: compile FAIL.
- [ ] **Step 3:** Implement the module with the signatures above.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): edit proposal model and merge rules`.

### Task 2: Storage (migration 006)

**Files:**
- Create: `crates/dotic-core/migrations/006_edit_proposals.sql` (the table and partial unique index exactly as in spec §6.7, including `base_snapshot` and `notified`)
- Create: `crates/dotic-core/src/store/proposals.rs`
- Modify: `crates/dotic-core/src/store/mod.rs` (register the migration, `pub mod proposals;`)
- Test: `crates/dotic-core/tests/store_proposals.rs`

**Interfaces:**
- Consumes: `Proposal` (Task 1).
- Produces (all `tx: &Transaction`):
  - `insert_proposal(tx, &Proposal) -> Result<i64>`
  - `update_proposal(tx, &Proposal) -> Result<()>`
  - `get_proposal(tx, id) -> Result<Option<Proposal>>`
  - `get_open(tx, task_id, agent: &str) -> Result<Option<Proposal>>`
  - `list_open(tx) -> Result<Vec<Proposal>>` (oldest first)
  - `list_open_for_task(tx, task_id) -> Result<Vec<Proposal>>`
  - `last_decided(tx, task_id, agent) -> Result<Option<Proposal>>` (state approved or rejected, newest `decided_at`)
  - `take_open_unnotified(tx) -> Result<Vec<Proposal>>` (sets `notified = 1` on the returned rows)

- [ ] **Step 1: Failing tests:**
  - `insert_get_roundtrip`
  - `second_open_for_same_task_agent_violates_unique`: the insert returns `Err(Error::Db(_))`.
  - `closed_proposal_allows_new_open`
  - `take_open_unnotified_returns_once`
  - `task_delete_cascades`: needs `PRAGMA foreign_keys`, which is already on (see the checks cascade).
- [ ] **Step 2:** Run `cargo test -p dotic-core --test store_proposals`. Expected: FAIL.
- [ ] **Step 3:** Implement. Store `changes` and `base_snapshot` as JSON text; map `state` with str helpers like `store/checks.rs`.
- [ ] **Step 4:** Run again. Expected: PASS. Then run the full `cargo test -p dotic-core` (migrations still apply).
- [ ] **Step 5:** Commit `feat(store): edit_proposals table`.

### Task 3: Permissions and service

**Files:**
- Modify: `crates/dotic-core/src/perms.rs`
- Create: `crates/dotic-core/src/service/proposals.rs` (declared with `mod proposals;` in `service.rs`)
- Modify: `crates/dotic-core/src/service.rs`:
  - Extract `update_task`'s body into `fn update_in_tx(tx, actor, id, patch, now) -> Result<Task>`.
  - In `update_in_tx`, call `close_open_proposals` when the resulting status is `Cancelled` (reason `task_cancelled`) or the policy goes HumanOnly→AgentOk (reason `task_agent_ok`).
  - Add `proposals` and `last_decided_proposal` to `TaskDetail`.
- Modify: `crates/dotic-core/src/service/handoff.rs` `fire`: after setting `AgentOk`, call `close_open_proposals(tx, task_id, "task_agent_ok", &Actor::System, now)`.
- Test: `crates/dotic-core/tests/service_proposals.rs`, `crates/dotic-core/tests/perms.rs` (extend)

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `Action::ProposeEdit`: for agents, Ok iff the task is HumanOnly and its status ≠ Cancelled. Otherwise forbidden: `"task is agent-ok: claim it and edit directly"` / `"task is cancelled"`.
  - `Action::ApproveProposal`, `Action::RejectProposal`: forbidden for agents (`"agents cannot approve proposals"`).
  - `Action::WithdrawProposal`: Ok for agents.
  - `pub struct ProposalView { #[serde(flatten)] proposal: Proposal, stale_fields: Vec<ProposalField> }`
  - `pub enum EditOutcome { Applied(Task), Proposed(ProposalView) }`
  - `Service::edit_task(&self, actor, id, patch: TaskPatch) -> Result<EditOutcome>`: human, agent-ok task, or no proposable fields means it delegates to `update_in_tx` and returns `Applied`. For a human-only task and an agent: authorize `ProposeEdit`; apply `source` / `agent_policy: HumanOnly` directly via `update_in_tx` if present; then open or merge (same tx). `status` in the patch: only `Open` is accepted, and only if the task is Done. Otherwise `Invalid("status can only be proposed as open on a done task")`.
  - `Service::complete_or_propose(&self, actor, id) -> Result<EditOutcome>`: for an agent on human-only, propose `status: done`. If the task is already Done: `Invalid("task is already done")`. Otherwise it is the existing `complete_task`.
  - `Service::approve_proposal(&self, actor, id, version: i64) -> Result<Task>`. Errors: not open, `Invalid("proposal changed since you looked")` on a version mismatch, `Invalid("task changed since proposed: {fields}")` if stale. Applies `to_patch` via `update_in_tx(tx, &Actor::Human, ...)`, sets Approved and `decided_at`, and logs `proposal_approved` (actor Human; the proposal JSON carries the agent).
  - `Service::reject_proposal(&self, actor, id) -> Result<Proposal>`
  - `Service::approve_all(&self, actor, items: &[(i64, i64)]) -> Result<ApproveAllResult>`, where `ApproveAllResult { approved: Vec<i64>, skipped: Vec<(i64, String)> }`. It runs one tx per item; errors become `skipped` with `error_text`-style messages.
  - `Service::withdraw_proposal(&self, actor, task_id) -> Result<Proposal>`: NotFound if the caller has no open proposal.
  - `Service::list_open_proposals(&self, actor) -> Result<Vec<(Task, ProposalView, bool /*has_check*/)>>`, human only.
  - `Service::take_proposal_notifications(&self) -> Result<Vec<(Task, Proposal)>>`
  - `pub(crate) fn close_open_proposals(tx, task_id, reason: &str, actor: &Actor, now) -> Result<()>`: sets Rejected with that reason and logs `proposal_rejected`.
  - `TaskDetail.proposals: Vec<ProposalView>`: for a human, all open proposals; for an agent, only their own. `TaskDetail.last_decided_proposal: Option<Proposal>`: agents only.
  - Opening a new proposal whose values `same_values` the caller's `last_decided` proposal, with state Rejected and `reason == None`, returns `Invalid` with the exact refusal message (Global Constraints). If merging leaves zero changes, the proposal is set Withdrawn and logged `proposal_withdrawn`. An empty proposal is never inserted.

- [ ] **Step 1: Failing perms tests:** `agent_propose_edit_human_only_ok`, `agent_propose_edit_on_agent_ok_forbidden`, `agent_propose_edit_on_cancelled_forbidden`, `agent_cannot_approve_proposal`.
- [ ] **Step 2: Failing service tests** (setup and helpers copied from `tests/service_tasks.rs`):
  - `agent_edit_on_human_only_creates_proposal_task_unchanged`
  - `successive_calls_merge_and_notify_once`: notes, then `complete_or_propose`; one proposal with notes+status, version 2; `take_proposal_notifications` returns 1, then 0.
  - `revert_to_base_closes_as_withdrawn`
  - `mixed_source_and_notes`: source applied, notes pending.
  - `approve_applies_as_human_with_side_effects`: status done clears the claim, the check is paused (as `sync_check_pause`), and the time hand-off is disarmed; the `updated` activity actor is Human.
  - `approve_with_old_version_fails`
  - `fired_reminder_makes_proposal_stale`: `fire_reminder`, then approve returns Err and `stale_fields == [RemindAt]`.
  - `approving_one_agent_stales_other`
  - `approve_all_skips_stale`
  - `identical_reproposal_after_reject_refused`, and `different_values_after_reject_allowed`
  - `cancel_closes_open_proposals`, `policy_to_agent_ok_closes_open_proposals`, `handoff_fire_closes_open_proposals` (fire via the existing manual hand-off test helper in `tests/handoff.rs`)
  - `reopen_only_on_done`
  - `complete_on_done_is_invalid`
  - `agent_get_task_sees_only_own_proposal_and_last_decided`
  - `due_change_proposal_ignores_agent_due_rule`: on a task with a check, proposing a later due date is allowed.
  - `agent_ok_task_edit_unchanged`: still needs a claim.
- [ ] **Step 3:** Run `cargo test -p dotic-core --test service_proposals --test perms`. Expected: FAIL.
- [ ] **Step 4:** Implement perms, the `update_in_tx` refactor, `service/proposals.rs`, and the handoff hook.
- [ ] **Step 5:** Run the full `cargo test -p dotic-core`. Expected: all PASS, existing 261 included.
- [ ] **Step 6:** Commit `feat(core): agents propose edits on human-only tasks`.

### Task 4: MCP tools

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs`
- Test: `crates/dotic-core/tests/mcp.rs` (extend; use the existing `start()` / `connected()` helpers)

**Interfaces:**
- Consumes: `edit_task`, `complete_or_propose`, `withdraw_proposal`, `TaskDetail.proposals` / `last_decided_proposal` (Task 3).
- Produces:
  - `UpdateTaskArgs.status: Option<ReopenStatus>`, where `enum ReopenStatus { Open }` (snake_case).
  - New tool `withdraw_proposal(task_id)`.
  - `AgentTaskView` gains `pending_proposal: Option<ProposalView>` and `last_decided_proposal: Option<Proposal>`, both `skip_serializing_if = "Option::is_none"`.
  - For `EditOutcome::Proposed`, `update_task` / `complete_task` return two texts: first `Pending human approval — NOT applied yet. Proposal #{id} now contains: {comma-separated fields}.`, second the proposal JSON. `Applied` returns the task JSON as today.
  - Descriptions:
    - `update_task`: replace the start with `"Edit a task. On a human-only task this creates or updates a proposal the human must approve; nothing changes until then. On an agent-ok task you need an active claim. agent_policy can only be tightened to human_only; status accepts only \"open\" (propose reopening a done human-only task)."`
    - `complete_task`: `"Mark a task done. On an agent-ok task you must hold an active claim; on a human-only task this proposes completion for the human to approve."`
    - Server instructions: append `" On human-only tasks, update_task and complete_task create a proposal the human approves; tell the human it is pending, never that it is done."`

- [ ] **Step 1: Failing tests:**
  - `lists_all_tools` updated to include `withdraw_proposal`.
  - `update_human_only_returns_pending_text`
  - `complete_human_only_returns_pending_text`
  - `get_task_shows_pending_proposal`
  - `withdraw_proposal_tool`
  - `update_task_rejects_status_done`: unknown enum value means a schema error.
- [ ] **Step 2:** Run `cargo test -p dotic-core --test mcp`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(mcp): edits on human-only tasks become proposals`.

### Task 5: Tauri commands, tray count, notifications

**Files:**
- Modify: `src-tauri/src/commands.rs`, `src-tauri/src/main.rs` (register commands), `src-tauri/src/tray.rs`
- Modify: `crates/dotic-core/src/scheduler.rs` (proposal notifications next to `take_approval_notifications`)
- Test: in-file tests in `commands.rs`, `tray.rs`; `crates/dotic-core/tests/scheduler.rs`

**Interfaces:**
- Produces commands (all as HUMAN):
  - `list_open_proposals() -> Vec<PendingProposalDto { task: TaskDto, proposal: ProposalDto, has_check: bool }>`
  - `approve_proposal(id, version) -> TaskDto`
  - `reject_proposal(id)`
  - `approve_all_proposals(items: Vec<(i64, i64)>) -> ApproveAllResultDto { approved: Vec<i64>, skipped: Vec<{id, reason}> }`
  - `ProposalDto` mirrors `ProposalView`. `TaskDetailDto.proposals: Vec<ProposalDto>`.
- Tray `to_approve` = the number of distinct task ids across pending checks and open proposals.
- Scheduler notification: title `Approval needed: {task.title}`, body `{agent} proposes {n} change(s)`. Batch summary: `🔔 {n} edits need your approval`.

- [ ] **Step 1: Failing tests:**
  - `tray`: `counts_tasks_with_check_and_proposal_once`
  - `scheduler`: `proposal_opened_notifies_once`
  - `commands`: `approve_all_proposals_reports_skipped`
- [ ] **Step 2:** Run the tests. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests plus the full `cargo test`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(tauri): proposal commands, tray count, notifications`.

### Task 6: UI

**Files:**
- Modify: `ui/src/types.ts`, `ui/src/api.ts`, `ui/src/views/Approvals.tsx`, `ui/src/views/TaskDetail.tsx`, `ui/src/App.tsx`, `ui/src/fixtures.ts`
- Create: `ui/src/components/ProposalCard.tsx`, `ui/src/components/ProposalCard.test.tsx`
- Test: `ui/src/views/Approvals.test.tsx` (extend)

**Interfaces:**
- Consumes: Task 5 commands and DTOs.
- Produces:
  - `ProposalCard({ task, proposal, hasCheck, onApprove, onReject })`. It shows one row per change (title, notes as a line diff, dates formatted with `dates.ts`, tags, status) and side-effect hints:
    - `due_at` and `hasCheck`: `Check now stops at {date}`
    - `remind_at`: `Reminder fires at {date}`
    - `due_at` with `task.handoff.at` after the new due: `Time hand-off at {date} is after the new due time`
    - When `stale_fields` is non-empty: `Changed since proposed: {fields}`, and no Approve button. Approve passes `proposal.version`.
  - Approvals: a "Proposed edits" section grouped by `proposal.agent`. Each group header has `Approve all ({n})`, counting non-stale cards only, and shows the skipped reasons from the result in the existing error/notice area.
  - TaskDetail: a banner `{agent} proposes {n} change(s)` with the ProposalCard(s) above the fields.
  - App badge: distinct task ids from `listPendingChecks()` and `listOpenProposals()`.

- [ ] **Step 1: Failing tests:**
  - `ProposalCard`: `renders_changes_and_approve_passes_version`, `stale_card_has_no_approve`, `shows_check_stop_hint_for_due_change`.
  - Approvals: `groups_by_agent_and_approve_all_sends_non_stale`.
  - App/badge: `badge_counts_distinct_tasks` (put it in `App.test.tsx`).
- [ ] **Step 2:** Run `cd ui && pnpm test`. Expected: FAIL.
- [ ] **Step 3:** Implement. Reuse the styles from `.approval-card`, and use `ConfirmButton` for Reject (not `window.confirm`).
- [ ] **Step 4:** Run `pnpm test && pnpm build`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(ui): review and approve agent edit proposals`.

### Task 7: Docs and manual check

**Files:** `README.md` ("Try it": add steps for proposals), the spec's Status set to `implemented`.

- [ ] **Step 1:** Add the README steps:
  1. From an agent, edit the notes on a human-only task and see the pending reply.
  2. Approve it in Approvals and see the task updated.
  3. Complete another task twice; there should be one card.
  4. Reject it, then resend the identical proposal; it should be refused.
- [ ] **Step 2:** Run the full `cargo test && (cd ui && pnpm test)`. Expected: all PASS.
- [ ] **Step 3:** Commit `docs: edit proposals`.
