# Task lifecycle: ready/done checks, blockers, Awaiting review, PR merge → done

Roadmap project B (items 3, 5, 7, 8) from `claude/agent-feedback-roadmap.md`. Builds on feat/v1 at c62f6f9 (launch workspace merged).

## 1. Intent

Agent hand-offs should run end to end without Matias babysitting them:

1. A task waits until it is actually ready: another task is done, a GitHub PR is merged, and/or a command check matches.
2. It hands off to an agent.
3. The agent's work lands in **Awaiting review**, with the PR linked.
4. When the PR merges, the app closes the task itself. No agent is involved; the app reads the state through `gh`.

The feedback behind this:

- **#37:** the single check slot ended up holding the *completion* condition as the hand-off trigger.
- **#31** waited on #30, and **#37** waited on PR #2173. There was no way to say so.
- **#33** mixed human and agent work and had to be split by hand.
- "Needs review" was deferred in the hand-off spec.

## 2. Goals

- **G1. Separate checks for "ready" and "done".** Each task has at most one *ready* check (it can hand off) and at most one *done* check (it notifies or completes).
- **G2. Blockers.** A task can be "blocked by" other tasks and/or GitHub PRs. Matias sets them in the UI. Agents set them over MCP.
- **G3. Status `awaiting_review`** and a **PR link** field on tasks.
- **G4. The app polls GitHub through Matias's logged-in `gh`.**
  - A merged PR completes a task in Awaiting review and clears blockers.
  - A PR closed without merging sends the task back to Open.
- **G5. A per-task "Review before done" toggle.** It defaults from the project.
- **G6. Subtasks (item 8) are sibling tasks linked by blockers.** No parent/child structure.

## 3. Non-goals

- Parent/child subtasks, nesting, or grouping under a parent. Matias chose linked siblings "for now".
- Hosts other than GitHub, an integrations layer, GitHub tokens or API clients of our own, and webhooks. Only the `gh` CLI is used.
- CI status, review requests, flipping a draft PR to ready, or anything else the app writes to GitHub. The app only **reads** PR state.
- Roadmap project C: structured agent fields, branch-name validation, duplicate warnings.

## 4. Anti-goals (a failure even if it works)

- **Agents freeing themselves.** An agent removes its own blocker, or turns review off, without Matias.
- **Completing work that didn't merge.** The app marks a task done when its PR was closed unmerged, or when `gh` failed.
- **Breaking existing hand-offs.** Check-triggered hand-offs that work today stop working after the upgrade.
- **Hammering GitHub.** Polling often enough to hit rate limits, or polling PRs nobody is waiting on.
- **A noisy app.** A notification on every poll, or a `gh` failure.

## 5. Constraints

- **Existing rules stay:**
  - New tasks are human-only.
  - Agents may tighten but never loosen (§8 applies this to blockers and review).
  - Every agent-proposed check is pending until a human approves that exact definition (hash-bound).
  - Agents never arm hand-offs.
  - Checks stop at the task's due time.
- **SQLite migration `008_task_lifecycle.sql`.** Store::init already runs migrations with foreign keys OFF and checks FKs afterwards (see 007).
- **`gh` runs the same way checks run:** `$SHELL -lc`, so the macOS login PATH applies. The app's own PATH is minimal on macOS.
- **macOS webview gotchas** from earlier work still apply: no `window.confirm` (use ConfirmButton), and date inputs are uncontrolled.

## 6. Approaches considered

1. **Two check slots, "ready" and "done", plus blockers and PRs as new tables. Chosen by Matias.**
   - `checks` gets a `role` column. The uniqueness rule becomes one check per (task, role).
   - Check approval, hashing, the runner and history carry over unchanged.
   - Command-based ready conditions ("hand off when CI is green") keep working.
   - Cost: two check panels in the detail view, and `role` on `propose_check`.
2. **Blockers are the only ready condition; the single check becomes the done check.**
   - Smallest change.
   - Removes "hand off when this command matches", which works today, and existing check-triggered hand-offs would have to be disarmed.
   - Rejected for that reason.
3. **One general conditions table** (blockers, PRs and commands as rows with role and kind).
   - Tidiest long term.
   - Rewrites working check approval and runner code for no new behaviour.
   - Rejected.

## 7. Data model

### 7.1 Migration 008

**`checks`.** Rebuild it to drop `UNIQUE(task_id)` and add `role TEXT NOT NULL` (`ready` | `done`), with a unique index on `(task_id, role)`. Keep ids, so `check_runs` stays valid.

- Existing checks with `notify_mode = on_match_handoff` get `role = 'ready'`.
- All others get `role = 'done'`.
- Behaviour is unchanged for every existing check (see §9).

