# AuTo-DoTic — Agent hand-off

Date: 2026-11-29 · Status: draft for approval · Owner: Matias
Builds on: `2026-11-28-auto-dotic-design.md` (v1). Branch: `feat/v1`.

## 1. Intent

Today an agent-ok task waits until some agent session happens to look at the list — in practice, until Matias remembers to start one. This feature makes the app **start an agent itself** when a task is handed off, so delegating is one click (or zero, when a condition is met).

A task is handed off when it becomes agent-ok, in one of three ways:

1. **By hand** — Matias flips it to agent-ok; the agent starts right away.
2. **At a set time** — the flip and launch happen at a scheduled time.
3. **When its check matches** — the task's check (e.g. "CI on PR #123 is green") goes from not-matching to matching; the flip and launch happen then.

Matias's own words for why: "be able to delegate some tasks to agents" and "schedule agent tasks to be able to wait for the check conditions runs from the scheduler." The check-match trigger is the part that can't be done today without watching the check yourself.

## 2. Goals, non-goals, anti-goals

**Goals**
- Launch an agent when a task is handed off (manual flip, set time, check match).
- Named **launchers**: exact commands, including the agent's tool grants, written by Matias in Settings. Custom launchers allowed.
- Agents can propose a check-match hand-off as part of a check proposal; it runs only after approval.
- Record every launch (output, exit code, timing) and notify on hand-off and on launch failure.
- **Every check stops running once its task's due time has passed.**

**Non-goals (this feature)**
- A "needs review" status for agent-finished work (later idea).
- Retries, queues, chains of hand-offs, several hand-offs per task.
- Choosing between agent products automatically; remote agents.

**Anti-goals — failure even if it works**
- Any shell text running that Matias did not write or approve character for character, other than the substituted task id.
- Task title/notes or any agent-written text reaching the shell.
- An agent loosening a task's policy or triggering a launch without Matias's approval.
- Repeated launches from one hand-off; notification spam.
- Drifting into an agent orchestrator.

## 3. Constraints
- All v1 rules still hold (human-only default, agents only tighten, hash-bound check approval, agents never touch settings/tokens, append-only activity log).
- An unattended `claude -p` can only use tools granted on its command line. Those grants live in the launcher text, so approving the launcher approves what the agent may do.
- macOS first; app is a menu-bar process that may be asleep or closed.

## 4. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **1 (chosen)** | Hand-off as **fields on the task and its check**, plus new `launchers` and `launch_runs` tables; the existing 15 s scheduler tick fires hand-offs. | Least new code, reuses tested paths (reminder-style time triggers, the existing not-matching→matching edge, check-run storage). One hand-off per task, matching the one check per task. |
| 2 | A separate **Hand-off record** with its own lifecycle; several per task. | More flexible for retries/chains later; more code and UI for cases not asked for. |
| 3 | Run launches **as checks**. | Ruled out: a task has one check and in the main case it's the condition watcher; check timeouts (60 s) and per-definition hashing don't fit a launch. |

Chosen: **1**, picked by Matias.

## 5. Decided with Matias
1. Flipping a task to agent-ok is the launch moment; scheduled flips launch at their time; check-match flips launch on the match.
2. **Launchers**: several named ones, Matias can create custom ones; each hand-off picks one (default otherwise).
3. Only Matias creates/edits launchers in Settings; a launcher he writes counts as approved. The only substitution is `{id}` (the task id).
4. After a check hands off, it **stops** — one hand-off per check.
5. The agent **completes** the task when done; Matias gets a notification. ("Needs review" left for later.)
6. **Every** check stops running once its task's due time has passed, not only hand-off checks.
7. Agents may propose a hand-off **only inside a check proposal** (pending until approved; command, condition, hand-off and launcher approved together). Agents cannot set a time hand-off.
8. A launcher in use by an armed hand-off **can't be disabled or deleted**; no fallback to another launcher.

## 6. Design

