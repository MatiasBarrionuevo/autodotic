# Agent Task Fields and Create-Time Checks Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Tasks carry a ticket, an enforced branch name and an out-of-scope note. Hand-offs run in a worktree on that branch. An agent's `create_task` is refused until it acknowledges similar tasks.

**Architecture:**
- **Pure naming rules** go in a new `dotic_core::branch` module.
- **The service** stores and validates the fields. It gets the branch owner and a `git check-ref-format` checker through injected closures, the same way `OriginResolver` works.
- **Duplicate candidates** come from a SQLite FTS5 table kept in sync by triggers.
- **The scheduler's workspace step** creates the worktree on the task's branch. It uses an existing branch only if this task's own workspace made it.

**Tech Stack:** Rust (dotic-core, rusqlite 0.32 bundled with FTS5, rusqlite_migration, rmcp), Tauri 2 (src-tauri), React/TS + vitest (ui).

**Spec:** `docs/superpowers/specs/2026-12-03-agent-task-fields-design.md` (c21d286). Section numbers below (§) refer to it.

## Global Constraints

- **Branch pattern:** `^<owner>/(<TICKET>_)?[a-z0-9]+(-[a-z0-9]+)*$`. Without a ticket the name is `<owner>/<slug>`, with no leading `_`.
- **Owner characters:** `[a-z0-9][a-z0-9._-]*`. The owner is empty by default.
- **Ticket:** `^[A-Z][A-Z0-9]*-[0-9]+$`. Input is trimmed and upper-cased.
- **Slug:**
  - Strip a leading ticket from the title (case-insensitive) when it equals the task's ticket, plus any following `:`, `-` or space.
  - Transliterate to ASCII, lowercase, and turn each run of other characters into one `-`, trimmed at both ends.
  - Cut to at most 50 characters, at a `-` when possible.
  - If the result is empty, use `task-<id>`.
- **A written branch** must pass both the pattern and `git check-ref-format --branch` (output must equal input). If git can't run, the pattern alone decides.
- **A written branch with no owner configured** is refused with "Set your branch prefix in Settings first."
- **If both have a ticket,** the branch's ticket must equal the task's ticket.
- **One task per branch:** tasks that aren't cancelled can't share a branch. A colliding *generated* name gets `-<id>` appended to the slug.
- **Generated branches** follow ticket and owner changes until locked. Written ones never change automatically.
- **Lock:** while the task has a live workspace, the branch can't change ("the branch is in use by the task's workspace; remove the workspace first").
- **Duplicate candidates:**
  - at most 5;
  - statuses open, in_progress and awaiting_review, plus done tasks updated in the last 14 days;
  - the same project after autofill, plus the same ticket in any project; all projects when there's no project;
  - same-ticket matches first, then bm25.
- **Refusal copy** starts with `NOT created:` and ends with: "If your task is different work, call create_task again with the same arguments plus checked_duplicates: [ids]. If it is the same work, add a comment on that task instead (or propose edits to it)."
- **Hand-off failure copy** (exact):
  - "#N: set your branch prefix in Settings before handing off repo tasks"
  - "#N: branch X is checked out at <path>"
  - "#N: branch X already exists and wasn't made for this task; rename the task's branch"
  - "#N: branch X has diverged from origin; reconcile it first"
  - "#N: branch X doesn't match your branch convention; edit it"
- **Starter prompt migration:** only rewrite starters whose text is unchanged from 009. Edited or copied starters stay as they are.
- **Proposals:** new fields follow the notes rules. A direct edit applies on agent-ok tasks; a proposal is made on human-only tasks.
- **Build:** use `CARGO_INCREMENTAL=0` in the cloud clone. Leave the `minimumReleaseAgeExclude` lines in pnpm-workspace.yaml out of commits.

## Review Focus

