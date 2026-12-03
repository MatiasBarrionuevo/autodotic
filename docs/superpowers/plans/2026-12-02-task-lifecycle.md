# Task Lifecycle Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every task gets separate ready and done checks, plus blockers (tasks or GitHub PRs), an `awaiting_review` status with a PR link and a review toggle, and a `gh` poller. A merged PR closes the task.

**Architecture:**
- **Data.** Migration 008 adds a `role` to `checks`, plus three tables: `task_blockers`, `pull_requests` and a `lifecycle_notices` queue.
- **Service.** `dotic-core` gains a `lifecycle` service module that handles blockers, review and PR transitions. Its status-change hook is called from every path that changes `status`, in the same transaction.
- **Polling.** A `prs` module parses PR references and runs `gh` behind a `Gh` trait, mirroring the `Git` trait in `workspace.rs`. The scheduler polls due PRs on its tick and drains `lifecycle_notices` into one batch.
- **Front ends.** MCP, Tauri commands and the React views expose all of this.

**Tech Stack:** Rust (rusqlite + rusqlite_migration, tokio, rmcp 3.12, async-trait), Tauri 2, React/TS + vitest.

**Spec:** `docs/superpowers/specs/2026-12-02-task-lifecycle-design.md` (approved 2026-12-02, commit 59fecee). Read it first; `§` refs point there.

**Where to build and test:**
- Use the cloud clone (Linux). For src-tauri, install `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev`.
- Bring commits back to the Mac with a git bundle in `Claude outputs/`.
- Core tests: `cargo test -p dotic-core`.
- UI tests: `cd ui && pnpm vitest run` and `pnpm tsc --noEmit`.
- Don't commit the temporary `minimumReleaseAgeExclude` lines in `pnpm-workspace.yaml`.

## Global Constraints

- **Migration** is `008_task_lifecycle.sql`, appended in `store/mod.rs::migrations()`. It rebuilds `checks` keeping ids, the same way 007 rebuilt `launchers`.
- **Existing check definitions must hash identically** after this change. `def_hash` output for every pre-existing `CheckDef` JSON is unchanged.
- **`role` is a column on `checks`, not a field of `CheckDef`.**
- **Agents never loosen.** Agents may add blockers, turn review on, and set `pr_url` while it's empty.
  - Removing a blocker, turning review off, or replacing/clearing a set `pr_url` is an edit proposal on human-only tasks.
  - The same on agent-ok tasks is refused with `Forbidden("ask the human in a comment")`.
- **`gh` runs through the same `$SHELL -lc` lookup** as `checks::runner::shell()`, with positional args: `$SHELL -lc 'gh "$@"' gh pr view <url> --json state,isDraft,mergedAt`. Timeout **30 s**. At most one `gh` process runs at a time.
- **PR poll interval:** setting `pr_poll_minutes`, default **60**, valid **5..=1440**.
- **Canonical PR URL:** `https://github.com/<owner>/<repo>/pull/<n>`, with owner and repo lowercased.
- **Short PR form in copy:** `<owner>/<repo>#<n>`.
- **Notification copy (exact).** `{s}` = short PR form, `{status}` = STATUS_LABEL lowercased:
  - `"#{id} is unblocked"`
  - `"#{id}'s blocker #{b} was cancelled"`
  - `"#{id}'s blocker PR {s} was closed without merging"`
  - `"#{id} is ready for your review"`
  - `"#{id} done (PR merged)"`
  - `"#{id}'s PR was closed without merging; back to Open"`
  - `"#{id}'s PR was closed without merging"`
  - `"#{id}'s PR merged but the task is still {status}"`
  - `"Can't check PR {s}: {first stderr line}"`
  - `"#{id} done (check matched)"`
- **Error and refusal copy (exact):**
  - Delete refusal: `"#{id} blocks #{a}, #{b}; remove it from their blockers or cancel it instead"`
  - Cycle: `"that would make a cycle: #{a} → #{b} → … → #{a}"`
  - Self-block: `"a task can't block itself"`
  - Blocked claim: `"blocked by #{a}, PR {s}"` (blockers in insertion order)
  - Command-less ready check with no blockers: `"nothing to wait for, use Hand off now"`
  - `complete_task` into review, with a PR: `"Moved to Awaiting review (PR linked); the human or the PR merge will close it."`
  - `complete_task` into review, without a PR: `"Moved to Awaiting review; the human will close it."`
  - Launcher warning: `"This launcher can merge PRs; a merge closes tasks that need your review."`
- **Activity actions:** `blocker_added`, `blocker_removed`, `blocker_cleared` (actor system), `pr_merged`, `pr_closed`, `check_completed`, `review_requested`.
- **Lifecycle notifications** form one batch per tick. More than 3 become one summary: title `"AuTo-DoTic"`, body `"{n} task updates"`. Hand-off notifications stay individual.

