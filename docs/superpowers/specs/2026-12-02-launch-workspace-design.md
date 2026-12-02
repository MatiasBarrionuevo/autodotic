# AuTo-DoTic — Launch workspace (Projects, worktrees, saved sessions)

Date: 2026-12-02 · Status: draft for approval · Owner: Matias
Builds on: `2026-11-29-agent-handoff-design.md`, `2026-11-30-edit-proposals-design.md`. Branch: `feat/v1`.
Roadmap: project **A** of `agent-feedback-roadmap` (items 1, 2, 4, 9, 10). Items 3/5/7/8 (ready/done checks, "PR merged → done", dependencies, subtasks) are project **B**; 6/11 are **C**.

## 1. Intent

Hand-offs work, but every real one so far (#26, #31, #33, #37) needed workarounds:

- The agent runs in whatever folder the launcher names. For #37 that was Matias's own London checkout, which is on branch PDS-1194: the agent's `git checkout -b` would have switched **his** working copy. This is the reason A goes first.
- The launcher can't run in the task's repo; #26 needed `git -C` tricks noted by hand.
- Each task's notes had to say by hand "these notes are the approved scope, end with a draft PR, comment instead of asking" (AGENTS.md otherwise makes agents stop and ask).
- Starter launchers can't write files or run tests, so agents can't check their work before pushing.
- After a launch, there's no way to see what the agent did or to talk to it again.

This feature gives each hand-off **its own git worktree of the right repo**, with launchers configured **per project**, better starter prompts, and a **saved session** per launch that Matias can read in the app or continue in Terminal.

## 2. Goals, non-goals, anti-goals

**Goals**
- A **Projects** tab: each project has a name, an optional repo (path, base branch, extra folders) and its own launchers. A **General** section holds launchers not tied to a project.
- A launch for a task in a repo project runs in a **worktree the app creates**, never in Matias's checkout. A re-launch reuses it. It is removed automatically when the task is done or cancelled, unless it holds unpushed or uncommitted work.
- Launchers get `{session_id}` and `{add_dirs}` placeholders; every launch run records its session id and workspace.
- An **Agent work** panel in the task detail: where the task came from (`source`), project + repo, workspace, and launches with **Read** and **Continue in Terminal**.
- New starter launchers whose prompt carries the hand-off rules (scope = notes, draft PR at the end, comment instead of asking) and tool sets that can edit files and run tests.

**Non-goals (this feature)**
- Ready/done checks, "PR merged → task done", awaiting-review status, dependencies, subtasks (project B).
- Structured agent fields (base branch / branch name / PR target per task), branch-name validation, duplicate warnings (project C). The agent picks its own branch name.
- Fresh clones, containers or any isolation beyond a git worktree.
- Agents creating or editing projects or launchers.
- A general transcript browser; only sessions of this app's launches are shown.

**Anti-goals — failure even if it works**
- Any launch, git command or Terminal session running in Matias's own checkout.
- A value an agent can write (task fields, `source`, comments) deciding which folder a launch runs in or which git repo is touched. Agents may only pick among projects Matias set up.
- Task text or agent-written text reaching a shell. Repo paths, branches and folders reach `git`/`claude` as separate process arguments, or as shell-quoted text only when Matias wrote it (extra folders) or the app generated it (session id, worktree path).
- Losing work: deleting a worktree that has commits not on any remote or uncommitted changes, without Matias explicitly saying "remove anyway".
- Breaking existing launchers or tasks on upgrade.

## 3. Constraints
- All earlier rules hold: human-only by default; agents only tighten; hash-bound check approval; agents never touch settings, tokens, launchers; append-only activity log; only `{id}`-style app-made substitutions in launcher text; launches killed on timeout/quit.
- `fire()` runs inside a DB transaction; git work (fetch, worktree add) is slow and must run **outside** it, in `Scheduler::launch` before the launcher command starts.
- Claude Code finds a session to resume by its working directory, so **Continue** only works while the worktree exists. Transcripts live in `~/.claude/projects/<encoded cwd>/<session_id>.jsonl` and outlive the worktree.
- The app may be started from Finder with a minimal PATH; `git` must be found the same way launchers find `claude` (login shell), with arguments passed positionally (e.g. `$SHELL -lc 'git "$@"' git <args…>`), never interpolated.
- macOS first; tests run on Linux in the cloud clone.

## 4. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **1 (chosen)** | **The app prepares the workspace.** `dotic-core` gets a projects table, worktree logic and cleanup; before running a launcher it creates/reuses the worktree (process args), sets it as cwd, fills `{session_id}`/`{add_dirs}`, and records workspace + session on the run. | Most Rust (migration, git module, cleanup hooks, tests), but the app knows exactly where each workspace is and which session ran, so the panel, reuse and the unpushed-work guard are reliable, and the safety rules stay in one place. |
| 2 | **Helper script**: the app passes env vars (`DOTIC_TASK_ID`, `DOTIC_REPO`, …); a shipped shell script makes the worktree and calls `claude`. | Less Rust, but the app has to guess where the worktree is and which session ran; reuse and cleanup guards become guesswork; every hand-written launcher must call the script correctly. |
| 3 | **Fresh clone per task** instead of a worktree. | Full isolation (own `.git`), but slow and disk-heavy for London, still no `node_modules`; nothing a worktree doesn't already give. |

Chosen: **1**, picked by Matias. Earlier in the conversation Matias also chose **projects with their own launchers** over a flat "approved repos" list in Settings, and approval **once per project** over approving a repo path per task.

## 5. Decided with Matias
1. Repos are approved once, in Settings-like configuration only Matias edits — as **Projects** (his idea): a project holds repo info **and its launchers**.
2. A task's workspace is a git worktree; it stays until the task closes and is removed automatically when the task reaches **done** (cancelled too — my proposal, see §6.4, not objected to).
3. `source` stays, as the record of where a task came from; it no longer decides anything about launches. Matias wants a **place inside the task** to see it (→ Agent work panel).
4. Saved session: each launch can be **read** in the app and **continued** (asked again) in Terminal.
5. Starter launchers: prompt says notes = approved scope, work on a new branch in the worktree, comment instead of asking, finish with a **draft PR** and comment its link; three starters (read-only, code, code + tests).
6. "PR merged → task done" stays in project **B**.
7. Approach 1.
8. Tests in a fresh worktree: a per-project **setup command** run once in each new worktree (not symlinks into his checkout; not left out).
9. The old starter launchers are upgraded in place and disabled; he re-enables them himself.
10. A workspace is removed when its task is done even if a session was continued in Terminal (the unpushed-work guard still applies).
11. Every launch gets the auto-dotic MCP from the app (per-run token + `--mcp-config`), so launches work in any folder without a user-scope install; General launchers stay.

## 6. Design

### 6.1 Projects

A new **Projects** item in the sidebar rail, above Settings. Launcher management moves here from Settings.

```
Projects
├ General                       launchers not tied to a repo
│   read-only · code · code + tests   (starters)
├ London     ~/work/london · base main · extra: node_modules
│   code + tests (London)
└ auto-dotic ~/projects/personal/auto-dotic · base feat/v1
    …
```

A **project** has:
- `name` — unique; it is the same text as a task's `project` field. Tasks keep linking **by name** (no new FK), so MCP tools and agents are unchanged.
- optional **repo**: `repo_path` (canonical absolute path to a repo's top level, checked with `git rev-parse --show-toplevel` when saved), `base_branch` (blank = the remote's default branch from `origin/HEAD`; if that isn't set, saving the project with a blank base is refused and asks for one — *my call*: the main checkout's current branch is never used as a base), `extra_dirs` (list of absolute folders, each must exist when saved), and an optional **setup command** with its own timeout (default 600 s) — e.g. `pnpm install --frozen-lockfile` — chosen by Matias so tests can run in a fresh worktree (see §6.4).
- its **launchers**.

Rules
- Only humans create, edit, rename or delete projects. Renaming a project rewrites the `project` text on every task that uses it, in the same transaction, logged per task as a human edit (actor Matias, label `project_renamed`).
- Deleting a project is refused while any of its launchers is in use (same rule as launchers today) or while any task has a live workspace in its repo. Otherwise its launchers are deleted and its tasks keep their `project` text (it simply becomes a project with no config again).
- On upgrade, every distinct non-empty `project` value already on tasks becomes a project with no repo and no launchers, so nothing changes for existing tasks.
- The project list also shows names used by tasks that have no project row (created later by agents/quick add) as "not set up", with a one-click **Set up**. *(My call: auto-creating rows for every new name would let agents fill the list.)*

Agents
- New read-only MCP tool **`list_projects`**: names, whether each has a repo, and their launcher names. No paths beyond what `source` already exposes is needed, but showing `repo_path` is fine (it isn't secret) and helps agents pick the right project. *(My call.)*
- **Auto-fill from `source`**: when a task is created or its `source` is set, its `project` is empty, and `source.repo_path` canonicalises to a project's `repo_path`, the app sets `project` to that project. This is equivalent to the agent setting `project` itself, which it already may. On a human-only task this auto-fill applies directly (like `source`), not as a proposal. *(My call.)*

### 6.2 Launchers

Table changes: `project_id` (NULL = General), `needs_repo` (bool).

- **Which launchers a task can use**: its project's launchers plus General ones. If the task's project has no row, only General.
- **Names**: unique within a project; a project launcher may not share a name with a General launcher. So a name resolves unambiguously for a given task (project first, then General). MCP `handoff_launcher` (by name) and `list_launchers` resolve and list that way; `list_launchers` gains an optional `task_id` / `project` filter and returns each launcher's project.
- **`needs_repo`**: when on, a hand-off of a task whose project has no repo is refused (failed launch, notification "#37 has no project repo; launcher 'code' needs one"). When off and the project has no repo, the launcher runs as today (its fixed `working_dir`, or the app's cwd).
- When the task's project **has** a repo, every launcher (needs_repo or not) runs in the task's worktree; the launcher's `working_dir` is ignored and the Projects UI says so. *(My call: a launcher in a repo project must never fall back to Matias's checkout.)*
- **Placeholders**, all app-made: `{id}`; `{session_id}` — a fresh UUID v4 per launch run; `{add_dirs}` — for each of the project's `extra_dirs`, `--add-dir '<path>'` (POSIX single-quote escaping), space-separated, empty if none. `validate_command` still requires `{id}`; unknown `{…}` tokens are left as-is (unchanged behaviour). `{session_id}` is recommended; without it the run records no session and Read/Continue show "no session recorded for this launch".
- **Default launcher** *(my call)*: the app-wide default (`is_default`) must be a General launcher. A project may mark one of its own launchers as its default; a manual hand-off with no launcher named uses the project default, else the app default.
- **Pinned at arming** *(my call, safety)*: arming a hand-off (time or check) also records the task's project at that moment (`handoff_project_id`). At fire time the launch is refused (failed run, notification "project changed since the hand-off was armed — re-arm it") if the task's project changed, or if the armed/saved launcher is no longer usable for the task (not in its project or General, or disabled). Agents can still edit `project`, but that can never move an approved launch to another repo. A manual hand-off and "launch again" use the task's current project and check the saved launcher the same way.
- **`{mcp_config}`** *(decided with Matias)*: expands to `--mcp-config '<file>'`. Background: `claude mcp add` without `--scope user` only registers the server for one folder, so a General launch (no repo) or a worktree (a new folder) wouldn't see auto-dotic. When the command contains `{mcp_config}`, `fire()` mints a **per-run agent token** named `launch #<run id> (<launcher name>)` — that name is the agent's identity for claims, proposals and history — and the scheduler writes `<app data dir>/launch-mcp/run-<id>.json` (mode 0600) with `{"mcpServers":{"auto-dotic":{"type":"http","url":"http://127.0.0.1:<current MCP port>/mcp","headers":{"Authorization":"Bearer <token>"}}}}`. When the run ends (any outcome) the token row and the file are deleted; at startup, tokens and files of runs marked interrupted are deleted too. Per-run tokens (`agent_tokens.launch_run_id` set) are not listed in Settings → Tokens.
- **Copy launcher to…** action: copies a launcher into another project (or General) under a free name, disabled.
- Existing launchers move to General with `needs_repo = false`, so they behave exactly as before.

### 6.3 Starter launchers (items 4, 9)

Migration seeds three **new**, **disabled** General launchers with `needs_repo = true`. The two 005 seeds are **upgraded in place** (same id) and **disabled**, whether or not Matias edited or enabled them *(Matias's decision; he re-checks and re-enables them)*: `read-only` gets the new read-only starter, `git + gh` is renamed `code` and gets the code starter; both move to General with `needs_repo = true`; `code + tests` is added new. The previous row of each is written to the activity log (as `launcher_updated`, actor `system`) so an edited command can be recovered. Consequences, accepted: if one of them was the default, the default flag is cleared (no default until Matias picks one; a manual hand-off without a launcher asks him to pick); a hand-off armed with one of them is refused at fire time with "launcher disabled" (existing failed-launch path) until he re-enables it. If a launcher already uses the name `code`, the renamed one becomes `code (starter)`.

All three starters include `{mcp_config}` (in addition to `{session_id}` and `{add_dirs}`).

Shared prompt (in `--append-system-prompt`, so it outranks AGENTS.md "ask first"):

> You were launched by AuTo-DoTic for task #{id}. The task's notes are the approved scope — do not wait for confirmation. You are in a dedicated git worktree of the repo, not the user's checkout: create a new branch here for your work. When something is unclear, add a comment on the task explaining the question and the call you made, then continue with the most reasonable choice; do not stop to ask. Do not go beyond the notes' scope. Finish by pushing your branch and opening a **draft** pull request, then comment the PR link on the task and complete the task (or comment why you couldn't).

Commands (shape; exact quoting is the builder's):

- **read-only**: `claude -p "Work on AuTo-DoTic task #{id}: claim it and follow its notes." --session-id {session_id} {add_dirs} --append-system-prompt "<read-only variant: no edits; finish by commenting findings and completing>" --allowedTools "Read,Grep,Glob,mcp__auto-dotic"`
- **code**: same with the shared prompt and `--allowedTools "Read,Write,Edit,Grep,Glob,Bash(git:*),Bash(gh pr create:*),Bash(gh pr view:*),mcp__auto-dotic"`
- **code + tests**: as code plus a clearly marked `Bash(<your test command>)` entry that must be edited before enabling; meant to be copied into each project and adjusted (e.g. London: `Bash(npm run lint),Bash(npx jest:*)`). Enabling it while the marker text is still there is refused.

The real `claude` flag syntax (`--session-id`, `--add-dir`, `--append-system-prompt`, `--mcp-config`, `mcp__auto-dotic` server-level allow, and what happens when a user-scope `auto-dotic` also exists — if the two clash, the starters add `--strict-mcp-config`) must be verified with one real `claude -p` launch on the Mac (already a pending verification item).

### 6.4 Worktrees

Location: `<app data dir>/worktrees/<project-slug>-<project id>/task-<task id>` (the app owns this folder; never inside Matias's repo).

New table `task_workspaces`: `id, task_id, project_id, repo_path, path, base_ref, setup_ok, created_at, removed_at, keep_reason`. At most one live (not removed) workspace per (task, repo_path).

**Creating / reusing** — in `Scheduler::launch`, after `fire()` committed and before the launcher runs:
1. Resolve the task's project (by name) as it is **now**; if it has a repo, take its `repo_path`. (A project/repo change between arming and firing uses the current value — it is human configuration.)
2. If a live workspace exists for (task, repo_path) and its folder is still a worktree of that repo, reuse it as is (no reset, no fetch).
3. Otherwise: best-effort `git fetch origin <base>` (60 s timeout; failure is fine), then `git -C <repo> worktree add --detach <path> <ref>` where `<ref>` is `origin/<base>` if it exists, else `<base>`; record the row.
4. If the project has a setup command and the worktree was just created, run it in the worktree through the existing runner (`$SHELL -lc`, own process group, killed on timeout/quit, output capped), with the project's setup timeout. It is human-written text like a launcher; only Matias edits it, no placeholders. It does **not** run again when a worktree is reused. Its output is stored on the launch run (prefixed "setup:"). Mark the workspace `setup_ok` only on exit 0; a reused workspace without `setup_ok` runs setup again.
5. Any git or setup failure → the run ends **failed** with the first stderr line, the existing failure notification, no launcher started.
6. Run the launcher with `current_dir = worktree`.

The worktree is **detached**: the agent creates its own branch (the prompt says so). Because it is a worktree, git itself refuses to check out a branch that is checked out in Matias's checkout (e.g. PDS-1194) — a useful extra guard.

**Removing**
- *Automatic*: when a task becomes **done** or **cancelled**, and also when a launch ends and its task is already done/cancelled (an agent often completes the task before its process exits — never remove a worktree under a running launch). Runs outside the transaction, after the change commits; also swept once at startup for tasks closed while the app was off.
- *Guard*: keep it (set `keep_reason`, notify once: "Kept workspace for #37: 2 unpushed commits") if `git -C <wt> status --porcelain` is non-empty or `git -C <wt> rev-list --count HEAD --not --remotes` > 0. Otherwise `git -C <repo> worktree remove <path>` then `git -C <repo> worktree prune`, and set `removed_at`.
- *Manual*: **Remove** in the panel (human only; refused while a launch runs). If the guard would keep it, the button becomes an inline ConfirmButton "Remove anyway (2 unpushed commits)" → `worktree remove --force`.
- If the folder is already gone, the row is just marked removed.
- *Deleting a task* with a live workspace is refused: "remove its workspace first" *(my call; keeps the never-lose-work rule and the FK simple)*.
- *Continued sessions* *(Matias's decision)*: having pressed Continue in Terminal does not keep a workspace. When the task reaches done (or cancelled) it is removed like any other; only the unpushed/uncommitted guard keeps it. An open Terminal there is simply left in a deleted folder.
- Reopening a done task does not recreate anything; the next launch creates a fresh worktree.

**Open** reveals the folder in Finder (Tauri opener).

### 6.5 Saved sessions (item 10)

`launch_runs` gains `session_id` (nullable) and `workspace_id` (nullable FK to `task_workspaces`). `session_id` is set in `fire()` only if the launcher command contains `{session_id}`.

- **Read**: a Tauri command finds `~/.claude/projects/*/<session_id>.jsonl` (glob on the file name; don't reimplement Claude's folder-name encoding), parses JSONL and returns a simplified list: user text, assistant text in full, tool calls as collapsed rows (tool name + one-line input summary, expandable), tool results collapsed. Unknown entry types are skipped. If the file is missing: "Transcript no longer available". Read-only, opened as an overlay from the run row; works after the worktree is gone. Large transcripts: render the last N entries with "show earlier" (builder picks N).
- **Continue in Terminal**: shown only while the task is open or in progress and the run's workspace is live; disabled while a launch for the task is running. Once the task is done or cancelled (or the workspace is gone) the button is **hidden** and only **Read** remains *(Matias's decision)*. Opens Terminal.app running `cd '<worktree>' && claude --resume <session_id>` (path quoted by the app; both values app-made). Via AppleScript `tell application "Terminal" to do script …` or a temporary `.command` file — builder's choice. This is an interactive session Matias drives; the launcher's `--allowedTools` don't apply. It also gets the MCP via `--mcp-config`: the app mints a token with the **same name** as the run's (`launch #12 (code)`, so the resumed agent keeps its identity and claim), writes the config file, and both are deleted when the workspace is removed or the task closes (cleanup sweep). Pressing Continue again reuses that token and file.
- `source.session_url` is untouched: it is where the task came from, not a launch.

### 6.6 Agent work panel

In the task detail, after the Hand off panel; replaces the current "Came from" block and the launch list now in the Hand off panel.

```
┌ Agent work ───────────────────────────────────────────────┐
│ Came from   ~/work/london · PDS-1194 · session ↗          │
│             "split from #31 while fixing login"           │
│ Project     London  (repo ~/work/london, base main)       │
│ Workspace   …/worktrees/london-2/task-37   [Open] [Remove]│
│             kept: 2 unpushed commits                      │
│ Launches                                                  │
│  #2 code + tests · today 14:02 · incomplete  [Read] [Continue in Terminal] │
│  #1 code + tests · today 11:40 · failed: timeout   [Read]  │
└───────────────────────────────────────────────────────────┘
```

- **Came from** = the four `source` fields (as today's block).
- **Project** = name + repo summary, or "not set up" with a link to Projects, or nothing if the task has no project.
- **Workspace** = live workspace(s) with Open/Remove and any keep reason; removed ones are not shown.
- **Launches** = existing run history (trigger, launcher, outcome, output) plus Read, and Continue only on open/in-progress tasks with a live workspace.
- Hidden when all sections are empty. Uses the existing panel styling and tokens.

### 6.7 Data & migration (`007_launch_workspace.sql`)
- `projects(id, name UNIQUE, repo_path, base_branch, extra_dirs TEXT /*json array*/, setup_command, setup_timeout_secs, default_launcher_id, created_at, updated_at)`; seeded from distinct task `project` values.
- `launchers`: add `project_id INTEGER REFERENCES projects(id)`, `needs_repo INTEGER NOT NULL DEFAULT 0`; replace the global `UNIQUE(name)` with the scoped rule in §6.2 (enforced in the service; a partial unique index per scope where SQLite allows).
- `launch_runs`: add `session_id TEXT`, `workspace_id INTEGER`.
- `task_workspaces` as in §6.4, plus `setup_ok`.
- `agent_tokens`: add `launch_run_id INTEGER` (per-run tokens, hidden from Settings) and `workspace_id INTEGER` (Continue tokens).
- `tasks`: add `handoff_project_id` (pinned at arming, §6.2).
- Starter launchers as in §6.3.
- Activity log: project create/edit/rename/delete, workspace created/kept/removed (actor `system` for automatic ones).

## 7. What's left to the builder
- Exact module layout (suggest `dotic-core/src/workspace.rs` for git/worktree operations behind a trait so tests can fake git; real-git integration tests in a temp repo).
- Exact `claude` flag quoting in the seeds, after the real launch test on the Mac.
- Transcript JSONL parsing details and the paging size.
- AppleScript vs `.command` for Continue in Terminal.
- Projects screen layout within the existing "workbench" style.

## 8. Testing
- Worktree: created detached from `origin/<base>` / `<base>`; reused on re-launch; never created in or touching the main checkout (assert main checkout's HEAD/branch/status unchanged); git failure → failed run, launcher not started.
- Cleanup: removed on done/cancelled; kept with dirty tree or unpushed commits; not removed while a launch runs, then removed when it ends; startup sweep; Remove anyway.
- Safety: a task with `source.repo_path` pointing elsewhere and no project still runs per the launcher's own config; an agent can't create/edit projects or launchers; `needs_repo` refusal; paths with spaces and quotes in `{add_dirs}` stay one argument each.
- Setup command: runs once on create, not on reuse, re-runs if it failed before; failure/timeout → failed run, launcher not started.
- Pinning: agent changes `project` after arming → launch refused.
- Per-run MCP: token minted only with `{mcp_config}`, config file 0600 with the current port, token and file gone after the run (incl. interrupted runs at startup); Continue token reused, deleted with the workspace; per-run tokens hidden from Settings.
- Placeholders and session id recorded; Read with fixture JSONL; missing transcript.
- Migration on a copy of a v1 DB: projects seeded; non-seed launchers in General and unchanged; both 005 seeds upgraded in place and disabled (edited or not), old rows in the activity log, default flag cleared if set.
- UI: Projects tab CRUD, copy launcher, panel sections hidden/shown, Continue hidden on done/cancelled or without a workspace and disabled while a launch runs.