1. **A title with no ASCII letters** (`"🔥🔥"`, `"修复登录"`) must generate `owner/task-<id>`. That needs the id, so the name is generated after the insert, in the same transaction. Owned by Task 3 (`generated_branch_for_symbol_only_title`).
2. **A ticket already in the title in other case** (`"pds-1: Fix login"` with ticket `PDS-1`) must give `owner/PDS-1_fix-login`, not `PDS-1_pds-1-fix-login`. Owned by Task 2 (`slug_strips_ticket_any_case`).
3. **Cutting to 50 characters must not leave a trailing `-`** or cut a word when there's a `-` to cut at. Owned by Task 2 (`slug_cuts_at_hyphen_without_trailing_dash`).
4. **An agent retries after changing the title.** A new candidate it never saw must refuse again and list only the unchecked ids. Owned by Task 5 (`retry_refuses_only_unchecked_new_candidates`).
5. **Re-hand-off after a workspace was removed.** The branch exists only on origin, pushed by this task's earlier workspace: it must be reused with tracking. The same situation for a branch this task never made must be refused. Owned by Task 7 (`remote_branch_from_own_earlier_workspace_is_reused`, `remote_branch_not_ours_is_refused`).

---

### Task 1: Migration 010 and storage of the new fields

**Files:**
- Create: `crates/dotic-core/migrations/010_task_fields.sql`
- Modify:
  - `crates/dotic-core/src/store/mod.rs` (register 010)
  - `crates/dotic-core/src/model.rs` (`Task`)
  - `crates/dotic-core/src/projects.rs` (`TaskWorkspace`)
  - `crates/dotic-core/src/store/tasks.rs` (insert, update, row reading)
  - `crates/dotic-core/src/store/workspaces.rs` (the `branch` column)
- Test:
  - Create `crates/dotic-core/tests/migration_010.rs`
  - Modify `crates/dotic-core/tests/store_tasks.rs`

**Interfaces:**
- Produces:
  - `Task` gains `ticket: Option<String>`, `branch: Option<String>`, `branch_generated: bool` and `out_of_scope: String`, all with `#[serde(default)]`.
  - `TaskWorkspace` gains `branch: Option<String>`.
  - `store::workspaces::insert_workspace` takes the branch.
  - `store::tasks::branch_holder(tx, branch: &str, except_task: i64) -> Result<Option<i64>>` returns a non-cancelled task holding that branch.

- [ ] **Step 1: Write the failing tests**
  - `migration_010.rs`, `adds_columns_with_defaults`: an existing 009 task reads back with `ticket`/`branch` `None`, `branch_generated` false and `out_of_scope` "".
  - `starters_unchanged_from_009_are_rewritten`: the `code` starter's command contains "Do not create or switch branches" and "out_of_scope", and no longer contains "create a new branch here".
  - `edited_starter_is_left_alone`: edit a starter's command before 010 runs; it's unchanged after.
  - `branch_unique_among_live_tasks`: inserting two non-cancelled tasks with the same branch fails. A cancelled holder plus a new one succeeds.
  - `store_tasks.rs`, `roundtrips_task_fields`: all four fields round-trip. `branch_holder` finds the other task, ignores itself and ignores cancelled tasks.

- [ ] **Step 2: Run them to make sure they fail**
  Run: `cargo test -p dotic-core --test migration_010 --test store_tasks`. Expected: compile errors or FAIL.

- [ ] **Step 3: Write 010 and the store changes**
  - `ALTER TABLE tasks ADD ticket TEXT`, `branch TEXT`, `branch_generated INTEGER NOT NULL DEFAULT 0` and `out_of_scope TEXT NOT NULL DEFAULT ''`.
  - `CREATE UNIQUE INDEX idx_tasks_branch_live ON tasks(branch) WHERE branch IS NOT NULL AND status <> 'cancelled'`.
  - `ALTER TABLE task_workspaces ADD branch TEXT`.
  - Two `UPDATE launchers SET command = REPLACE(...)` statements, in the 009 style, applied only where the command still equals the 009 text:
    - `create a new branch here for your work.` becomes `you are on the task's branch (see branch in get_task); commit there and push that branch. Do not create or switch branches.`
    - Insert `The task's out_of_scope lists what not to touch: comment on the task instead of doing it. ` before `When something is unclear`.
    
    Use plain quotes in the prompt, because the command is shell-quoted.