**`tasks`**, three new columns:

- `pr_url TEXT`: canonical `https://github.com/<owner>/<repo>/pull/<n>`, or NULL.
- `review_required INTEGER NOT NULL DEFAULT 0`
- `unblocked_notified INTEGER NOT NULL DEFAULT 0`: a builder's helper for the one-shot notification. The builder may model this differently.

**`projects`.** Add `review_agent_work INTEGER NOT NULL DEFAULT 0`. Backfill it to 1 where `repo_path IS NOT NULL`.

**`task_blockers`:**

```
id INTEGER PK, task_id INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
kind TEXT NOT NULL,                 -- 'task' | 'pr'
blocker_task_id INTEGER REFERENCES tasks(id),   -- kind='task'
pr_url TEXT,                        -- kind='pr', canonical form
added_by TEXT NOT NULL, added_at TEXT NOT NULL
UNIQUE(task_id, blocker_task_id), UNIQUE(task_id, pr_url)
```

**`pull_requests`**, one row per canonical URL that anything references:

```
pr_url TEXT PK, state TEXT NOT NULL,   -- 'unknown' | 'open' | 'merged' | 'closed'
is_draft INTEGER, merged_at TEXT, last_checked_at TEXT,
last_error TEXT, error_notified INTEGER NOT NULL DEFAULT 0
```

Rows nothing references any more may be left or swept; that's the builder's call.

### 7.2 Status

`Status` gains `AwaitingReview` (`awaiting_review`). It is non-terminal. In the UI it counts in the **Open** view, next to `in_progress`.

### 7.3 PR references

All three are accepted wherever a PR is given (the PR field, PR blockers, MCP):

- the full URL `https://github.com/o/r/pull/123` (trailing path or query is ignored)
- `o/r#123`
- a bare `#123` or `123` **only** on a task whose project has a repo with a GitHub `origin`, resolved from `git remote get-url origin`

Anything else is rejected with a clear message. They are stored in canonical URL form.

## 8. Behaviour

### 8.1 Blockers

**Clearing:**

- A **task blocker** clears when that task is `done`.
- A **PR blocker** clears when the PR is `merged`.
- A task is **blocked** while any blocker is uncleared. `blocked` and each blocker's state are derived, never stored.

**Abandoned blockers.** A cancelled blocker task, or a PR closed unmerged, does **not** clear. The blocked task stays blocked, and Matias gets one notification ("#31's blocker #30 was cancelled", "#37's blocker PR o/r#2173 was closed without merging") so he can decide.

**Deleting a blocker task** is refused while it blocks any task that isn't done or cancelled. The message names those tasks and says to remove the blocker or cancel instead. This is my call, so deletion can't silently unblock anything.

**Cycles:**

- A task-blocker cycle is refused when it is set, with the path in the error.
- A task can't block itself.

**Who can add and remove blockers:**

- **Human:** can add or remove any blocker, any time.
- **Agent adding** (restrictive): applied directly on any task the agent can see.
- **Agent removing:**
  - on a human-only task, it becomes an **edit proposal**: a new proposable field, `blockers_removed`, which is a set of blocker references;
  - on an agent-ok task, it is **refused** ("ask the human in a comment").
  - My call, extending "agents never loosen": item 7 lets the MCP *set* blockers, and nothing asked for agents to unblock themselves.

**What being blocked stops:**

- `claim_task` is refused ("blocked by #30, PR o/r#2173").
- Both checks pause, the ready check and the done check (see "Checks pause while the task is held" below).
- A time hand-off that comes due while the task is blocked waits until it unblocks, then fires on the next tick.
- Matias's manual **Hand off now** still works. It sits behind a ConfirmButton that names the blockers. A human override is allowed.

**Checks pause while the task is held.** A task is *held* while it has at least one uncleared blocker or its status is `awaiting_review`. While it is held, both of its checks pause, whatever their notify mode (the ready check, and the done check including `on_match_complete` and plain reminders):

- The check is not due, and it doesn't run. **Run now** is refused: "#31 is blocked; its checks are paused" (or "is awaiting review").
- Its `next_run_at` isn't advanced. On the first tick after the hold lifts, it runs once to catch up, then follows its schedule.
- If the hold starts while a check's command is running, the run is stored in history, but `last_match` isn't updated, no notification is sent, and nothing hands off or completes. The next run after the hold lifts decides from the previous `last_match`, so a match then hands off or completes.
- A paused check is still approved. Pausing changes nothing about approval.
- Not affected: `remind_at` reminders, due-date notifications, and stop-at-due (it still applies as today). Command-less "When ready" checks and time hand-offs already wait while held.
- The check panels show "Paused while the task is blocked" (or "awaiting review") under each check, and Run now is disabled.

