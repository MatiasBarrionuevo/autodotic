# Agent task fields and create-time checks: ticket, branch, out of scope, duplicate check

Roadmap project C (items 6, 11) from `claude/agent-feedback-roadmap.md`. Builds on feat/v1 at bc0e049 (launch workspace and task lifecycle merged).

## 1. Intent

Tasks that agents leave behind for later should carry what the next agent needs to start cleanly, and agents should stop filing the same work twice.

The feedback behind this:

- **#37** carried a branch name that git rejects. Nothing checked it until an agent tried to use it.
- **#27 and #37** described the same work in different words. Both were created, and the cleanup fell to Matias, since agents can't cancel or delete tasks.
- Agents asked for structured fields (repo, base branch, branch name, PR target, out of scope) instead of free text in notes.

What is already covered and stays as it is:

- **Repo and base branch come from the task's project.** Each hand-off runs in its own worktree from `origin/<project base>` (launch workspace, project A).
- **PR target = the project's base branch.** Matias decided: no per-task base or PR target. Stacked work waits on "blocked by PR" (project B) instead of building on an unmerged branch.

## 2. Goals

- **G1. The task decides its branch.** A task carries a branch name. At hand-off, the app creates the worktree *on that branch* instead of detached. The launched agent commits there and pushes it. This replaces project A's "the agent picks its branch name".
- **G2. One naming convention, enforced.** Every branch is `{name}/{ticket}_{title}`, e.g. `mbarrionuevo/PDS-1_fix-login-error`. Without a ticket it is `{name}/{title}`, e.g. `mbarrionuevo/fix-login-error`. The same convention holds for every repo.
- **G3. Ticket field.** Optional, Jira-style (`PDS-1`).
- **G4. Out of scope field.** Free text naming what the agent must not touch.
- **G5. Duplicate check before an agent's task is created.** The app finds similar tasks; the creating agent judges whether its task is the same work.
- **G6. A non-blocking "Similar: …" note** when Matias creates a task in quick add.

## 3. Non-goals

- Per-task base branch or PR target, and stacked PRs (Matias chose option 1).
- A per-project naming pattern (one convention for all repos).
- Deleting branches. The branch stays in the repo after the worktree is removed.
- Duplicate checks on `update_task`, or by the app on its own (no local embedding model).
- Ticket lookups against Jira, or validating that a ticket exists.
- Renaming a branch after its worktree exists.

## 4. Anti-goals (a failure even if it works)

- **An agent's work lands on a branch that breaks the convention**, or on a branch git rejects.
- **The app touches Matias's own checkout or his own branches.** For example: checking out a branch that is checked out in his London checkout, or resetting an existing branch.
- **The duplicate check creates a task anyway** when the agent hasn't acknowledged the candidates. Or the opposite: it refuses so often, with irrelevant candidates, that agents learn to pass every id blindly.
- **A refused create leaves partial state** (blockers, an inline check, a PR link).

## 5. Approaches considered (duplicate check)

The branch half has one sensible way given Matias's answers (option 2 of the first question: the task's branch is enforced, and the app creates the worktree on it). Its alternatives were a hint the agent may ignore, or dropping the field. The duplicate half had three:

