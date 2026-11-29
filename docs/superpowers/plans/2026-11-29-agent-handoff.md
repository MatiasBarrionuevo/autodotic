# Agent Hand-off Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** When a task is handed off (manual flip, set time, or its check matching), the app flips it to agent-ok and runs a human-written launcher command that starts an agent on it.

**Architecture:** Hand-off state lives on the task (`HandoffInfo`) and in the check definition (`NotifyMode::OnMatchHandoff` + `handoff_launcher_id`, both inside the approval hash). Launchers and launch runs get their own tables. The existing 15 s scheduler tick fires time hand-offs; `run_check` fires check-match hand-offs on the existing not-matching→matching edge; both call one service operation `hand_off`, then the scheduler runs the launch.

**Tech Stack:** Rust (dotic-core: rusqlite + rusqlite_migration, tokio, rmcp 3.12, schemars), Tauri 2 (src-tauri), React + Vite + TypeScript + vitest (ui).

**Spec:** `docs/superpowers/specs/2026-11-29-agent-handoff-design.md` (builds on `2026-11-28-auto-dotic-design.md`).

## Global Constraints

- Only `{id}` is substituted in a launcher command, replaced by the decimal task id. No other placeholder exists; `{` `}` elsewhere are literal. A launcher command without `{id}` cannot be saved.
- Task title, notes, source context or any agent-written text never reaches the shell.
- Launchers are created/edited/deleted only by `Actor::Human` (Tauri commands). MCP exposes them read-only.
- A launcher referenced by an armed hand-off cannot be disabled or deleted. No fallback to another launcher, ever.
- Default launch timeout: 1800 s, per launcher.
- One armed hand-off per task (time XOR check). When one fires, all others on the task are disarmed.
- Agents may propose a hand-off only inside `propose_check`; agents may call `cancel_handoff` on any task; agents never arm a time hand-off.
- Every check stops running once `now >= task.due_at`; moving `due_at` later or clearing it resumes it. Human "Run now" still works past due, but a run past due never hands off.
- Agents may only move `due_at` earlier (never later, never clear) on a task that has a check.
- Activity actions (exact strings): `handoff_armed`, `handoff_cancelled`, `handoff_fired`, `handoff_failed`, `handoff_incomplete`, `check_stopped_due`, `launcher_created`, `launcher_updated`, `launcher_deleted`. Actor `system` for time/check triggers and app bookkeeping, `human` for manual.
- Notification copy (exact): `🤖 Handed #{id} to an agent ({launcher})`, `⚠️ Launch failed for #{id}: {first stderr line}`, `🤖 Agent finished without completing #{id}`, `✅ #{id} completed by an agent`, due body suffix ` · check stopped, never matched`.
- Existing approved checks must stay approved after upgrade: adding fields must not change `def_hash` of existing definitions.
- Run before every commit: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`; UI tasks also `pnpm --dir ui test`. (`pnpm --dir ui build` must have run once so `ui/dist` exists.)

## Review Focus

1. **Upgrade with approved checks:** an existing approved check (no hand-off) must still be runnable after migration 005 — `def_hash` unchanged. Test in Task 1.
2. **Double fire:** a manual hand-off and a time trigger (or two ticks) racing on one task must produce exactly one launch. Test in Task 4.
3. **App closed past both `handoff_at` and `due_at`:** the time hand-off still fires once on the next tick; a check hand-off on a past-due task never fires. Tests in Tasks 3 and 5.
4. **Check edited after arming:** an agent re-proposing a hand-off check sends it back to pending and nothing launches until re-approved; a human edit clears `stopped_reason` and re-arms. Test in Task 4.
5. **Task or launcher deleted during a running launch:** the run finishes without error or panic and no notification references a missing task; the launch_run keeps its command snapshot. Test in Task 5.

---

## File Structure

**dotic-core**
- Create `crates/dotic-core/migrations/005_handoff.sql` — new columns and tables, two seeded disabled launchers.
- Create `crates/dotic-core/src/launchers.rs` — `Launcher`, `LaunchRun`, `LaunchTrigger`, `expand_command`, `validate_command`.
- Modify `crates/dotic-core/src/model.rs` — `HandoffInfo`, `HandoffState`; `Task.handoff`.
- Modify `crates/dotic-core/src/checks/model.rs` — `NotifyMode::OnMatchHandoff`, `CheckDef.handoff_launcher_id`, `Check.stopped_reason`, `Check.run_requested`, `StopReason`, `Check::is_runnable_at`.
- Modify `crates/dotic-core/src/checks/schedule.rs` (`validate`) — hand-off field rules.
- Create `crates/dotic-core/src/store/launchers.rs` — launcher + launch_run CRUD.
- Modify `crates/dotic-core/src/store/{tasks.rs,checks.rs,mod.rs}` — new columns, migration 005.
- Create `crates/dotic-core/src/service/handoff.rs` (child module of `service.rs`, declared `mod handoff;`) — launcher management, arming, cancel, `hand_off`, launch bookkeeping.
- Modify `crates/dotic-core/src/service.rs` — due-stop, `run_requested`, due-change rule, due notification info.
- Modify `crates/dotic-core/src/perms.rs` — `ManageLaunchers`, `CancelHandoff`, `authorize_due_change`.
- Modify `crates/dotic-core/src/checks/runner.rs` — `run_command_cancellable`.
- Modify `crates/dotic-core/src/scheduler.rs` — `CommandRunner::run_cancellable`, `FakeRunner::commands`, `launch`, time triggers, check-match trigger, `Tick.launches`, `shutdown`.
- Modify `crates/dotic-core/src/mcp/tools.rs` — `propose_check.handoff_launcher`, `list_launchers`, `cancel_handoff`, hand-off fields in task views.
- Tests: `crates/dotic-core/tests/{launchers.rs,handoff.rs,scheduler_handoff.rs}` (new), `tests/{perms.rs,service_checks.rs,mcp.rs}` (extend).

**src-tauri**
- Modify `src-tauri/src/commands.rs`, `src-tauri/src/main.rs` (register), `src-tauri/src/startup.rs` (startup recovery, shutdown).

**ui**
- Modify `ui/src/types.ts`, `ui/src/api.ts`.
- Create `ui/src/components/LauncherSettings.tsx` (+ `.test.tsx`), used by `ui/src/views/Settings.tsx`.
- Create `ui/src/components/HandoffPanel.tsx` (+ `.test.tsx`), used by `ui/src/views/TaskDetail.tsx`.
- Modify `ui/src/components/CheckEditor.tsx`, `ui/src/components/CheckDetails.tsx`, `ui/src/views/Approvals.tsx` (+ tests).
- Modify `README.md`.

---

### Task 1: Data model and migration

**Files:**
- Create: `crates/dotic-core/migrations/005_handoff.sql`, `crates/dotic-core/src/launchers.rs`, `crates/dotic-core/src/store/launchers.rs`
- Modify: `crates/dotic-core/src/model.rs`, `src/lib.rs`, `src/checks/model.rs`, `src/checks/schedule.rs`, `src/store/{mod.rs,tasks.rs,checks.rs}`, `src/service.rs` (struct literals only)
- Test: `crates/dotic-core/tests/launchers.rs`

**Interfaces:**
- Produces:
  - `model.rs`: `enum HandoffState { None, Scheduled, Fired, Failed, Incomplete }` (serde snake_case, `Default = None`); `struct HandoffInfo { at: Option<DateTime<Utc>>, launcher_id: Option<i64>, state: HandoffState, handed_off_at: Option<DateTime<Utc>> }` (`Default`); `Task.handoff: HandoffInfo` with `#[serde(default)]`.
  - `checks/model.rs`: `NotifyMode::OnMatchHandoff`; `CheckDef.handoff_launcher_id: Option<i64>` with `#[serde(default, skip_serializing_if = "Option::is_none")]` (keeps old hashes identical); `enum StopReason { HandedOff, Cancelled }`; `Check.stopped_reason: Option<StopReason>`; `Check.run_requested: bool`.
  - `launchers.rs`: `struct Launcher { id: i64, name: String, command: String, working_dir: Option<String>, timeout_secs: u64, is_default: bool, enabled: bool, created_at, updated_at }`; `enum LaunchTrigger { Manual, Time, CheckMatch }`; `struct LaunchRun { id, task_id: i64, launcher_id: Option<i64>, launcher_name: String, command: String, trigger: LaunchTrigger, started_at, ended_at: Option<DateTime<Utc>>, output: Option<RunOutput>, interrupted: bool }`; `pub const DEFAULT_LAUNCH_TIMEOUT_SECS: u64 = 1800;` `pub fn validate_command(cmd: &str) -> Result<()>`; `pub fn expand_command(cmd: &str, task_id: i64) -> String`.
  - `store/launchers.rs`: `insert_launcher`, `update_launcher`, `delete_launcher`, `get_launcher(tx, id) -> Result<Option<Launcher>>`, `get_launcher_by_name`, `list_launchers(tx) -> Result<Vec<Launcher>>`, `insert_launch_run(tx, &LaunchRun) -> Result<i64>`, `finish_launch_run(tx, id, ended_at, &RunOutput) -> Result<()>`, `list_launch_runs(tx, task_id, limit) -> Result<Vec<LaunchRun>>`, `mark_unfinished_interrupted(tx, now) -> Result<Vec<LaunchRun>>`.