**Unblocked notification.** When the last blocker clears on a task that isn't terminal and has **no** armed hand-off, Matias gets one notification ("#31 is unblocked"). If a hand-off is armed, the hand-off notification covers it.

**Re-evaluation.** Blockers are re-checked:

- whenever a task's status changes (in the service, in the same transaction as the change)
- after each PR poll that changes a PR's state

**History.** Each blocker add or remove writes an activity entry on the blocked task. Clearing writes `blocker_cleared` (actor `system`).

### 8.2 Ready check and hand-off "when ready"

**A ready check** (role `ready`) is today's check with the same notify modes (`always`, `on_match`, `on_match_handoff`) and the same approval, hash and stop-at-due rules. There are two differences:

1. **It doesn't run while the task is held** (blocked or awaiting review; §8.1 "Checks pause while the task is held"). Its `next_run_at` isn't advanced, and it runs on the first tick after the hold lifts. A command-less ready check likewise waits while the task is in review.
2. **It may have no command** when `notify_mode = on_match_handoff`. That means "hand off as soon as the task is unblocked".
   - `schedule` is ignored for such a check. The builder may make `schedule` optional in `CheckDef` **as long as existing definitions hash identically**: serde serialises `Some(x)` the same as `x`, so `skip_serializing_if = "Option::is_none"` keeps old hashes.
   - Validation: a command-less `on_match_handoff` check is only valid with role `ready`, and only on a task that has at least one blocker when it's created or approved. Otherwise it's refused: "nothing to wait for, use Hand off now".

**UI.** The Hand off panel gains a **"When ready"** row beside Now and Later:

- **No ready check yet:** "When ready" creates a command-less ready check with the chosen launcher. It is human-set, so it's approved as set, and it pins the project like any hand-off arm (launch workspace §pinning).
- **Ready check with a command:** the row reads "When ready (blockers cleared and \<check summary\> matches)". It edits that check's launcher.
- **Status line:** it shows what it's waiting on: "Waiting on #30 (in progress), PR o/r#2173 (open, checked 12 min ago)".

**Agents** propose "hand off when #30 is done" by adding the blocker and calling `propose_check` with `role: "ready"`, `notify_mode: "on_match_handoff"`, a launcher and no command. As today, it lands pending until Matias approves it.

**After the hand-off fires,** the ready check stops (`stopped_reason = handed_off`, as today).

### 8.3 Done check

A done check (role `done`) has notify modes `always`, `on_match` and a new **`on_match_complete`**.

- `on_match_complete`: on the first match, the task becomes `done` (actor `system`, activity action `check_completed`, naming the check). Matias gets a notification.
  - This applies whatever the task's policy or review toggle. A human approved that exact definition, so it *is* the verification.
  - It requires a command.
- **When it runs:** on its schedule whenever the task is non-terminal and not held. While the task is blocked or awaiting review it pauses like the ready check (§8.1 "Checks pause while the task is held") and catches up on the first tick after. It still stops at the due time, as today.
- **Hand-off has no effect on it.** It keeps running after a hand-off.
- Existing non-hand-off checks become done checks with their current mode, so nothing changes for them.

### 8.4 PR link and Awaiting review

**The `pr_url` field:**