### 6.1 Launchers
- **Launcher**: id, name (unique), command (text containing `{id}` at least once), working_dir (optional, fixed), timeout_secs (default 1800), is_default, enabled, created/updated.
- Managed only in Settings (Tauri commands), never through MCP writes. Human-written = approved; no pending state.
- Saving is refused if the command has no `{id}`. `{id}` is replaced with the decimal task id; nothing else is substituted (`{`/`}` elsewhere are literal).
- Exactly one default among enabled launchers when any exist.
- Ship one or two **starter launchers, disabled**, e.g.:
  - `read-only` — `claude -p "Work on AuTo-DoTic task #{id}: claim it, follow its notes, comment what you did, complete it." --allowedTools "Read,Grep,Glob,mcp__auto-dotic"`
  - `git + gh` — same prompt, `--allowedTools "Read,Edit,Grep,Glob,Bash(git:*),Bash(gh:*),mcp__auto-dotic"`
  (Exact flags are the builder's to verify against current Claude Code; Matias reviews before enabling.)
- Settings shows each launcher's full command, which tasks/checks currently reference it, and its recent launch runs.
- **A launcher referenced by an armed hand-off cannot be disabled or deleted** (decided by Matias). Settings lists the referencing tasks so he can cancel those hand-offs or switch them to another launcher first. There is never a fallback to another launcher, so a hand-off always runs exactly the launcher that was chosen/approved. Switching an approved check's launcher is a definition change and re-approves in the same step when Matias does it in the UI (v1 rule).
- Hand-offs that name no launcher ("default") resolve the default **when armed** and store that id, so changing the default later doesn't change what an armed hand-off runs. *(My call, same reason.)* The default launcher therefore can't be disabled while an armed hand-off uses it either.
- Editing a launcher's command is allowed while referenced (it's Matias's own text); the next launch uses the new text.

### 6.2 Data model changes
- **Task**: `handoff_at` (optional time), `handoff_launcher_id` (optional; null = default), `handoff_state` (`none` · `scheduled` · `fired` · `failed` · `incomplete`), `handed_off_at`.
- **CheckDef** (hashed): `notify_mode` gains `on_match_handoff`; new `handoff_launcher_id` (required when mode is `on_match_handoff`, else null). Because both are inside the definition hash, changing the mode or launcher sends the check back to pending.
- **Check** (not hashed): `stopped_reason` (`null` · `handed_off` · `cancelled`) — persistent stop; cleared when Matias edits/re-approves the check.
- **LaunchRun**: id, task_id, launcher_id, launcher name + expanded command (snapshot), trigger (`manual` · `time` · `check_match`), started/ended, exit code, stdout/stderr (capped like check runs), timed_out, interrupted.
- Migrations add these columns/tables; existing rows default to no hand-off.

### 6.3 Triggers and the hand-off sequence
All three triggers run one service operation, `hand_off(task, launcher, trigger)`, in one transaction:
1. Refuse if the task is not open/in-progress. (The stored launcher is guaranteed to exist and be enabled by 6.1; if it somehow isn't, mark `failed` and notify rather than substitute.)
2. Set `agent_policy = agent_ok` (if not already), `handoff_state = fired`, `handed_off_at = now`; clear `handoff_at`.
3. If the trigger is `check_match`, set the check's `stopped_reason = handed_off`.
4. Log `handoff_fired` (actor `system` for time/check triggers, `human` for manual) with launcher name and trigger.
Then, outside the transaction, start the launch (6.4) and notify "Handed #N to an agent (launcher)".

- **Manual**: the policy toggle in the UI becomes "Agent-ok" with a **"launch agent"** option (on by default, launcher picker showing the default). Off = plain flip as in v1. *(My call: keeps v1's plain flip available for tasks meant for an interactive session.)*
- **Time**: Matias sets "Hand off at <time>" (+ launcher) on a task; `handoff_state = scheduled`. The tick fires it when due, like reminders. Missed while asleep/closed → fires once on next tick.
- **Check match**: in `run_check`, when the mode is `on_match_handoff` and the result goes not-matching → matching (same edge as `on_match` alerts), call `hand_off`. The run's notification is replaced by the hand-off notification.
- **Armed hand-offs and cancelling** *(my calls)*: a task has at most one armed hand-off at a time — either a time hand-off or an approved `on_match_handoff` check. Arming one while the other is armed is refused with a clear message.
  - Disarmed by: task done/cancelled/deleted; Matias clicking **Cancel hand-off** (time: clears `handoff_at`; check: sets the check's `stopped_reason = cancelled`); or an **agent calling `cancel_handoff`** over MCP. Cancelling is the safe direction, like tightening a policy, so agents may do it on any task, but never arm or re-arm. Logged with the actor.
  - Setting a task human-only does not by itself cancel anything (waiting tasks are usually already human-only); cancelling is always the explicit action above.
- **After a hand-off** *(my calls)*: when any trigger fires, every other trigger on the task is disarmed, so one hand-off gives one launch. Afterwards Matias may arm a new hand-off on the same task (new time, or re-approve/edit the check, which clears `stopped_reason`). On a `failed` or `incomplete` hand-off the task shows **Launch again** (human only, same launcher, logged as trigger `manual`).
- A task already agent-ok when a trigger fires still launches (the flip is a no-op).

### 6.4 Launch runner
- Reuses the check runner's mechanics (`$SHELL -lc`, own process group, capped output) with the launcher's working dir and timeout.
- Runs detached from the tick; the result is written to `launch_runs`.
- **Failure** (non-zero exit, timeout, spawn error, working dir missing): `handoff_state = failed`, notify "Launch failed for #N" with the first line of stderr; clicking opens the task showing the run. No automatic retry; the task stays agent-ok.
- **Exit 0 but not completed** *(my call)*: after the process exits successfully, the runner re-reads the task. If it isn't done, `handoff_state = incomplete` and Matias gets "🤖 Agent finished without completing #N" (common when a tool grant was missing). The run's output is kept for him to look at.
- If the app quits while a launch runs, the process group is killed and the run is marked `interrupted` on next start. *(My call: no orphaned agents outliving the app.)*
- Two hand-offs of different tasks may run in parallel; a task never has two launches from one hand-off.

### 6.5 Checks stop when the task is due
- A check is runnable only while its task has no `due_at` or `now < due_at`. This is a derived condition (like the done/cancelled pause), so **moving the due date later resumes the check** and clearing the due date resumes it. *(My call.)*
- When the due time passes and a check stopped this way never matched (for hand-off checks: never handed off), the existing "📅 due" notification adds "check stopped, never matched". Activity logs `check_stopped_due` (actor `system`).
- Human "Run now" on such a check is still allowed. *(My call.)*
- **Agents may only move `due_at` earlier on a task that has a check** *(my call)*: otherwise a claiming agent could restart a stopped, human-approved check by pushing the date out. New rule in `perms.rs`; tasks without a check keep v1's rule.

### 6.6 MCP changes
- `propose_check` accepts `notify_mode: "on_match_handoff"` and `handoff_launcher` (launcher **name**). Unknown/disabled launcher → clear error. Lands pending as today.
- The same applies to `create_task`'s inline `check` (same `CheckDef` type, see `2026-11-29-agent-check-nudge-design.md`); it lands pending too.
- New `cancel_handoff(task_id)`: disarms an armed hand-off; allowed for any agent on any task.
- New `list_launchers`: name, whether default, and the full command text (so the proposing agent can see what tools a launcher grants). Read-only.
- `get_task` / `list_tasks` include `handoff_state`, `handoff_at`, launcher name.
- Agents cannot set `handoff_at`/`handoff_launcher` on tasks (unknown-argument rejection already covers it), cannot edit launchers, and cannot see launch-run output on human-only tasks (same rule as check output).

### 6.7 UI
```
Task detail
  Policy: [Human-only ▾]  →  Agent-ok  [✓ launch agent: git + gh ▾]
  Hand off: [ at  2026-12-01 09:00 ▾ ]  launcher [default ▾]   (Clear)
  ⏳ hands off when check matches (git + gh)        ← check-based
  ✔ handed off 09:00 · launch exit 0 · view run     ← after
Check editor / Approvals
  Alert: ( ) always  ( ) on match  (•) on match → hand off to [git + gh ▾]
Settings → Launchers
  name · command (full text) · working dir · timeout · default · enabled
  used by: #42, #57 · recent runs
```
Approvals shows the hand-off and the launcher's full command next to the check's command, so Matias sees everything that would run.

### 6.8 Notifications
- "🤖 Handed #N to an agent" on every hand-off; "⚠️ Launch failed for #N" on failure. Agent completion already shows in history; a notification "✅ #N completed by <agent>" fires when an agent completes a handed-off task. Batching (>3 → summary) applies.

## 7. Left to the builder
- Migration layout, exact column names, Rust module placement (`launchers` alongside `checks`).
- Whether `hand_off` reuses `update_task` internals or is a separate path (must log like other policy changes).
- Exact starter-launcher flags (verify against current `claude` CLI); README section "Hand-off and launchers" including MCP setup the launched agent needs (its own token, e.g. `claude-launcher`).
- Test strategy: fake runner as with checks; clock-driven tests for time triggers and due-stops.
- UI component structure.

## 8. Open for later
- "Needs review" status for agent-finished work.
- Retries, multiple hand-offs per task, hand-off chains.
- Passing extra safe placeholders to launchers (e.g. repo path) — deliberately excluded now.
