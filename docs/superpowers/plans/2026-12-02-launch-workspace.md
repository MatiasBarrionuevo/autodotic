# Launch Workspace Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Hand-offs run in an app-managed git worktree of a human-configured project, with per-project launchers, a setup command, saved sessions (read / continue), and an Agent work panel.

**Architecture:** `dotic-core` gains `projects` and `task_workspaces` tables plus a `workspace` module that drives `git` through the login shell with positional args. `Service::hand_off` still fires inside one transaction. It now resolves the task's project, generates the session id and returns a `WorkspacePlan`. `Scheduler::launch` creates or reuses the worktree and runs setup outside the transaction before the launcher starts. A cleanup sweep on each scheduler tick removes worktrees of closed tasks. The Tauri commands and React views add a Projects rail item, an Agent work panel and a transcript overlay.

**Tech Stack:** Rust (rusqlite + rusqlite_migration, tokio, rmcp 3.12, async-trait), Tauri 2, React/TS + vitest.

**Spec:** `docs/superpowers/specs/2026-12-02-launch-workspace-design.md` (approved 2026-12-02, commit ff2222c). Read it first; section refs below (§6.x) point there.

**Where to build/test:** In the cloud clone (Linux; for src-tauri install `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev`). Bring commits back to the Mac with a git bundle in `Claude outputs/`. Core tests: `cargo test -p dotic-core`. UI tests: `cd ui && pnpm vitest run` and `pnpm tsc --noEmit`. Don't commit the temporary `minimumReleaseAgeExclude` lines in `pnpm-workspace.yaml`.

## Global Constraints

- No task text or agent-written text ever reaches a shell. Repo paths, branches, worktree paths and session ids reach `git`, `claude` and `osascript` as separate process arguments. The only exception: `{add_dirs}`, which is Matias's text, shell-quoted by `shell_quote`.
- `git` is always run as `$SHELL -lc 'git "$@"' git <args…>`. Use the same shell lookup as `checks::runner::shell()`.
- Agents can never create, edit or delete projects or launchers. The new mutating service fns refuse `Actor::Agent` and `Actor::System`, using the same `Forbidden` messages style as `set_handoff`.
- A launch whose task's project has a repo never runs anywhere but its worktree. The launcher's `working_dir` is ignored then.
- Worktree root: `<app data dir>/worktrees`. Folder: `<root>/<slug(project.name)>-<project.id>/task-<task id>`, where `slug` lowercases the name, turns runs of non-`[a-z0-9]` into `-` and trims the `-`.
- Default setup timeout: **600 s**. Git fetch timeout: **60 s**. Other git calls: **30 s**.
- Notification copy (exact):
  - `"Kept workspace for #{id}: {reason}"`
  - `"#{id} has no project repo; launcher '{name}' needs one"`
  - `"project changed since the hand-off was armed — re-arm it"`
- Seed marker for code + tests: `TEST_MARKER = "<your test command>"`. A launcher whose command contains it can't be enabled.
- Per-run MCP: token name `launch #{run_id} ({launcher name})`; config file `<app data dir>/launch-mcp/run-{run_id}.json`, mode 0600, content `{"mcpServers":{"auto-dotic":{"type":"http","url":"http://127.0.0.1:{port}/mcp","headers":{"Authorization":"Bearer {token}"}}}}`; the plaintext token exists only in memory and that file.
- Migration is `007_launch_workspace.sql`, appended in `store/mod.rs::migrations()`.

## Review Focus

1. **Worktree folder deleted by hand** (Finder, `rm -rf`). The next launch should prune and recreate it, not fail. → Task 5 `ensure_recreates_missing_worktree`.
2. **Paths with spaces, quotes or non-ASCII** in repo path, extra folders and worktree path. Each must stay one argument. → Task 3 `add_dirs_quotes_each_path`, Task 5 `worktree_in_path_with_spaces`.
3. **App quit or crash during fetch or setup.** On next start the run is interrupted, and the next launch re-runs setup because `setup_ok` is false. → Task 6 `setup_reruns_after_interrupted_setup`.
4. **Transcript still being written**: the last JSONL line is partial, or a line is malformed. Skip it, don't fail. → Task 9 `parse_skips_malformed_and_partial_lines`.
5. **Repo given as a symlink, with a trailing slash, or as a subfolder of the repo.** Saving stores the canonical top level, and auto-fill matches by canonical path. → Task 2 `autofill_matches_canonical_path`, Task 5 `repo_toplevel_canonicalises`.

---

### Task 1: Migration 007, model types, store

**Files:**
- Create: `crates/dotic-core/migrations/007_launch_workspace.sql`
- Create: `crates/dotic-core/src/projects.rs` (types only), `crates/dotic-core/src/store/projects.rs`, `crates/dotic-core/src/store/workspaces.rs`
- Modify: `crates/dotic-core/src/store/mod.rs` (register migration, modules), `src/store/launchers.rs` (new columns), `src/store/tasks.rs` (`handoff_project`), `src/launchers.rs`, `src/model.rs`, `src/lib.rs`
- Test: `crates/dotic-core/tests/store_projects.rs`, `crates/dotic-core/tests/migration_007.rs`

