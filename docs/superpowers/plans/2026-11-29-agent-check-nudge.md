# Agent Check Nudge Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make agents attach checks to follow-ups they create, by allowing an inline `check` on `create_task`, returning a tip when none was given, and documenting checks well enough to fill in.

**Architecture:** One new service entry point creates a task and (optionally) its pending check in a single transaction, reusing the bodies of `create_task` and `set_check`. The MCP `create_task` tool calls it and returns the task JSON as block 1 plus a second text block (check JSON or tip). Descriptions, server instructions and schemars doc comments carry the "when to use a check" guidance.

**Tech Stack:** Rust, rmcp 3.12 (`#[tool]` macros, schemars JSON schema), rusqlite via `Store::tx`, tokio tests.

**Spec:** `docs/superpowers/specs/2026-11-29-agent-check-nudge-design.md`

## Global Constraints

- Every agent-supplied check lands `pending`, `proposed_by = Actor::Agent(<token name>)`; nothing about approval changes.
- Task + inline check are atomic: an invalid check leaves **no task**.
- `content[0]` of every `create_task` result is the task JSON, byte-for-byte what it is today.
- The tip appears only on `create_task` without a check; never on other tools.
- `propose_check`'s description must keep the phrases "Every proposal, with or without a command", "waits for human approval in the app", "commands never run until approved" (existing test `lists_all_ten_tools`).
- Tip text (exact): `Tip: if finishing this task can be verified by a command (CI status, PR merged, deploy reachable, file exists), attach a check with propose_check(task_id, check) so the human is notified when it holds. Skip this if nothing can verify it.`
- After every task: `cargo test -p dotic-core` and `cargo clippy -p dotic-core --all-targets -- -D warnings` pass.

## Review Focus

1. Malformed inline check (bad regex, `every_secs` < 60, bad cron) → tool error naming the problem, and no task created. (Task 2 test.)
2. Inline check on a freshly created agent task: task stays `human_only`, activity has exactly `created` and `check_proposed`. (Task 1 test.)
3. Inline check JSON in block 2 must not leak `approved_hash`. (Task 2 test.)
4. `command: null` inline check (plain reminder) is accepted and pending. (Task 1 test.)
5. Clients reading only `content[0]` still get valid task JSON when a check or tip is present. (Task 2 test.)

---

### Task 1: Service — create a task with an optional check, atomically

**Files:**
- Modify: `crates/dotic-core/src/service.rs` (`create_task` ~L171, `set_check` ~L456)
- Test: `crates/dotic-core/tests/service_checks.rs`

**Interfaces:**
- Produces: `pub fn create_task_with_check(&self, actor: &Actor, input: NewTask, check: Option<CheckDef>) -> Result<(Task, Option<Check>)>` on `Service`.
- `create_task` and `set_check` keep their public signatures and behavior; they delegate to private tx-scoped helpers `fn insert_new_task(&self, tx: &Transaction, actor: &Actor, input: NewTask, now: DateTime<Utc>) -> Result<Task>` and `fn put_check(&self, tx: &Transaction, actor: &Actor, task_id: i64, def: CheckDef, now: DateTime<Utc>) -> Result<Check>` (move the existing tx bodies there; title trim/empty check stays before the tx, `validate(&def)` before the tx).

- [ ] **Step 1: Write the failing tests** (use existing `setup`, `nt`, `agent`, `def`, `actions` helpers)

```rust
#[test]
fn create_with_check_is_pending_and_logged() {
    let env = setup();
    let (t, c) = env.svc
        .create_task_with_check(&agent("a"), nt("wait ci", AgentPolicy::AgentOk), Some(def(Some("gh pr checks 1"))))
        .unwrap();
    let c = c.unwrap();
    assert_eq!(t.agent_policy, AgentPolicy::HumanOnly);
    assert_eq!(c.task_id, t.id);
    assert_eq!(c.approval, ApprovalState::Pending);
    assert_eq!(c.proposed_by, agent("a"));
    let acts = actions(&env, t.id);
    assert_eq!(acts.len(), 2);
    assert!(acts.contains(&"created".to_string()) && acts.contains(&"check_proposed".to_string()));
}

#[test]
fn create_with_reminder_check_without_command() {
    let env = setup();
    let (_, c) = env.svc.create_task_with_check(&agent("a"), nt("r", AgentPolicy::HumanOnly), Some(def(None))).unwrap();
    assert_eq!(c.unwrap().approval, ApprovalState::Pending);
}

#[test]
fn create_with_invalid_check_creates_nothing() {
    let env = setup();
    let mut bad = def(Some("x"));
    bad.schedule = Schedule::Interval { every_secs: 10 };
    let err = env.svc.create_task_with_check(&agent("a"), nt("t", AgentPolicy::HumanOnly), Some(bad)).unwrap_err();
    assert!(matches!(err, Error::Invalid(_)));
    assert!(env.svc.list_tasks(&Actor::Human, Default::default()).unwrap().is_empty());
}

#[test]
fn create_without_check_matches_create_task() {
    let env = setup();
    let (t, c) = env.svc.create_task_with_check(&agent("a"), nt("t", AgentPolicy::HumanOnly), None).unwrap();
    assert!(c.is_none());
    assert_eq!(actions(&env, t.id), vec!["created".to_string()]);
}
```