## Review Focus

1. **`gh` missing, not logged in, or offline** when a PR merges. No task changes status, Matias gets one notification for the whole failure streak, and the next successful poll applies the merge. → Task 6 `gh_error_never_changes_status_and_notifies_once`, `success_after_error_applies_merge`.
2. **Task enters review when its PR is already merged** (merged mid-run, or an already-merged PR was linked). It goes to done at once instead of waiting forever. → Task 5 `entering_review_with_merged_pr_completes`.
3. **Upgrade with an armed check-triggered hand-off.** After migration it has role ready, the same hash, stays approved, and still fires on match. → Task 1 `migration_roles_and_hashes`, Task 4 `migrated_ready_check_still_hands_off`.
4. **The same PR written different ways** (`…/pull/12/files`, `?x=1`, `http://`, `Owner/Repo#12`, trailing slash). They are one blocker and one poll row, never two. → Task 2 `canonicalizes_variants`, Task 3 `duplicate_pr_blocker_is_noop`.
5. **A blocker cancelled or deleted while its dependent waits.** The dependent stays blocked with one notice, and deleting is refused. → Task 3 `cancelled_blocker_keeps_blocked_and_notifies_once`, `delete_refused_while_blocking`.

---

### Task 1: Migration 008, model, store

**Files:**
- Create: `crates/dotic-core/migrations/008_task_lifecycle.sql`
- Create: `crates/dotic-core/src/lifecycle.rs` (types only), `crates/dotic-core/src/store/lifecycle.rs`
- Modify:
  - `src/store/mod.rs` (register the migration and module)
  - `src/model.rs` (`Status::AwaitingReview`, Task fields)
  - `src/checks/model.rs` (`CheckRole`, `Check.role`, `NotifyMode::OnMatchComplete`)
  - `src/store/checks.rs`, `src/store/tasks.rs`, `src/store/projects.rs`, `src/projects.rs`, `src/lib.rs`
- Test: `crates/dotic-core/tests/migration_008.rs`, `crates/dotic-core/tests/store_lifecycle.rs`

**Interfaces:**
- Produces, model:
  - `Status::AwaitingReview` (serde `awaiting_review`)
  - `Task { pr_url: Option<String>, review_required: bool }`
  - `Project { review_agent_work: bool }`
- Produces, `checks::model`:
  - `pub enum CheckRole { Ready, Done }` (serde snake_case, JsonSchema)
  - `Check { role: CheckRole }`
  - `NotifyMode::OnMatchComplete`
  - `CheckDef.command` stays `Option<String>`
  - `CheckDef.schedule` becomes `Option<Schedule>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`
- Produces, `lifecycle.rs`:
  - `pub enum BlockerKind { Task, Pr }`
  - `pub struct Blocker { id, task_id, kind: BlockerKind, blocker_task_id: Option<i64>, pr_url: Option<String>, added_by: Actor, added_at }`
  - `pub enum PrState { Unknown, Open, Merged, Closed }`
  - `pub struct PullRequest { pr_url: String, state: PrState, is_draft: Option<bool>, merged_at: Option<DateTime<Utc>>, last_checked_at: Option<DateTime<Utc>>, last_error: Option<String>, error_notified: bool }`
  - `pub struct LifecycleNotice { id, task_id: i64, body: String, created_at }`
- Produces, store (`store::checks`):
  - `get_check_for_task(tx, task_id, role: CheckRole) -> Result<Option<Check>>` (replaces the one-arg form; update callers to pass the role they mean)
  - `get_checks_for_task(tx, task_id) -> Result<Vec<Check>>`
- Produces, store (`store::lifecycle`):
  - `insert_blocker(tx,&Blocker)->Result<i64>`
  - `delete_blocker(tx,id)`
  - `list_blockers(tx, task_id)->Result<Vec<Blocker>>`
  - `tasks_blocked_by_task(tx, blocker_task_id)->Result<Vec<i64>>`
  - `tasks_blocked_by_pr(tx,&str)->Result<Vec<i64>>`
  - `upsert_pr(tx,&PullRequest)`
  - `get_pr(tx,&str)->Result<Option<PullRequest>>`
  - `ensure_pr(tx,&str)` (inserts an `Unknown` row if missing)
  - `push_notice(tx, task_id, body, now)`
  - `take_notices(tx)->Result<Vec<LifecycleNotice>>` (deletes what it returns)

**Schema:**
- `checks`:
  - rebuild with `role TEXT NOT NULL` and `CREATE UNIQUE INDEX idx_checks_task_role ON checks(task_id, role)`
  - set `role='ready'` where `json_extract(def,'$.notify_mode')='on_match_handoff'`, otherwise `'done'`