- [ ] **Step 4: Run the tests and make sure they pass**, then run the full `cargo test -p dotic-core` (existing struct literals need the new fields).

- [ ] **Step 5: Commit** with `feat(core): migration 010 adds ticket, branch, out_of_scope`.

---

### Task 2: Pure naming rules (`branch` module)

**Files:**
- Create: `crates/dotic-core/src/branch.rs`
- Modify: `crates/dotic-core/src/lib.rs` (`pub mod branch;`), `crates/dotic-core/Cargo.toml` (`deunicode = "1"` for transliteration)
- Test: unit tests at the bottom of `src/branch.rs`

**Interfaces:**
- Produces:
  - `pub fn normalize_ticket(s: &str) -> Result<String, String>`
  - `pub fn valid_owner(s: &str) -> bool`
  - `pub fn slug(title: &str, ticket: Option<&str>) -> String` (may return "")
  - `pub fn generate(owner: &str, ticket: Option<&str>, title: &str, id: i64) -> String`
  - `pub fn check_pattern(name: &str, owner: &str, ticket: Option<&str>) -> Result<(), String>`. The error names the expected form, e.g. "branch must look like mbarrionuevo/PDS-1_fix-login-error or mbarrionuevo/fix-login-error".
  - `pub fn with_suffix(name: &str, id: i64) -> String` appends `-<id>`.