- [ ] **Step 1: Write the failing tests** in `tests/launchers.rs`:

```rust
#[test]
fn old_check_def_hash_is_unchanged() {
    // A v1 definition serialized before this change must hash identically.
    let def: CheckDef = serde_json::from_str(r#"{"command":"echo hi","working_dir":null,
      "schedule":{"type":"interval","every_secs":300},"conditions":[],"combinator":"all",
      "notify_mode":"on_match","timeout_secs":60}"#).unwrap();
    assert_eq!(def.handoff_launcher_id, None);
    assert_eq!(serde_json::to_string(&def).unwrap().contains("handoff"), false);
    assert_eq!(def_hash(&def), V1_HASH); // V1_HASH: computed from the JSON above on the pre-change commit and pasted as a const
}

#[test]
fn migration_seeds_two_disabled_launchers() {
    let store = Store::open_in_memory().unwrap();
    let ls = store.tx(|tx| ldb::list_launchers(tx)).unwrap();
    assert_eq!(ls.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["read-only", "git + gh"]);
    assert!(ls.iter().all(|l| !l.enabled && !l.is_default && l.timeout_secs == 1800));
    assert!(ls.iter().all(|l| l.command.contains("{id}")));
}

#[test]
fn expand_replaces_only_exact_id_token() {
    assert_eq!(expand_command("x {id} y {id} {ids} {ID} {{id}}", 42), "x 42 y 42 {ids} {ID} {42}");
}

#[test]
fn validate_command_requires_id() {
    assert!(validate_command("claude -p 'task #{id}'").is_ok());
    assert!(matches!(validate_command("claude -p hi"), Err(Error::Invalid(_))));
    assert!(matches!(validate_command("   "), Err(Error::Invalid(_))));
}

#[test]
fn task_and_check_new_fields_roundtrip() { /* insert task with handoff {at, launcher_id, Scheduled}, check with stopped_reason Some(HandedOff), run_requested true; read back equal */ }

#[test]
fn launch_run_roundtrip_and_interrupt_marking() {
    // insert run with ended_at None; mark_unfinished_interrupted(now) returns it with interrupted=true, ended_at=Some(now);
    // a second call returns empty.
}
```