- `tasks`: add `pr_url TEXT`, `review_required INTEGER NOT NULL DEFAULT 0`
- `projects`: add `review_agent_work INTEGER NOT NULL DEFAULT 0`, then `UPDATE … SET review_agent_work=1 WHERE repo_path IS NOT NULL`
- `task_blockers` and `pull_requests`: as in spec §7.1
- `lifecycle_notices(id INTEGER PK, task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, body TEXT NOT NULL, created_at TEXT NOT NULL)`
- The spec's `unblocked_notified` column is not needed: notices are pushed on the transition (Task 3).

- [ ] **Step 1: Write failing tests**
  - `migration_008.rs::migration_roles_and_hashes`:
    - build a DB at 007 with one `on_match_handoff` check and one `on_match` check, both approved
    - migrate
    - assert roles are `Ready`/`Done`, ids are unchanged, `approved_hash == current_hash()` for both, and `is_runnable()` for both
  - `migration_008.rs::project_review_backfill`: a project with a repo gets `review_agent_work == true`; one without gets `false`.
  - `store_lifecycle.rs::schedule_none_roundtrips_and_old_defs_hash_same`:
    - a `CheckDef` JSON with `schedule` present hashes the same as before. Paste a literal hash computed on c62f6f9 as the expected value.
    - a def with `schedule: None` omits the key.
  - `store_lifecycle.rs::blockers_and_prs_roundtrip`
  - `store_lifecycle.rs::notices_take_deletes`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test migration_008 --test store_lifecycle`. Expected: compile failure / FAIL.
- [ ] **Step 3:** Write the migration, types and store fns. Every existing reader of `def.schedule` treats `None` as "no schedule": `next_run` returns `None`.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: all pass. Existing tests are updated only where they call `get_check_for_task`.
- [ ] **Step 5:** Commit `feat(core): migration 008 — check roles, blockers, PRs, notices`.

### Task 2: PR references and the `gh` adapter

**Files:**
- Create: `crates/dotic-core/src/prs.rs`
- Modify: `src/lib.rs`
- Test: `crates/dotic-core/tests/prs.rs`

**Interfaces:**
- Produces:
  - `pub fn canonical_pr(input: &str, origin: Option<&str>) -> Result<String>`
    - accepts the full URL (http or https; ignores trailing path, query and fragment), `owner/repo#n`, and bare `#n`/`n` only when `origin` is a GitHub remote
    - `origin` forms: `https://github.com/o/r(.git)` and `git@github.com:o/r(.git)`
    - otherwise returns `Error::Invalid("not a GitHub PR: …")`
  - `pub fn short_pr(url: &str) -> String` → `o/r#n`
  - `pub enum BlockerRef { Task(i64), Pr(String) }`
  - `pub fn parse_blocker_ref(input: &str) -> Result<BlockerRef>`: `#30`/`30` → Task; any PR form except bare numbers → Pr, canonicalised with `origin=None`
  - `#[async_trait] pub trait Gh: Send + Sync { async fn pr_view(&self, url: &str) -> std::result::Result<GhPr, String>; }`
  - `pub struct GhPr { state: PrState, is_draft: bool, merged_at: Option<DateTime<Utc>> }`
  - `pub struct ShellGh;`: the real one. `Err` carries the first non-empty stderr line, or `"timed out"`.
  - `pub struct FakeGh` (`#[cfg(any(test, feature = "test-util"))]`, the same gating as the existing fakes): per-URL scripted results and a call log.
  - `pub fn can_merge_prs(command: &str) -> bool`: true if `--dangerously-skip-permissions` is present, an unscoped `Bash` is in `--allowedTools`, or any `Bash(gh…)` grant other than `gh pr create`/`gh pr view`/`gh pr list`/`gh pr diff`.

- [ ] **Step 1: Write failing tests** in `tests/prs.rs`:
  - `canonicalizes_variants`: these all equal `https://github.com/o/r/pull/12`:
    - `https://github.com/O/R/pull/12/files?x=1#y`
    - `http://github.com/o/r/pull/12/`
    - `O/r#12`
    - `#12` with origin `git@github.com:o/R.git`
  - `bare_number_needs_github_origin`: `#12` with `None` → Err, and with a gitlab origin → Err.
  - `rejects_non_github`
  - `parse_blocker_ref_bare_number_is_task`: `"#30"` → `Task(30)`, `"o/r#30"` → `Pr(..)`
  - `short_form`
  - `can_merge_prs_cases`:
    - false for the 007 `code` starter command (paste it)
    - true for the 005 `git + gh` seed (`Bash(gh:*)`), for `Bash(gh pr merge:*)`, for a bare `Bash`, and for `--dangerously-skip-permissions`
  - `shell_gh_parses_json`: with a fake `gh` script on PATH printing `{"state":"MERGED","isDraft":false,"mergedAt":"2026-12-01T10:00:00Z"}` → `Merged`. Unix only; same technique as the existing runner tests.
