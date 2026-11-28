# AuTo-DoTic v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A macOS menu-bar to-do app whose tasks can be read and worked by local AI agents over MCP, with human-approved scheduled shell checks and native notifications.

**Architecture:** A Cargo workspace with a pure-Rust core crate (`dotic-core`: model, SQLite store, permission rules, service layer, scheduler, command runner, MCP server) that holds every rule and is tested without Tauri, plus a thin Tauri 2 shell (`src-tauri`) that wires the core to the tray, notifications and a React UI. UI and MCP both call the same `Service`, so rules live in one place.

**Tech Stack:** Rust (stable), Tauri 2, `rusqlite` (bundled) + `rusqlite_migration`, `chrono`, `croner`, `regex`, `sha2`, `tokio`, `axum`, `rmcp` (official MCP Rust SDK, streamable-HTTP server transport), `thiserror`, `serde`; UI: React + Vite + TypeScript, `@tauri-apps/api`; Tauri plugins: `notification`, `autostart`.

**Spec:** `docs/superpowers/specs/2026-11-28-auto-dotic-design.md`

## Global Constraints

- macOS first; nothing may rule out Windows/Linux later (no macOS-only crates in `dotic-core`).
- All data local, single SQLite file in the Tauri app data dir (`auto-dotic.db`).
- MCP server binds `127.0.0.1` only; default port `47821`, configurable; endpoint path `/mcp`; transport Streamable HTTP.
- Every MCP request needs `Authorization: Bearer <token>`; reject bad `Host` (must be `127.0.0.1:<port>` or `localhost:<port>`) and any present `Origin` not matching those.
- New tasks default to `HumanOnly`, including agent-created ones. Agents may tighten policy (AgentOk→HumanOnly), never loosen.
- Agents never delete, approve checks, manage tokens, or change settings.
- Claim lease: 2 h (`CLAIM_LEASE = 7200s`), renewed by any action from the claiming agent.
- A check with a command runs only when `approval == Approved` and the current definition hash equals `approved_hash`. Any non-human edit sets `Pending`.
- Command execution: `$SHELL -lc <command>` (fallback `/bin/zsh`), default timeout 60 s, stdout/stderr each capped at 64 KiB, one concurrent run per check.
- `OnMatch` alerts are edge-triggered: notify on not-matching→matching and once on recovery.
- Missed runs (sleep/app closed): run once, then schedule from now; never replay missed slots.
- Agents see full check output only on `AgentOk` tasks.
- Closing the window hides it; quit only from the tray. Launch-at-login on by default.
- Activity log is append-only; every mutation writes one entry with actor.

## Review Focus

1. Agent changes any part of an approved check (only the working dir, or only the schedule) → check returns to `Pending` and does not run. Pinned in Task 6.
2. Command hangs or spawns children that outlive the timeout → whole process group killed, run recorded as timed out. Pinned in Task 7.
3. Command prints megabytes or non-UTF-8 bytes → output truncated to 64 KiB, decoded lossily, no panic. Pinned in Task 7.
4. Mac sleeps for 10 hours with an every-5-min check → exactly one run on wake and at most one notification. Pinned in Task 8.
5. Two agents claim the same task at the same moment → exactly one succeeds, the other gets a `Forbidden` naming the holder. Pinned in Task 4.

---

## File Structure

```
Cargo.toml                         workspace: crates/dotic-core, src-tauri
crates/dotic-core/
  Cargo.toml
  migrations/001_init.sql          schema
  src/lib.rs                       re-exports
  src/model.rs                     Task, Actor, Status, AgentPolicy, Claim, SourceContext, Comment, ActivityEntry
  src/clock.rs                     Clock trait, SystemClock, FakeClock (cfg test + feature "testing")
  src/error.rs                     Error
  src/store/mod.rs                 Store (connection, migrations, transactions)
  src/store/tasks.rs               task/comment/activity SQL
  src/store/checks.rs              check/check_run SQL
  src/store/tokens.rs              agent token SQL
  src/perms.rs                     authorize() — pure permission rules
  src/service.rs                   Service — all mutations, perms + activity
  src/checks/model.rs              CheckDef, Check, CheckRun, Schedule, Condition, …
  src/checks/hash.rs               def_hash()
  src/checks/condition.rs          evaluate()
  src/checks/schedule.rs           next_run()
  src/checks/runner.rs             run_command()
  src/checks/alert.rs              alert_decision()
  src/scheduler.rs                 Scheduler::tick()
  src/notify.rs                    Notifier trait
  src/tokens.rs                    token generation/verification
  src/mcp/mod.rs                   router builder (axum + rmcp)
  src/mcp/auth.rs                  bearer + host/origin middleware
  src/mcp/tools.rs                 MCP tool handlers → Service
  tests/                           integration tests (one file per task below)
src-tauri/                         Tauri shell (main.rs, tray.rs, commands.rs, notifier.rs, tauri.conf.json)
ui/                                React app (src/api.ts, src/views/*, src/components/*)
```