- [ ] **Step 2: Run** `cargo test -p dotic-core --test service_checks create_` — Expected: FAIL, `no method named create_task_with_check`.
- [ ] **Step 3: Implement** the helpers and `create_task_with_check` (one `self.store.tx`, `insert_new_task` then `put_check` if `Some`); make `create_task`/`set_check` call the helpers inside their own `tx`.
- [ ] **Step 4: Run** `cargo test -p dotic-core` — Expected: all pass (existing service tests prove the refactor kept behavior).
- [ ] **Step 5: Commit** `feat(core): create a task with an optional check in one transaction`

---

### Task 2: MCP — inline `check` on `create_task`, second block with check or tip

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs` (`CreateTaskArgs` ~L30, `run` ~L258, `create_task` tool ~L325)
- Test: `crates/dotic-core/tests/mcp.rs`

**Interfaces:**
- Consumes: `Service::create_task_with_check` (Task 1); existing `AgentCheckView`.
- Produces: `CreateTaskArgs.check: Option<CheckDef>` (`#[serde(default)]`, doc comment: "Optional check to propose with the task (same shape as propose_check's `check`); it waits for human approval."). `pub const CHECK_HINT: &str` = the tip text from Global Constraints. `async fn run_texts<F>(parts: &Parts, f: F) -> ToolResult where F: FnOnce(&Actor) -> crate::Result<Vec<String>> + Send + 'static` — one `ContentBlock::text` per string; `run` becomes a thin wrapper that serializes `T` into a one-element vec.
- `create_task` result blocks: `[task_json]` + `[serde_json::to_string(&AgentCheckView::from(check))]` if a check was attached, else `[CHECK_HINT]`.

- [ ] **Step 1: Write the failing tests.** Add to `Client`: `async fn call_all(&mut self, name: &str, args: Value) -> (bool, Vec<String>)` returning every `content[i].text`.

```rust
#[tokio::test]
async fn create_task_without_check_returns_tip() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, blocks) = c.call_all("create_task", json!({"title": "wait for ci"})).await;
    assert!(!err);
    assert_eq!(blocks.len(), 2);
    assert!(serde_json::from_str::<Value>(&blocks[0]).unwrap()["id"].is_i64());
    assert_eq!(blocks[1], dotic_core::mcp::tools::CHECK_HINT);
}

#[tokio::test]
async fn create_task_with_inline_check_is_pending() {
    let env = start().await;
    let mut c = connected(&env).await;
    let check = json!({"command": "gh pr checks 123 --required", "working_dir": null,
        "schedule": {"type": "interval", "every_secs": 600},
        "conditions": [{"type": "exit_code", "op": "eq", "value": 0}],
        "combinator": "all", "notify_mode": "on_match", "timeout_secs": 60});
    let (err, blocks) = c.call_all("create_task", json!({"title": "wait for ci", "check": check})).await;
    assert!(!err, "{blocks:?}");
    assert_eq!(blocks.len(), 2);
    let id = serde_json::from_str::<Value>(&blocks[0]).unwrap()["id"].as_i64().unwrap();
    let cv: Value = serde_json::from_str(&blocks[1]).unwrap();
    assert_eq!(cv["approval"], "pending");
    assert!(!blocks[1].contains("approved_hash"));
    let stored = env.svc.get_task(&Actor::Human, id).unwrap().check.unwrap();
    assert_eq!(stored.approval, ApprovalState::Pending);
    assert_eq!(stored.proposed_by, Actor::Agent("claude-code".into()));
}

#[tokio::test]
async fn create_task_with_invalid_check_creates_nothing() {
    let env = start().await;
    let mut c = connected(&env).await;
    let check = json!({"command": "x", "working_dir": null,
        "schedule": {"type": "interval", "every_secs": 600},
        "conditions": [{"type": "regex", "pattern": "("}],
        "combinator": "all", "notify_mode": "on_match", "timeout_secs": 60});
    let (err, text) = c.call("create_task", json!({"title": "t", "check": check})).await;
    assert!(err);
    assert!(text.starts_with("Invalid: bad regex"), "{text}");
    assert!(env.svc.list_tasks(&Actor::Human, Default::default()).unwrap().is_empty());
}
```
- [ ] **Step 2: Run** `cargo test -p dotic-core --test mcp create_task_` — Expected: FAIL (no `CHECK_HINT`, unknown field `check`).
- [ ] **Step 3: Implement** the field, `CHECK_HINT`, `run_texts`, and the `create_task` tool body per Interfaces. Make `CHECK_HINT` reachable from tests (`pub mod tools` is already public).
- [ ] **Step 4: Run** `cargo test -p dotic-core` — Expected: all pass, including the unchanged existing tests that read `content[0]`.
- [ ] **Step 5: Commit** `feat(mcp): inline check on create_task and a tip when none is given`