- [ ] **Step 1: Write the failing tests**
  - `normalize_ticket`: `" pds-1 "` gives `"PDS-1"`; `"ABC-1234"` passes; `"PDS1"`, `"1-PDS"`, `"PDS-"` and `"PDS_1"` are Err.
  - `valid_owner`: `"mbarrionuevo"` and `"m.b-x_1"` are true; `""`, `"-x"`, `"M"` and `"a/b"` are false.
  - `slug_strips_ticket_any_case`: `slug("pds-1: Fix login", Some("PDS-1"))` gives `"fix-login"`.
  - `slug_keeps_other_ticket`: `slug("PDS-2 fix", Some("PDS-1"))` gives `"pds-2-fix"`.
  - `slug_transliterates`: `slug("Corrección de Ñandú", None)` gives `"correccion-de-nandu"`.
  - `slug_cuts_at_hyphen_without_trailing_dash`: a 70-character title gives a result of at most 50 characters, ending in `[a-z0-9]`, and a prefix of the uncut slug ending at a word boundary. A single 70-letter word is hard-cut to 50.
  - `generate` gives `"mbarrionuevo/PDS-1_fix-login-error"` for the title "Fix login error" with ticket `PDS-1`, gives `"mbarrionuevo/fix-login-error"` with no ticket, and gives `"mbarrionuevo/task-7"` for the title "🔥" with id 7.
  - `check_pattern`:
    - passes `mbarrionuevo/PDS-1_fix-x` (ticket PDS-1) and `mbarrionuevo/fix-x` (ticket PDS-1);
    - fails `mbarrionuevo/PDS-2_fix-x` when the ticket is PDS-1;
    - fails `other/fix-x`, `mbarrionuevo/Fix`, `mbarrionuevo/fix--x`, `mbarrionuevo/_fix` and `mbarrionuevo/fix-`.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --lib branch`.

- [ ] **Step 3: Implement the module.** Build the regex by hand or with `regex` if it's already a dependency. Don't add `regex` just for this.

- [ ] **Step 4: Run the tests and make sure they pass.**

- [ ] **Step 5: Commit** with `feat(core): branch naming rules`.

---

### Task 3: Service, fields on create and update

**Files:**
- Modify:
  - `crates/dotic-core/src/service.rs` (`NewTask`, `TaskPatch`, `Service`, `insert_new_task`, `update_in_tx`)
  - `crates/dotic-core/src/service/workspaces.rs` (lock lookup)
- Create: `crates/dotic-core/src/service/fields.rs` (validation and generation helpers that use the store)
- Test: create `crates/dotic-core/tests/service_branch.rs`

**Interfaces:**
- Consumes: Task 1's fields and `branch_holder`; Task 2's functions.
- Produces:
  - `pub type BranchOwner = Arc<dyn Fn() -> Option<String> + Send + Sync>;`
  - `pub type RefCheck = Arc<dyn Fn(&str) -> Option<bool> + Send + Sync>;` (`None` means git couldn't run)
  - `Service::with_branch_owner(self, BranchOwner) -> Service` and `Service::with_ref_check(self, RefCheck) -> Service`
  - `Service::branch_owner(&self) -> Option<String>` (valid owners only)
  - `NewTask` and `TaskPatch` gain `ticket`, `branch` and `out_of_scope`. In `TaskPatch` they are `Option<Option<String>>`, `Option<Option<String>>` and `Option<String>`.
  - `pub(crate) fn ensure_branch(tx, t: &mut Task, owner: &str) -> Result<()>` generates or regenerates as the rules say, used again by Task 7.
  - `Service::on_owner_changed(&self) -> Result<usize>` regenerates the generated branches of every unlocked, non-closed task, logs `branch_set` as System, and returns the count.

- [ ] **Step 1: Write the failing tests** in `service_branch.rs`, with owner `mbarrionuevo` and a `RefCheck` that returns `Some(true)` unless noted:
  - `create_generates_branch`: title "Fix login error" and ticket "pds-1" give ticket `PDS-1`, branch `mbarrionuevo/PDS-1_fix-login-error` and `branch_generated` true.
  - `generated_branch_for_symbol_only_title`: "🔥🔥" gives `mbarrionuevo/task-<id>`.
  - `no_owner_leaves_branch_empty`: without an owner, the branch is None and the create succeeds.
  - `written_branch_without_owner_refused`: the error contains "Set your branch prefix in Settings first."
  - `written_branch_validated`: `mbarrionuevo/PDS-2_x` with ticket `PDS-1` is Invalid, and nothing is inserted. A RefCheck returning `Some(false)` makes the call Invalid. A RefCheck returning `None` lets the pattern alone decide.
  - `written_branch_taken_refused`: the error contains "#<other> already uses this branch".
  - `generated_collision_gets_id_suffix`: the second "Fix login error" task gets `…/fix-login-error-<id>`.
  - `ticket_change_regenerates_generated_branch`, `ticket_change_keeps_written_branch`.
  - `on_owner_changed_regenerates_unlocked_generated`: locked tasks and written branches are untouched.
  - `title_edit_keeps_branch`.
  - `branch_locked_while_workspace_live`: after `begin_workspace`, a branch edit fails with the lock message, and a ticket edit leaves a generated branch unchanged. After the workspace is removed, the edit succeeds.
  - `agent_edits_follow_notes_rules`: on agent-ok tasks, ticket, branch and out_of_scope edits apply directly; on human-only tasks they become a pending proposal (asserted fully in Task 4).

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --test service_branch`.

- [ ] **Step 3: Implement.**
  - **Order inside `insert_new_task`:** normalize the ticket, validate a written branch (pattern, holder, then ref check, done outside the transaction like `canonical_patch`), insert, then `ensure_branch` and update. The id-dependent fallbacks (`task-<id>`, `-<id>`) need the id.
  - **Lock check:** `wdb::live_workspace_for_task(tx, task_id)` must return a non-removed row.
  - **Activity:** `branch_set` logs before and after.

- [ ] **Step 4: Run the tests and make sure they pass**, then the full `cargo test -p dotic-core`.

- [ ] **Step 5: Commit** with `feat(core): ticket, branch and out_of_scope on tasks`.