---

### Task 1: Workspace, core model, store bootstrap

**Files:**
- Create: `Cargo.toml`, `.gitignore`, `crates/dotic-core/{Cargo.toml,migrations/001_init.sql,src/lib.rs,src/model.rs,src/clock.rs,src/error.rs,src/store/mod.rs,src/store/tasks.rs}`
- Test: `crates/dotic-core/tests/store_tasks.rs`

**Interfaces:**
- Produces:
  - `enum Actor { Human, Agent(String) }` (serde, `Display` → `"human"` / agent name)
  - `enum Status { Open, InProgress, Done, Cancelled }`, `enum AgentPolicy { HumanOnly, AgentOk }`
  - `struct SourceContext { repo_path, branch, session_url, note: Option<String> }`
  - `struct Claim { agent: String, claimed_at: DateTime<Utc>, lease_expires_at: DateTime<Utc> }`
  - `struct Task { id: i64, title: String, notes: String, status: Status, agent_policy: AgentPolicy, due_at: Option<DateTime<Utc>>, remind_at: Option<DateTime<Utc>>, project: Option<String>, tags: Vec<String>, created_by: Actor, source: Option<SourceContext>, claim: Option<Claim>, created_at: DateTime<Utc>, updated_at: DateTime<Utc> }`
  - `struct Comment { id: i64, task_id: i64, author: Actor, text: String, created_at }`
  - `struct ActivityEntry { id: i64, task_id: Option<i64>, actor: Actor, action: String, before: Option<serde_json::Value>, after: Option<serde_json::Value>, at }`
  - `trait Clock: Send + Sync { fn now(&self) -> DateTime<Utc>; }`, `SystemClock`, `FakeClock { fn set(&self, t); fn advance(&self, d: Duration) }` (behind feature `testing`, enabled in dev-deps)
  - `enum Error { NotFound, Forbidden(String), Invalid(String), Db(#[from] rusqlite::Error) }`
  - `Store::open(path: &Path) -> Result<Store>`, `Store::open_in_memory() -> Result<Store>`, `Store::tx<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T>` (uses `IMMEDIATE` transactions; `Store` wraps `Mutex<Connection>`)
  - In `store::tasks`: `insert_task(tx, &Task) -> i64`, `get_task(tx, id) -> Option<Task>`, `update_task(tx, &Task)`, `delete_task(tx, id)`, `list_tasks(tx, &TaskFilter) -> Vec<Task>`, `insert_comment`, `list_comments(tx, task_id)`, `insert_activity(tx, &ActivityEntry)`, `list_activity(tx, task_id)`
  - `struct TaskFilter { status: Option<Vec<Status>>, policy: Option<AgentPolicy>, project: Option<String>, claimed_by: Option<String>, due_before: Option<DateTime<Utc>> }` (Default = all)

- [ ] **Step 1:** `git init`, add `.gitignore` (`target/`, `node_modules/`, `dist/`, `*.db`), commit the existing `docs/`.
- [ ] **Step 2: Write failing tests** in `tests/store_tasks.rs`:

```rust
#[test] fn migrations_apply_on_fresh_db() { Store::open_in_memory().unwrap(); }
#[test] fn task_roundtrip_preserves_all_fields() {
    // insert a Task with tags ["a","b"], source{repo_path:"~/x"}, claim Some, due_at Some
    // get_task returns == inserted (with assigned id)
}
#[test] fn list_filters_by_status_policy_and_claimed_by() {
    // 3 tasks: Open/HumanOnly, InProgress/AgentOk claimed by "cc", Done/AgentOk
    // filter{status:[Open,InProgress]} -> 2; filter{policy:AgentOk} -> 2; filter{claimed_by:"cc"} -> 1
}
#[test] fn activity_is_listed_in_insertion_order() { /* 3 entries -> same order */ }
```
- [ ] **Step 3:** Run `cargo test -p dotic-core` — expect compile failure.
- [ ] **Step 4:** Implement schema + store. Tags and source stored as JSON text columns; timestamps as RFC 3339 text. Enable `PRAGMA foreign_keys=ON` and `journal_mode=WAL`.
- [ ] **Step 5:** `cargo test -p dotic-core` — PASS.
- [ ] **Step 6:** Commit `feat(core): model and sqlite store`.