**Interfaces:**
- Produces (`projects.rs`):
  - `pub struct Project { id: i64, name: String, repo_path: Option<String>, base_branch: Option<String>, extra_dirs: Vec<String>, setup_command: Option<String>, setup_timeout_secs: u64, default_launcher_id: Option<i64>, created_at, updated_at }`
  - `pub struct TaskWorkspace { id, task_id, project_id: Option<i64>, repo_path: String, path: String, base_ref: String, setup_ok: bool, created_at, removed_at: Option<DateTime<Utc>>, keep_reason: Option<String> }`
  - `pub const DEFAULT_SETUP_TIMEOUT_SECS: u64 = 600;`
- Produces (field additions):
  - `Launcher { project_id: Option<i64>, needs_repo: bool }`
  - `LaunchRun { session_id: Option<String>, workspace_id: Option<i64> }`
  - `HandoffInfo { project: Option<String> }` (pinned project name. The spec says `handoff_project_id`; we store the name because tasks link to projects by name, and rename rewrites it, see Task 2)
- Produces (store fns):
  - `store::projects`:
    - `insert_project(tx,&Project)->Result<i64>`
    - `update_project`
    - `delete_project(tx,id)`
    - `get_project(tx,id)->Result<Option<Project>>`
    - `get_project_by_name(tx,&str)->Result<Option<Project>>`
    - `list_projects(tx)->Result<Vec<Project>>`
    - `rename_task_projects(tx, old:&str, new:&str)->Result<Vec<i64>>` (returns the changed task ids, and also rewrites `handoff_project`)
  - `store::workspaces`:
    - `insert_workspace(tx,&TaskWorkspace)->Result<i64>`
    - `get_workspace(tx,id)`
    - `live_workspace(tx, task_id, repo_path:&str)->Result<Option<TaskWorkspace>>`
    - `live_workspaces_for_task(tx, task_id)->Result<Vec<TaskWorkspace>>`
    - `set_setup_ok(tx,id,bool)`
    - `set_keep_reason(tx,id,Option<&str>)`
    - `mark_removed(tx,id,now)`
    - `cleanup_candidates(tx)->Result<Vec<TaskWorkspace>>`: live, `keep_reason IS NULL`, task done/cancelled, no unfinished launch run for the task
    - `set_run_workspace(tx, run_id, workspace_id)`