---

### Task 4: Proposals for the new fields

**Files:**
- Modify: `crates/dotic-core/src/proposals.rs` (`ProposalField` adds `Ticket`, `Branch` and `OutOfScope`, also in `ALL`, the names and `stale_fields`), `crates/dotic-core/src/service/proposals.rs` (approval re-validates)
- Test: modify `crates/dotic-core/tests/service_proposals.rs`

**Interfaces:**
- Consumes: Task 3's `TaskPatch` fields and validation.
- Produces: the field names `"ticket"`, `"branch"` and `"out_of_scope"` in `ProposalView`, used by the UI in Task 9.

- [ ] **Step 1: Write the failing tests**
  - `agent_proposes_ticket_branch_out_of_scope_on_human_only`: the response is "Pending human approval"; the proposal holds all three; approving applies them as Human.
  - `branch_proposal_validated_at_proposal_time`: an invalid branch is refused immediately, and no proposal is made.
  - `branch_proposal_approval_refused_while_locked`: approving fails with the lock message, and the proposal stays open.
  - `stale_out_of_scope_blocks_approval`: Matias edits out_of_scope after the proposal; approval reports it stale.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --test service_proposals`.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run them to make sure they pass**, plus `--test proposals_rules --test store_proposals`.

- [ ] **Step 5: Commit** with `feat(core): proposals cover ticket, branch, out_of_scope`.

---

### Task 5: Duplicate candidates and the refused create

**Files:**
- Create:
  - `crates/dotic-core/migrations/011_task_fts.sql`
  - `crates/dotic-core/src/service/duplicates.rs`
- Modify: `crates/dotic-core/src/store/mod.rs` (register 011), `crates/dotic-core/src/service.rs` (`create_task`/`create_task_with_check` entry)
- Test: create `crates/dotic-core/tests/service_duplicates.rs`

**Interfaces:**
- Consumes: Task 1's fields and Task 3's `NewTask`.
- Produces:
  - `pub struct DuplicateCandidate { id: i64, title: String, status: Status, project: Option<String>, ticket: Option<String> }`
  - `pub enum CreateOutcome { Created(Task, Option<Check>), PossibleDuplicates(Vec<DuplicateCandidate>) }`
  - `Service::create_task_checked(&self, actor, input: NewTask, check: Option<(CheckRole, CheckDef)>, checked_duplicates: &[i64]) -> Result<CreateOutcome>`. It only checks for duplicates when `actor` is an Agent. The existing `create_task`/`create_task_with_check` skip the check (UI and tests).
  - `Service::similar_tasks(&self, actor, task_id: i64) -> Result<Vec<DuplicateCandidate>>` (at most 3, excluding itself), for quick add.

- [ ] **Step 1: Write the failing tests**
  - `same_work_different_words_matches`:
    - Existing task: "Fix Safari login redirect loop", notes "LoginForm redirects back to /login after auth on Safari".
    - New task: "Investigate LoginForm Safari auth bounce".
    - It must return the existing task.
  - `unrelated_same_project_does_not_match`: "Update CI cache key" doesn't match "Investigate LoginForm Safari auth bounce".
  - `one_common_word_is_not_enough`: "Fix typo in README" against "Fix Safari login…" gives no candidates.
  - `same_ticket_first_any_project`.
  - `status_window`: cancelled tasks and tasks done more than 14 days ago are excluded; a task done 3 days ago is included.
  - `refusal_creates_nothing`: an agent create with an inline check, `blocked_by_add` and `pr_url` returns `PossibleDuplicates`, and the task count, checks and blockers are unchanged.
  - `acknowledged_ids_create`: the `created` activity's `after` (or a field next to it) records `checked_duplicates`.
  - `retry_refuses_only_unchecked_new_candidates`.
  - `at_most_five`.
  - `human_and_system_never_refused`.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --test service_duplicates`.