---

### Task 2: Permission rules

**Files:**
- Create: `crates/dotic-core/src/perms.rs`
- Test: `crates/dotic-core/tests/perms.rs`

**Interfaces:**
- Consumes: `Actor`, `Task`, `AgentPolicy` (Task 1)
- Produces:
  - `enum EditField { Title, Notes, DueAt, RemindAt, Project, Tags, Status }`
  - `enum Action { Read, Comment, AddSource, Claim, Release, Complete, Edit(EditField), SetPolicy(AgentPolicy), Cancel, Delete, ProposeCheck, ApproveCheck, ManageTokens }`
  - `fn authorize(actor: &Actor, task: Option<&Task>, action: &Action, now: DateTime<Utc>) -> Result<(), Error>` — `Err(Error::Forbidden(msg))` with a human-readable rule in `msg`.

Rules (agent = `Actor::Agent(name)`; a claim is *active* if `lease_expires_at > now`):
Human: everything allowed. Agent: `Read`, `Comment`, `AddSource`, `ProposeCheck` always; `SetPolicy(HumanOnly)` always; `SetPolicy(AgentOk)` never; `Delete`, `ApproveCheck`, `ManageTokens`, `Cancel` never; `Claim` only on `AgentOk` tasks with status `Open`/`InProgress` and no active claim by another agent; `Release`, `Complete`, `Edit(_)` only on `AgentOk` tasks where the actor holds the active claim.

- [ ] **Step 1: Write failing tests** (one per rule; key ones):

```rust
#[test] fn human_can_do_everything() { /* all Action variants Ok on HumanOnly task */ }
#[test] fn agent_cannot_claim_human_only() { assert!(matches!(authorize(&agent("cc"), Some(&human_only()), &Action::Claim, now()), Err(Error::Forbidden(m)) if m.contains("human-only"))); }
#[test] fn agent_cannot_claim_task_held_by_other_agent() { /* claim by "cursor" active → Forbidden containing "cursor" */ }
#[test] fn agent_can_claim_when_other_claim_expired() { /* lease_expires_at < now → Ok */ }
#[test] fn agent_cannot_complete_without_claim() {}
#[test] fn agent_can_tighten_but_not_loosen_policy() {}
#[test] fn agent_never_deletes_approves_or_manages_tokens() {}
#[test] fn agent_can_comment_and_add_source_on_human_only() {}
```
- [ ] **Step 2:** `cargo test -p dotic-core --test perms` — FAIL.
- [ ] **Step 3:** Implement `authorize` as a single `match` on `(actor, action)`.
- [ ] **Step 4:** Tests PASS.
- [ ] **Step 5:** Commit `feat(core): agent permission rules`.

---

### Task 3: Agent tokens

**Files:**
- Create: `crates/dotic-core/src/tokens.rs`, `crates/dotic-core/src/store/tokens.rs` (+ table in a new `migrations/002_tokens.sql`)
- Test: `crates/dotic-core/tests/tokens.rs`

**Interfaces:**
- Produces:
  - `struct AgentToken { id: i64, name: String, created_at, last_used_at: Option<DateTime<Utc>>, revoked: bool }`
  - `fn create_token(store: &Store, name: &str, now) -> Result<(AgentToken, String)>` — returns plaintext once; format `adt_` + 32 random bytes base64url; stores SHA-256 hex only. Names unique, `[a-z0-9-]{1,32}`, else `Error::Invalid`.
  - `fn verify_token(store: &Store, plaintext: &str, now) -> Result<Option<String>>` — agent name if valid and not revoked; updates `last_used_at`.
  - `fn revoke_token(store, id)`, `fn list_tokens(store) -> Vec<AgentToken>`