- [ ] **Step 1: Write failing tests**
  - `migration_007.rs::upgrades_v1_db`: open a DB migrated to 006, with:
    - tasks whose projects are `"London"`, `"London"` and `null`
    - an edited `git + gh` seed that is enabled and set as default
    - a custom launcher `"mine"`
    
    Migrate to 007. Assert:
    - exactly one project, `"London"`, with no repo
    - `"mine"` is unchanged, with `project_id = None` and `needs_repo = false`
    - the former `git + gh` row, same id, is now named `code`, `enabled = false`, `is_default = false`, `needs_repo = true`, and its command contains `{session_id}`, `{mcp_config}` and `--append-system-prompt`
    - `read-only` is upgraded the same way
    - a new disabled `code + tests` exists, and its command contains `TEST_MARKER`
    - an activity row `launcher_updated` (actor `system`) holds the old command
  - `migration_007.rs::renames_code_on_clash`: a custom launcher named `code` already exists → the upgraded seed is named `code (starter)`.
  - `store_projects.rs`:
    - round-trip of a `Project`, including `extra_dirs` with a path containing spaces and `'`
    - `rename_task_projects` rewrites both `project` and `handoff_project`
    - `cleanup_candidates` excludes these: an open task, a task with `keep_reason` set, a task with an unfinished launch run, and an already-removed workspace

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test migration_007 --test store_projects`. Expected: compile errors / FAIL.

- [ ] **Step 3: Write migration 007**
  - `projects(id INTEGER PK, name TEXT NOT NULL UNIQUE, repo_path TEXT, base_branch TEXT, extra_dirs TEXT NOT NULL DEFAULT '[]', setup_command TEXT, setup_timeout_secs INTEGER NOT NULL DEFAULT 600, default_launcher_id INTEGER REFERENCES launchers(id) ON DELETE SET NULL, created_at, updated_at)`
  - Seed `INSERT … SELECT DISTINCT project FROM tasks WHERE project IS NOT NULL AND project <> ''`.
  - `launchers`: add `project_id INTEGER REFERENCES projects(id) ON DELETE CASCADE` and `needs_repo INTEGER NOT NULL DEFAULT 0`. Rebuild the table to drop the old `UNIQUE(name)`. Scoped uniqueness is enforced in the service (Task 3).
  - `launch_runs`: add `session_id TEXT` and `workspace_id INTEGER REFERENCES task_workspaces(id) ON DELETE SET NULL`.
  - `tasks`: add `handoff_project TEXT`.
  - `agent_tokens`: add `launch_run_id INTEGER` and `workspace_id INTEGER` (both nullable).
  - `task_workspaces(… task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE RESTRICT …)`. RESTRICT backs Task 2's "delete refused".
  - Seed upgrade: match `WHERE name IN ('read-only','git + gh')` (any command), rename on clash, set `enabled=0, is_default=0, needs_repo=1`, then insert `code + tests`. Write the activity rows (`launcher_updated`, before/after JSON) in the same migration.
  - Starter commands, three of them. All share the prompt text from spec §6.3 verbatim, with `{id}` left in, plus `--session-id {session_id} {add_dirs} {mcp_config}`. Allowed tools:
    - read-only: `Read,Grep,Glob,mcp__auto-dotic`. Its prompt variant tells the agent to make no edits and to finish by commenting and completing.
    - code: `Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic`
    - code + tests: the code tools plus `Bash(<your test command>)`.

- [ ] **Step 4: Store fns and model fields as in Interfaces.** `extra_dirs` is stored as JSON text. Update `store/launchers.rs` and `store/tasks.rs` row mapping.

- [ ] **Step 5: Run the tests.** Run `cargo test -p dotic-core`. Expected: all PASS, including the existing suites. Fix fixtures that build `Launcher`, `LaunchRun` or `HandoffInfo` literals with the new fields set to their defaults.

- [ ] **Step 6: Commit** `feat(core): migration 007 — projects, workspaces, scoped launchers, starter upgrade`

### Task 2: Project service

**Files:**
- Create: `crates/dotic-core/src/service/projects.rs`
- Modify: `src/service.rs` (`create_task`/`update_task` auto-fill; `delete_task` refusal), `src/perms.rs` if actions are enumerated there
- Test: `crates/dotic-core/tests/service_projects.rs`

**Interfaces:**
- Consumes: Task 1 store fns.
- Produces:
  - `pub struct ProjectInput { name: String, repo_path: Option<String>, base_branch: Option<String>, extra_dirs: Vec<String>, setup_command: Option<String>, setup_timeout_secs: Option<u64>, default_launcher_id: Option<i64> }`
  - `Service::list_projects(&self, actor:&Actor)->Result<Vec<Project>>`: any actor.
  - `Service::create_project(&self, actor, ProjectInput)->Result<Project>`: human only.
  - `Service::update_project(&self, actor, id, ProjectInput)->Result<Project>`: human only. Rename calls `rename_task_projects` and logs `project_renamed` per task (actor Human).
  - `Service::delete_project(&self, actor, id)->Result<()>`: refused if any of its launchers is in use (reuse `armed_launcher_users`) or if any live workspace has `project_id = id`.
  - `Service::unconfigured_project_names(&self)->Result<Vec<String>>`: task project names with no project row.
  - `pub(crate) fn project_for_task(tx,&Task)->Result<Option<Project>>`
  - `pub(crate) fn canonical(path:&str)->Result<String>`: `std::fs::canonicalize`, error `"folder does not exist: {path}"`.
- The service validates names (non-empty, trimmed, unique) and checks that `extra_dirs` exist (canonicalised). Git validation of `repo_path` and `base_branch` happens in Task 5's `validate_repo`, called by the Tauri command before `create_project`/`update_project`. The service only canonicalises.
- `default_launcher_id` must be a launcher whose `project_id == Some(id)`.
- Activity: log `project_created` / `project_updated` / `project_deleted` the way `log_launcher` logs launcher changes (same table and shape, before/after JSON).

- [ ] **Step 1: Write failing tests**
  - `agents_cannot_change_projects`: Agent → `Forbidden` for create, update and delete.
  - `rename_rewrites_tasks_and_pins`: rename moves `project` and `handoff_project` and logs `project_renamed`.
  - `delete_refused_with_live_workspace`, `delete_refused_when_launcher_armed`.
  - `autofill_from_source_on_create`: an agent creates a task with `source.repo_path` equal to the project's repo and no project → the task's project is the project's name. Also applies on a human-only task via `update_task(source=…)`, directly with no proposal.
  - `autofill_matches_canonical_path`: `source.repo_path` is a symlink to the repo and has a trailing slash → it still matches.
  - `autofill_never_overwrites_project`.
  - `delete_task_refused_with_live_workspace`: error text contains `"remove its workspace first"`.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test service_projects`. Expected: FAIL.

- [ ] **Step 3: Implement** as in Interfaces. For auto-fill, inside `create_task` and the `source` branch of `update_task` (and the proposals path at `service/proposals.rs:266` that applies `source` directly): if the task's `project` is empty, canonicalise `repo_path` (ignore errors) and compare it with each project's `repo_path`.

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): projects service, rename, auto-fill from source`

### Task 3: Scoped launchers and placeholders

**Files:**
- Modify: `crates/dotic-core/src/launchers.rs`, `src/service/handoff.rs` (`clean`, `create_launcher`, `update_launcher`, `set_default_launcher`, `default_launcher`, `usable_launcher`)
- Test: `crates/dotic-core/tests/launchers.rs` (extend), `crates/dotic-core/tests/handoff.rs` (extend)

**Interfaces:**
- Produces:
  - `LauncherInput` gains `project_id: Option<i64>` and `needs_repo: bool` (serde default false).
  - `pub fn expand_command(cmd:&str, task_id:i64, session_id:Option<&str>, add_dirs:&[String], mcp_config:Option<&Path>)->String`: replaces `{id}`, `{session_id}` (empty string if None), `{add_dirs}` (`--add-dir <q>` joined by spaces, empty if none) and `{mcp_config}` (`--mcp-config <q>`, empty if None).
  - `pub fn shell_quote(s:&str)->String`: POSIX single quotes. `'` becomes `'\''`.
  - `pub const TEST_MARKER:&str = "<your test command>";`
  - `pub(crate) fn launchers_for_task(tx,&Task)->Result<Vec<Launcher>>`: the project's launchers plus General ones, enabled or not.
  - `pub(crate) fn usable_for_task(tx,&Task,id:i64)->Result<Launcher>`: must be enabled and in `launchers_for_task`. Otherwise `Invalid("launcher \"X\" can't be used for #N")`.
  - `pub(crate) fn launcher_by_name_for_task(tx,&Task,name:&str)->Result<Option<Launcher>>`
  - `Service::copy_launcher(&self, actor, id, to_project:Option<i64>)->Result<Launcher>`: human only; the copy is disabled; a taken name gets ` (2)`, ` (3)` and so on.
  - Defaults: `set_default_launcher` only accepts General launchers (`project_id None`). The default for a task is its project's `default_launcher_id` if usable, else the app default.

- [ ] **Step 1: Write failing tests**
  - `add_dirs_quotes_each_path`: `["/a b", "/it's"]` → `--add-dir '/a b' --add-dir '/it'\''s'`.
  - `expand_replaces_all_placeholders` (all four, with an `mcp_config` path containing a space), `expand_without_session_leaves_empty`.
  - `name_unique_within_project_and_not_shadowing_general`: two projects can each have `x`; a project launcher can't be named like a General one, and a General one can't be named like an existing project launcher.
  - `enable_refused_with_test_marker`.
  - `default_must_be_general`, `project_default_preferred_for_manual_handoff`.
  - `copy_launcher_disabled_with_free_name`.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test launchers --test handoff`. Expected: FAIL.

- [ ] **Step 3: Implement.** Replace callers of `usable_launcher` and `default_launcher` in `fire`, `set_handoff` and `check_handoff_def` with the task-scoped versions.

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): project-scoped launchers, {session_id}/{add_dirs}, copy launcher`