1. **The creating agent decides (picked).** The app shortlists similar tasks and refuses the create until the agent acknowledges them by id. The agent, a language model, does the semantic match ("same work in different words", which is what #27/#37 were). It costs one extra call per create that finds candidates.
2. **A local embedding model decides.** It catches paraphrases for humans and agents alike. But it adds roughly 100 MB to the app, needs a tuned threshold, and gives false alarms.
3. **Warn after creating.** Easy, but agents can't cancel, so every duplicate becomes Matias's cleanup, which is exactly the #27/#37 problem.

Matias picked 1, with the non-blocking note for his own quick add.

## 6. Design

### 6.1 Data

Migration `010`:

- `tasks.ticket TEXT NULL`
- `tasks.branch TEXT NULL`
- `tasks.out_of_scope TEXT NOT NULL DEFAULT ''`

Existing tasks get nulls, an empty out of scope and no back-fill. Their branch is generated at hand-off (§6.4).

A **branch owner** setting (`{name}`, e.g. `mbarrionuevo`) is needed by the core when a task is created. Today's settings live in `src-tauri/settings.json`, which the core can't see. How the core gets the value is the builder's call. One option is a provider closure like `PollMinutes`; another is a core settings table. The constraints: it's live, changed in Settings, and it's empty by default. Allowed characters: `[a-z0-9][a-z0-9._-]*`.

### 6.2 Ticket

- Format: `^[A-Z][A-Z0-9]*-[0-9]+$`. Anything else is `Invalid` with an error that shows the expected form. Input is trimmed, and lowercase is upper-cased (`pds-1` becomes `PDS-1`).
- Agents set it in `create_task`. Matias sets it in task detail.
- Later edits follow the notes rules: a direct edit on an agent-ok task, a proposal on a human-only task. Add `Ticket` to `ProposalField`.

### 6.3 Branch name

**Generated name.** `{owner}/{ticket}_{slug}`, or `{owner}/{slug}` when there's no ticket.

`slug(title)` works like this:

1. Strip a leading ticket from the title if it matches the task's ticket (`"PDS-1 Fix login"` becomes `"Fix login"`, so the ticket isn't repeated), plus any following separator (`:`, `-`, space).
2. Transliterate to ASCII. Accents go (`"Corrección"` becomes `correccion`); Matias writes in Spanish too.
3. Lowercase. Every run of other characters becomes one `-`. Trim `-` from both ends.
4. Cut to at most 50 characters at a `-` boundary when possible.
5. If the result is empty, use `task-<id>`.

The length is my call; it keeps the whole name readable in `git branch`.

**When it's set:**

- **At creation**, if the input has no branch and the owner is configured, the generated name is stored.
- **At hand-off**, if the task still has no branch (an old task, or the owner was unset at creation), it is generated from the current title and stored (actor `system`, action `branch_set`).
- **Title edits don't change a stored branch.** The branch is stable once written; Matias can edit it until it's locked.

**A branch someone writes** (agent in `create_task`, or Matias in detail) must pass both checks, or the call is `Invalid` and nothing is created:

1. **The pattern:** `^<owner>/(<TICKET>_)?[a-z0-9]+(-[a-z0-9]+)*$`. If the task has a ticket, the branch's ticket part must be that ticket (my call: a mismatch is almost always a mistake). A branch without a ticket part is allowed even when the task has one.
2. **`git check-ref-format --branch <name>`,** whose output must equal the input, as `check_base` already does for base branches. The pattern already keeps out nearly everything this check would reject. It stays because Matias asked for it. If git can't run at creation time, the pattern alone decides (my call).

When the owner isn't configured, a written branch can't be checked, so it's refused with "Set your branch prefix in Settings first."

**One task per branch.** No two tasks (cancelled ones excepted) may hold the same branch: a partial unique index on `tasks.branch`. A written branch that another task holds is `Invalid` ("#27 already uses this branch"). A *generated* name that collides gets `-<id>` appended to the slug, which still matches the pattern. That's my call.

**Generated vs written.** `tasks.branch_generated INTEGER NOT NULL DEFAULT 0` records whether the app made the name. When the ticket changes, or the owner setting changes, a *generated*, unlocked branch is regenerated (actor `system`, action `branch_set`). A *written* one is left alone. At hand-off the stored branch is checked against the current rules:
- A generated one that no longer matches is regenerated.
- A written one that no longer matches fails the launch with "#N: branch X doesn't match your branch convention; edit it". Ticket edits are never refused because of the branch.

That's my call.

**Lock.** Once the task has a live workspace (a `task_workspaces` row with `removed_at` null), the branch can't change: "the branch is in use by the task's workspace; remove the workspace first". After removal it can change again. The next hand-off then creates a fresh worktree on the new name.

Later edits follow the notes rules (direct on agent-ok, proposal on human-only); add `Branch` to `ProposalField`. The lock is checked again when a proposal is approved.