- [ ] **Step 1: Failing tests:** `created_token_verifies_to_its_name`, `revoked_token_fails`, `unknown_token_fails`, `plaintext_is_not_stored` (scan the tokens table: no column contains the plaintext), `duplicate_or_invalid_name_rejected` (`"Claude Code"` → Invalid).
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement (use `rand` + `base64`). **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): agent tokens`.

---

### Task 4: Service layer for tasks

**Files:**
- Create: `crates/dotic-core/src/service.rs`
- Test: `crates/dotic-core/tests/service_tasks.rs`

**Interfaces:**
- Consumes: Store fns (Task 1), `authorize` (Task 2)
- Produces:
  - `const CLAIM_LEASE: chrono::Duration` = 2 h
  - `struct NewTask { title: String, notes: String, due_at, remind_at, project, tags: Vec<String>, source: Option<SourceContext>, agent_policy: Option<AgentPolicy> }`
  - `struct TaskPatch { title, notes, due_at: Option<Option<DateTime<Utc>>>, remind_at: Option<Option<…>>, project: Option<Option<String>>, tags: Option<Vec<String>>, agent_policy: Option<AgentPolicy>, source: Option<SourceContext>, status: Option<Status> }`
  - `struct TaskDetail { task: Task, comments: Vec<Comment>, activity: Vec<ActivityEntry> }` (Task 6 adds `check: Option<Check>`)
  - `Service::new(store: Arc<Store>, clock: Arc<dyn Clock>) -> Service` (`Clone`)
  - `create_task(&self, actor: &Actor, input: NewTask) -> Result<Task>` — agents: policy forced `HumanOnly` regardless of input; empty title → `Invalid`
  - `update_task(&self, actor, id: i64, patch: TaskPatch) -> Result<Task>` — authorizes each changed field (`status: Cancelled` → `Action::Cancel`, `agent_policy` → `SetPolicy`, `source` → `AddSource`)
  - `add_comment(&self, actor, id, text: String) -> Result<Comment>`
  - `claim_task`, `release_task`, `complete_task(&self, actor, id) -> Result<Task>` — claim sets `InProgress` + lease; release → `Open`, clears claim; complete → `Done`, clears claim
  - `delete_task(&self, actor, id) -> Result<()>`
  - `get_task(&self, actor, id) -> Result<TaskDetail>`, `list_tasks(&self, actor, filter: TaskFilter) -> Result<Vec<Task>>`
  - `expire_claims(&self) -> Result<usize>` — expired claims → `Open`, clears claim; activity actor `Agent(<holder>)`, action `"claim_expired"`
  - Every successful agent action on a task it holds renews the lease to `now + CLAIM_LEASE`. Every mutation writes one `ActivityEntry` inside the same transaction.

- [ ] **Step 1: Failing tests:**

```rust
#[test] fn agent_created_task_is_human_only_even_if_requested_agent_ok() {}
#[test] fn claim_then_complete_by_same_agent() { /* status Done, claim None, 3 activity entries */ }
#[test] fn concurrent_claims_exactly_one_wins() {
    // AgentOk task; spawn 8 threads alternating "a"/"b" calling claim_task
    // exactly one Ok; others Forbidden mentioning the winner
}
#[test] fn action_renews_lease() { /* claim at t0, comment at t0+90m → lease_expires_at == t0+90m+2h */ }
#[test] fn expired_claim_returns_task_to_open() { /* advance 2h+1s, expire_claims()==1, status Open */ }
#[test] fn agent_update_on_human_only_is_forbidden_and_writes_no_activity() {}
#[test] fn every_mutation_logs_activity_with_actor() {}
```
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement; read-check-write inside `Store::tx` (IMMEDIATE) so concurrent claims serialize. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): task service`.

---

### Task 5: Check definitions — conditions and schedules

**Files:**
- Create: `crates/dotic-core/src/checks/{mod.rs,model.rs,condition.rs,schedule.rs,hash.rs}`
- Test: `crates/dotic-core/tests/{conditions.rs,schedule.rs}`

**Interfaces:**
- Produces:
  - `enum CmpOp { Eq, Ne, Gt, Ge, Lt, Le }`
  - `enum Condition { ExitCode { op: CmpOp, value: i32 }, Contains { text: String }, Regex { pattern: String }, Number { pattern: String, op: CmpOp, value: f64 } }` — `Contains`/`Regex`/`Number` search stdout then stderr concatenated
  - `enum Combinator { All, Any }`, `enum NotifyMode { Always, OnMatch }`
  - `enum Schedule { Once { at: DateTime<Utc> }, Interval { every_secs: u64 }, Cron { expr: String } }` — `every_secs >= 60`; cron evaluated in the system local timezone
  - `struct CheckDef { command: Option<String>, working_dir: Option<String>, schedule: Schedule, conditions: Vec<Condition>, combinator: Combinator, notify_mode: NotifyMode, timeout_secs: u64 }` (`command: None` = plain recurring reminder, needs no approval)
  - `struct RunOutput { exit_code: Option<i32>, stdout: String, stderr: String, timed_out: bool, truncated: bool }`
  - `fn validate(def: &CheckDef) -> Result<(), Error>` — bad regex/cron, interval < 60, timeout 0 or > 3600 → `Invalid`
  - `fn evaluate(conds: &[Condition], comb: Combinator, out: &RunOutput) -> bool` — empty list → `true`; timed-out run: `ExitCode` conditions see `None` and are false
  - `fn next_run(schedule: &Schedule, after: DateTime<Utc>) -> Option<DateTime<Utc>>` — strictly after `after`; `Once` in the past → `None`
  - `fn def_hash(def: &CheckDef) -> String` — SHA-256 hex of canonical serde_json of the whole def