- **Human:** sets it in the detail view.
- **Agent on an agent-ok task:** sets it via `update_task`.
- **Agent on a human-only task:** it is proposable (it's a new `ProposalField::PrUrl`).
- Setting it **doesn't** change status by itself, so an agent can link the draft PR mid-run. Setting it starts polling that PR immediately, then on the interval.

**Entering `awaiting_review`:**

1. **An agent's `complete_task` on an agent-ok task** goes to `awaiting_review` instead of `done` when `review_required` is on **or** `pr_url` is set. The tool's reply says so: "Moved to Awaiting review (PR linked); the human or the PR merge will close it."
   - With review off and no PR, it goes straight to `done`, as today.
   - On human-only tasks nothing changes: the edit proposal already is the review.
2. **A human** can pick Awaiting review from the status control at any time.
3. **An agent's `update_task` with `status: "awaiting_review"`:**
   - on an agent-ok task it is allowed (its own claim is released);
   - on a human-only task it is proposable.
   - Agents can't move a task *out* of awaiting_review except back to `open` on agent-ok tasks (e.g. "I found a problem").

**Entering the status:**

- **Releases any claim.** Claims are refused while in it.
- Writes activity.
- Sends no notification if a PR is linked (the merge will close it).
- If no PR is linked, Matias gets one notification ("#37 is ready for your review").

**Leaving the status:**

- **Matias marks it done.**
- **Matias reopens it** (`open`).
- **The PR is merged:** the task goes `done` (actor `system`, action `pr_merged`). Notification: "#37 done (PR merged)".
- **The PR is closed without merging:** the task goes `open` (actor `system`, action `pr_closed`). Notification: "#37's PR was closed without merging; back to Open". Policy and hand-off state are unchanged.

**The PR's state is already known when a task enters awaiting_review** (my call; it closes a dead end the builder check found). Entering the status reads the cached PR state in the same transaction:

- **already merged:** go straight to `done` (action `pr_merged`)
- **already closed:** go to `open` (action `pr_closed`), with the usual notification
- **unknown, or never checked:** stay, and poll right away

Setting `pr_url` to a PR that is already in the cache doesn't change status. It reuses the cached state, and that state is applied on entering review as above.

**Changing a linked PR** (my call):

- An agent may set `pr_url` while it is empty.
- An agent replacing or clearing a set `pr_url` counts as loosening:
  - on a human-only task it becomes a proposal
  - on an agent-ok task it is refused ("ask the human in a comment")

**A PR closed without merging while the task isn't in awaiting_review:** no status change. Matias gets one notification ("#37's PR was closed without merging").

**A merged PR while the task isn't in awaiting_review** (open or in progress): no status change. Matias gets one notification ("#37's PR merged but the task is still in progress"). It clears any PR blockers on *other* tasks as normal.

**Launch outcomes** (from agent hand-off): a run that ends with the task `done` **or** `awaiting_review` is **completed**. Everything else is unchanged.

### 8.5 Polling GitHub

**What gets polled.** A PR is polled only while either of these holds:

- some task with that `pr_url` is non-terminal
- some uncleared PR blocker on a non-terminal task references it

Polling also stops once its state is `merged` or `closed`. A closed PR is re-checked only when someone presses Check now, since it might have been reopened.

**The command:** `gh pr view <url> --json state,isDraft,mergedAt`, via `$SHELL -lc`, with a 30 s timeout. GitHub's state `MERGED`/`CLOSED`/`OPEN` maps directly.

**Interval:**

- **Default 60 minutes.** It's a new Settings value, `pr_poll_minutes`, from 5 to 1440 and validated, stored with the other settings in `src-tauri/src/settings.rs`.
- Each PR is checked when `now - last_checked_at >= interval`, on the existing scheduler tick.
- PRs are polled one at a time, so at most one `gh` process runs.

**"Check now":**

- It sits on the PR field and on each PR blocker.
- It polls that PR immediately, outside the interval.
- It's also exposed as a Tauri command. It is **not** exposed over MCP.

**Errors** (gh missing, not logged in, offline, timeout, PR not found):

- **The UI:** the PR's row shows "Can't check: \<first stderr line\>" and the time.
- **Matias is notified once** per error streak (`error_notified`). It resets on the next success.
- **The state is unchanged.** An error never completes or reopens anything.

### 8.6 Review toggle

**What it is:** `review_required` on the task, labelled **"Review before done"** in the detail view, next to "Who can work on it".

**The default** comes from the task's project `review_agent_work` when the task is created:

- the migration backfills it to on for projects with a repo
- General and tasks with no project start off
- changing a task's project later doesn't change its toggle

The Projects tab gains this setting on each project.

**Who can change it:**

- **Human:** can flip it freely.
- **Agent turning it on:** applied directly.
- **Agent turning it off:**
  - on a human-only task it's proposable (`ProposalField::ReviewRequired`)
  - on an agent-ok task it's refused, by the same rule as blockers

### 8.7 Notifications

New kinds:

- unblocked
- blocker abandoned
- ready for review
- PR merged → done
- PR closed → open
- PR merged while not in review
- `gh` check failing
- done-check completed

They form one **lifecycle** batch: more than 3 at once become one summary, using the existing batching. Hand-off notifications stay individual, as today.

## 9. Migration and compatibility

- Every existing check keeps its exact definition and hash, so approvals survive.
  - `on_match_handoff` checks become `ready`. They behave as before, because their tasks have no blockers.
  - All other checks become `done`.
- `awaiting_review` is new. No existing task gets it.
- **Who merged a PR.** Matias's decision: **any merge counts as the review.** Agents run under his `gh` login, so the app can't tell who merged. The guard is in the launchers instead:
  - The 007 starters already allow only `Bash(gh pr create:*)` and `Bash(gh pr view:*)`, so they can't merge. Keep it that way.
  - The **Projects tab warns** on any enabled launcher whose command could merge:
    - its `--allowedTools` contains a `gh` grant broader than `gh pr create`/`gh pr view`/`gh pr list`/`gh pr diff` (for example `Bash(gh:*)`, `Bash(gh pr:*)`, `Bash(gh pr merge:*)`)
    - it contains an unscoped `Bash`
    - it uses `--dangerously-skip-permissions`
  - The warning text: "This launcher can merge PRs; a merge closes tasks that need your review." It is a warning, not a block. The old `git + gh` seed, if Matias kept it, triggers it.
  - The builder may also add `--disallowedTools "Bash(gh pr merge:*)"` to the pristine starters as belt and braces.
- **Starter launchers.** Update the prompt text of the **pristine** starters (the same "unchanged since seeded" test 007 uses) from "comment the draft PR link" to "set the task's `pr_url` with update_task, then complete the task". Leave launchers Matias edited alone. Log the change in activity, as 007 does.

## 10. MCP

**`create_task` / `update_task`:**

- `blocked_by_add: [ref]` and `blocked_by_remove: [ref]`. A ref is `"#30"`/`"30"` for a task, or any PR form from §7.3.
  - A ref that is a bare number is a **task** id here. Use `o/r#n` or the full URL for PRs, since bare numbers would be ambiguous.
- `pr_url: string | null`
- `review_required: bool`
- `status` accepts `awaiting_review`, subject to §8.4.
- An inline check in `create_task` takes `role`.

**`propose_check`:**

- It takes `role: "ready" | "done"`.
  - If it's omitted: `ready` when `notify_mode` is `on_match_handoff`, otherwise `done`. That keeps existing agent calls working.
- `notify_mode` accepts `on_match_complete` (done checks only).
- A proposal replaces the pending/approved check *of that role* only.

**`get_task` returns:**

- `blocked: bool`
- `blockers: [{ kind, ref, state, cleared }]`
- `pr: { url, state, is_draft, last_checked_at, last_error } | null`
- `review_required`
- `checks: { ready?, done? }`

`check` becomes `checks`. Since rmcp tools reject unknown args but we control the output shape, the builder decides whether to also keep a deprecated `check` field.

**`list_tasks`:**

- the status filter accepts `awaiting_review`
- new optional filter `blocked: bool`

**Unchanged:** `list_projects` shows each project's `review_agent_work`.

**Errors and refusals** use the plain-text style of the existing tools. Proposals return the existing "Pending human approval — NOT applied yet."

## 11. Desktop UI

**Rail.** A new view, **Review** (role=tab, with count), between In progress and Agent-ok. Its hint: "Waiting on you or on a PR merge".

**List row note line:**

- violet "Blocked by #30, PR o/r#2173" while blocked
- amber "Ready for your review" when awaiting_review with no PR (amber = needs you)
- neutral "PR o/r#2173 · open/draft/merged" when a PR is linked
- red-ish "PR check failing" on a `gh` error

**Detail view:**

- the status chip gains Awaiting review
- **Fields:** a **PR** field with a state chip, "checked N min ago", and **Check now**
- **"Review before done"** toggle
- **Ready when** panel:
  - the blockers list, each with its state and a remove ×
  - "Add blocker", which takes `#id` (with the task-search matcher from `ui/src/search.ts` for picking) or a PR ref
  - the ready check (existing CheckEditor/CheckDetails with role `ready`)
- **Done when** panel: the done check (CheckEditor with role `done`, offering "Complete the task" as the on-match action)
- **Hand off** panel: gains "When ready" (§8.2)

**Approvals.** Proposals show the new fields readably ("Remove blocker #30", "PR → o/r#2173", "Turn off review"). Check approvals show the role.

**Settings.** "Check GitHub PRs every [60] minutes".

**Projects.** Each project gets "Review agent work by default". Each launcher that can merge PRs shows the warning described in §9.

## 12. Left to the builder

- Module layout. For example `blockers.rs`, `prs.rs`, `service/lifecycle.rs`, and a `Gh` trait mirroring the `Git` trait so tests fake `gh`.
- Exact copy for notifications and errors, and the exact styling (reuse existing tokens; violet = agent, amber = needs you).
- Whether to sweep unreferenced `pull_requests` rows.
- Whether `get_task` keeps a deprecated `check` field.
- Test plan. Follow the existing pattern: Rust integration tests per area, plus vitest for components. Cover:
  - migration 008 on a DB with both kinds of checks
  - cycle refusal
  - agent tighten/loosen rules
  - merged/closed/error polling
  - the launch outcome for awaiting_review
  - command-less ready hand-off on unblock