- [ ] **Step 2: Run to verify failure**

Run: `cargo test -p dotic-core --test launchers`
Expected: FAIL to compile (`launchers` module, `handoff_launcher_id` missing).

- [ ] **Step 3: Write `migrations/005_handoff.sql`** and register it in `store/mod.rs`. Columns: `tasks.handoff_at TEXT`, `tasks.handoff_launcher_id INTEGER`, `tasks.handoff_state TEXT NOT NULL DEFAULT 'none'`, `tasks.handed_off_at TEXT`; `checks.stopped_reason TEXT`, `checks.run_requested INTEGER NOT NULL DEFAULT 0`. Tables `launchers` (name UNIQUE, enabled/is_default INTEGER) and `launch_runs` (`task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE`, `launcher_id INTEGER REFERENCES launchers(id) ON DELETE SET NULL`, `output TEXT` nullable JSON, `ended_at TEXT` nullable, `interrupted INTEGER NOT NULL DEFAULT 0`). Seed, both `enabled=0, is_default=0, timeout_secs=1800`, timestamps `'2026-11-29T00:00:00Z'`:
  - `read-only`: `claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, then complete it." --allowedTools "Read,Grep,Glob,mcp__auto-dotic"`
  - `git + gh`: same prompt, `--allowedTools "Read,Edit,Grep,Glob,Bash(git:*),Bash(gh:*),mcp__auto-dotic"`

- [ ] **Step 4: Add the types and store functions** listed in Interfaces; extend task/check row mapping, insert and update SQL for the new columns; add `pub mod launchers;` to `lib.rs` and `store/mod.rs`. `validate` in `checks/schedule.rs`: `OnMatchHandoff` requires `command.is_some()` and `handoff_launcher_id.is_some()`; other modes require `handoff_launcher_id.is_none()`. Fix struct literals in `service.rs` (`stopped_reason: None, run_requested: false`).

- [ ] **Step 5: Run tests**

Run: `cargo test --workspace`
Expected: PASS (all v1 tests still green).

- [ ] **Step 6: Commit**

```bash
git add crates/dotic-core
git commit -m "feat(core): hand-off data model, launchers and launch_runs tables"
```

---

### Task 2: Launcher management in the service

**Files:**
- Create: `crates/dotic-core/src/service/handoff.rs` (declare `mod handoff;` in `service.rs`)
- Modify: `crates/dotic-core/src/perms.rs`
- Test: `crates/dotic-core/tests/launchers.rs`

**Interfaces:**
- Consumes: Task 1 store functions, `Launcher`, `validate_command`.
- Produces (on `impl Service`):
  - `struct LauncherInput { name: String, command: String, working_dir: Option<String>, timeout_secs: Option<u64>, enabled: bool }`
  - `list_launchers(&self, actor) -> Result<Vec<Launcher>>` (any actor)
  - `create_launcher(&self, actor, LauncherInput) -> Result<Launcher>`
  - `update_launcher(&self, actor, id: i64, LauncherInput) -> Result<Launcher>`
  - `delete_launcher(&self, actor, id: i64) -> Result<()>`
  - `set_default_launcher(&self, actor, id: i64) -> Result<Launcher>`
  - `launcher_users(&self, actor, id: i64) -> Result<Vec<i64>>` — task ids with an armed hand-off on this launcher
  - `pub(crate) fn armed_launcher_users(tx, launcher_id) -> Result<Vec<i64>>`: tasks with `handoff.state == Scheduled && handoff.launcher_id == id`, plus live tasks (Open/InProgress) whose check has `handoff_launcher_id == Some(id)`, `stopped_reason == None`, approval not `Rejected`.
  - `perms.rs`: `Action::ManageLaunchers` (agents: `forbidden("agents cannot manage launchers")`), `Action::CancelHandoff` (agents: allowed).

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn agents_cannot_manage_launchers()      // create/update/delete/set_default as Agent("cc") → Error::Forbidden
#[test] fn create_rejects_missing_id_and_duplicate_name()  // Error::Invalid for both
#[test] fn first_enabled_launcher_becomes_default() // enable "read-only" via update → is_default true
#[test] fn exactly_one_default() // set_default(b) → a.is_default false, b true; set_default on disabled → Invalid
#[test] fn cannot_disable_or_delete_default_while_others_enabled() // Invalid "make another launcher the default first"
#[test] fn last_enabled_default_can_be_disabled() // then list has no default
#[test] fn cannot_disable_or_delete_launcher_in_use() {
    // arm a time hand-off on task #1 with launcher L (use Task 4's set_handoff, or insert via store directly in this task)
    // update(L, enabled=false) and delete(L) → Error::Invalid containing "#1"
    // editing L's command while in use → Ok
}
#[test] fn timeout_defaults_to_1800()
```

- [ ] **Step 2: Run** `cargo test -p dotic-core --test launchers` → FAIL (methods missing).

- [ ] **Step 3: Implement** the methods in `service/handoff.rs`, each in one `store.tx`, authorizing `Action::ManageLaunchers`, logging `launcher_created` / `launcher_updated` / `launcher_deleted` with `task_id: None` in the activity entry. In-use errors read `launcher "<name>" is used by armed hand-offs on #1, #4; cancel them or switch launcher first`.