- [ ] **Step 3: Implement.**
  - **011:** an `fts5` table over `title`, `notes` and `out_of_scope` with `content='tasks'` and `content_rowid='id'`, porter unicode61 `remove_diacritics 2`; insert, update and delete triggers; a backfill with `INSERT INTO tasks_fts(tasks_fts) VALUES('rebuild')`.
  - **Query:** take the new task's title + notes terms, drop stop words (a short fixed English + Spanish list in `duplicates.rs`) and words shorter than 3 letters, and OR them as prefix terms.
  - **Relevance floor:** a candidate must match at least 2 distinct query terms. Count them by checking each term on its own, or use FTS5's `NEAR` with match info; the builder picks. Adjust only until the four matching tests above pass.

- [ ] **Step 4: Run the tests and make sure they pass**, then the full core suite.

- [ ] **Step 5: Commit** with `feat(core): duplicate candidates refuse agent creates until acknowledged`.

---

### Task 6: MCP surface

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs`
- Test: modify `crates/dotic-core/tests/mcp.rs`

**Interfaces:**
- Consumes: Tasks 3 and 5.
- Produces:
  - `CreateTaskArgs` gains `ticket`, `branch`, `out_of_scope` and `checked_duplicates: Option<Vec<i64>>`.
  - `UpdateTaskArgs` gains `ticket`, `branch` and `out_of_scope`. Clear a value by passing `""` for ticket and branch.
  - `ListTasksArgs` gains `ticket`.
  - `get_task`/`list_tasks` JSON gains `ticket`, `branch` and `out_of_scope`.

- [ ] **Step 1: Write the failing tests**
  - `create_task_refusal_text`: the result isn't an error. Its text starts with `NOT created:`, lists `#<id> <title> (<status>, <project>, <ticket>)` and ends with the exact guidance sentence from Global Constraints. `list_tasks` shows no new task.
  - `create_task_with_checked_duplicates_creates`.
  - `invalid_branch_error_names_owner`: the error contains `mbarrionuevo/`.
  - `get_task_returns_fields`.
  - `list_tasks_ticket_filter`.
  - `unknown_args_still_rejected`.
  - The tool descriptions mention that the branch is generated when omitted and the pattern `{owner}/{TICKET}_{slug}`. Assert with a substring of the description.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --test mcp`.

- [ ] **Step 3: Implement.** `create_task` calls `create_task_checked`.

- [ ] **Step 4: Run them to make sure they pass.**

- [ ] **Step 5: Commit** with `feat(mcp): ticket, branch, out_of_scope and checked_duplicates`.

---

### Task 7: Hand-off on the task's branch

**Files:**
- Modify:
  - `crates/dotic-core/src/workspace.rs` (new `ensure_branch_worktree`)
  - `crates/dotic-core/src/scheduler.rs` (the workspace step near `ensure_worktree`)
  - `crates/dotic-core/src/service/workspaces.rs` (`begin_workspace` stores the branch; `prepare_branch_for_handoff`)
- Test: modify `crates/dotic-core/tests/workspace_git.rs` and `crates/dotic-core/tests/scheduler_workspace.rs`

**Interfaces:**
- Consumes: Task 3's `ensure_branch` and `branch_owner`; Task 1's `TaskWorkspace.branch`.
- Produces:
  - `Service::prepare_branch_for_handoff(&self, task_id) -> Result<String, String>`. It returns the branch to use, or the exact failure copy:
    - fails when no owner is set;
    - generates the branch when it's empty;
    - regenerates a stale generated branch;
    - fails on a stale written one.
  - `Service::branch_made_for_task(&self, task_id, branch) -> Result<bool>`: true if any `task_workspaces` row of this task, removed or not, has that branch.
  - `pub async fn ensure_branch_worktree(g: &dyn Git, repo: &Path, path: &Path, base: &str, branch: &str, ours: bool) -> Result<String, String>` returns the start ref. `ours` comes from `branch_made_for_task`.
  - `Service::begin_workspace(task_id, plan, path, base_ref, branch: Option<&str>)`.

- [ ] **Step 1: Write the failing tests**
  - **`workspace_git.rs`** (real temp repos with a bare origin, as the existing helpers do):
    - `new_branch_from_origin_base`: the worktree's `HEAD` is on `refs/heads/<branch>` at `origin/main`.
    - `checked_out_elsewhere_refused`: the branch is checked out in the main repo, and the error equals "branch X is checked out at <path>". The `#N:` prefix is added by the caller.
    - `existing_local_not_ours_refused`, `remote_branch_not_ours_is_refused`: the error contains "already exists and wasn't made for this task".
    - `remote_branch_from_own_earlier_workspace_is_reused`: `ours=true`, the branch exists only on origin, and the result tracks `origin/<branch>`.
    - `local_behind_is_fast_forwarded`, `local_ahead_used_as_is`, `diverged_refused`.
    - `local_branch_never_reset`: with `ours=true`, a local branch with an extra commit keeps that commit.
  - **`scheduler_workspace.rs`:**
    - `handoff_without_owner_fails`: the run fails with the exact copy.
    - `handoff_generates_missing_branch`: an old task with a null branch gets a branch stored, with `branch_set` by System.
    - `stale_written_branch_fails`: the owner changed and the task has a written branch.
    - `reused_detached_worktree_untouched`: a pre-010 workspace row with branch null is reused without changes.
    - `workspace_row_records_branch`.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p dotic-core --test workspace_git --test scheduler_workspace`.

- [ ] **Step 3: Implement.**
  - **Order in the scheduler, for a new worktree only:** `prepare_branch_for_handoff`, then `branch_made_for_task`, then `ensure_branch_worktree`, then `begin_workspace(.., Some(&branch))`.
  - **Reuse:** a reused worktree skips all of it.
  - **Inside `ensure_branch_worktree`:**
    1. Check-base.
    2. Best-effort `fetch origin <base>` and `fetch origin <branch>`.
    3. Find which worktree holds the branch, from `worktree list --porcelain`.
    4. Check whether the local branch and `origin/<branch>` exist.
    5. If either exists and `!ours`, refuse.
    6. Compare with `merge-base --is-ancestor` both ways.
    7. For a strictly-behind branch, `branch -f <branch> origin/<branch>`, which is safe because nothing has it checked out.
    8. Run `worktree add` in the §6.4 form for the case.
  - **The stale `--force`** stays as today.

- [ ] **Step 4: Run them to make sure they pass**, then the full core suite.

- [ ] **Step 5: Commit** with `feat(core): hand-offs run on the task's branch`.