### 6.4 Hand-off: a worktree on the branch

This changes `workspace::ensure_worktree` and its caller in `scheduler.rs` for repo projects:

- **No owner configured:** the launch fails with notification "#N: set your branch prefix in Settings before handing off repo tasks". My call: a one-time setup, rather than keeping a second, detached code path alive.
- **Branch empty:** generate it and store it (§6.3).
- **Best-effort fetch** of `origin <base>` and `origin <branch>`.
- **Reusing our worktree** (it exists and is ours): keep it, as today. If it's on a different branch or detached (made before this change), keep it as it is. Don't switch branches under work in progress. The prompt (§6.6) tells the agent to read its branch from `get_task`; the builder decides whether a mismatch shows a line in the Agent work panel.
- **New worktree, by the branch's state:**
  - **Checked out in any other worktree** (Matias's checkout included; see `git worktree list --porcelain`): fail the launch with "#N: branch X is checked out at <path>". Never force it.
  - **Local branch exists:** `git worktree add <path> <branch>`, and never reset it. Compare it with `origin/<branch>` first, when that exists:
    - **Equal or ahead:** use the local branch.
    - **Strictly behind:** fast-forward the branch ref (`git branch -f` is safe only when it's checked out nowhere, which was already checked above), then add.
    - **Diverged:** fail the launch with "#N: branch X has diverged from origin; reconcile it first".
    
    That's my call. Whether to use a branch at all if the app didn't create it: see §6.4a.
  - **Only `origin/<branch>` exists:** `git worktree add --track -b <branch> <path> origin/<branch>`.
  - **Neither exists:** `git worktree add -b <branch> <path> origin/<base>`, falling back to local `<base>` as today.
  - The stale-registration `--force` case stays as today, for our own path only.
- **`task_workspaces`** gains `branch TEXT` (the branch the worktree was made on, null for old detached ones). `base_ref` keeps meaning "the start point".
- **Cleanup** is unchanged. The unpushed check (`rev-list HEAD --not --remotes`) and the dirty check already cover a branch. `git worktree remove` leaves the branch in the repo.

### 6.4a Only branches made for this task (Matias decided)

The app uses an existing branch, local or `origin/`, only if it made that branch for this same task. That means a `task_workspaces` row of this task, current or removed, has that `branch`. Otherwise the launch fails with "#N: branch X already exists and wasn't made for this task; rename the task's branch". This applies to generated and written names alike. It keeps agents off Matias's own `mbarrionuevo/…` branches and off branches of other tasks, and the cases in §6.4 about an existing branch only apply after this check passes.

The create/edit check (§6.3) doesn't look at git for existing branches; the hand-off check is the guard. Whether also to warn at create time when the branch already exists in the project repo is the builder's call.

### 6.5 Out of scope

- It is free text. Agents set it in `create_task`.
- Edits follow the notes rules; add `OutOfScope` to `ProposalField`.
- Task detail shows it under Notes as an "Out of scope" field, empty by default.

### 6.6 Starter prompt

Migration `010` rewrites starters whose text is unchanged from 009. The same rule as R12: edited or copied starters are left alone, and the README tells Matias what to change by hand.

- Replace "create a new branch here for your work" with "you are on the task's branch (see `branch` in get_task); commit there and push that branch. Do not create or switch branches."
- Add: "The task's `out_of_scope` lists what not to touch: comment on the task instead of doing it."

A `{branch}` placeholder is the builder's call. The prompt above works without one.

### 6.7 Duplicate check (agents)

**When:** every agent `create_task`. Humans aren't refused (see §6.8). The System actor skips it.

**Candidates.** Up to 5 tasks, found inside the create transaction, before anything is written:

- **Statuses:** open, in progress, awaiting review, plus done in the last 14 days. That was my call: the duplicate may already be finished.
- **Scope:** the new task's project (after `autofill_project`), plus any task with the same ticket in any project. With no project, all projects.
- **Order:**
  1. Same ticket first.
  2. Then by text similarity of title + notes + out of scope against the new task's title + notes. SQLite FTS5 with bm25 is available (rusqlite `bundled`); an FTS table over tasks, kept in sync by triggers, is the builder's call, as is any simpler token overlap.
- **Relevance floor.** It keeps irrelevant candidates out (anti-goal). The builder sets it so that one shared common word isn't enough, and stop words are dropped. Tests should include the #27/#37 shape: a shared component name and different verbs, which must match. Unrelated tasks in the same project must not match.

**Refusal.** If any candidate isn't in the call's `checked_duplicates`, nothing is created: no task, no inline check, no blockers, no PR link. The tool returns a normal (non-error) result that starts "NOT created:" and lists each candidate as `{id, title, status, project, ticket}`, followed by:

> "If your task is different work, call create_task again with the same arguments plus checked_duplicates: [ids]. If it is the same work, add a comment on that task instead (or propose edits to it)."

Whether this is a tool error or a structured result is the builder's call. It must not read as success, and the agent must get the list.

**Acknowledged.** `checked_duplicates: [i64]` covers candidates by id. A retry only refuses again if a candidate *not* in the list turns up (for example, one created in the meantime), and the refusal lists only the unchecked ones. Ids that aren't candidates are ignored. The created task's history records `checked_duplicates` in its `created` activity, so Matias can see what the agent waved through.

### 6.8 Similar tasks (Matias, quick add)

After quick add creates a task, the status line that already says `Added "X"` gains "Similar: #27 Fix login on Safari" (up to 3, each opens that task), using the same candidate search excluding the new task. It doesn't block anything, and there's no extra click when nothing matches. Exposed as a Tauri command, `similar_tasks(task_id)`.

### 6.9 MCP surface

- `create_task`: `ticket`, `branch`, `out_of_scope`, `checked_duplicates`.
- `update_task`: `ticket`, `branch`, `out_of_scope` (rules above).
- `get_task` and `list_tasks` entries: `ticket`, `branch`, `out_of_scope`.
- `list_tasks`: a `ticket` filter.
- Descriptions tell agents the branch is generated when omitted and must follow `{owner}/{TICKET}_{slug}` when given. Return the configured owner in the error, so the agent can fix the name.

### 6.10 UI

- **Task detail fields:** Ticket, Branch, Out of scope.
  - Branch shows the generated name as a placeholder when it's empty and the owner is set.
  - When locked, Branch is read-only with "In use by the workspace".
  - Errors show inline.
- **Agent work panel, Workspace section:** shows the branch.
- **Row note:** the ticket before the project, when set. That's my call.
- **Settings:** a "Branch prefix" field (the owner) with the example `mbarrionuevo/PDS-1_fix-login-error` rendered live.
- **Approvals:** labels for the three new proposal fields.

## 7. Left to the builder

- How the core reads the owner setting (§6.1).
- The FTS table versus simpler matching, and the relevance floor (§6.7), within the stated tests.
- Tool error versus structured result for the refusal (§6.7).
- A `{branch}` placeholder (§6.6).
- The transliteration crate or approach (§6.3).
- Whether a mismatched reused worktree shows a note (§6.4).

## 8. Calls Claude made (for Matias to check)

- Two tasks can't share a branch; a colliding generated name gets `-<id>`.
- A generated branch follows ticket and owner changes until it's locked; a written one doesn't. A written branch that has gone stale fails the hand-off.
- An existing local branch that is behind origin is fast-forwarded; one that has diverged fails the launch.

- The ticket regex is Jira-style; lowercase input is upper-cased.
- The slug is cut to 50 characters; accents are transliterated; a leading ticket is stripped from the title.
- A branch's ticket must match the task's ticket when both are present.
- Title edits don't rename a stored branch.
- A repo hand-off with no branch prefix configured fails, instead of falling back to a detached worktree.
- A branch checked out elsewhere fails the launch. An existing branch is used only if the app made it for this task (Matias's decision, §6.4a).
- Duplicate candidates include tasks done in the last 14 days, the same project plus the same ticket anywhere, and at most 5.
- Old detached worktrees are reused unchanged.