- [ ] **Step 4: Run** `cargo test --workspace` → PASS.

- [ ] **Step 5: Commit** `git commit -m "feat(core): launcher management with in-use and default rules"`

---

### Task 3: Checks stop at the due time; due-change rule for agents

**Files:**
- Modify: `crates/dotic-core/src/checks/model.rs`, `src/service.rs`, `src/perms.rs`, `src/scheduler.rs` (due notification body only)
- Test: `crates/dotic-core/tests/service_checks.rs`, `tests/perms.rs`, `tests/scheduler.rs`

**Interfaces:**
- Produces:
  - `Check::is_runnable_at(&self, task: &Task, now: DateTime<Utc>) -> bool` = `is_runnable() && stopped_reason.is_none() && (run_requested || task.due_at.map_or(true, |d| now < d))`. `due_checks` and `begin_check_run` use it (load the task in `due_checks`). `begin_check_run` clears `run_requested`.
  - `run_now` sets `run_requested = true` and refuses only when `!is_runnable() || stopped_reason.is_some()`.
  - `perms::authorize_due_change(actor: &Actor, has_check: bool, before: Option<DateTime<Utc>>, after: Option<DateTime<Utc>>) -> Result<()>` — agents with `has_check`: Ok only when `after` is `Some(a)` and (`before` is None or `a <= before`); else `forbidden("agents can only move the due date earlier on a task with a check")`. Called from `update_task` after `authorize`.
  - `take_due_notifications` returns `Vec<(Task, bool)>` — the bool is "a check stopped here and never matched" (task has an approved check with `stopped_reason == None` and `last_match != Some(true)`); logs `check_stopped_due` (actor System) for every due task with an approved, non-stopped check. Scheduler appends ` · check stopped, never matched` to `📅 due` when true.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn check_does_not_run_after_due()          // due_at = t0+10m, interval 5m; at t0+10m due_checks() is empty
#[test] fn moving_due_later_resumes_check()        // human sets due_at = t0+1h → check in due_checks again
#[test] fn clearing_due_resumes_check()
#[test] fn run_now_works_past_due_once()           // run_now ok; begin_check_run returns Some; next due_checks empty; run_requested false afterwards
#[test] fn run_now_refused_on_stopped_check()      // stopped_reason Some(Cancelled) → Invalid
// perms.rs
#[test] fn agent_due_change_with_check() {
    let b = Some(t(10)); 
    assert!(authorize_due_change(&agent(), true, b, Some(t(5))).is_ok());
    assert!(matches!(authorize_due_change(&agent(), true, b, Some(t(20))), Err(Error::Forbidden(_))));
    assert!(matches!(authorize_due_change(&agent(), true, b, None), Err(Error::Forbidden(_))));
    assert!(authorize_due_change(&agent(), false, b, Some(t(20))).is_ok());
    assert!(authorize_due_change(&Actor::Human, true, b, None).is_ok());
}
// scheduler.rs
#[tokio::test] async fn due_notice_mentions_stopped_check() // body == "📅 due · check stopped, never matched"; activity has "check_stopped_due" by system
#[tokio::test] async fn due_notice_plain_when_check_matched() // last_match Some(true) → body "📅 due"
```

- [ ] **Step 2: Run** `cargo test -p dotic-core` → new tests FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(core): checks stop at the task's due time; agents only move due earlier on checked tasks"`

---

### Task 4: Arming, cancelling and firing a hand-off (service)

**Files:**
- Modify: `crates/dotic-core/src/service/handoff.rs`, `src/service.rs` (`set_check`, `update_task` status changes)
- Test: `crates/dotic-core/tests/handoff.rs`

