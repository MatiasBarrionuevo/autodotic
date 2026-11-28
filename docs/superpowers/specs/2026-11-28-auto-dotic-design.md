# AuTo-DoTic — Design

Date: 2026-11-28 · Status: draft for approval · Owner: Matias

## 1. Intent

A desktop to-do app that lives in the menu bar and doubles as a **shared task list between Matias and his AI agents**. Agents (Claude Code, Cursor, Claude Desktop, …) connect over MCP to record the leftovers of their sessions ("migration tests skipped", "rotate key Friday") and, where Matias allows it, to claim and finish tasks themselves. The app can also run **scheduled terminal commands** and notify on their result or on a condition over it — but only commands a human has approved.

Why: agent sessions end with loose ends buried in chat summaries. This gives them one place to land, with clear rules about what an agent may touch.

v1 is for local use on Matias's Mac. Opening it to others is a later decision; v1 must not make that harder.

## 2. Goals, non-goals, anti-goals

**Goals (v1)**
- Fast personal to-do list: add, edit, complete, due dates, reminders.
- Agents can create, read, update, comment on, claim, release and complete tasks via MCP — within the permission rules below.
- Per-task agent permission: *human-only* vs *agent-ok*.
- Scheduled checks: run an approved shell command on a schedule, capture result, notify always or only when a condition matches.
- Always running (menu bar), native notifications, starts at login.
- Full activity history: who (human or which agent) changed what, when.

**Non-goals (v1)**
- Sync, accounts, multi-device, mobile.
- Remote/cloud agents (but see §6.5 — the door stays open).
- Windows/Linux builds (stack must not rule them out).
- Code signing, auto-update, public distribution.
- Teams, assignees other than "human" vs agents, Jira-style workflows.

**Anti-goals — failure even if it "works"**
- Any path where an agent causes a command to run without explicit human approval of that exact command.
- An agent completing or altering a human-only task.
- Silently losing tasks or history.
- Alert spam (the same failing check notifying every 5 minutes).
- Growing into a project-management tool.

## 3. Constraints
- macOS first; single local user; data stays on the machine.
- MCP server reachable only on `127.0.0.1` in v1.
- Must be usable while the main window is closed.
- Matias wants to learn Rust: core logic lives in Rust.

## 4. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **A (chosen)** | **Tauri 2** — Rust core (DB, scheduler, command runner, notifications, MCP server via `rmcp`) + TypeScript web UI | Light for an always-on app (~10 MB install, tens of MB RAM), native tray/notifications, cross-platform later. Cost: Rust core — accepted, Matias wants to learn it. |
| B | Electron, TypeScript everywhere, official TS MCP SDK | Fastest to v1, one language; heavy for always-on (~150–300 MB RAM), shell execution needs careful hardening. |
| C | Headless service (Go/Node) + thin UI client | Cleanest server story for "open later"; two things to build/package/autostart — overkill for local testing. |

Chosen: **A**, picked by Matias.

## 5. Decided with Matias
1. Agents may **claim and complete** tasks — but only tasks tagged **agent-ok**. Human-only tasks are visible to agents but not claimable/completable by them.
2. Scheduled tasks can carry a **terminal command**; the app runs it, captures the result, and either notifies with it or evaluates **conditions** and alerts on match.
3. **Commands require human approval.** Agents may write/propose a command into a task, but it never runs until a human approves it in the app.
4. **Local only for v1**, designed so a tunnel/relay can be added later without a rewrite.
5. Stack: **Tauri 2 + Rust core**.

## 6. Design

### 6.1 Architecture
```
┌──────────── Tauri app (one process, menu bar) ─────────────┐
│  UI (webview, TS)  ◄── Tauri commands/events ──►  Rust core │
│                                                  ├ store (SQLite, single file)
│                                                  ├ scheduler (reminders + checks)
│                                                  ├ runner (approved commands)
│                                                  ├ notifier (native)
│                                                  └ MCP server (Streamable HTTP,
│                                                       127.0.0.1:<port>/mcp, bearer tokens)
└─────────────────────────────────────────────────────────────┘
        ▲ agents: Claude Code / Cursor / Claude Desktop on the same Mac
```
- UI and MCP both go through the same Rust service layer, so permission rules are enforced in one place, not in the UI.
- Closing the window hides it; quitting is explicit from the tray menu. Launch at login on by default.

### 6.2 Data model (core fields)
- **Task**: id, title, notes (markdown), status (`open` · `in_progress` · `done` · `cancelled`), `agent_policy` (`human_only` · `agent_ok`), due_at, remind_at (optional), project (free-text, optional) + tags, `created_by` (human | agent name), source context (optional: repo path, branch, session URL, free text), claim (agent, claimed_at, lease_expires_at), timestamps.
- **Check** (0..1 per task): command, working dir, schedule, condition(s), notify mode (`always` · `on_match`), `approval_state` (`pending` · `approved` · `rejected`), approved_by/at, hash of approved definition.
- **CheckRun**: started/ended, exit code, stdout/stderr (truncated), condition result, notified?
- **Comment**: task, author, text, time.
- **Activity**: every mutation — actor, action, before/after, time. Append-only.
- **AgentToken**: name, token hash, created, last used, revoked.

