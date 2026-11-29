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
- Agents never delete tasks, approve checks, manage tokens or change settings.
- A check's command never runs until you approve it. Editing an approved command
  (by anyone but you) sends it back to pending and it stops running.
- Alerts set to "on match" fire when the check goes from not-matching to
  matching, and once when it recovers, not on every run.
- If the app was asleep or closed, a missed check runs once and then continues
  on schedule from now; missed slots are not replayed.
- Agents see a check's full output only on agent-ok tasks.
- Every change is written to an append-only activity log with who did it.

## Notifications

You get a notification when:
- a task's **due time** passes (once per due date) or its **reminder** time arrives;
- an agent **proposes a check** that needs your approval (or changes one, sending it back to pending);
- a check runs (every run in "always" mode; when the condition starts and stops matching in "on match" mode).

If more than 3 of one kind arrive at once you get a single summary. Clicking a
notification opens the task.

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

## Layout

- `crates/dotic-core` - domain model, SQLite store, permissions, service, scheduler,
  check runner, MCP server (no macOS-only dependencies)
- `src-tauri` - Tauri shell: tray, settings, notifications, commands, startup
- `ui` - React + Vite front end
- `docs` - design spec and plans