---

### Task 8: Tauri wiring

**Files:**
- Modify:
  - `src-tauri/src/settings.rs` (`branch_owner: String`, default `""`, validated with `branch::valid_owner` when non-empty)
  - `src-tauri/src/startup.rs` (`with_branch_owner` reading live settings; `with_ref_check` running `git check-ref-format --branch` through the login shell, as `ShellGit` does, synchronously with a 5 s timeout; returns `None` on spawn failure or timeout)
  - `src-tauri/src/commands.rs` (create and update take the new fields; new `similar_tasks(task_id)` command; saving settings calls `on_owner_changed` when the owner changed)
- Test: modify the existing tests in `settings.rs`

**Interfaces:**
- Consumes: Task 3's `BranchOwner`, `RefCheck` and `on_owner_changed`; Task 5's `similar_tasks`.
- Produces: the Tauri commands `similar_tasks(taskId: number) -> DuplicateCandidate[]`, `create_task`/`update_task` with `ticket`, `branch` and `outOfScope`, and settings with `branch_owner`, all used by Task 9.

- [ ] **Step 1: Write the failing tests** in settings: `branch_owner_defaults_empty`, `invalid_branch_owner_rejected` (`"M/x"`), `old_settings_json_without_owner_loads`.
- [ ] **Step 2: Run them to make sure they fail.** Run: `cargo test -p auto-dotic settings` (use the crate name from src-tauri/Cargo.toml).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and make sure they pass, and build the binary.** Run: `CARGO_INCREMENTAL=0 cargo build -p <tauri crate>`. Expected: 0 warnings.
- [ ] **Step 5: Commit** with `feat(app): branch prefix setting and new task fields`.

