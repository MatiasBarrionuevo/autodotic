# AuTo-DoTic

A menu-bar to-do app (Tauri 2 + Rust, React UI) that local AI agents can work
through MCP. It keeps your side tasks and agent leftovers in one place, and
lets agents propose scheduled shell checks that only run after you approve them.
All data stays on your machine.

**Download:** [latest release](https://github.com/MatiasBarrionuevo/autodotic/releases/latest) ·
**Website:** https://matiasbarrionuevo.github.io/autodotic/ ·
macOS and Linux · MIT license

New here? Start with the [getting-started guide](https://matiasbarrionuevo.github.io/autodotic/getting-started.html).
Feedback is very welcome: [open a feedback issue](https://github.com/MatiasBarrionuevo/autodotic/issues/new?template=feedback.yml).

## Build from source

- Rust (stable)
- Node 26 (see `.node-version`) and pnpm
- macOS: Xcode Command Line Tools (`xcode-select --install`)
- Linux: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf`

## Build and run

```sh
pnpm install                 # root: installs the Tauri CLI
pnpm --dir ui install
pnpm --dir ui build          # must come BEFORE any cargo build: generate_context! needs ui/dist
pnpm tauri dev               # dev run (starts the Vite dev server for you)
pnpm tauri build             # release bundle (.app on macOS)
```

Closing the window hides it; quit from the tray icon. Launch at login is on by
default.

## Connect an agent

1. Open Settings, create a token (for example `claude-code`) and copy it. It is shown once.
2. Add the server to your agent. For Claude Code:

```sh
claude mcp add --transport http auto-dotic http://127.0.0.1:47821/mcp \
  --header "Authorization: Bearer <token>"
```

The server listens on `127.0.0.1` only (default port `47821`, configurable in
Settings). Every request needs the bearer token, and requests with an unexpected
`Host` or `Origin` are rejected.

## The rules, in plain words

- Tasks are human-only by default, including tasks an agent creates. You flip a
  task to agent-ok to let agents work on it.
- Agents can only tighten a task's policy (agent-ok to human-only), never loosen it.
- A claim on a task expires after 2 hours; any action by the claiming agent renews it.
- On a human-only task, an agent's `update_task` / `complete_task` don't change
  the task's fields: they create an edit proposal ("Pending human approval — NOT
  applied yet"). A `source` or a policy tightening (to human-only) in the same
  call still applies directly. There is one proposal per task and agent; further
  edits merge into it. You approve or reject it in Approvals ("Proposed edits",
  with Approve all per agent) or in the task's banner. An agent can take its
  proposal back with `withdraw_proposal`, and an identical re-proposal after a
  rejection is refused ("add a comment instead"). A proposal can't be approved
  if any of the task's editable fields changed since it was proposed (a reminder
  firing only counts if the proposal changes the reminder). Open proposals close
  when the task is cancelled or becomes agent-ok.
- Agents never delete tasks, approve checks, manage tokens or change settings.
- A check's command never runs until you approve it. Editing an approved command
  (by anyone but you) sends it back to pending and it stops running.
- Alerts set to "on match" fire when the check goes from not-matching to
  matching, and once when it recovers, not on every run.
- If the app was asleep or closed, a missed check runs once and then continues
  on schedule from now; missed slots are not replayed.
- Agents see a check's full output only on agent-ok tasks.
- Every check stops running once the task's due time passes. Moving the due
  time later (or clearing it) resumes it. "Run now" still works past due, but a
  run past due never hands off.
- On a task that has a check, agents may only move the due time earlier, never
  later and never clear it.
- Agents can cancel a hand-off on any task, but they never arm one. The only way
  an agent can propose a hand-off is inside a proposed check, and that waits for
  your approval like any check.
- Every change is written to an append-only activity log with who did it.

## Hand-off and launchers

A hand-off sends a task to an agent for you, without you typing anything. Arm
one on a task with one of three triggers:

- **By hand**: on a human-only task, tick "launch agent", pick a launcher and
  press "Make agent-ok". An agent-ok task has no other manual hand-off button
  except "Launch again" after a failed or incomplete run.
- **At a time**: it fires once at the time you pick.
- **When a check matches**: it fires when the task's check starts matching.

A task has at most one armed hand-off. When one fires, any other on the task is
disarmed.

A **launcher** is the shell command that starts the agent. You write it and
approve it in the Projects tab; agents can see launchers but never create or edit them.
Only `{id}` is replaced, with the task's number (plus the app-managed
`{session_id}`, `{add_dirs}` and `{mcp_config}`). Task titles, notes and
anything an agent wrote never reach the shell. Any other `{` or `}` is literal,
and a command without `{id}` can't be saved. What the agent may do is decided by
the tool grants in the command itself (`--allowedTools`), so read them before you
enable a launcher. Three starters are included, all disabled after upgrade, and
they live under Projects → General:

- `read-only`: `Read,Grep,Glob` plus the AuTo-DoTic tools.
- `code`: `Read, Write, Edit, Grep, Glob, Bash(git:*), Bash(gh pr create:*),
  Bash(gh pr view:*)` plus the AuTo-DoTic tools, to push a branch and open a
  draft PR. `Bash(git:*)` allows any git subcommand (for example
  `push --force`); edit the launcher if you want it narrower.
- `code + tests`: like `code`, plus your test command. It contains the marker
  `<your test command>`; replace it (copy the launcher into a project and edit
  the copy) before it can be enabled.

All three starters need a repo: a hand-off of a task whose project has no repo
is refused ("#N has no project repo; launcher 'X' needs one"), so set up a
project with a repo first (see below).

Launches get the AuTo-DoTic MCP server from the app itself through
`{mcp_config}`, with a per-run token, so nothing needs installing for launches.
The `claude mcp add` snippet above is only for your own interactive Claude
sessions.

### Projects and worktrees

The Projects tab holds a project per codebase: its repos (path and base branch,
for example `main`) and its own launchers. Each hand-off for a task in a
project with a repo (whichever launcher, General ones included) runs in its own git worktree under `<app data dir>/worktrees`, so your
checkout is never touched. An optional per-project setup command (for example
`pnpm install --frozen-lockfile`) runs in the worktree before the agent starts.
A General launcher only runs outside a worktree when the task has no project
repo; it then uses its own working directory, as before.

On a task with an agent launch, the Agent work panel has Read (the transcript)
and Continue in Terminal (resume the session there). Continue shows only while
the task is open or in progress and its worktree exists; it is disabled while a
launch is running and hidden once the task is done or cancelled (Read stays).
When the task is marked
done or cancelled the worktree is removed automatically on the next tick; it is
kept, with a "Kept..." note, if it has unpushed commits or uncommitted changes.

Details:

- A launcher that an armed hand-off uses can't be disabled or deleted.
- A launch has a timeout (default 30 minutes, set per launcher).
- Each launch runs in its own process group. The whole group is killed when the
  launch ends, times out, or the app quits, so an agent can't leave background
  processes running.
- "Launch again" after the launcher was deleted or disabled is refused. There is
  no fallback to another launcher; arm a new hand-off and pick one.
- A hand-off check an agent proposed shows "awaiting your approval" until you
  approve it.
- A check stops at the task's due time. If it never matched, the due
  notification says so.

## Task lifecycle

- **Blockers**: a task can wait on other tasks or on a GitHub PR. A task blocker
  clears when that task is done, a PR blocker when the PR is merged. A cancelled
  blocker task or a PR closed unmerged does not clear; you get one notification.
  A blocked task can't be claimed and its ready check doesn't run. Agents add
  blockers directly (`blocked_by_add`); removing one (`blocked_by_remove`) is a
  proposal on a human-only task and refused on an agent-ok one.
- **Ready and done checks**: a ready check (`propose_check` with role `ready`)
  gates the hand-off: use the "When ready" row, or a command-less
  `on_match_handoff` check, to hand off as soon as the blockers clear. A done
  check (role `done`) with `on_match_complete` closes the task on its first
  match. Both need your approval like any check.
- **Awaiting review**: an agent's `complete_task` moves an agent-ok task to
  Awaiting review (instead of done) when "Review before done" (`review_required`)
  is on or a PR is linked (`pr_url`). A launch that ends there counts as completed.
- **PR merge closes the task**: the app polls linked PRs with `gh`
  (Settings: "Check GitHub PRs every [n] minutes", minimum 5). A merged PR moves
  an Awaiting review task to done; a PR closed unmerged moves it back to Open.
  If an agent linked a PR that was already merged before the link, the task
  stays in Awaiting review and you get one notification to check it.
  If `gh` fails you get one "Can't check PR" notification and nothing changes.
- A launcher that can merge PRs gets a warning ("This launcher can merge PRs; a
  merge closes tasks that need your review.").
- If you edited or copied a starter, change 'comment the PR link on the task' to
  'set the task's pr_url with update_task' yourself.

## Branches, scope and duplicates

- **Branch prefix**: Settings → "Branch prefix" is empty by default. Until it is
  set, a repo hand-off fails with "#N: set your branch prefix in Settings before
  handing off repo tasks".
- **Task branch**: each task has a branch, `{prefix}/{ticket}_{slug}` with the
  ticket lowercased (e.g. `mbarrionuevo/pds-1_fix-login`), or `{prefix}/{slug}`
  when it has no ticket. It is generated when left blank; a name you type is
  checked against the convention and git (its ticket may be `PDS-1` or
  `pds-1`). Branches that differ only in case count as the same branch. Older
  upper-case generated branches are renamed at their next hand-off (or ticket
  edit), unless a worktree was already made on them. It is locked while the task's workspace
  exists.
- **Hand-off worktrees** are created on the task's branch. An existing branch
  the app didn't make for this task is refused ("branch X already exists and
  wasn't made for this task; rename the task's branch"). The app's own git
  commands run in the C locale. A workspace made before task branches is
  reused as it is (detached); the Agent work panel says so, and removing it
  makes the next hand-off start on the task's branch.
- **Out of scope**: a task's `out_of_scope` lists what the agent must not touch;
  the unedited starters tell it to comment on the task instead.
- **Duplicates**: an agent's `create_task` is refused with "NOT created:" and up
  to 5 similar tasks until it passes `checked_duplicates`. Quick add shows a
  "Similar:" note (up to 3).
- **Starter prompts**: migration 010 rewrites starters whose text is unchanged
  from 009. If you edited or copied a starter, update it by hand: replace
  "create a new branch here for your work" with "you are on the task's branch
  (see branch in get_task); commit there and push that branch. Do not create or
  switch branches." and add "The task's out_of_scope lists what not to touch:
  comment on the task instead of doing it." before "When something is unclear".

## Notifications

Every kind of notification has a **level**, set in Settings → Notifications:

- **Urgent**: a pop-up with a `🔴 ` title and a sound.
- **Normal**: a pop-up with a `🔵 ` title, silent.
- **Quiet**: no pop-up. It is kept in **Activity** and counts as unseen.
- **Off**: not shown and not kept in Activity (the task's own history still records task changes).

Changes save as you make them and apply to the very next notification, with no
restart. "Reset to defaults" clears your overrides. "Test Urgent" and "Test
Normal" send a sample of each level (test notifications are not kept in
Activity).

| Settings label | When | Default |
|---|---|---|
| Reminder | a task's reminder time arrives (also a command-less check's `⏰ reminder`) | Urgent |
| Due date passed | a task's due time passes (once per due date); ends with ` · check stopped, never matched` if its check never matched | Urgent |
| Check needs approval | an agent proposes a check (or changes one, sending it back to pending) | Normal |
| Edit needs approval | an agent proposes an edit on a human-only task (once per proposal, not on each merge) | Normal |
| Check matched, failed or timed out | a check's condition matches, fails to run, or times out | Normal |
| Check passed or recovered | a check runs OK (every run in "always" mode) or recovers | Quiet |
| Task done by its check | a check completes its task | Quiet |
| Handed off to an agent | a hand-off fires: `🤖 Handed #12 to an agent (read-only)` | Quiet |
| Agent completed the task | `✅ #12 completed by an agent` | Normal |
| Agent finished without completing | `🤖 Agent finished without completing #12` | Normal |
| Launch failed | `⚠️ Launch failed for #12: <first line of the error>` | Urgent |
| Workspace kept | a finished agent's workspace was kept | Normal |
| Unblocked | a blocked task becomes unblocked | Normal |
| Blocker cancelled or PR closed unmerged | a blocker was cancelled or its PR closed unmerged | Normal |
| Ready for your review | a task is ready for your review | Normal |
| PR merged (task done) | a PR merged and the task is done | Quiet |
| PR closed (task back to Open) | a PR closed and the task went back to Open | Normal |
| PR needs a look | a PR needs your attention | Normal |
| Can't check PR | a PR could not be checked | Quiet |

The check's notify mode ("every run" or "on match") still decides *whether* a
run notifies; the level decides *how*. System notifications (for example "MCP
server failed to start") are always Normal and are not configurable.

**Batching.** In one batch, more than 3 notifications at the same level become
a single summary at that level. Urgent ones are never folded into a Normal
summary, and Quiet and Off ones never count. Every item behind a summary is
still recorded in Activity. Clicking a notification opens the task.

**Activity.** The rail has an **Activity** item under Approvals. Its count is
the number of unseen (Quiet) updates; opening Activity marks them seen. The tray
menu shows "N new updates" ("1 new update") and opens Activity. Urgent and
Normal rows are kept too, already seen. Clicking a row opens its task. Rows
older than 30 days are removed.

**Settings file.** Only your overrides are stored, in `settings.json` under
`notification_levels` (kind key → `urgent`, `normal`, `quiet` or `off`). An
unknown key or bad value is ignored and the default is used, so a bad edit
never stops the app.

- **In `pnpm tauri dev`, notifications are sent as Terminal** (`com.apple.Terminal`); the
  notification plugin does this on purpose because a dev build isn't an installed app. If
  nothing appears, open System Settings → Notifications → Terminal and allow notifications.
  This applies even if you run the command from iTerm, VS Code or Warp. Also check that a
  Focus mode isn't on.
- **The built app notifies as itself.** Run `pnpm tauri build`, then open
  `target/release/bundle/macos/AuTo-DoTic.app`. macOS asks for permission the first time
  it notifies.
- **Alerts vs Banners:** in System Settings → Notifications, choose "Alerts" (not
  "Banners") if you want the app's pop-ups (Urgent and Normal alike) to stay on
  screen until dismissed; Banners disappear on their own. The style applies to all
  of the app's pop-ups, not just Urgent.

## Where data lives

The app data directory (macOS: `~/Library/Application Support/com.matias.autodotic/`):

- `auto-dotic.db` - SQLite database (tasks, checks, tokens, activity log)
- `settings.json` - port, launch at login, other settings

## Tests

```sh
pnpm --dir ui build                              # once, so ui/dist exists
cargo test --workspace
pnpm --dir ui test
cargo clippy --workspace --all-targets -- -D warnings
```

## Try it on your Mac

End-to-end check with a real agent (not automated):

1. `pnpm tauri build`, open the `.app`, and confirm launch at login is registered
   (System Settings > General > Login Items).
2. In Settings create token `claude-code`, run the `claude mcp add` snippet above.
3. In Claude Code, ask it to add a leftover task. It appears in the Inbox as a
   human-only task with origin `claude-code`.
4. Ask it to claim the task: it is refused with the human-only message. Flip the
   task to agent-ok and ask again: it is claimed, then completed on request.
   The task history shows each step.
5. Ask the agent to propose a check `df -h / | tail -1` with condition: number
   `(\d+)%` > 1, every 1 min, alert on match. It shows in Approvals and does
   not run yet.
6. Approve it: you get one notification within about 75 seconds and no repeat on
   the following runs.
7. Ask the agent to change the command: the check goes back to Pending and runs stop.
8. Projects tab: create project "London" with your repo, base `main`, and setup
   command `pnpm install --frozen-lockfile`. Then review the launchers under
   General and tick "Enabled" on `code`
   first (step 9 needs `gh`); the first launcher you enable becomes the default.
   Then review and enable `read-only` too (step 11). Nothing needs installing
   for launches. Put the tasks in steps 9-11 in project London, since the
   starters need a repo.
9. Create a task in London, "List my open PRs and comment them here" (human-only), tick
   "launch agent", pick `code` and press "Make agent-ok". The agent runs,
   comments, completes the task, and you get a notification.
10. Arm a time hand-off on another task 2 minutes out. It fires once, at that time.
11. Ask an agent to propose a hand-off check `test -f /tmp/go` (exit code == 0,
    every 1 min, launcher `read-only`). It shows as awaiting your approval.
    Approve it, then run `touch /tmp/go`: the hand-off fires within about 75
    seconds and the check stops.
12. Edit proposals: on a human-only task, ask an agent to change its notes. The
    reply starts with "Pending human approval — NOT applied yet" and the task is
    unchanged. A banner appears on the task, and Approvals shows it under
    "Proposed edits" with a notes diff.
13. Approve it in Approvals: the task's notes are now updated, and the history
    shows the change by you, with the agent named on the approval entry.
14. Ask an agent to complete another human-only task, then ask it to also change
    the notes of that same task. There should still be only one card for that
    task, with both changes merged.
15. Reject that card, then have the agent resend the identical proposal: it is
    refused with "add a comment instead". A different proposal opens a new card.

16. Copy `code + tests` into London, replace `<your test command>`, and enable it.
17. Hand off a test task to it. A worktree appears under
    `<app data dir>/worktrees`, and your checkout's branch and status stay
    unchanged.
18. In the task's Agent work panel, press Read to see the transcript, then (while
    the task is still open and no launch is running) Continue in Terminal to
    resume the session. The `code` prompt completes the task, so Continue may
    already be gone; Read still works.
19. Mark an open task done: Continue disappears and the worktree is removed on the
    next tick, or stays with "Kept..." if it has unpushed commits.

20. Task lifecycle: create tasks A and B in London. Block B by A (blocker
    field), then arm "When ready" on B with launcher `read-only`. B shows
    "Waiting on #A". Mark A done: B hands off within about a tick, and you get
    one notification.
21. Hand off a task to the `code` starter. The run ends with the task in
    Awaiting review and its PR link set (the agent opened a draft PR); no
    "ready for review" notification, since a PR is linked.
22. Settings: set "Check GitHub PRs every" to 5 minutes. Merge that PR on GitHub.
    Within 5 minutes the task becomes done and you get "done (PR merged)".
23. Repeat 21 with a new task, then close the PR on GitHub without merging.
    Within 5 minutes the task goes back to Open with a "closed without merging"
    notification.
24. Run `gh auth logout`, then wait for a poll with a PR still open: exactly one
    "Can't check PR" notification, and the task is unchanged. Run `gh auth login`
    to restore.
25. Projects > General: enable or edit a launcher whose command allows
    `gh pr merge` (e.g. add `Bash(gh:*)` to its --allowedTools). It shows "This launcher can merge PRs;
    a merge closes tasks that need your review."
26. Settings: set "Branch prefix" (for example `me`). Create a task with ticket
    PDS-1 and title "Fix the login bug": its generated branch is
    `me/PDS-1_fix-the-login-bug`. With the prefix empty, a repo hand-off is
    refused with "set your branch prefix in Settings".
27. Have an agent create a task similar to an open one: it is refused with
    "NOT created:" and the similar tasks. It succeeds when the agent repeats the
    call with `checked_duplicates` listing those ids.
28. Hand off a London task. Run `git -C <worktree> branch --show-current`: it is
    the task's branch. Your London checkout's branch and status are unchanged.
29. Take a task that has never been handed off, create a branch by hand with
    its branch name in London, then hand that task off: it is refused ("branch
    X already exists and wasn't made for this task").
30. Quick add a title similar to an open task: a "Similar:" note appears.
31. Settings → Notifications: press "Test Urgent" and "Test Normal". Urgent shows
    `🔴` with a sound; Normal shows `🔵` and is silent.
32. Set Reminder to Quiet, then give a task a reminder a minute away. No pop-up
    appears; the reminder lands in Activity and the tray menu shows "1 new update".
33. Open Activity: the count and the tray's "new updates" line clear.
34. Set a kind (for example Reminder) to Off and trigger it: nothing pops up and
    nothing appears in Activity.
35. Quit the app, put `"notification_levels": {"launch_failed": "loud", "foo": "urgent"}`
    in `settings.json` and start it: the app starts and those entries use their defaults.
36. Edit a check, change its command without saving and press Test: the output,
    exit code and a ✓/✗ per condition appear; the check's run history is unchanged.
37. On an agent's pending check (Approvals or the task page), press Test next to
    Approve: it runs once and the check stays pending.
38. Test a hand-off or "complete the task" check whose command matches: "Would
    match" shows, nothing launches and the task stays open.
39. Give a new task the ticket `pds-7`: the ticket shows `PDS-7` and the
    generated branch `…/pds-7_…`. A task generated before this change (never
    handed off) gets a lowercase branch when you hand it off.

## Layout

- `crates/dotic-core` - domain model, SQLite store, permissions, service, scheduler,
  check runner, MCP server (no macOS-only dependencies)
- `src-tauri` - Tauri shell: tray, settings, notifications, commands, startup
- `ui` - React + Vite front end
- `docs` - design spec and plans