- [ ] **Step 1: Failing tests:** `exit_code_ne_zero_matches_failure`; `number_extracts_first_capture` (`"Use% 93"`, pattern `r"(\d+)"`, `Gt 90.0` → true); `number_without_capture_is_false`; `all_vs_any_combinator`; `timed_out_run_fails_exit_code_conditions`; `interval_next_run_is_after_plus_every`; `cron_next_run_every_15_min` (`"*/15 * * * *"` after 10:07 local → 10:15); `once_in_past_is_none`; `hash_changes_when_any_field_changes` (command, working_dir, schedule, a condition — each mutated alone gives a different hash); `validate_rejects_bad_regex_cron_and_short_interval`.
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement (`regex`, `croner`). **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): check conditions, schedules, hashing`.

---

### Task 6: Checks in the store and service (approval flow)

**Files:**
- Create: `crates/dotic-core/src/store/checks.rs`, `migrations/003_checks.sql`
- Modify: `crates/dotic-core/src/service.rs`
- Test: `crates/dotic-core/tests/service_checks.rs`

**Interfaces:**
- Consumes: Task 5 types, Task 4 `Service`
- Produces:
  - `enum ApprovalState { Pending, Approved, Rejected }`
  - `struct Check { id: i64, task_id: i64, def: CheckDef, approval: ApprovalState, approved_hash: Option<String>, approved_at: Option<DateTime<Utc>>, proposed_by: Actor, paused: bool, last_match: Option<bool>, next_run_at: Option<DateTime<Utc>> }`
  - `struct CheckRun { id: i64, check_id: i64, started_at, ended_at, output: RunOutput, matched: bool, notified: bool }`
  - `Check::is_runnable(&self) -> bool` — `!paused && (def.command.is_none() || (approval == Approved && approved_hash == Some(def_hash(&def))))`
  - `Service::set_check(&self, actor, task_id, def: CheckDef) -> Result<Check>` — creates or replaces the task's single check; `validate` first; agents → `Pending`; human → `Approved` with fresh hash (UI edit = re-approve); command-less defs are always `Approved`
  - `Service::approve_check(&self, actor, check_id)`, `reject_check(&self, actor, check_id)` — human only
  - `Service::run_now(&self, actor, check_id) -> Result<()>` — human only, sets `next_run_at = now` if runnable
  - `Service::list_pending_checks(&self, actor) -> Result<Vec<(Task, Check)>>`
  - `Service::get_check_runs(&self, actor, check_id, limit: usize) -> Result<Vec<CheckRun>>` — for agents on `HumanOnly` tasks, `stdout`/`stderr` replaced with `""`
  - `complete_task` / cancel (Task 4) now also set the check `paused = true`; reopening a task unpauses
  - Add `check: Option<Check>` to `TaskDetail` and populate it

- [ ] **Step 1: Failing tests:**

```rust
#[test] fn agent_proposed_check_is_pending_and_not_runnable() {}
#[test] fn human_approval_makes_it_runnable() {}
#[test] fn agent_edit_of_approved_check_resets_to_pending() {
    // approve; agent set_check with only working_dir changed → Pending, !is_runnable()
    // repeat with only schedule changed → Pending
}
#[test] fn tampered_definition_with_stale_hash_is_not_runnable() { /* write def directly via store, keep Approved → !is_runnable */ }
#[test] fn agent_cannot_approve_or_run_now() {}
#[test] fn completing_task_pauses_check() {}
#[test] fn agents_get_no_output_on_human_only_tasks() {}
#[test] fn command_less_reminder_needs_no_approval() {}
```
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): check approval flow`.

---

### Task 7: Command runner