- [ ] **Step 2:** Run `cargo test -p dotic-core --test prs`. Expected: FAIL.
- [ ] **Step 3:** Implement. Map the `gh` state `OPEN`/`MERGED`/`CLOSED` to `PrState`; anything else is `Err`.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): PR references and gh adapter`.

### Task 3: Blockers service

**Files:**
- Create: `crates/dotic-core/src/service/lifecycle.rs`
- Modify:
  - `src/service.rs` (call the hook from `apply_patch`'s status path, `finish`, `delete_task`, `claim_task`)
  - `src/perms.rs` (`Action::AddBlocker`, `Action::RemoveBlocker`)
  - `src/proposals.rs` (`ProposalField::BlockersRemoved`, value = JSON array of canonical refs `"#30"` / PR URL)
  - `src/service/proposals.rs`
- Test: `crates/dotic-core/tests/service_blockers.rs`

**Interfaces:**
- Consumes: Task 1 store, Task 2 `BlockerRef`.
- Produces (on `Service`):
  - `add_blockers(&self, actor, task_id, refs: Vec<BlockerRef>) -> Result<Task>`
  - `remove_blockers(&self, actor, task_id, refs: Vec<BlockerRef>) -> Result<EditOutcome>` (`Applied` or `Proposed`)
  - `blocker_views(&self, actor, task_id) -> Result<Vec<BlockerView>>`
- Produces (crate):
  - `pub struct BlockerView { blocker: Blocker, label: String /* "#30" or short PR */, state: String /* task status or PR state */, cleared: bool }`
  - `pub(crate) fn is_blocked(tx, task_id) -> Result<bool>`
  - `pub(crate) fn on_status_change(tx, before: &Task, after: &Task, now) -> Result<()>`
- `TaskDetail` gains `blockers: Vec<BlockerView>` and `blocked: bool`.

**Rules (spec §8.1):**
- **Clearing.** A task blocker clears on `Done`; a PR blocker clears on `Merged`.
- **`on_status_change`:**
  - When `after.status == Done`, for each dependent: write `blocker_cleared`, and if the dependent is now unblocked, non-terminal and has no armed hand-off (`handoff.state == Scheduled` or an approved ready check with `on_match_handoff`), push `"#{id} is unblocked"`.
  - When `after.status == Cancelled`, push `"#{dep}'s blocker #{id} was cancelled"` for each non-terminal dependent.
- **Adding** a PR blocker calls `ensure_pr`.
- **Cycle detection** is a DFS over task blockers. Adding an existing ref is a no-op.
- **`claim_task`** on a blocked task → `Forbidden` with the blocked-claim copy.
- **`delete_task`** of a task that blocks any non-terminal task → `Forbidden` with the delete-refusal copy.

- [ ] **Step 1: Write failing tests** in `service_blockers.rs`:
  - `agent_adds_blocker_directly`
  - `self_block_refused`
  - `cycle_refused_with_path`
  - `duplicate_pr_blocker_is_noop`
  - `agent_remove_on_human_only_is_proposal_and_approve_removes`
  - `agent_remove_on_agent_ok_forbidden`
  - `human_removes_directly`
  - `done_blocker_unblocks_and_notices_once`
  - `cancelled_blocker_keeps_blocked_and_notifies_once`
  - `delete_refused_while_blocking` (allowed once the dependent is done)
  - `blocked_claim_refused_with_labels`
  - `no_unblocked_notice_when_handoff_armed`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test service_blockers`. Expected: FAIL.