**Interfaces:**
- Consumes: Task 2 `armed_launcher_users`, Task 1 types.
- Produces (on `impl Service`):
  - `set_handoff(&self, actor, task_id: i64, at: DateTime<Utc>, launcher_id: Option<i64>) -> Result<Task>` — human only (agents: `Forbidden "agents cannot schedule hand-offs"`). `None` resolves to the current default at arm time and stores that id; Invalid if none/disabled. Refused if the task has an armed check hand-off, or isn't Open/InProgress. Sets `state = Scheduled`. Logs `handoff_armed`.
  - `cancel_handoff(&self, actor, task_id: i64) -> Result<Task>` — any actor (`Action::CancelHandoff`). Time: clear `at`/`launcher_id`, `state = None`. Check hand-off armed: set check `stopped_reason = Cancelled`. Invalid "no armed hand-off" if neither. Logs `handoff_cancelled`.
  - `pub struct HandoffTicket { task: Task, launcher: Launcher, trigger: LaunchTrigger, run_id: i64, command: String }`
  - `hand_off(&self, actor, task_id: i64, launcher_id: Option<i64>, trigger: LaunchTrigger) -> Result<HandoffTicket>` — one tx: refuse unless task Open/InProgress; refuse with Invalid "a launch is already running for #N" if a launch_run for the task has `ended_at IS NULL`; resolve launcher (explicit id, else stored `handoff.launcher_id`, else default for `Manual`); launcher missing/disabled → Invalid (caller handles as failure, never substitutes). Set `agent_policy = AgentOk`, `handoff.state = Fired`, `handed_off_at = now`, clear `handoff.at`; set the task's check `stopped_reason = HandedOff` if it has `handoff_launcher_id` and no stop reason (disarms the other trigger); insert the `LaunchRun` (ended_at None, command = `expand_command`); log `handoff_fired` (actor as passed; System for Time/CheckMatch) with launcher name and trigger in `after`. Manual by agents → Forbidden (agents can't loosen).
  - `due_handoffs(&self) -> Result<Vec<i64>>` — Open/InProgress tasks with `state == Scheduled && at <= now`.
  - `set_check` changes: when the def has `handoff_launcher_id`, the launcher must exist and be enabled (Invalid otherwise); refused if the task has a Scheduled time hand-off; a human `set_check` clears `stopped_reason`. Agent `set_check` leaves `stopped_reason` as is (it's pending anyway).
  - Status change to Done/Cancelled (in `update_task`/`complete_task`): a Scheduled time hand-off becomes `None` (log `handoff_cancelled`, actor as caller).

- [ ] **Step 1: Write failing tests** in `tests/handoff.rs` (FakeClock, in-memory store, one enabled default launcher `L` = `"run {id}"`):

```rust
#[test] fn manual_handoff_flips_policy_and_records_run() {
    let tk = svc.hand_off(&Actor::Human, id, None, LaunchTrigger::Manual).unwrap();
    assert_eq!(tk.task.agent_policy, AgentPolicy::AgentOk);
    assert_eq!(tk.task.handoff.state, HandoffState::Fired);
    assert_eq!(tk.command, format!("run {id}"));
    // activity last entry: action "handoff_fired", actor Human
}
#[test] fn agents_cannot_hand_off_or_schedule()     // hand_off / set_handoff as Agent → Forbidden
#[test] fn set_handoff_resolves_default_at_arm_time() // arm, then set_default(other) → task.handoff.launcher_id still L
#[test] fn one_armed_handoff_per_task()  // set_handoff then set_check with handoff → Invalid; and reverse order
#[test] fn second_fire_is_refused()      // hand_off twice while first run unfinished → Invalid "already running"   (Review Focus 2)
#[test] fn time_and_check_disarm_each_other_on_fire() // check hand-off fires → task.handoff state Fired, check stopped HandedOff; due_handoffs empty
#[test] fn agent_can_cancel_check_handoff()  // cancel_handoff as Agent → check.stopped_reason == Some(Cancelled), log actor agent
#[test] fn cancel_without_armed_is_invalid()
#[test] fn completing_task_cancels_time_handoff()
#[test] fn agent_reproposal_sends_handoff_check_to_pending() {   // Review Focus 4
    // human set_check with handoff (approved); agent set_check same def with different launcher → approval Pending, not runnable
    // human set_check (edit) → Approved, stopped_reason None
}
#[test] fn set_check_rejects_unknown_or_disabled_launcher()
#[test] fn disabled_launcher_at_fire_time_is_refused_not_substituted() // force-disable via store; hand_off → Invalid; no LaunchRun row
#[test] fn hand_off_refused_for_done_task()
```

- [ ] **Step 2: Run** `cargo test -p dotic-core --test handoff` → FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(core): arm, cancel and fire hand-offs"`

---

### Task 5: Launch execution in the scheduler

**Files:**
- Modify: `crates/dotic-core/src/checks/runner.rs`, `src/scheduler.rs`, `src/service/handoff.rs`
- Test: `crates/dotic-core/tests/scheduler_handoff.rs`, `tests/runner.rs`

**Interfaces:**
- Consumes: Task 4 `hand_off`, `HandoffTicket`, `due_handoffs`.
- Produces:
  - `runner.rs`: `pub async fn run_command_cancellable(command: &str, working_dir: Option<&Path>, timeout: Duration, cancel: CancellationToken) -> (RunOutput, bool /*interrupted*/)`; on cancel the process group is SIGKILLed like a timeout. `run_command` delegates with a never-cancelled token.
  - `CommandRunner::run_cancellable(&self, cmd, dir, timeout, cancel) -> (RunOutput, bool)` with a default impl (`select!` on `run` and `cancel.cancelled()`); `ShellRunner` overrides with `run_command_cancellable`.
  - `FakeRunner::commands(&self) -> Vec<String>` — every command it was asked to run, in order.
  - Service: `finish_launch(&self, run_id: i64, output: RunOutput, interrupted: bool) -> Result<LaunchOutcome>` where `enum LaunchOutcome { Completed, Incomplete, Failed(String), Interrupted, Gone }`: writes the run; re-reads the task (`Gone` if deleted); failure = `interrupted || timed_out || exit_code != Some(0)` → `state = Failed`, log `handoff_failed` (System); exit 0 and task not Done → `state = Incomplete`, log `handoff_incomplete`; Done → `Completed`. `recover_interrupted_launches(&self) -> Result<Vec<i64>>` (marks unfinished runs interrupted, sets their tasks to Failed).
  - Scheduler: `pub async fn launch(&self, ticket: HandoffTicket) -> LaunchOutcome` — notifies `🤖 Handed #{id} to an agent ({launcher})`, runs `run_cancellable(command, working_dir, launcher.timeout_secs, self.cancel.child_token())`, calls `finish_launch`, then notifies per outcome (`✅ #{id} completed by an agent`, `🤖 Agent finished without completing #{id}`, `⚠️ Launch failed for #{id}: {first non-empty stderr line, or "timed out", or "interrupted"}`; none for `Gone`).
  - `Tick.launches: Vec<(i64, JoinHandle<LaunchOutcome>)>`; `tick()` fires each `due_handoffs()` id via `hand_off(System, id, None, Time)` and spawns `launch`; refused hand-offs (e.g. launcher unavailable) set state Failed + notify failure. `Tick::finish` awaits launches too (`TickReport.launches: usize`).
  - In `run_check`: when `def.notify_mode == OnMatchHandoff` and `decision == AlertDecision::Notify` and `matched` and `task.due_at.map_or(true, |d| started < d)`, call `hand_off(System, task.id, def.handoff_launcher_id, CheckMatch)` instead of the run notification and `await self.launch(ticket)` inline.
  - `Scheduler::shutdown(&self)` cancels `self.cancel` (a `CancellationToken` created in `new`).

- [ ] **Step 1: Write failing tests** in `tests/scheduler_handoff.rs` (reuse the `Env` setup pattern from `tests/scheduler.rs`):

```rust
#[tokio::test] async fn time_handoff_fires_once_on_tick() {
    // arm at t0+1m; advance 2m; tick().finish() → runner.commands() == ["run 1"]; second tick → still 1 command
    // notes include "🤖 Handed #1 to an agent (L)"
}
#[tokio::test] async fn time_handoff_fires_after_sleep_past_due() {   // Review Focus 3
    // due_at t0+5m, handoff t0+3m; advance 1h; tick → launched once
}
#[tokio::test] async fn check_match_hands_off_and_stops_check() {
    // runner outputs: check run exit 0 (matches exit_code==0), then launch exit 0
    // after tick: commands == ["echo hi", "run 1"]; task agent_ok; check.stopped_reason == Some(HandedOff); next ticks run nothing
}
#[tokio::test] async fn no_match_no_handoff()
#[tokio::test] async fn past_due_check_never_hands_off() // run_now past due with match → no launch command, run notification as on_match
#[tokio::test] async fn exit0_but_not_done_is_incomplete() // state Incomplete; note "🤖 Agent finished without completing #1"
#[tokio::test] async fn agent_completes_during_launch_is_completed() // FakeRunner delayed; complete_task as claimed agent before finish → "✅ #1 completed by an agent"
#[tokio::test] async fn nonzero_exit_is_failed_with_stderr() // stderr "claude: command not found\n..." → "⚠️ Launch failed for #1: claude: command not found"
#[tokio::test] async fn shutdown_interrupts_running_launch()  // delayed runner; shutdown(); outcome Interrupted; run.interrupted true
#[tokio::test] async fn task_deleted_during_launch_is_gone() { // Review Focus 5
    // delayed runner; delete task mid-run; outcome Gone; no notification after the "Handed" one; no panic
}
#[tokio::test] async fn launcher_deleted_during_launch_keeps_snapshot() // cancel hand-off is impossible mid-run, so delete via store; run row keeps command
#[test] fn recover_marks_unfinished_runs_interrupted()  // returns task ids; task state Failed
// runner.rs
#[tokio::test] async fn cancellable_run_kills_group_on_cancel() // "sleep 30" cancelled after 100ms → interrupted true, returns < 2s
```

- [ ] **Step 2: Run** `cargo test -p dotic-core --test scheduler_handoff --test runner` → FAIL.
- [ ] **Step 3: Implement** per Interfaces.
- [ ] **Step 4: Run** `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(core): run launches on time and check-match hand-offs"`

---

### Task 6: MCP tools

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs`
- Test: `crates/dotic-core/tests/mcp.rs`

**Interfaces:**
- Consumes: `Service::list_launchers`, `cancel_handoff`, `set_check`.
- Produces:
  - `ProposeCheckArgs` gains `handoff_launcher: Option<String>` (launcher name). Tool layer: if `check.handoff_launcher_id` is set by the caller → error `"use handoff_launcher (a launcher name) instead of handoff_launcher_id"`; resolve name via `get_launcher_by_name` (unknown/disabled → `"unknown or disabled launcher: <name>"`) into `handoff_launcher_id`. Description adds: hand-off checks flip the task to agent-ok and run the named launcher when the condition starts matching, only after human approval.
  - `list_launchers` tool: returns `[{ name, is_default, command }]` for enabled launchers only.
  - `cancel_handoff { task_id }` tool.
  - Agent task views include `handoff: { state, at, launcher }` (launcher name) and check views include `handoff_launcher` name and `stopped_reason`.

- [ ] **Step 1: Write failing tests** (existing HTTP harness in `tests/mcp.rs`):

```rust
#[tokio::test] async fn propose_handoff_check_by_launcher_name()   // lands pending; get_task shows handoff_launcher "git + gh"
#[tokio::test] async fn propose_with_unknown_launcher_errors()     // text contains "unknown or disabled launcher"
#[tokio::test] async fn propose_with_raw_launcher_id_errors()
#[tokio::test] async fn list_launchers_hides_disabled()           // seeded ones disabled → []; enable one → 1 entry with command
#[tokio::test] async fn agent_cancels_handoff()
#[tokio::test] async fn agent_cannot_set_handoff_fields_on_update_task() // unknown-argument rejection for "handoff_at"
```

- [ ] **Step 2: Run** `cargo test -p dotic-core --test mcp` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(mcp): hand-off checks, list_launchers, cancel_handoff"`

---

### Task 7: Tauri commands and startup/shutdown

**Files:**
- Modify: `src-tauri/src/commands.rs`, `src-tauri/src/main.rs`, `src-tauri/src/startup.rs`
- Test: `src-tauri/src/startup.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: Tasks 2, 4, 5 service/scheduler methods.
- Produces (Tauri commands, all `Actor::Human`, emit `data-changed` after writes):
  - `list_launchers() -> Vec<LauncherDto>` (`LauncherDto` = Launcher + `used_by: Vec<i64>`)
  - `create_launcher(input: LauncherInput) -> LauncherDto`, `update_launcher(id, input)`, `delete_launcher(id)`, `set_default_launcher(id)`
  - `set_handoff(task_id, at: DateTime<Utc>, launcher_id: Option<i64>) -> Task`, `cancel_handoff(task_id) -> Task`
  - `hand_off_now(task_id, launcher_id: Option<i64>) -> Task` — calls `hand_off(Human, …, Manual)` then `tauri::async_runtime::spawn(scheduler.launch(ticket))`; also used for "Launch again".
  - `list_launch_runs(task_id: Option<i64>, launcher_id: Option<i64>, limit) -> Vec<LaunchRun>` (exactly one filter; add `ldb::list_launch_runs_for_launcher` alongside Task 1's store fn) — per task for the hand-off panel, per launcher for Settings' "recent runs"
  - `TaskDetailDto` and `TaskListItem` carry `handoff`.
  - `start_core` calls `service.recover_interrupted_launches()` before spawning the scheduler; the app's exit path (tray Quit / `RunEvent::Exit`) calls `scheduler_ref.shutdown()`.

- [ ] **Step 1: Write failing test** in `startup.rs` tests: `start_core_recovers_interrupted_launches` — pre-insert an unfinished launch_run into a temp DB, call `start_core`, assert the run is `interrupted` and the task state is `Failed`.
- [ ] **Step 2: Run** `cargo test -p auto-dotic start_core_recovers` → FAIL.
- [ ] **Step 3: Implement** commands and wiring; register in `main.rs` `invoke_handler`.
- [ ] **Step 4: Run** `cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(tauri): launcher and hand-off commands, launch recovery and shutdown"`

---

### Task 8: UI — types, API and Settings → Launchers

**Files:**
- Modify: `ui/src/types.ts`, `ui/src/api.ts`, `ui/src/views/Settings.tsx`, `ui/src/fixtures.ts`
- Create: `ui/src/components/LauncherSettings.tsx`, `ui/src/components/LauncherSettings.test.tsx`

**Interfaces:**
- Consumes: Task 7 commands.
- Produces: TS types `Launcher`, `LauncherDto`, `LauncherInput`, `LaunchRun`, `LaunchTrigger`, `HandoffInfo`, `HandoffState`; `NotifyMode` adds `"on_match_handoff"`; `CheckDef.handoff_launcher_id?: number | null`; `Task.handoff`. API wrappers `listLaunchers`, `createLauncher`, `updateLauncher`, `deleteLauncher`, `setDefaultLauncher`, `setHandoff`, `cancelHandoff`, `handOffNow`, `listLaunchRuns` (camelCase args per api.ts convention).
- `LauncherSettings`: list with name, full command (monospace, with the existing `hiddenChars` highlighting), working dir, timeout, default radio, enabled toggle, "used by #…" links, recent runs (last 5 via `listLaunchRuns({launcherId})`: time, task, exit/timed out/interrupted), Edit/Delete (`ConfirmButton`), Add form. Save disabled with message `Command must contain {id}` when missing. Backend errors shown inline.

- [ ] **Step 1: Write failing tests** (`LauncherSettings.test.tsx`, mocking `api`):

```tsx
it("shows each launcher's full command and used-by tasks")
it("disables Save until the command contains {id}")    // text "Command must contain {id}"
it("shows the backend error when disabling a launcher in use")
it("sets a launcher as default")                        // calls setDefaultLauncher(2)
```

- [ ] **Step 2: Run** `pnpm --dir ui test LauncherSettings` → FAIL.
- [ ] **Step 3: Implement** and mount in `Settings.tsx` under a "Launchers" heading.
- [ ] **Step 4: Run** `pnpm --dir ui test && pnpm --dir ui build` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(ui): launchers settings"`

---

### Task 9: UI — hand-off on tasks, check editor and approvals

**Files:**
- Create: `ui/src/components/HandoffPanel.tsx`, `ui/src/components/HandoffPanel.test.tsx`
- Modify: `ui/src/views/TaskDetail.tsx`, `ui/src/components/CheckEditor.tsx` (+ test), `ui/src/components/CheckDetails.tsx`, `ui/src/views/Approvals.tsx` (+ test)

**Interfaces:**
- Consumes: Task 8 types/API.
- `HandoffPanel` props `{ task: Task; check: CheckDto | null; launchers: LauncherDto[] }`:
  - Human-only task: "Make agent-ok" control with a "launch agent" checkbox (checked by default) and launcher picker (default preselected). Checked → `handOffNow`; unchecked → plain `updateTask({agent_policy:"agent_ok"})`.
  - "Hand off at" uncontrolled `datetime-local` read on Save (macOS webview rule) + launcher picker → `setHandoff`; when Scheduled shows the time, launcher and **Cancel hand-off**.
  - Armed check hand-off: `⏳ hands off when check matches (<launcher>)` + **Cancel hand-off**.
  - Fired/Failed/Incomplete: last run summary (exit code, timed out/interrupted) with expandable output; **Launch again** on Failed/Incomplete → `handOffNow(task.id, task.handoff.launcher_id)`.
  - No enabled launchers: controls disabled with "Add a launcher in Settings".
- `CheckEditor`: alert mode radio adds "on match → hand off to [launcher ▾]" (enabled launchers only); sets `notify_mode: "on_match_handoff"` and `handoff_launcher_id`.
- `Approvals` and `CheckDetails`: for hand-off checks show "On match: hand off to <name>" and the launcher's full command beneath the check's command.

- [ ] **Step 1: Write failing tests**

```tsx
// HandoffPanel.test.tsx
it("flipping with 'launch agent' checked calls handOffNow with the default launcher")
it("flipping with it unchecked only updates the policy")
it("schedules a hand-off reading the date input on Save")
it("shows Cancel hand-off for an armed check hand-off and calls cancelHandoff")
it("shows Launch again after a failed launch")
it("disables hand-off controls when no launcher is enabled")
// CheckEditor.test.tsx
it("on-match hand-off mode requires choosing a launcher")
// Approvals.test.tsx
it("shows the hand-off launcher command next to the check command")
```

- [ ] **Step 2: Run** `pnpm --dir ui test` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `pnpm --dir ui test && pnpm --dir ui build && cargo test --workspace` → PASS.
- [ ] **Step 5: Commit** `git commit -m "feat(ui): hand-off panel, hand-off checks and approvals"`

---

### Task 10: README and manual end-to-end check

**Files:**
- Modify: `README.md`

- [ ] **Step 1: Add a "Hand-off and launchers" section** covering: what a hand-off is (three triggers); launchers (exact text you approve, only `{id}` substituted, tool grants live in `--allowedTools`); that the launched agent needs the AuTo-DoTic MCP server configured at user scope with its own token (`claude mcp add --scope user --transport http auto-dotic http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token>"`, token e.g. `claude-launcher`); checks stop at the task's due time; launcher in-use rule. Add to "The rules, in plain words": the due-stop rule, agents only move due earlier on checked tasks, agents can cancel but never arm hand-offs. Add notifications for hand-off/failed/incomplete/completed.
- [ ] **Step 2: Add "Try it" steps 8–11:** enable `read-only` after reviewing it; create a task "List my open PRs and comment them here", hand it off by hand → agent runs, comments, completes, notification; arm a time hand-off 2 minutes out → fires once; ask an agent to propose a hand-off check `test -f /tmp/go` exit code == 0 every 1 min with launcher `read-only` → approve → `touch /tmp/go` → hand-off within ~75 s, check stops.
- [ ] **Step 3: Verify** the starter launcher flags against `claude --help` on the Mac (`--allowedTools` spelling, MCP tool naming `mcp__auto-dotic`) and correct migration 005 seed text in a follow-up migration only if wrong (never edit 005 after it has shipped).
- [ ] **Step 4: Run** full suite: `pnpm --dir ui build && cargo test --workspace && pnpm --dir ui test && cargo clippy --workspace --all-targets -- -D warnings` → all PASS.
- [ ] **Step 5: Commit** `git commit -m "docs: hand-off and launchers"`
