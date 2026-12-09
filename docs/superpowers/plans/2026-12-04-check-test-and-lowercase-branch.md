# Check test and lowercase branch tickets Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A side-effect-free **Test** button for checks (form contents or a pending check), and generated branch names with a lowercase ticket.

**Architecture:** `Scheduler::test_def` runs a `CheckDef` through the scheduler's own `CommandRunner` and condition evaluation, touching no store; a Tauri command exposes it to a new `CheckTest` UI component used in `CheckEditor` and next to every Approve of a pending check. Branch naming changes live in `branch.rs` (pure) and `service/fields.rs` + store lookups (stale detection, case-insensitive holders), mirrored in `ui/src/branch.ts`.

**Tech Stack:** Rust (dotic-core, Tauri 2), React 19 + Vitest, SQLite.

**Spec:** docs/superpowers/specs/2026-12-04-check-test-and-lowercase-branch-design.md

## Global Constraints

- A test never writes: no `check_runs` row, no `last_match`, no notification, no hand-off, no completion, no `next_run_at` change, no `publish_change`.
- Tests are human-only: Tauri command only, no MCP tool.
- The ticket field stays upper-case (`PDS-1`); only branch names use `pds-1`.
- Written branches accept the ticket prefix all upper or all lower (`PDS-1_` / `pds-1_`), never mixed (`Pds-1_`).
- Live branches differing only in case are the same branch (macOS refs are case-insensitive).
- No new migration.
- `window.confirm` is unavailable in Tauri's macOS webview: use `ConfirmButton`.

## Review Focus

1. A tested command that hangs: the form's `timeout_secs` ends it and the result says "Timed out"; the UI stays usable. (Task 1 test `test_def_reports_timeout`.)
2. Testing a hand-off check never launches anything and leaves the check untouched. (Task 1 test `test_def_has_no_side_effects`.)
3. An old uppercase generated branch that a (removed) workspace was made on must **not** be renamed: on macOS `pds-1_x` would collide with the existing `PDS-1_x` ref and the hand-off would fail. (Task 4 test `uppercase_generated_branch_with_workspace_record_is_kept`.)
4. Typing `mb/PDS-1_fix` while another task holds `mb/pds-1_fix` is refused. (Task 4 test `branch_holder_ignores_case`.)
5. Leaving the editor (or the result arriving after Approve/Save closed it) while a test runs: no React warning, no stale panel. (Task 2 test `ignores_result_after_unmount`.)

---

### Task 1: Core — `Scheduler::test_def`

**Files:**
- Modify: `crates/dotic-core/src/checks/condition.rs` (add `evaluate_each`, make `evaluate` use it)
- Modify: `crates/dotic-core/src/checks/mod.rs` (export `evaluate_each`)
- Modify: `crates/dotic-core/src/checks/model.rs` (add `TestOutcome`)
- Modify: `crates/dotic-core/src/scheduler.rs` (add `test_def`)
- Test: `crates/dotic-core/tests/scheduler_test_check.rs` (new; set up like `tests/scheduler.rs`, with `FakeRunner`)