- [ ] **Step 3:** Implement. Proposal staleness for `BlockersRemoved`: stale only if one of the refs is no longer a blocker.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): task and PR blockers`.

### Task 4: Ready and done checks

**Files:**
- Modify:
  - `src/checks/schedule.rs` (validation)
  - `src/service.rs` (`set_check`, `put_check`, `create_task_with_check`, `due_checks`, `begin_check_run`, `record_run`, `TaskDetail.checks`)
  - `src/service/handoff.rs` (`hand_off_on_match`, `due_handoffs`, new `fire_ready_on_unblock`)
  - `src/scheduler.rs` (`run_check` handles `OnMatchComplete`; tick calls `fire_ready_on_unblock`)
  - `src/checks/alert.rs`
- Test: `crates/dotic-core/tests/service_check_roles.rs`, additions to `tests/scheduler_handoff.rs`

**Interfaces:**
- Changed:
  - `Service::set_check(&self, actor, task_id, role: CheckRole, def) -> Result<Check>`
  - `create_task_with_check(.., check: Option<(CheckRole, CheckDef)>)`
  - `TaskDetail.check` → `TaskDetail.checks: TaskChecks { ready: Option<Check>, done: Option<Check> }`
- Produces:
  - `Service::fire_ready_on_unblock(&self) -> Result<Vec<HandoffTicket>>`: for every approved, unstopped, command-less ready check whose task is unblocked and non-terminal, fire the hand-off exactly like `hand_off_on_match`
  - `Service::complete_on_match(&self, check_id, ran_hash: &str) -> Result<Option<Task>>`: sets Done (actor System, action `check_completed`), calls `on_status_change`, pushes `"#{id} done (check matched)"`

**Validation (`validate(def, role)`):**
- `OnMatchComplete` → role must be `Done` and `command` must be `Some`.
- `OnMatchHandoff` → role must be `Ready`.
- Command-less `OnMatchHandoff`: `schedule` is ignored (stored as given), and the task must have ≥1 blocker when it's set or approved (error copy above).
- Command-less in any other case keeps today's rules and requires `schedule`.

**Gating:**
- `due_checks` skips ready checks whose task `is_blocked`.
- `due_handoffs` (time hand-offs) skips blocked tasks; they fire on a later tick once unblocked.
- `hand_off` by a human ignores blockers.

- [ ] **Step 1: Write failing tests:**
  - `on_match_complete_requires_done_role_and_command`
  - `handoff_mode_requires_ready_role`
  - `commandless_ready_needs_blocker`
  - `ready_and_done_coexist_and_replace_per_role`
  - `agent_propose_replaces_only_its_role`
  - `blocked_task_ready_check_not_due`
  - `done_check_runs_while_blocked`
  - `done_check_completes_task_with_notice`
  - `scheduler_handoff.rs::commandless_ready_fires_when_last_blocker_done`
  - `scheduler_handoff.rs::time_handoff_waits_while_blocked`
  - `scheduler_handoff.rs::migrated_ready_check_still_hands_off`
  - `human_hand_off_now_ignores_blockers`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test service_check_roles --test scheduler_handoff`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): ready and done check roles`.

### Task 5: Awaiting review, PR link, review toggle

**Files:**
- Modify:
  - `src/service.rs` (`NewTask.review_required: Option<bool>`, `TaskPatch.pr_url: Option<Option<String>>`, `TaskPatch.review_required: Option<bool>`, `finish`, `claim_task`, `insert_new_task`)
  - `src/service/lifecycle.rs` (`enter_review`, `settle_review`)
  - `src/perms.rs` (`EditField::PrUrl`, `EditField::ReviewRequired`)
  - `src/proposals.rs` (`ProposalField::PrUrl`, `ProposalField::ReviewRequired`; `Status` proposals accept `awaiting_review`)
  - `src/service/handoff.rs` (`finish_launch`)
  - `src/service/projects.rs` and `ProjectInput.review_agent_work`
- Test: `crates/dotic-core/tests/service_review.rs`

**Interfaces:**
- Produces:
  - `pub enum CompleteOutcome { Done(Task), AwaitingReview(Task), Proposed(..existing EditOutcome::Proposed..) }`, returned by a new `Service::complete_or_review(&self, actor, id) -> Result<CompleteOutcome>`. MCP `complete_task` uses it (Task 8).
  - `pub(crate) fn settle_review(tx, task: &mut Task, now) -> Result<()>`:
    - if `status == AwaitingReview` and the cached PR is `Merged` → Done (`pr_merged`)
    - if the cached PR is `Closed` → Open (`pr_closed`) plus the closed→open notice
- Consumes: `on_status_change` from Task 3.

**Rules (spec §8.4, §8.6):**
- **Agent `complete_task` on an agent-ok task** goes to `AwaitingReview` when `review_required || pr_url.is_some()`, otherwise to `Done`. On a human-only task it's unchanged (a proposal).
- **Entering `AwaitingReview`, any path:**
  - clear the claim
  - log `review_requested`
  - if `pr_url` is set: `ensure_pr`, then `settle_review`
  - if there's no PR: push `"#{id} is ready for your review"`
- **Claims** are refused while in AwaitingReview.
- **Agent `update_task` status:**
  - `awaiting_review` is allowed on agent-ok tasks
  - leaving AwaitingReview to `open` is allowed on agent-ok tasks
  - any other status out of AwaitingReview is `Forbidden` for agents
- **`pr_url`:**
  - stored canonical (`canonical_pr` with the project repo's origin from `git remote get-url origin`, via the existing `Git` trait; `None` if no repo)
  - agents may set it from `None`
  - an agent replacing or clearing it follows the loosen rule
- **`review_required`:**
  - an agent setting it `true` applies directly; `false` follows the loosen rule
  - the default at create = the project's `review_agent_work` (`false` with no project)
- **`finish_launch`:** a task in `Done` **or** `AwaitingReview` → `LaunchOutcome::Completed`.

- [ ] **Step 1: Write failing tests:**
  - `agent_complete_with_review_goes_awaiting`
  - `agent_complete_with_pr_goes_awaiting_even_if_toggle_off`
  - `agent_complete_plain_goes_done`
  - `entering_review_with_merged_pr_completes`
  - `entering_review_with_closed_pr_reopens_and_notices`
  - `review_without_pr_notices_once`
  - `claim_refused_in_review`
  - `agent_cannot_mark_review_done`
  - `agent_can_send_review_back_to_open_on_agent_ok`
  - `agent_sets_empty_pr_url`
  - `agent_replace_pr_url_proposal_or_forbidden`
  - `agent_review_off_proposal_or_forbidden`
  - `review_default_from_project`
  - `launch_completed_when_awaiting_review`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test service_review`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): awaiting review, PR link, review toggle`.

### Task 6: PR polling

**Files:**
- Modify: `src/service/lifecycle.rs`, `src/scheduler.rs`
- Test: `crates/dotic-core/tests/scheduler_prs.rs`

**Interfaces:**
- Consumes: `Gh`/`FakeGh` (Task 2), `settle_review` (Task 5), `on_status_change` (Task 3).
- Produces:
  - `Service::prs_due(&self, interval: Duration) -> Result<Vec<String>>`: canonical URLs that are referenced (a `pr_url` on a non-terminal task, or an uncleared PR blocker on a non-terminal task), not `Merged`/`Closed`, and either never checked or checked ≥ `interval` ago. Oldest first.
  - `Service::apply_pr_result(&self, url: &str, result: std::result::Result<GhPr, String>) -> Result<()>`:
    - **Ok:** store the state, clear the error, reset `error_notified`.
    - **Merged:** for each task with this `pr_url`:
      - AwaitingReview → Done (`pr_merged`, notice)
      - Open/InProgress → push the merged-but-still notice
      - for each blocker: `blocker_cleared`, and the unblocked notice via Task 3's logic
    - **Closed:** AwaitingReview tasks → Open with the notice; other tasks with that `pr_url` → the closed-only notice; PR blockers → the abandoned notice.
    - **Err:** set `last_error`, and if `!error_notified`, push the `"Can't check PR …"` notice once per referencing task (dedupe to one notice per URL; attach it to the first task) and set `error_notified`. Status never changes.
  - `Service::check_pr_now(&self, actor: &Actor, url: &str) -> Result<()>`: human only; marks the PR for the next poll by clearing `last_checked_at`, and re-opens `Closed` for one check.
  - `Scheduler::with_gh(self, gh: Arc<dyn Gh>, interval_minutes: Arc<dyn Fn() -> u64 + Send + Sync>) -> Self`
  - The tick polls at most one PR per tick, sequentially (`gh` processes never overlap). It runs `prs_due`, then `pr_view`, then `apply_pr_result`.

- [ ] **Step 1: Write failing tests** with `FakeGh` and the test clock:
  - `polls_only_referenced_prs`
  - `respects_interval`
  - `merged_completes_review_task_and_clears_blockers`
  - `merged_while_in_progress_only_notices`
  - `closed_reopens_review_task`
  - `closed_pr_blocker_stays_blocked_with_notice`
  - `stops_polling_after_terminal_state`
  - `check_now_repolls_closed`
  - `gh_error_never_changes_status_and_notifies_once`
  - `success_after_error_applies_merge`
  - `one_gh_at_a_time`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test scheduler_prs`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): poll GitHub PRs via gh`.

### Task 7: Lifecycle notification batch

**Files:**
- Modify: `src/service/lifecycle.rs` (`take_lifecycle_notices`), `src/scheduler.rs` (drain each tick)
- Test: `crates/dotic-core/tests/scheduler_lifecycle_notify.rs`

**Interfaces:**
- Produces: `Service::take_lifecycle_notices(&self) -> Result<Vec<(Task, String)>>`
- The tick turns each notice into `Notification { title: task.title, body, task_id }`. If there are more than 3, it sends one summary (Global Constraints), using the same summary path as due/approval batches.

- [ ] **Step 1:** Write failing tests `three_notices_sent_individually` and `four_notices_become_summary`.
- [ ] **Step 2:** Run `cargo test -p dotic-core --test scheduler_lifecycle_notify`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): lifecycle notifications`.