**Files:**
- Create: `crates/dotic-core/src/checks/runner.rs`
- Test: `crates/dotic-core/tests/runner.rs` (unix-only, `#[cfg(unix)]`)

**Interfaces:**
- Produces: `async fn run_command(command: &str, working_dir: Option<&Path>, timeout: Duration) -> RunOutput`
  - Spawns `$SHELL -lc <command>` (fallback `/bin/zsh`) via `tokio::process::Command` in a new process group (`process_group(0)`); on timeout sends SIGKILL to the group (`libc::killpg`); reads stdout/stderr concurrently, keeping the first 64 KiB each (`OUTPUT_CAP = 65_536`), decoded with `String::from_utf8_lossy`; `truncated = true` if either was cut. Missing working dir → `exit_code: None`, `stderr` explains.

- [ ] **Step 1: Failing tests:** `captures_stdout_and_exit_code` (`"echo hi; exit 3"` → `"hi\n"`, `Some(3)`); `respects_working_dir` (`pwd` in a tempdir); `timeout_kills_process_group` (`"sleep 30 & sleep 30"`, timeout 1 s → `timed_out`, returns < 3 s, and `pgrep -f "sleep 30"` finds nothing afterwards); `huge_output_is_capped` (`"yes | head -c 5000000"` → `stdout.len() <= 65_536`, `truncated`); `non_utf8_output_does_not_panic` (`"printf '\\xff\\xfe'"`); `missing_working_dir_reports_error`.
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): sandboxed command runner`.

---

### Task 8: Scheduler and alerts

**Files:**
- Create: `crates/dotic-core/src/scheduler.rs`, `crates/dotic-core/src/checks/alert.rs`, `crates/dotic-core/src/notify.rs`
- Test: `crates/dotic-core/tests/scheduler.rs`

**Interfaces:**
- Consumes: Service (Tasks 4, 6), `run_command` (Task 7), `evaluate`/`next_run` (Task 5)
- Produces:
  - `struct Notification { title: String, body: String, task_id: i64 }`; `trait Notifier: Send + Sync { fn notify(&self, n: Notification); }`; test `RecordingNotifier`
  - `enum AlertDecision { Notify, Recovered, Silent }`; `fn alert_decision(mode: NotifyMode, last_match: Option<bool>, matched: bool) -> AlertDecision` — `Always` → `Notify`; `OnMatch`: `matched && last_match != Some(true)` → `Notify`, `!matched && last_match == Some(true)` → `Recovered`, else `Silent`
  - `trait CommandRunner: Send + Sync { async fn run(  /* via #[async_trait] */&self, cmd: &str, dir: Option<&Path>, timeout: Duration) -> RunOutput; }` with the real impl wrapping `run_command` and a `FakeRunner` for tests
  - `Scheduler::new(service: Service, runner: Arc<dyn CommandRunner>, notifier: Arc<dyn Notifier>)`
  - `async fn tick(&self) -> Result<TickReport>` — (1) `expire_claims`; (2) due one-shot `remind_at` on open tasks → notify once, clear `remind_at`; (3) every runnable check with `next_run_at <= now`, not already running → run (command-less: just notify), record `CheckRun`, apply `alert_decision`, update `last_match`, set `next_run_at = next_run(schedule, now)` (from *now*, so missed slots are never replayed). `TickReport { runs: usize, notifications: usize, expired_claims: usize }`
  - `fn spawn(self, interval: Duration) -> JoinHandle<()>` — calls `tick` every 15 s
  - Notification copy: title = task title; body = `"✓ check passed"` / `"⚠ condition matched: <first 120 chars of stdout>"` / `"✓ recovered"` / `"⏰ reminder"`

- [ ] **Step 1: Failing tests:**

```rust
#[tokio::test] async fn pending_check_never_runs() {}
#[tokio::test] async fn on_match_notifies_once_then_on_recovery() {
    // FakeRunner outputs: fail, fail, fail, ok → notifications: [matched, recovered]
}
#[tokio::test] async fn always_mode_notifies_every_run() {}
#[tokio::test] async fn long_sleep_runs_once_and_reschedules_from_now() {
    // every 300s check, next_run_at = t0; advance clock 10h; tick → runs==1, notifications<=1,
    // next_run_at == now + 300s; second tick immediately → runs==0
}
#[tokio::test] async fn due_reminder_notifies_once() {}
#[tokio::test] async fn paused_check_does_not_run() {}
```
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): scheduler and edge-triggered alerts`.

---

### Task 9: MCP server