---

### Task 9: UI

**Files:**
- Modify:
  - `ui/src/types.ts`, `ui/src/api.ts`
  - `ui/src/views/TaskDetail.tsx` (Ticket, Branch and Out of scope fields)
  - `ui/src/components/AgentWorkPanel.tsx` (branch in the Workspace section)
  - `ui/src/views/TaskList.tsx` (ticket in the row note, before the project)
  - `ui/src/views/Settings.tsx` ("Branch prefix" field with a live example)
  - `ui/src/components/ProposalCard.tsx` (labels "Ticket", "Branch" and "Out of scope")
  - `ui/src/components/QuickAdd.tsx` ("Similar:" line)
- Test: create `ui/src/views/TaskDetail.fields.test.tsx`; modify `ui/src/views/Settings.test.tsx`, `ui/src/components/AgentWorkPanel.test.tsx` and `ui/src/components/ProposalCard.test.tsx`; create `ui/src/components/QuickAdd.test.tsx`

**Interfaces:**
- Consumes: Task 8's commands and Task 4's proposal field names.

- [ ] **Step 1: Write the failing tests**
  - **Branch field:**
    - With the branch empty and the owner set, the placeholder is the generated preview. The UI needs the same slug rules, so add `ui/src/branch.ts` mirroring `generate` with tests for the same three examples as Task 2.
    - When locked, the field is read-only with "In use by the workspace".
    - A save error shows inline.
  - **Out of scope** renders under Notes and saves.
  - **Settings:** typing `mbarrionuevo` shows `mbarrionuevo/PDS-1_fix-login-error`; an invalid owner shows an error and disables Save.
  - **AgentWorkPanel** shows the workspace branch.
  - **ProposalCard** labels the new fields.
  - **QuickAdd:** after adding, with `similar_tasks` mocked to return #27, it shows "Similar: #27 Fix login on Safari", and clicking it opens #27. When the list is empty there's no line.
  - **Row note** shows `PDS-1` before the project.

- [ ] **Step 2: Run them to make sure they fail.** Run: `cd ui && pnpm vitest run`.
- [ ] **Step 3: Implement.** Use the uncontrolled-input pattern for the new text fields, as for date fields; see the macOS gotchas in the design doc. Add no web fonts.
- [ ] **Step 4: Run the tests and make sure they pass.** Run: `pnpm vitest run && pnpm tsc --noEmit`. Expected: all green, tsc clean.
- [ ] **Step 5: Commit** with `feat(ui): ticket, branch, out of scope, branch prefix, similar tasks`.

---

### Task 10: README and verification

**Files:**
- Modify: `README.md` (feature notes; "Try it" steps 26-30; a note for edited starters to replace "create a new branch here for your work" by hand)

- [ ] **Step 1: Write the steps.**
  - **26.** Set the branch prefix; create a task with ticket PDS-1 and see the generated branch.
  - **27.** Have an agent create a task similar to an open one: it's refused with candidates, then created with `checked_duplicates`.
  - **28.** Hand off a London task and check `git -C <worktree> branch --show-current` and that the London checkout is untouched.
  - **29.** Create a branch by hand with the task's name and hand off: it's refused.
  - **30.** Quick add something similar: the "Similar" note appears.
- [ ] **Step 2: Run the full verification.** Run: `CARGO_INCREMENTAL=0 cargo test --workspace && cd ui && pnpm vitest run && pnpm tsc --noEmit`. Expected: all pass, 0 warnings. Record the counts in the commit message.
- [ ] **Step 3: Commit** with `docs: README for agent task fields; try-it steps 26-30`.