**Interfaces:**
- Produces:
  - `pub fn evaluate_each(conds: &[Condition], out: &RunOutput) -> Vec<bool>` (one per condition, same rules as today's `eval_one`; `evaluate` must equal `all`/`any` over it, `true` when empty).
  - `#[derive(Debug, Clone, PartialEq, Serialize)] pub struct TestOutcome { pub output: RunOutput, pub duration_ms: u64, pub conditions: Vec<bool>, pub matched: bool }`
  - `impl Scheduler { pub async fn test_def(&self, role: CheckRole, def: &CheckDef) -> Result<TestOutcome> }`

- [ ] **Step 1: Write failing tests** in `scheduler_test_check.rs`:
  - `test_def_runs_form_command_and_reports_conditions`: `FakeRunner::with_outputs(vec![RunOutput{exit_code:Some(0), stdout:"build ok\n".into(), ..}])`; def with command `"make check"`, working_dir `Some("/tmp/x")`, conditions `[ExitCode{Eq,0}, Contains{"failed"}]`, combinator `Any` → `conditions == vec![true,false]`, `matched == true`, `runner.commands() == ["make check"]`, `runner.dirs() == [Some("/tmp/x".into())]`. Same with `All` → `matched == false`.
  - `test_def_has_no_side_effects`: create a task with an approved `on_match_handoff` ready check (as `tests/scheduler_handoff.rs` does) whose command matches; call `test_def` with its def → `matched == true`; afterwards the check's runs list is empty, `last_match` and `next_run_at` unchanged, no launch recorded (no `task_workspaces` row / launcher fake not called), notifier received nothing, task status unchanged.
  - `test_def_rejects_commandless`: def with `command: None` → `Err(Error::Invalid(m))` with `m == "this check has no command to test"`; runner not called.
  - `test_def_validates_like_save`: condition `Regex{"("}` → `Err(Error::Invalid(m))`, `m.starts_with("bad regex")`; runner not called.
  - `test_def_reports_timeout`: FakeRunner output `{exit_code:None, timed_out:true, ..}` with condition `ExitCode{Eq,0}` → `conditions == [false]`, `output.timed_out`.
- [ ] **Step 2: Run** `cargo test -p dotic-core --test scheduler_test_check` — expect compile failure (`test_def` not found).
- [ ] **Step 3: Implement.** `test_def`: `checks::validate(def, role)?`; `command == None` → the exact error above; time with `tokio::time::Instant`; `self.runner.run(cmd, def.working_dir.as_deref().map(Path::new), Duration::from_secs(def.timeout_secs))`; fill `TestOutcome` from `evaluate_each` and `evaluate`. Do not touch `self.running` or `self.service`.
- [ ] **Step 4: Run** `cargo test -p dotic-core` — all pass (existing condition tests prove `evaluate` unchanged).
- [ ] **Step 5: Commit** `feat(core): test a check definition without side effects`

### Task 2: App + UI — Test button

**Files:**
- Modify: `src-tauri/src/commands.rs` (command `test_check`), `src-tauri/src/main.rs` (register it)
- Modify: `ui/src/types.ts` (`TestOutcome`), `ui/src/api.ts` (`testCheck`)
- Create: `ui/src/components/CheckTest.tsx`, Test: `ui/src/components/CheckTest.test.tsx`
- Modify: `ui/src/components/CheckEditor.tsx` (Test beside Save, line ~369), `CheckEditor.test.tsx` (add `testCheck` to the `vi.mock`)
- Modify: `ui/src/views/Approvals.tsx` (~177) and `ui/src/views/TaskDetail.tsx` (~451): `<CheckTest>` next to each Approve; `Approvals.test.tsx`
- Modify: `ui/src/styles.css` (result panel), `README.md` ("Try it" steps 36–38)

**Interfaces:**
- Consumes: `Scheduler::test_def`, `TestOutcome` (Task 1).
- Produces:
  - `#[tauri::command] pub async fn test_check(state: State<'_, AppState>, role: CheckRole, def: CheckDef) -> CmdResult<TestOutcome>` — calls `state.scheduler.test_def(role, &def)`, no `publish_change`.
  - TS `interface TestOutcome { output: RunOutput; duration_ms: number; conditions: boolean[]; matched: boolean }`; `export const testCheck = (role: CheckRole, def: CheckDef) => invoke<TestOutcome>("test_check", { role, def })`.
  - `export default function CheckTest({ role, def }: { role: CheckRole; def: CheckDef | string })` — a string `def` is a form validation error.

- [ ] **Step 1: Write failing tests** in `CheckTest.test.tsx` (mock `../api`):
  - `shows_result`: `testCheck` resolves `{output:{exit_code:0,stdout:"ok",stderr:"",timed_out:false,truncated:false}, duration_ms:1200, conditions:[true,false], matched:true}` for a def with two conditions; click **Test** → region "Test result" shows "Would match", "Exit code 0", "1.2 s", "✓" + `describeCondition(c1)`, "✗" + `describeCondition(c2)`, and "ok". `matched:false` → "Wouldn't match"; `exit_code:null,timed_out:true` → "Timed out"; `exit_code:null,timed_out:false` → "Didn't start"; `truncated:true` → "Output truncated".
  - `string_def_shows_error`: `def="bad regex"` → click Test shows "bad regex", `testCheck` not called.
  - `no_command_disabled`: `def.command=null` → Test button disabled and text "Nothing to test: this check has no command."
  - `hidden_chars_confirm`: command containing `"​"` → first click shows the question "Run this command with hidden characters?", `testCheck` called only after the confirm button.
  - `disabled_while_running`: unresolved promise → button reads "Testing…" and is disabled.
  - `marks_out_of_date`: after a result, rerender with a different def → "Out of date — the form changed since this test."
  - `ignores_result_after_unmount`: unmount before the promise resolves → no error/warning (spy on `console.error`).
  - In `CheckEditor.test.tsx`, `test_sends_unsaved_form`: open editor on an existing check, change Command to `"echo new"`, click Test → `testCheck` called with `("done", expect.objectContaining({command:"echo new"}))`; `setCheck` not called.
  - In `Approvals.test.tsx`, `test_next_to_approve`: pending check → Test calls `testCheck(check.role, check.def)`.
- [ ] **Step 2: Run** `pnpm -C ui test` — new tests fail.
- [ ] **Step 3: Implement** the Tauri command + registration, types, api, `CheckTest` (use `ConfirmButton` when `hasHiddenChars(def.command)`; remember `JSON.stringify(def)` at test start to detect out of date; a mounted ref to drop late results; duration shown as seconds with one decimal), and place it: in `CheckEditor` pass `def={build()}` beside Save; in Approvals/TaskDetail pass `role={check.role} def={check.def}` beside Approve.
- [ ] **Step 4: Run** `pnpm -C ui test`, `pnpm -C ui build` (tsc), `cargo build -p auto-dotic` (or the src-tauri crate name) — all pass, no warnings.
- [ ] **Step 5: README** "Try it": 36. Edit a check's command and press Test: output and ✓/✗ appear, run history unchanged. 37. On a pending agent check, Test next to Approve runs it without approving. 38. Test a hand-off check whose command matches: nothing launches.
- [ ] **Step 6: Commit** `feat(ui): Test button for checks`

### Task 3: Branch naming — lowercase ticket (pure rules)

**Files:**
- Modify: `crates/dotic-core/src/branch.rs` (`generate`, `check_pattern`, tests)
- Modify: `ui/src/branch.ts` (`generate`), `ui/src/branch.test.ts`

**Interfaces:**
- Produces: unchanged signatures; `generate` emits the ticket lowercased; `check_pattern` accepts the ticket prefix as all-upper or all-lower.

- [ ] **Step 1: Update/add tests** in `branch.rs`:
  - `generate("mbarrionuevo", Some("PDS-1"), "Fix login error", 1) == "mbarrionuevo/pds-1_fix-login-error"`; no-ticket form unchanged.
  - with `t = Some("PDS-1")`: `check_pattern` ok for `mbarrionuevo/PDS-1_fix-x`, `mbarrionuevo/pds-1_fix-x`, `mbarrionuevo/fix-x`; err for `mbarrionuevo/Pds-1_fix-x`, `mbarrionuevo/pds-2_fix-x`.
  - with `None`: ok for `o/PDS-9_fix`, `o/pds-9_fix`; err for `o/Pds-9_fix`.
  - error text with `Some("PDS-1")` contains `mbarrionuevo/pds-1_fix-login-error`; with `None` contains `/pds-1_fix-login-error`.
  - `branch.test.ts`: `generate("mb","PDS-1","Fix login error",1) === "mb/pds-1_fix-login-error"`.
- [ ] **Step 2: Run** `cargo test -p dotic-core branch::` and `pnpm -C ui test branch` — fail.
- [ ] **Step 3: Implement.** Ticket prefix regex with a ticket: `(?:{escape(T)}|{escape(t_lower)})`; without: `(?:[A-Z][A-Z0-9]*|[a-z][a-z0-9]*)-[0-9]+`. Doc comments say `<ticket>` lowercased.
- [ ] **Step 4: Run** `cargo test -p dotic-core` and `pnpm -C ui test` — note any service tests now failing on expected names; they are fixed in Task 4 only if they concern stale/holder logic, otherwise update their expected strings here.
- [ ] **Step 5: Commit** `feat: lowercase ticket in generated branch names`

### Task 4: Branch naming — regeneration, case-insensitive holders, text

**Files:**
- Modify: `crates/dotic-core/src/service/fields.rs` (`ticket_part`, `stale_generated`, `ensure_branch`)
- Modify: `crates/dotic-core/src/store/tasks.rs:263` (`branch_holder`), `crates/dotic-core/src/store/workspaces.rs:133` (`branch_recorded_for_other`, new `branch_recorded_for_task`)
- Modify: `crates/dotic-core/src/mcp/tools.rs` (lines ~147, ~206, ~713, ~779), `README.md:182`
- Test: `crates/dotic-core/tests/service_branch.rs` (use its `env`, `ticketed`, `written`, `get`, `invalid` helpers)

**Interfaces:**
- Consumes: Task 3's `generate` / `check_pattern`.
- Produces: `pub fn branch_recorded_for_task(tx: &Transaction, branch: &str, task_id: i64) -> Result<bool>` (exact match); `ticket_part(name) -> Option<String>` returning the ticket upper-cased when the part is all-upper or all-lower.

- [ ] **Step 1: Write failing tests** in `service_branch.rs`:
  - `generated_branch_uses_lowercase_ticket`: `ticketed("Fix login", "PDS-1")` → branch `"{owner}/pds-1_fix-login"`.
  - `uppercase_generated_branch_is_regenerated_lowercase`: create it, then set `branch = '{owner}/PDS-1_fix-login'` (branch_generated stays 1) with direct SQL; edit the task's notes → branch is `"{owner}/pds-1_fix-login"` and a branch-set activity entry is logged.
  - `uppercase_generated_branch_with_workspace_record_is_kept`: as above, plus insert a removed `task_workspaces` row for this task on `'{owner}/PDS-1_fix-login'` → after the edit the branch is unchanged.
  - `written_uppercase_branch_is_kept`: `written("x", Some("PDS-1"), "{owner}/PDS-1_x")` → accepted, and stays after an edit.
  - `branch_holder_ignores_case`: task A written `{owner}/pds-1_fix`; task B written `{owner}/PDS-1_fix` → `invalid(..) == format!("#{a} already uses this branch")`.
  - `generated_name_skips_case_variant`: task A written `{owner}/PDS-1_fix-login` (ticket PDS-1); task B `ticketed("Fix login","PDS-1")` → `{owner}/pds-1_fix-login-{b}`.
- [ ] **Step 2: Run** `cargo test -p dotic-core --test service_branch` — new tests fail.
- [ ] **Step 3: Implement.** `branch_holder` and `branch_recorded_for_other` compare `branch = ?1 COLLATE NOCASE`. `stale_generated(tx, name, owner, ticket, task_id) -> Result<bool>`: stale if the owner prefix differs, or `ticket_part(name) != ticket`, or the ticket part isn't lowercase **and** `!branch_recorded_for_task(tx, name, task_id)`. `ensure_branch` passes `tx` and `t.id`. The hand-off path in `service/workspaces.rs` needs no change (it calls `ensure_branch`).
- [ ] **Step 4: Text.** In `tools.rs` replace `{owner}/{TICKET}_{slug}` with `{owner}/{ticket}_{slug}` and add once per description/field doc: "(the ticket lowercased, e.g. mbarrionuevo/pds-1_fix-login)". README line 182 likewise, plus: older generated branches are renamed on the next edit or hand-off unless a worktree was already made on them.
- [ ] **Step 5: Run** `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` (if clean before), `pnpm -C ui test`, `pnpm -C ui build` — all pass, 0 warnings.
- [ ] **Step 6: README** "Try it": 39. Give a new task ticket `pds-7`: branch shows `…/pds-7_…`, ticket shows `PDS-7`.
- [ ] **Step 7: Commit** `feat: case-insensitive branch ownership and lowercase regeneration`