**Files:**
- Create: `crates/dotic-core/src/mcp/{mod.rs,auth.rs,tools.rs}`
- Test: `crates/dotic-core/tests/mcp.rs`

**Interfaces:**
- Consumes: Service (all), `verify_token` (Task 3)
- Produces:
  - `async fn serve_mcp(service: Service, store: Arc<Store>, port: u16, shutdown: CancellationToken) -> Result<SocketAddr>` — binds `127.0.0.1:port` (port 0 allowed in tests), mounts rmcp's streamable-HTTP service at `/mcp` behind `auth::layer`
  - `auth::layer`: 401 without/invalid bearer; 403 if `Host` isn't `127.0.0.1:<port>`/`localhost:<port>` or a present `Origin` isn't `http://127.0.0.1:<port>`/`http://localhost:<port>`; on success inserts `Actor::Agent(name)` into request extensions, which tool handlers read
  - Tools (names exact, JSON args mirror `NewTask`/`TaskPatch`/`TaskFilter` with snake_case and RFC 3339 dates): `list_tasks`, `get_task`, `create_task`, `update_task`, `add_comment`, `claim_task`, `release_task`, `complete_task`, `propose_check` (→ `set_check`), `get_check_runs`. `Error::Forbidden(m)` → tool result with `isError: true` and text `"Not allowed: <m>"`; `NotFound`/`Invalid` likewise. Each tool description states the agent rules in one sentence (e.g. `claim_task`: "Only tasks marked agent-ok can be claimed; claims expire after 2h of inactivity.")
  - Follow current `rmcp` docs for the `#[tool_router]`/`#[tool]` macros and `StreamableHttpService`; pin the exact version in `Cargo.toml`.