### Task 8: MCP and starters

**Files:**
- Modify: `src/mcp/tools.rs`, `src/mcp/mod.rs`
- Create: `crates/dotic-core/migrations/009_lifecycle_starters.sql`. A separate migration so 008 stays schema-only.
- Test: additions to `crates/dotic-core/tests/mcp.rs`, plus `crates/dotic-core/tests/migration_009.rs`

**Interfaces (spec §10):**
- `create_task` / `update_task` args:
  - `blocked_by_add: Option<Vec<String>>`
  - `blocked_by_remove: Option<Vec<String>>` (update only)
  - `pr_url: Option<Option<String>>` (via the existing `double_option`)
  - `review_required: Option<bool>`
  - `status` accepts `awaiting_review`
  - the inline check takes `role: Option<CheckRole>`
  - Refs are parsed with `parse_blocker_ref`; `pr_url` goes through Task 5's canonicalisation.
- `propose_check` args:
  - `role: Option<CheckRole>`; the default is `Ready` iff `notify_mode == on_match_handoff`, else `Done`
  - `notify_mode` accepts `on_match_complete`
  - `schedule` is optional
- `complete_task` uses `complete_or_review` and returns the exact review copy.
- `get_task` output:
  - adds `blocked`, `blockers: [{kind, ref, state, cleared}]`, `pr: {url, state, is_draft, last_checked_at, last_error} | null`, `review_required`
  - `checks: {ready, done}`
  - **drops `check`** (my call: agents read the JSON as text, and a stale `check` would mislead)