### Task 4: Pinning and fire() planning

**Files:**
- Modify: `src/service/handoff.rs` (`set_handoff`, `check_handoff_arm`, `fire`, `HandoffTicket`), `src/service.rs` (callers at lines ~386 and ~929 already go through `check_handoff_arm`)
- Test: `crates/dotic-core/tests/handoff.rs`

**Interfaces:**
- Produces:
  - `pub struct WorkspacePlan { project_id: i64, repo_path: String, base_branch: Option<String>, setup_command: Option<String>, setup_timeout_secs: u64 }`
  - `HandoffTicket` gains `session_id: Option<String>`, `workspace: Option<WorkspacePlan>` and `mcp: Option<LaunchMcp>` where `pub struct LaunchMcp { path: PathBuf, token: String }` (plaintext, memory only).
  - `tokens::create_token_tx(tx:&Transaction, name:&str, now, launch_run_id:Option<i64>)->Result<(AgentToken,String)>`: `create_token` delegates to it.
  - Arming (time via `set_handoff`, check via `check_handoff_arm` when `def.handoff_launcher_id.is_some()`) sets `task.handoff.project = task.project.clone()` and saves it.
  - `fire()` checks, in order:
    1. For Time/CheckMatch triggers, refuse if `handoff.project != task.project`, with the exact copy from Global Constraints.
    2. Resolve the launcher with `usable_for_task`.
    3. If the launcher has `needs_repo` and the project has no repo, refuse with the exact copy.
    4. If the command contains `{mcp_config}`: insert the run first (to know its id), mint a token in the same transaction with `tokens::create_token_tx(tx, &format!("launch #{run_id} ({name})"), now, Some(run_id))`, and compute the config path `<mcp_dir>/run-{run_id}.json` (`mcp_dir` passed into `hand_off` via `Service::with_launch_mcp_dir(PathBuf)`).
    5. Generate `session_id` (UUID v4 via `rand`, formatted 8-4-4-4-12) only if the command contains `{session_id}`.
    6. Expand with the project's `extra_dirs` and the config path.
    7. Build `WorkspacePlan` when the project has a repo.
    8. Store `session_id` on the run.
    
    Refusals go through the existing failed-launch path, so the notifications stay unchanged.
  - The pin is cleared wherever `handoff.launcher_id` is cleared today (cancel, finish).

- [ ] **Step 1: Write failing tests**
  - `agent_project_change_after_arming_refuses_launch`: arm a time hand-off on a London task; an agent sets the project to `auto-dotic`; the tick fires → the run is failed with the pinned-project copy, and the runner is not called.
  - `check_armed_pins_project`: same flow through an approved hand-off check.
  - `needs_repo_refused_without_repo`.
  - `ticket_has_session_and_plan`: London has a repo → the ticket has a 36-char `session_id` and a plan with London's values, and the run row stores the same `session_id`.
  - `no_session_placeholder_no_session`.
  - `mcp_placeholder_mints_named_token`: the token is named `launch #<run> (<launcher>)` and verifies with `verify_token`; without the placeholder no token is minted.
  - `general_launcher_without_repo_runs_as_before`: no project → `workspace: None`, and the `working_dir` behaviour is unchanged.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test handoff --test scheduler_handoff`. Expected: FAIL.

- [ ] **Step 3: Implement** as in Interfaces.

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): pin project at arming; fire plans workspace and session`

### Task 5: Git workspace module

**Files:**
- Create: `crates/dotic-core/src/workspace.rs`
- Modify: `src/checks/runner.rs` (make `shell()` `pub(crate)`), `src/lib.rs`
- Test: `crates/dotic-core/tests/workspace_git.rs`. Use a real `git` in temp dirs: a bare "origin", a clone as the "main checkout" on a feature branch with uncommitted edits, and `SHELL=/bin/sh`.

