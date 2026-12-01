# AuTo-DoTic

A menu-bar to-do app (Tauri 2 + Rust, React UI) that local AI agents can work
through MCP. It keeps your side tasks and agent leftovers in one place, and
lets agents propose scheduled shell checks that only run after you approve them.
All data stays on your machine.

## Requirements

- Rust (stable)
- Node 22+ and pnpm
- macOS: Xcode Command Line Tools (`xcode-select --install`)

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
approve it in Settings; agents can see launchers but never create or edit them.
Only `{id}` is replaced, with the task's number. Task titles, notes and
anything an agent wrote never reach the shell. Any other `{` or `}` is literal,
and a command without `{id}` can't be saved. What the agent may do is decided by
the tool grants in the command itself (`--allowedTools`), so read them before you
enable a launcher. Two starters are included, both disabled until you enable them:

- `read-only`: `Read,Grep,Glob` plus the AuTo-DoTic tools.
- `git + gh`: also `Edit`, `git` and `gh`.

The launched agent needs the AuTo-DoTic server in its own Claude Code config,
at user scope so it works from any directory, with its own token (create one in
Settings, for example `claude-launcher`):

```sh
claude mcp add --scope user --transport http auto-dotic http://127.0.0.1:47821/mcp \
  --header "Authorization: Bearer <token>"
```

The server must be named `auto-dotic`: the starters allow `mcp__auto-dotic`.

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

## Notifications

You get a notification when:
- a task's **due time** passes (once per due date) or its **reminder** time arrives;
- an agent **proposes a check** that needs your approval (or changes one, sending it back to pending);
- an agent **proposes an edit** on a human-only task (once per proposal, not on each merge);
- a check runs (every run in "always" mode; when the condition starts and stops matching in "on match" mode);
- a hand-off fires: `🤖 Handed #12 to an agent (read-only)`;
- a launch fails or times out: `⚠️ Launch failed for #12: <first line of the error>`;
- the agent ends without completing the task: `🤖 Agent finished without completing #12`;
- the agent completes the task: `✅ #12 completed by an agent`;
- a check stops at the due time without ever matching: the due notification
  ends with ` · check stopped, never matched`.

If more than 3 due-time or approval notifications arrive at once you get a
single summary for that kind. Everything else (reminders, check runs, hand-off
and launch notifications) is sent one by one. Clicking a notification opens the
task.

- **In `pnpm tauri dev`, notifications are sent as Terminal** (`com.apple.Terminal`); the
  notification plugin does this on purpose because a dev build isn't an installed app. If
  nothing appears, open System Settings → Notifications → Terminal and allow notifications.
  This applies even if you run the command from iTerm, VS Code or Warp. Also check that a
  Focus mode isn't on.
- **The built app notifies as itself.** Run `pnpm tauri build`, then open
  `target/release/bundle/macos/AuTo-DoTic.app`. macOS asks for permission the first time
  it notifies.
- Settings → **Send test notification** sends one right away.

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
8. Create a token `claude-launcher`, run the user-scope `claude mcp add` from
   "Hand-off and launchers", then review the launchers in Settings and tick
   "Enabled" on `git + gh` first (step 9 needs `gh`); the first launcher you
   enable becomes the default, so that is `git + gh`. Then review and enable
   `read-only` too (step 11).
9. Create a task "List my open PRs and comment them here" (human-only), tick
   "launch agent", pick `git + gh` and press "Make agent-ok". The agent runs,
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

## Layout

- `crates/dotic-core` - domain model, SQLite store, permissions, service, scheduler,
  check runner, MCP server (no macOS-only dependencies)
- `src-tauri` - Tauri shell: tray, settings, notifications, commands, startup
- `ui` - React + Vite front end
- `docs` - design spec and plans