- `list_tasks`: the status filter accepts `awaiting_review`; there's a new `blocked: Option<bool>`.
- `list_projects`: adds `review_agent_work`.
- **Migration 009:** in the **pristine** 007 starters (the same pristine test as 007: unchanged command, disabled, not default), replace `then comment the PR link on the task and complete the task` with `then set the task's pr_url with update_task and complete the task`. Log the prior row to activity, as 007 does.

- [ ] **Step 1: Write failing tests:**
  - `mcp.rs::create_with_blockers_and_pr`
  - `mcp.rs::update_remove_blocker_on_human_only_reports_pending`
  - `mcp.rs::complete_into_review_copy`
  - `mcp.rs::propose_check_role_default`
  - `mcp.rs::get_task_shows_lifecycle_fields`
  - `mcp.rs::list_tasks_blocked_filter`
  - `mcp.rs::unknown_args_still_rejected`
  - `migration_009.rs::pristine_starters_updated_edited_left_alone`
- [ ] **Step 2:** Run `cargo test -p dotic-core --test mcp --test migration_009`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p dotic-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(mcp): lifecycle fields and tools`.

### Task 9: Tauri commands, settings, UI API

**Files:**
- Modify:
  - `src-tauri/src/settings.rs` (`pr_poll_minutes: u64`, default 60, `validate` enforces 5..=1440, `#[serde(default)]` so old settings files load)
  - `src-tauri/src/commands.rs`, `src-tauri/src/main.rs`, `src-tauri/src/startup.rs` (`Scheduler::with_gh(Arc::new(ShellGh), …)` reading the live setting)
  - `ui/src/types.ts`, `ui/src/api.ts`, `ui/src/fixtures.ts`