**Interfaces:**
- Produces:
  - `#[async_trait] pub trait Git: Send+Sync { async fn git(&self, args:&[&str], cwd:Option<&Path>, timeout:Duration)->RunOutput; }`
  - `pub struct ShellGit;` implements it as `shell() -lc 'git "$@"' git <args>`.
  - `pub async fn repo_toplevel(g:&dyn Git, path:&Path)->Result<PathBuf,String>`: canonical.
  - `pub async fn default_base(g:&dyn Git, repo:&Path)->Result<String,String>`: from `symbolic-ref refs/remotes/origin/HEAD`, returning `main` from `origin/main`. Err `"set a base branch: origin/HEAD is not set"`.
  - `pub async fn validate_repo(g:&dyn Git, input:ProjectInput)->Result<ProjectInput,String>`: canonical toplevel; base blank → `default_base` must succeed (the field stays blank).
  - `pub fn worktree_dir(root:&Path, project:&Project, task_id:i64)->PathBuf`
  - `pub async fn ensure_worktree(g:&dyn Git, repo:&Path, path:&Path, base:&str)->Result<String /*base_ref*/,String>`: best-effort `fetch origin <base>` (60 s). Prune stale worktrees. `worktree add --detach <path> origin/<base>`, falling back to `<base>`. Err is the first stderr line.
  - `pub async fn is_worktree_of(g:&dyn Git, repo:&Path, path:&Path)->bool`: parse `worktree list --porcelain` and compare canonical paths.
  - `pub async fn unsaved_work(g:&dyn Git, wt:&Path)->Result<Option<String>,String>`: `"uncommitted changes"` if `status --porcelain` is non-empty; `"{n} unpushed commit(s)"` if `rev-list --count HEAD --not --remotes` > 0; `None` if clean.
  - `pub async fn remove_worktree(g:&dyn Git, repo:&Path, path:&Path, force:bool)->Result<(),String>`: `worktree remove [--force] <path>`, then `worktree prune`. If the folder is already missing, just prune and return Ok.

- [ ] **Step 1: Write failing tests**
  - `creates_detached_from_origin_base_and_leaves_main_checkout_untouched`: after `ensure_worktree`, the main checkout's branch, HEAD and `status --porcelain` are identical to before. The worktree is detached at `origin/main`.
  - `falls_back_to_local_base_without_remote_branch`.
  - `worktree_in_path_with_spaces`: the root contains `"a b/it's"`.
  - `ensure_recreates_missing_worktree`: `rm -rf` the folder, then call `ensure_worktree` again → Ok.
  - `unsaved_work_reports_commits_and_changes`.
  - `remove_refuses_dirty_without_force_and_force_removes`.
  - `repo_toplevel_canonicalises`: input is a symlink to a subfolder → returns the canonical top level.
  - `default_base_errors_without_origin_head`.
  - `checking_out_main_checkout_branch_in_worktree_fails`: documents git's guard.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test workspace_git`. Expected: FAIL.

- [ ] **Step 3: Implement.** Spawn exactly like `run_command_tracked`, but with args (`Command::new(shell()).arg("-lc").arg("git \"$@\"").arg("git").args(args)`). Capture output the same way.

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core --test workspace_git`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): git worktree operations via login shell with positional args`

### Task 6: Scheduler: prepare, setup, launch, cleanup

**Files:**
- Modify: `crates/dotic-core/src/scheduler.rs` (`Scheduler` fields, `with_workspaces`, `launch`, `tick`), `src/service/handoff.rs` (`finish_launch` stores `workspace_id`), `src-tauri/src/startup.rs` (pass `ShellGit` and `data_dir.join("worktrees")`)
- Create: `crates/dotic-core/src/service/workspaces.rs`
- Test: `crates/dotic-core/tests/scheduler_workspace.rs` (real git + `FakeRunner`)

**Interfaces:**
- Consumes: `WorkspacePlan` (Task 4); the `workspace::*` fns (Task 5).
- Produces:
  - `Scheduler::with_workspaces(self, git:Arc<dyn Git>, root:PathBuf)->Self`. Without it, a launch with a plan fails with `"workspaces are not configured"`.
  - `Service::begin_workspace(&self, task_id, plan:&WorkspacePlan, path:&Path, base_ref:&str)->Result<TaskWorkspace>`: reuses the live row or inserts one.
  - `Service::workspace_setup_done(&self, id, ok:bool)`
  - `Service::attach_workspace(&self, run_id, ws_id)`
  - `Service::keep_workspace(&self, id, reason:&str)->Result<bool /*newly kept*/>`
  - `Service::workspace_removed(&self, id)`
  - `Service::workspace_cleanup_candidates(&self)->Result<Vec<TaskWorkspace>>`
- Order inside `launch` when `ticket.workspace` is `Some`:
  1. If a live row exists and `is_worktree_of`, reuse it. Else call `ensure_worktree` and record the row with `begin_workspace`.
  2. Attach the workspace to the run.
  3. If `setup_command` is set and `!setup_ok`, run it via `self.runner.run_cancellable(setup, Some(wt), setup_timeout, …)`. Store `setup_ok` = exit 0. On failure, the run finishes **failed**, with output prefixed `setup:` and the reason being the setup's first stderr line.
  4. Run the launcher with `dir = wt`.
  
  A git error finishes the run as failed with that message. The launcher is not run.
