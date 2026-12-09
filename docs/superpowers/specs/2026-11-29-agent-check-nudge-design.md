# AuTo-DoTic — Nudge agents to attach checks

Date: 2026-11-29 · Status: approved · Owner: Matias · Size: small change
Branch: `feat/v1`. Touches only the MCP layer (`crates/dotic-core/src/mcp/`), check model doc comments, and one service entry point.

## 1. Intent

When an agent files a follow-up whose completion could be verified by a command (CI green, PR merged, deploy live, file exists), it creates the task and stops. It almost never calls `propose_check`, so Matias ends up watching the condition himself, which is exactly what checks exist for.

Why it happens today:
- Server instructions and `create_task`'s description never mention checks.
- `propose_check` explains approval, not *when* to use it, and has no example. `CheckDef` has 7 fields with tagged enums and no doc comments, so the schema alone is hard to fill.
- It takes a second call, and agents stop after the first one succeeds.

## 2. Goals, non-goals, anti-goals

**Goals**
- Agents attach a check, in the same call, whenever a follow-up is command-verifiable.
- Works for any MCP client (not only Claude), so the fix lives in the server.

**Non-goals**
- A Claude skill or MCP prompt for "file your leftovers at session end" (revisit after seeing how far this gets).
- Any change to approval: proposals still land pending.

**Anti-goals — failure even if it works**
- A check that runs without Matias's approval.
- A task created without its check because the check was malformed (half-done state).
- Nagging: hints on every tool call, or pushing checks onto tasks nothing can verify ("call the accountant").

## 3. Constraints
- All v1 rules hold. Agents may already propose a check on any task (`perms.rs`: `ProposeCheck` is always allowed), so an inline check grants nothing new.
- Must compose with the agent hand-off design (`2026-11-29-agent-handoff-design.md`): that design extends `CheckDef` with `on_match_handoff` + launcher.

## 4. Approaches considered

| | Approach | Trade-off |
|---|---|---|
| **1 (chosen)** | Fix it in the MCP server: inline `check` on `create_task`, a hint in the result, better descriptions + schema docs + one worked example. | Portable to every client; small. Can't make agents *remember* to file tasks at session end. |
| 2 | Ship a Claude skill alongside the MCP. | Only helps Claude clients; a skill's trigger is fuzzy, while a schema field is seen on every call. Good later for the session-end habit. |
| 3 | MCP prompt (`/file-leftovers`). | Portable but user-invoked, so it doesn't help unprompted follow-ups. |

Chosen: **1**, agreed with Matias ("go ahead"); 2/3 deferred.

## 5. Design

### 5.1 Inline check on `create_task`
- `CreateTaskArgs` gains `check: Option<CheckDef>` — the same type `propose_check` takes, so the hand-off extension to `CheckDef` applies here for free.
- Task and check are created in **one transaction**. An invalid check (bad regex, interval < 60 s, bad cron) rejects the whole call and leaves no task. *(My call: avoids the half-done state.)*
- The check lands `pending`, `proposed_by` = the agent, exactly as `propose_check` would. It shows up in Approvals as today; no UI change.
- Response: the task JSON as today, plus the check view (`AgentCheckView`) when one was attached.

### 5.2 Hint in the result
- When `create_task` is called **without** a check, the result carries a second text content block:
  `Tip: if finishing this task can be verified by a command (CI status, PR merged, deploy reachable, file exists), attach a check with propose_check(task_id, check) so the human is notified when it holds. Skip this if nothing can verify it.`
- Only on `create_task`, never elsewhere.
- **Delivery: separate text block (decided by Matias).** Options considered:
  | Option | Why not / why |
  |---|---|
  | **A. Second text block (chosen)** | Task JSON in `content[0]` unchanged, so clients and the tests (which read `content[0]`) don't change; agents read all blocks. A client that reads only `content[0]` just misses the tip, which is harmless. |
  | B. `hint` field in the JSON | Mixes an instruction into data (agents may treat it as a task property); the wrapped form `{task, hint}` changes the shape of one tool only and breaks tests. |
  | C. `structuredContent` + text | Cleanest split, but should apply to every tool to be consistent, and client support is uneven. Too big for one hint. |
  | D. A + `audience: assistant` annotation | Same as A in most clients today; not adopted. |
  | E. Descriptions only | Weakest: descriptions are what's being skipped now. |

### 5.3 Descriptions and schema docs
- **Server instructions** add: "When a follow-up can be verified by a command, attach a check (create_task's `check`, or propose_check later). It waits for human approval before it ever runs."
- **`create_task`**: mention the optional `check` and when to use it.
- **`propose_check`**: lead with *when* (waiting on something a command can test), then the approval rule, then one complete example:
  ```json
  {"task_id": 42, "check": {
    "command": "gh pr checks 123 --required",
    "working_dir": "/abs/path/to/repo",
    "schedule": {"type": "interval", "every_secs": 600},
    "conditions": [{"type": "exit_code", "op": "eq", "value": 0}],
    "combinator": "all", "notify_mode": "on_match", "timeout_secs": 60}}
  ```
- **Doc comments** (become JSON-schema descriptions via schemars) on every `CheckDef` field and on the `Schedule`, `Condition`, `CmpOp`, `Combinator`, `NotifyMode` variants: units (`every_secs` ≥ 60), cron is local time, conditions search stdout+stderr, `on_match` notifies on the not-matching→matching edge and once when it stops matching, `command: null` = plain recurring reminder.

### 5.4 Hand-off interplay
- Do this change **before** the hand-off plan; it's small and independent. When hand-off lands, its §6.6 should note that `create_task.check` accepts `on_match_handoff` too (same type, same pending approval). Add that line to the hand-off spec as part of this change.

### 5.5 Tests (in `tests/mcp.rs`)
- `create_task` with a valid check → task + pending check, `proposed_by` = agent, nothing runs.
- `create_task` with an invalid check → error, **no task** created.
- Hint block present without a check, absent with one; first block still parses as the task.
- `tools/list` includes the new `check` property and the field descriptions (guards against losing the docs).

## 6. Left to the builder
- Whether the service gets `create_task_with_check` or `NewTask.check`; only atomicity matters.
- Exact wording of descriptions, within the points above.
- Measuring the effect: after shipping, try a couple of real agent sessions and see whether checks get attached; that decides whether the skill (approach 2) is worth doing.