- [ ] **Step 1: Failing tests** (start server on port 0, drive with rmcp's client or raw JSON-RPC over `reqwest`):
  - `rejects_missing_and_bad_tokens` (401)
  - `rejects_foreign_origin_and_host` (`Origin: https://evil.example` → 403; `Host: evil.example:PORT` → 403)
  - `lists_all_ten_tools`
  - `agent_create_then_claim_human_only_is_refused` (create via tool → `claim_task` result `isError` and text contains `"human-only"`)
  - `actor_name_comes_from_token` (task `created_by == Agent("claude-code")`)
  - `propose_check_lands_pending`
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(core): MCP server over streamable HTTP`.

---

### Task 10: Tauri shell

**Files:**
- Create: `src-tauri/{Cargo.toml,build.rs,tauri.conf.json,capabilities/default.json,icons/*,src/main.rs,src/tray.rs,src/commands.rs,src/notifier.rs,src/settings.rs}`
- Test: `src-tauri/src/commands.rs` unit tests for DTO mapping; manual checklist below

**Interfaces:**
- Consumes: everything in `dotic-core`
- Produces (Tauri commands called by the UI; all run as `Actor::Human`): `list_tasks(filter)`, `get_task(id)`, `create_task(input)`, `update_task(id, patch)`, `add_comment(id, text)`, `delete_task(id)`, `set_check(task_id, def)`, `approve_check(id)`, `reject_check(id)`, `run_now(id)`, `list_pending_checks()`, `get_check_runs(id, limit)`, `list_tokens()`, `create_token(name) -> {token, plaintext}`, `revoke_token(id)`, `get_settings() -> Settings`, `set_settings(Settings)`. Event `"data-changed"` emitted after any mutation (UI or MCP) so the UI refreshes.
  - `struct Settings { mcp_port: u16 /*47821*/, launch_at_login: bool /*true*/ }` stored as `settings.json` in app data dir; port change restarts the MCP server.
  - `TauriNotifier` implements `Notifier` with `tauri-plugin-notification`; clicking focuses the window and emits `"open-task"` with the id.
- Behavior: app starts hidden-to-tray with `ActivationPolicy::Accessory` on macOS; window close → `hide()`; tray menu: "N due today", "N to approve", "Quick add…", "Open AuTo-DoTic", "Quit". On start: open store, spawn `Scheduler::spawn(15s)` and `serve_mcp`. If the port is busy, show a notification and keep running without MCP.

- [ ] **Step 1:** Scaffold with `cargo create-tauri-app` choices (React + TS + Vite, pnpm) into `ui/` + `src-tauri/`; join `src-tauri` to the workspace.
- [ ] **Step 2:** Write failing unit test `settings_default_port_is_47821_and_autostart_on`. Run `cargo test -p auto-dotic` — FAIL. Implement. PASS.
- [ ] **Step 3:** Implement commands, tray, notifier, startup wiring.
- [ ] **Step 4: Verify manually:** `pnpm tauri dev` → tray icon appears, closing window keeps tray, Quit exits; `curl -s -o /dev/null -w '%{http_code}' -X POST http://127.0.0.1:47821/mcp` prints `401`.
- [ ] **Step 5:** Commit `feat(app): tauri shell, tray, notifications, startup wiring`.

---

### Task 11: UI — tasks

**Files:**
- Create: `ui/src/api.ts` (typed wrappers over `invoke` + event listeners), `ui/src/types.ts` (mirrors core DTOs), `ui/src/views/TaskList.tsx`, `ui/src/views/TaskDetail.tsx`, `ui/src/components/{QuickAdd,PolicyBadge,OriginBadge,ActivityList}.tsx`, `ui/src/App.tsx`
- Test: `ui/src/**/*.test.tsx` with Vitest + Testing Library, `api.ts` mocked

**Interfaces:**
- Consumes: Task 10 commands/events
- Produces: tabs exactly `Inbox` (open, any policy), `Today` (due ≤ end of local day), `Agent-ok`, `In progress`, `Done`; header badge `⚠ N to approve` linking to Approvals (Task 12). List row: checkbox, title, due, `PolicyBadge` (👤 human-only / 🤖 agent-ok), `OriginBadge` (creator name if agent), ⏱ if task has a check. Detail: editable title/notes/due/remind/project/tags/policy, source context, claim holder + lease expiry, comments, history.

- [ ] **Step 1: Failing tests:** `quick_add_creates_task_and_clears_input`; `today_tab_shows_only_due_today`; `policy_toggle_calls_update_task_with_agent_ok`; `refreshes_on_data_changed_event`.
- [ ] **Step 2:** `pnpm --dir ui test` — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(ui): task list and detail`.

---

### Task 12: UI — checks, approvals, settings

**Files:**
- Create: `ui/src/views/{Approvals,Settings}.tsx`, `ui/src/components/{CheckEditor,CheckRuns}.tsx`
- Test: matching `*.test.tsx`

**Interfaces:**
- Consumes: Task 10 commands
- Produces:
  - `CheckEditor` in TaskDetail: command (monospace), working dir, schedule (once / every N min / cron), conditions builder (exit code, contains, regex, number), All/Any, notify mode, timeout; Save = `set_check` (human save = approved). Shows state chip `Pending approval` / `Approved` / `Rejected` / `Paused`, and **Run now**.
  - `Approvals`: one card per pending check showing exact command, dir, schedule, conditions, proposer, task link; buttons Approve / Edit / Reject.
  - `CheckRuns`: last 20 runs with time, exit code, matched, collapsible output.
  - `Settings`: MCP port, launch at login, agent tokens (create → plaintext shown once with copy button, list with last used, revoke), and a copyable snippet: `claude mcp add --transport http auto-dotic http://127.0.0.1:<port>/mcp --header "Authorization: Bearer <token>"`.

- [ ] **Step 1: Failing tests:** `approvals_shows_exact_command_and_proposer`; `approve_button_calls_approve_check`; `token_plaintext_shown_once_then_hidden_after_close`; `snippet_uses_current_port`.
- [ ] **Step 2:** Run — FAIL. **Step 3:** Implement. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(ui): checks, approvals, settings`.

---

### Task 13: End-to-end verification with a real agent

**Files:**
- Create: `README.md` (run/dev instructions, connecting an agent, the permission rules in plain words)

- [ ] **Step 1:** `cargo test --workspace && pnpm --dir ui test` — all PASS; `cargo clippy --workspace -- -D warnings` clean.
- [ ] **Step 2:** `pnpm tauri build` produces a `.app`; launch it; confirm launch-at-login registered.
- [ ] **Step 3:** Create token `claude-code` in Settings, run the snippet, then in Claude Code: ask it to add a leftover task → appears in Inbox as 👤 with origin `claude-code`; ask it to claim it → refused with the human-only message; flip to agent-ok, ask again → claimed, then completed; history shows each step.
- [ ] **Step 4:** Ask the agent to propose a check `df -h / | tail -1` with condition number `(\d+)%` > 1 every 1 min, on-match → it shows in Approvals and does not run; approve → one notification within ~75 s and no repeat on the next runs; ask the agent to change the command → back to Pending, runs stop.
- [ ] **Step 5:** Write README; commit `docs: readme and verification`.