- `tick` adds `cleanup_workspaces`, which spawns one task per candidate:
  - `unsaved_work` → Some(reason): `keep_workspace`, and if newly kept notify `"Kept workspace for #{id}: {reason}"`.
  - None: `remove_worktree(force=false)`, then `workspace_removed`.
  - Errors are logged with `eprintln!` and retried next tick.
  - A per-workspace in-flight set prevents doubles.
  - Continued-in-Terminal never blocks removal (spec §6.4, Matias's decision).
  - Activity on the task, actor `system`: `workspace_created` (in `begin_workspace` when it inserts a row), `workspace_kept` (only when newly kept), `workspace_removed`. A manual Remove (Task 9) logs `workspace_removed` with actor Human.

- [ ] **Step 1: Write failing tests**
  - `launch_runs_launcher_in_worktree`: `FakeRunner` records `dir`. Assert it equals `worktree_dir(...)` and differs from the repo path. Assert the run has `workspace_id`.
  - `relaunch_reuses_worktree_and_skips_setup`: `FakeRunner` sees the setup command once across two launches.
  - `setup_failure_fails_run_without_launcher`.
  - `setup_reruns_after_interrupted_setup`: cancel during setup → the next launch runs setup again.
  - `git_failure_fails_run`: the repo path was deleted.
  - `done_task_worktree_removed_on_tick`.
  - `not_removed_while_launch_running_then_removed_after`: the agent completes the task mid-run.
  - `kept_with_unpushed_commit_notifies_once`: two ticks → one notification.
  - `cancelled_task_also_cleaned`.
  - `workspace_activity_logged`: created, kept and removed rows appear on the task with actor `system`.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test scheduler_workspace`. Expected: FAIL.

- [ ] **Step 3: Implement** as in Interfaces.

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`, and `cargo build -p auto-dotic` (src-tauri) in the clone. Expected: PASS and a clean build.

- [ ] **Step 5: Commit** `feat(core): launches run in task worktrees; setup command; cleanup sweep`

### Task 7: Per-run MCP config

**Files:**
- Create: `crates/dotic-core/src/launch_mcp.rs`
- Modify: `src/scheduler.rs` (`launch` writes the file before the launcher and cleans up after, `with_mcp_port`), `src/service/handoff.rs` (`finish_launch` and `recover_interrupted_launches` delete per-run tokens), `src/tokens.rs` (`list_tokens` hides `launch_run_id`/`workspace_id` tokens; `delete_launch_tokens(tx, run_id)`), `src-tauri/src/startup.rs` (pass the port getter and `data_dir.join("launch-mcp")`; delete leftover files there at start)
- Test: `crates/dotic-core/tests/launch_mcp.rs`

**Interfaces:**
- Consumes: `LaunchMcp` (Task 4).
- Produces:
  - `pub fn write_config(path:&Path, port:u16, token:&str)->std::io::Result<()>`: creates the parent folder, writes the exact JSON from Global Constraints, sets mode 0600 on unix before writing the content (create with `OpenOptions` + `mode(0o600)`).
  - `pub fn remove_config(path:&Path)`: ignores NotFound.
  - `Scheduler::with_mcp_port(self, port: Arc<dyn Fn()->u16 + Send + Sync>)->Self`: reads the current port at launch time, since Settings can change it.
  - `Service::continue_mcp(&self, run_id, mcp_dir:&Path)->Result<LaunchMcp>`: used by Task 10. Reuses the workspace's Continue token if one exists, but its plaintext is gone, so it deletes and re-mints under the same name `launch #<run> (<launcher>)` with `workspace_id` set. Then it rewrites `<mcp_dir>/continue-ws-<workspace id>.json`.
  - The cleanup sweep (Task 6) also deletes tokens with that `workspace_id` and the `continue-ws-<id>.json` file when a workspace is removed.
- A failure to write the file fails the run, like a git failure (the launcher is not run). The token and file are removed on every outcome, including timeout and cancel.

- [ ] **Step 1: Write failing tests**
  - `config_file_has_exact_json_and_0600`
  - `launch_writes_config_then_removes_it_and_token`: `FakeRunner` asserts the file exists while running; afterwards the file is gone and `verify_token` returns None.
  - `uses_current_port`: change the getter between two launches, and the URLs differ.
  - `interrupted_run_tokens_deleted_on_recover`
  - `launch_tokens_hidden_from_list_tokens`
  - `continue_mcp_keeps_run_identity`: the token name equals the run's.
  - `continue_token_removed_with_workspace`

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test launch_mcp`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): launches get the auto-dotic MCP via a per-run token and --mcp-config`

### Task 8: MCP changes

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs`
- Test: `crates/dotic-core/tests/mcp.rs`

**Interfaces:**
- Produces:
  - New tool `list_projects` (no args). Returns `[{name, repo_path|null, base_branch|null, launchers:[names]}]`, with the description: "Projects Matias set up. Set a task's `project` to one of these names; hand-offs of that task can use its launchers and the General ones."
  - `list_launchers` gains optional `task_id: i64` and `project: String` (unknown arguments are still rejected). Each launcher in the result gains `project: name|null` and `needs_repo`.
  - `resolve_handoff_launcher` resolves the name with `launcher_by_name_for_task`.
  - No tool creates or edits projects.

- [ ] **Step 1: Write failing tests**
  - `list_projects_visible_to_agents`
  - `list_launchers_filtered_by_task`
  - `handoff_launcher_name_resolves_within_task_project`: the same name `x` in two projects resolves to the task's project's launcher.
  - `agent_cannot_reach_project_mutations`: the tool list has no project mutation tools.

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test mcp`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run the tests.** Run `cargo test -p dotic-core`. Expected: PASS.

- [ ] **Step 5: Commit** `feat(mcp): list_projects; project-scoped launcher listing and resolution`

### Task 9: Transcript reader

**Files:**
- Create: `crates/dotic-core/src/transcript.rs`
- Test: `crates/dotic-core/tests/transcript.rs` with fixture `tests/fixtures/transcript.jsonl` (hand-written in Claude Code's JSONL shape)

**Interfaces:**
- Produces:
  - `#[serde(tag="kind", rename_all="snake_case")] pub enum TranscriptEntry { User{text:String}, Assistant{text:String}, ToolCall{name:String, summary:String, input:serde_json::Value}, ToolResult{text:String, is_error:bool} }`
  - `pub fn find_transcript(claude_home:&Path, session_id:&str)->Option<PathBuf>`: refuses anything that isn't a lowercase 8-4-4-4-12 hex UUID. Scans `claude_home/projects/*/<id>.jsonl` (one directory level).
  - `pub fn parse_transcript(text:&str)->Vec<TranscriptEntry>`:
    - Reads lines with `type` of `user` or `assistant`.
    - `message.content` is a string or an array. Map `text` → User/Assistant, `tool_use` → ToolCall, `tool_result` → ToolResult.
    - `summary` is the first string value in `input` (`command`, `file_path`, `pattern`, …), cut to 120 chars.
    - Skip other types, and skip user lines that only hold tool results without text, as ToolResult only.

- [ ] **Step 1: Write failing tests**
  - `parses_text_tool_calls_and_results`
  - `parse_skips_malformed_and_partial_lines`: the last line is cut mid-JSON.
  - `find_rejects_non_uuid`: `../x` and `*` → None.
  - `find_locates_in_any_project_folder`

- [ ] **Step 2: Run them to make sure they fail.** Run `cargo test -p dotic-core --test transcript`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run the tests.** Expected: PASS.

- [ ] **Step 5: Commit** `feat(core): read launch transcripts`

### Task 10: Tauri commands and UI API

**Files:**
- Modify: `src-tauri/src/commands.rs`, `src-tauri/src/main.rs` (register), `ui/src/api.ts`, `ui/src/types.ts`, `ui/src/fixtures.ts`
- Test: `src-tauri/src/commands.rs` unit tests where pure; `ui/src/api` types compile via `pnpm tsc --noEmit`

**Interfaces:**
- Produces these commands, with matching `api.ts` names in camelCase:
  - `list_projects`, `create_project(input)`, `update_project(id,input)`, `delete_project(id)`. Create and update first run `workspace::validate_repo(&ShellGit, input)` and surface its error string.
  - `unconfigured_projects() -> string[]`
  - `copy_launcher(id, toProject: number|null)`
  - `list_launchers` DTO gains `project_id` and `needs_repo`. `create_launcher`/`update_launcher` input gains the same fields.
  - `task_workspaces(taskId) -> TaskWorkspaceDto[]` (live only, plus `unsaved: string|null`, computed on demand with `unsaved_work`)
  - `remove_workspace(id, force: bool)`: human. Refused while a launch runs. Without `force`, a `Some(reason)` from `unsaved_work` returns `Err("unsaved: {reason}")` so the UI can offer "Remove anyway".
  - `open_workspace(id)`: reveal in Finder with the Tauri opener plugin, already a dependency or added.
  - `read_transcript(runId) -> TranscriptEntry[] | null`: `claude_home` = `$HOME/.claude`.
  - `continue_session(runId)`: Service `continue_target(actor, run_id)->Result<(PathBuf,String)>`. It requires the task to be open or in progress, the run's workspace live, no unfinished launch and `session_id` set. Then call `continue_mcp` and run `osascript` with argv (path, session id, config path):
    ```
    osascript -e 'on run argv' -e 'tell application "Terminal" to do script ("cd " & quoted form of item 1 of argv & " && claude --resume " & quoted form of item 2 of argv & " --mcp-config " & quoted form of item 3 of argv)' -e 'tell application "Terminal" to activate' -e 'end run' <path> <session_id> <config path>
    ```
  - `LaunchRun` type gains `session_id` and `workspace_id`. `Task.handoff` gains `project`.

- [ ] **Step 1: Write failing tests**
  - Service-level, in `tests/service_projects.rs`: `continue_target_refused_when_task_done`, `continue_target_refused_while_launch_runs`.
  - Command wiring is covered by `cargo build` plus UI tests in Tasks 11 and 12.

- [ ] **Step 2: Run them to make sure they fail.** Expected: FAIL.

- [ ] **Step 3: Implement the commands, `api.ts` and `types.ts`. Add fixtures for the UI mocks.**

- [ ] **Step 4: Check it all passes**
  - `cargo test -p dotic-core`: PASS
  - `cargo build -p auto-dotic`: OK
  - `cd ui && pnpm tsc --noEmit`: OK

- [ ] **Step 5: Commit** `feat(app): commands for projects, workspaces, transcripts, continue`

### Task 11: Projects view

**Files:**
- Create: `ui/src/views/Projects.tsx`, `ui/src/components/ProjectEditor.tsx`
- Modify: `ui/src/App.tsx` (`View` gains `"projects"`; rail item "Projects" just above Settings), `ui/src/views/Settings.tsx` (remove the launcher section and link "Launchers moved to Projects"), `ui/src/components/LauncherSettings.tsx` (prop `projectId: number | null`; "needs a repo" switch; "Copy to…" select; working dir field hidden with note "Runs in the task's workspace" when the project has a repo; enable refused message for `TEST_MARKER`)
- Test: `ui/src/views/Projects.test.tsx`, update `Settings.test.tsx`, `LauncherSettings.test.tsx`

**What the screen holds:**
- A General section first.
- Then each project: name, repo path, base branch (placeholder "remote default"), extra folders (one per line), setup command plus timeout, default launcher select, and its launchers (`LauncherSettings`).
- "Not set up" names, each with a **Set up** button that prefills the name.
- Delete uses `ConfirmButton`, never `window.confirm`.
- Save errors from `validate_repo` show inline.
- Styling: existing tokens and panel classes.

- [ ] **Step 1: Write failing tests**
  - `shows_general_then_projects`
  - `set_up_prefills_name`
  - `save_shows_validate_error`
  - `rename_calls_update`
  - `launcher_copy_to_project`
  - `working_dir_hidden_for_repo_project`
  - `settings_no_longer_lists_launchers`

- [ ] **Step 2: Run them to make sure they fail.** Run `cd ui && pnpm vitest run src/views/Projects.test.tsx`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run the tests.** Run `cd ui && pnpm vitest run && pnpm tsc --noEmit`. Expected: all PASS.

- [ ] **Step 5: Commit** `feat(ui): Projects tab with per-project launchers`

### Task 12: Agent work panel and transcript overlay

**Files:**
- Create: `ui/src/components/AgentWorkPanel.tsx`, `ui/src/components/TranscriptView.tsx`
- Modify: `ui/src/views/TaskDetail.tsx` (replace `Source` with the panel, placed after the Hand off panel), `ui/src/components/HandoffPanel.tsx` (launcher choices = launchers for the task's project + General; drop its own last-run display, which moves to the panel)
- Test: `ui/src/components/AgentWorkPanel.test.tsx`, `TranscriptView.test.tsx`, update `HandoffPanel.test.tsx`

**Behaviour (spec §6.5–6.6):**
- The panel has four sections: Came from, Project, Workspace, Launches.
- It is hidden when all four are empty.
- The Project section shows "not set up" with a link that opens the Projects view.
- Workspace has **Open** and **Remove**. Remove on an `unsaved:` error turns into a `ConfirmButton` labelled "Remove anyway ({reason})", which calls `force=true`.
- Each launch row has:
  - **Read**, shown whenever `session_id` is set. Without one, show "no session recorded for this launch".
  - **Continue in Terminal**, rendered only when the task status is open or in progress and the run's workspace is live. It's disabled while a launch is running.
- TranscriptView is an overlay that closes on Esc. It shows the last 200 entries, with a "Show earlier" button. Tool calls and results are collapsed rows (name + summary) that expand on click. A `null` result shows "Transcript no longer available".

- [ ] **Step 1: Write failing tests**
  - `hidden_when_empty`
  - `shows_source_fields`
  - `continue_hidden_when_task_done`
  - `continue_hidden_without_workspace`
  - `continue_disabled_while_running`
  - `remove_anyway_after_unsaved_error`
  - `read_opens_transcript_and_esc_closes`
  - `transcript_missing_message`
  - `transcript_collapses_tool_calls`
  - `handoff_panel_offers_project_and_general_launchers_only`

- [ ] **Step 2: Run them to make sure they fail.** Run `cd ui && pnpm vitest run src/components/AgentWorkPanel.test.tsx src/components/TranscriptView.test.tsx`. Expected: FAIL.

- [ ] **Step 3: Implement.**

- [ ] **Step 4: Run the tests.** Run `cd ui && pnpm vitest run && pnpm tsc --noEmit`. Expected: all PASS.

- [ ] **Step 5: Commit** `feat(ui): Agent work panel with workspace, launches, transcript and continue`

### Task 13: Docs and Mac verification

**Files:**
- Modify: `README.md` ("Try it": add projects/worktree/continue steps), the starter commands in `007_launch_workspace.sql` *only if* the real launch shows a flag problem (then add a migration 008 adjusting the disabled seeds; 007 is already applied in dev DBs)

- [ ] **Step 1: Write the README steps**
  - Replace the README's "launched agent needs the server at user scope" section: launches now get it from the app through `{mcp_config}`, so nothing needs installing.
  - Create the London project: repo, base `main`, setup `pnpm install --frozen-lockfile`.
  - Copy `code + tests` into London and replace the marker.
  - Enable it.
  - Hand off a test task.
  - Watch the worktree appear under the app data dir.
  - Read the transcript.
  - Continue in Terminal.
  - Mark the task done → Continue disappears, and the worktree goes on the next tick (or stays with "Kept…" if there are unpushed commits).
- [ ] **Step 2: Full run in the clone.** Run `cargo test --workspace && cd ui && pnpm vitest run && pnpm tsc --noEmit`. Expected: all green. Record the counts in the commit message.
- [ ] **Step 3: Commit** `docs: launch workspace try-it steps`, then bundle for the Mac.
- [ ] **Step 4 (Matias, on the Mac):**
  - `pnpm tauri dev`
  - Run the new README steps with a real `claude -p` launch.
  - Confirm `--session-id`, `--add-dir`, `--append-system-prompt`, `--mcp-config` and the `mcp__auto-dotic` grant are accepted.
  - Check the case where a user-scope `auto-dotic` also exists. If the two clash, add `--strict-mcp-config` to the starters through migration 008.
  - Check that a General launch (no project) can call auto-dotic tools.
  - Confirm his London checkout's branch and status are unchanged afterwards.