- Test: `src-tauri/src/settings.rs` unit tests; `cargo build -p auto-dotic` (or the bin's name)

**Interfaces:**
- New commands:
  - `add_blockers(task_id, refs: Vec<String>)`
  - `remove_blockers(task_id, refs: Vec<String>)`
  - `check_pr_now(url)`
  - `set_check(task_id, role, def)` (role added)
- Existing commands gain fields: `update_task` takes `pr_url` and `review_required`; `TaskDetail` carries `blockers`, `blocked`, `pr`, `checks`.
- `types.ts`:
  - `Status` adds `"awaiting_review"`
  - `NotifyMode` adds `"on_match_complete"`
  - `CheckRole = "ready" | "done"`
  - `Blocker`, `PrInfo`, `TaskDetail.checks`, `Task.pr_url`, `Task.review_required`
  - `Project.review_agent_work`, `Settings.pr_poll_minutes`
  - `Launcher.can_merge_prs: boolean` (computed in the command with `prs::can_merge_prs`)

- [ ] **Step 1:** Write failing tests `settings_pr_poll_default_60_and_bounds` and `old_settings_file_loads`.
- [ ] **Step 2:** Run `cargo test -p auto-dotic settings`. Expected: FAIL.
- [ ] **Step 3:** Implement. Update `fixtures.ts` so the existing UI tests compile.
- [ ] **Step 4:** Run `cargo test -p auto-dotic`, `cargo build` (0 warnings), and `cd ui && pnpm tsc --noEmit && pnpm vitest run`. Expected: all pass.
- [ ] **Step 5:** Commit `feat(app): lifecycle commands and PR poll setting`.

### Task 10: UI — status, Review view, PR field, review toggle

**Files:**
- Modify:
  - `ui/src/status.ts` (`awaiting_review: "Awaiting review"`)
  - `ui/src/App.tsx` (rail tab **Review** between In progress and Agent-ok, hint `"Waiting on you or on a PR merge"`; Open view includes awaiting_review)
  - `ui/src/views/TaskList.tsx` (row notes)
  - `ui/src/views/TaskDetail.tsx` (PR field, review toggle)
  - `ui/src/views/Settings.tsx` (`"Check GitHub PRs every [n] minutes"`)
  - `ui/src/views/Projects.tsx` / `components/ProjectEditor.tsx` (`"Review agent work by default"`)
  - `components/LauncherSettings.tsx` (warning copy when `can_merge_prs`)
  - `styles.css`
- Test: `ui/src/App.test.tsx`, `ui/src/views/Settings.test.tsx`, `ui/src/views/Projects.test.tsx`, `ui/src/components/LauncherSettings.test.tsx`

**Row notes (spec §11):**
- violet `"Blocked by #30, PR o/r#2173"` when `blocked`
- amber `"Ready for your review"` when awaiting_review with no PR
- neutral `"PR o/r#2173 · open"` / `"· draft"` / `"· merged"` when a PR is linked
- `"PR check failing"` when `pr.last_error`

**Detail:**
- The PR field shows a state chip, `"checked N min ago"`, and a **Check now** button (`checkPrNow`).
- **"Review before done"** is a checkbox beside "Who can work on it".
- The status control offers Awaiting review.

- [ ] **Step 1: Write failing tests:**
  - `review_tab_counts_awaiting`
  - `open_view_includes_awaiting_review`
  - `row_note_blocked` / `row_note_ready_for_review_amber` / `row_note_pr_state`
  - `pr_field_check_now_calls_api`
  - `review_toggle_saves`
  - `settings_pr_poll_bounds`
  - `project_review_default_saves`
  - `launcher_merge_warning_shown`
- [ ] **Step 2:** Run `cd ui && pnpm vitest run`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `pnpm vitest run && pnpm tsc --noEmit`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(ui): awaiting review, PR field, review toggle`.

### Task 11: UI — Ready when / Done when, blockers, When ready, Approvals

**Files:**
- Create: `ui/src/components/BlockersEditor.tsx`
- Modify:
  - `ui/src/views/TaskDetail.tsx` (two panels: **Ready when** = BlockersEditor + CheckEditor(role ready); **Done when** = CheckEditor(role done))
  - `components/CheckEditor.tsx` (prop `role`; done offers `"Complete the task"` for `on_match_complete`; ready offers hand-off; command optional only for ready + hand-off)
  - `components/CheckDetails.tsx`
  - `components/HandoffPanel.tsx` (a **When ready** row: creates/edits a ready check with a launcher; status line `"Waiting on #30 (in progress), PR o/r#2173 (open, checked 12 min ago)"`; disabled with `"nothing to wait for, use Hand off now"` when there are no blockers and no ready command)
  - `views/Approvals.tsx` and `components/ProposalCard.tsx` (labels `"Remove blocker #30"`, `"PR → o/r#2173"`, `"Turn off review"`; check approvals show `Ready check`/`Done check`)
  - Hand off now on a blocked task: a ConfirmButton naming the blockers.
- Test: `BlockersEditor.test.tsx` (new), `CheckEditor.test.tsx`, `HandoffPanel.test.tsx`, `Approvals.test.tsx`

**BlockersEditor:**
- An input accepting `#id`, or any PR form. A number-only entry shows matching tasks from `search.ts`'s matcher to pick from. A bare number with no pick = a task id.
- A list of blockers with label, state, cleared ✓ and remove ×.

- [ ] **Step 1: Write failing tests:**
  - `blockers_add_task_via_search`
  - `blockers_add_pr`
  - `blockers_remove`
  - `check_editor_done_offers_complete`
  - `check_editor_ready_commandless_handoff`
  - `when_ready_creates_ready_check`
  - `when_ready_disabled_without_blockers`
  - `hand_off_now_blocked_confirms`
  - `approvals_lifecycle_labels`
- [ ] **Step 2:** Run `cd ui && pnpm vitest run`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `pnpm vitest run && pnpm tsc --noEmit`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(ui): ready/done panels, blockers, when-ready hand-off`.

### Task 12: Docs and Mac verification

**Files:** `README.md` ("Try it": new steps), the `claude/auto-dotic-design.md` project doc (summary), and the roadmap doc (B → built).

- [ ] **Step 1: Add README "Try it" steps:**
  - (a) Block task B by task A. Arm "When ready". Mark A done. B hands off.
  - (b) A launch with the `code` starter ends in Awaiting review with the PR set.
  - (c) Set Settings → 5 min. Merge the PR on GitHub. Within 5 min the task is done with a notification.
  - (d) Close a PR unmerged → the task goes back to Open.
  - (e) `gh auth logout` → one "Can't check PR" notification, and the task is unchanged.
  - (f) The old `git + gh` launcher shows the merge warning.
- [ ] **Step 2:** Run the full suite in the cloud clone: `cargo test --workspace`, `cargo build` with 0 warnings, `cd ui && pnpm vitest run && pnpm tsc --noEmit`.
- [ ] **Step 3:** Commit `docs: task lifecycle try-it steps`. Bundle the branch to `Claude outputs/`.
- [ ] **Step 4:** Matias runs the steps on the Mac.