---

### Task 3: Descriptions, server instructions, schema docs, hand-off note

**Files:**
- Modify: `crates/dotic-core/src/mcp/tools.rs` (`create_task`/`propose_check` descriptions, `#[tool_handler(instructions)]` ~L455)
- Modify: `crates/dotic-core/src/checks/model.rs` (doc comments on `CheckDef` fields and on `Schedule`, `Condition`, `CmpOp`, `Combinator`, `NotifyMode` variants)
- Test: `crates/dotic-core/tests/mcp.rs`

**Interfaces:** none new; text only.

Required content:
- **Instructions** append: `When a follow-up can be verified by a command (CI, PR merged, deploy reachable, file exists), attach a check: create_task's check field, or propose_check later. It waits for human approval before it ever runs.`
- **create_task** description: keep the existing sentence; add that an optional `check` can be attached when completion is command-verifiable and lands pending.
- **propose_check** description, in this order: when to use it (waiting on something a command can test); the existing approval sentence (keep the three tested phrases); then the example from spec §5.3 (`gh pr checks 123 --required`, interval 600, `exit_code eq 0`, `all`, `on_match`, timeout 60) as compact JSON.
- **Doc comments** (schemars turns them into schema `description`s): `command` — shell command run with `$SHELL -lc`; null = plain recurring reminder. `working_dir` — directory to run in (`~` allowed). `schedule` / `Schedule::Interval.every_secs` — seconds between runs, at least 60. `Schedule::Cron.expr` — cron in system local time. `Schedule::Once.at` — RFC 3339 time. `conditions` — tested against stdout then stderr concatenated; empty = always matches. `Condition` variants: exit_code compares the exit status; contains is a substring; regex a Rust regex; number extracts the first capture group of `pattern` as a number and compares it. `combinator` — all = every condition, any = at least one. `notify_mode` — always = notify after every run; on_match = notify only when the result goes from not-matching to matching. `timeout_secs` — kill the command after this many seconds.
  (Semantics verified against `checks/condition.rs`; also note there that a timed-out run counts as "not equal" for exit_code.)
- **Hand-off spec**: already updated in the design commit; nothing to do.

- [ ] **Step 1: Write the failing test**

```rust
#[tokio::test]
async fn check_guidance_is_visible_to_agents() {
    let env = start().await;
    let mut c = connected(&env).await;
    let init = c.rpc("initialize", init_body()["params"].clone()).await;
    assert!(init["instructions"].as_str().unwrap().contains("attach a check"));
    let r = c.rpc("tools/list", json!({})).await;
    let tool = |n: &str| r["tools"].as_array().unwrap().iter().find(|t| t["name"] == n).unwrap().clone();
    assert!(tool("create_task")["inputSchema"]["properties"]["check"].is_object());
    assert!(tool("create_task")["description"].as_str().unwrap().contains("check"));
    assert!(tool("propose_check")["description"].as_str().unwrap().contains("gh pr checks 123"));
    let schema = tool("propose_check")["inputSchema"].to_string();
    assert!(schema.contains("at least 60"), "every_secs doc missing");
    assert!(schema.contains("not-matching to matching"), "notify_mode doc missing");
}
```
- [ ] **Step 2: Run** `cargo test -p dotic-core --test mcp check_guidance` — Expected: FAIL on the first missing text.
- [ ] **Step 3: Write** the descriptions, instructions and doc comments above.
- [ ] **Step 4: Run** `cargo test -p dotic-core && cargo clippy -p dotic-core --all-targets -- -D warnings` — Expected: all pass (including `lists_all_ten_tools`).
- [ ] **Step 5: Manual check:** build the app, point `claude` at the MCP, ask it to "file a follow-up to merge PR #N once CI is green" and confirm the task arrives in Approvals with a pending check.
- [ ] **Step 6: Commit** `docs(mcp): tell agents when and how to attach checks`