### 6.3 Agent permission rules (enforced in core)
- New tasks default to **human_only**, including agent-created ones. *(My call: safe default; you flip to agent-ok.)*
- Agents can make a task *more* restrictive (agent-ok → human-only, e.g. "this needs you") but never less.
- On human-only tasks agents may: read, comment, add source context. Not: claim, complete, edit title/due/policy, cancel.
- On agent-ok tasks agents may claim; only the claiming agent may complete/edit until it releases or the lease expires.
- **Claim lease**: 2 h, renewed by any action from the claiming agent; expired claims return to `open` with an activity entry. *(My call.)*
- Agents never delete. Humans can delete; agents can at most propose cancel via comment. *(My call.)*
- Agents cannot approve checks, issue tokens, or change settings.

### 6.4 Scheduled checks & reminders
- **Schedules**: one-time at a datetime, fixed interval, or cron expression. Plain reminders are a schedule with no command.
- **Approval**: a check created or edited by anyone other than a human in the UI lands as `pending`. Approval stores a hash of (command, working dir, schedule, conditions). **Any edit to an approved check — by an agent or otherwise — resets it to pending.** *(My call: prevents swapping the command after approval.)* Humans editing in the UI re-approve in the same step.
- **Execution**: via the user's login shell (`$SHELL -lc`) so PATH matches the terminal (macOS GUI apps otherwise get a bare PATH). Default timeout 60 s, configurable per check; output capped (~64 KB); one run of a given check at a time.
- **Conditions** (v1): exit code (== / !=), output contains / matches regex, numeric comparison on a value extracted by regex capture. Multiple conditions combine with AND/OR.
- **Alert de-duplication**: in `on_match` mode, notify when the condition goes from not-matching → matching, and once when it recovers; not on every run while it stays matching. *(My call: anti-spam.)*
- **Missed runs** (Mac asleep/app closed): run once on wake, don't replay every missed slot.
- Clicking a notification opens the task with the latest run.
- Humans can **Run now** an approved check; completing or cancelling the task **pauses** its check. *(My call.)*
- Agents see run status, exit code and condition result; full stdout/stderr only on agent-ok tasks, since output of human checks may contain secrets. *(My call.)*

### 6.5 MCP server
- Transport: **Streamable HTTP** on `127.0.0.1`, default port configurable (stable so agent configs don't break).
- Auth: **per-agent bearer tokens**, created/revoked in Settings; the token name is how the agent appears in history. Required even locally.
- Validate `Host`/`Origin` headers to block DNS-rebinding from web pages.
- Tools (v1): `list_tasks` (filters: status, policy, project, claimed-by-me, due window), `get_task`, `create_task`, `update_task`, `add_comment`, `claim_task`, `release_task`, `complete_task`, `propose_check`, `get_check_runs`. Every tool returns a clear permission error explaining the rule when refused.
- Door open for later: remote access = put a tunnel/relay in front of the same endpoint + same tokens. Nothing in v1 may assume the caller is local beyond the bind address.
- Setup helper in Settings: copyable config snippet per agent (e.g. `claude mcp add --transport http auto-dotic http://127.0.0.1:<port>/mcp --header "Authorization: Bearer …"`).

### 6.6 UI (v1)
```
┌ AuTo-DoTic ───────────────────────────────────────────────┐
│ [Inbox] [Today] [Agent-ok] [In progress] [Done]  ⚠ 2 to approve │
│ ┌──────────────────────────┐ ┌───────────────────────────┐ │
│ │ □ Rotate API key  Fri  👤 │ │ Fix flaky e2e test        │ │
│ │ □ Fix flaky e2e    🤖 cc  │ │ agent-ok · claimed: claude-code │
│ │ □ Check prod disk  ⏱ 15m │ │ from: ~/work/api (main)   │ │
│ │ ...                      │ │ notes · comments · history │ │
│ └──────────────────────────┘ └───────────────────────────┘ │
└─────────────────────────────────────────────────────────────┘
Tray: due-today count, pending approvals, quick add, open, quit.
```
- **Approvals view**: pending checks showing the exact command, dir, schedule, conditions, and who proposed it; Approve / Edit / Reject.
- Each task shows its origin (human vs which agent) and policy at a glance.

## 7. Left to the builder
- Frontend framework (my lean: React + Vite + TypeScript), styling, component library.
- SQLite crate (`rusqlite` vs `sqlx`), migrations approach, cron parsing crate.
- Exact MCP tool schemas and error format, port number.
- Project structure, test strategy, logging.
- Initialize the git repo when implementation starts and commit this doc.

## 8. Open for later (not v1)
- Remote agents (tunnel/relay), public release, signing/auto-update, Windows/Linux builds.
- Recurring to-dos, global quick-add hotkey, natural-language dates, multiple checks per task, JSON-path conditions, checks that auto-create tasks.
