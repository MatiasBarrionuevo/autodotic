use chrono::{TimeZone, Utc};
use dotic_core::checks::ApprovalState;
use dotic_core::mcp::serve_mcp;
use dotic_core::service::{NewTask, Service};
use dotic_core::tokens::create_token;
use dotic_core::*;
use reqwest::StatusCode;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

struct Env {
    addr: SocketAddr,
    token: String,
    svc: Service,
    shutdown: CancellationToken,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn start() -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let svc = Service::new(store.clone(), clock).with_launch_mcp_dir(std::env::temp_dir());
    let (_, token) = create_token(&store, "claude-code", t0).unwrap();
    let shutdown = CancellationToken::new();
    let addr = serve_mcp(svc.clone(), store, 0, shutdown.clone())
        .await
        .unwrap();
    Env {
        addr,
        token,
        svc,
        shutdown,
    }
}

/// Minimal MCP client speaking raw JSON-RPC over Streamable HTTP.
struct Client {
    http: reqwest::Client,
    url: String,
    token: Option<String>,
    session: Option<String>,
    next_id: u64,
}

impl Client {
    fn new(env: &Env) -> Client {
        Client {
            http: reqwest::Client::new(),
            url: format!("http://{}/mcp", env.addr),
            token: Some(env.token.clone()),
            session: None,
            next_id: 1,
        }
    }

    fn request(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut req = self
            .http
            .post(&self.url)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .body(body.to_string());
        if let Some(t) = &self.token {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        if let Some(s) = &self.session {
            req = req.header("Mcp-Session-Id", s);
        }
        req
    }

    /// Sends a JSON-RPC request and returns its `result` (panics on transport errors).
    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        let msg = self.rpc_msg(method, params).await;
        assert!(msg.get("error").is_none(), "{method}: {msg}");
        msg["result"].clone()
    }

    /// The whole JSON-RPC response message, error or result.
    async fn rpc_msg(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let body = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let resp = self.request(&body).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{method}");
        if let Some(s) = resp.headers().get("mcp-session-id") {
            self.session = Some(s.to_str().unwrap().to_string());
        }
        let is_sse = resp
            .headers()
            .get("content-type")
            .is_some_and(|v| v.to_str().unwrap().starts_with("text/event-stream"));
        let text = resp.text().await.unwrap();
        let msg: Value = if is_sse {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
                .find(|v| v.get("id") == Some(&json!(id)))
                .expect("response in SSE stream")
        } else {
            serde_json::from_str(&text).unwrap()
        };
        msg
    }

    async fn initialize(&mut self) {
        self.rpc(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"}
            }),
        )
        .await;
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let resp = self.request(&note).send().await.unwrap();
        assert!(resp.status().is_success(), "initialized: {}", resp.status());
    }

    /// Calls a tool; returns (is_error, text of the first content block).
    async fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await;
        let text = r["content"][0]["text"].as_str().unwrap_or("").to_string();
        (r["isError"].as_bool().unwrap_or(false), text)
    }

    /// Like `call`, but returns the text of every content block.
    async fn call_all(&mut self, name: &str, args: Value) -> (bool, Vec<String>) {
        let r = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await;
        let blocks = r["content"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|b| b["text"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        (r["isError"].as_bool().unwrap_or(false), blocks)
    }
}

async fn connected(env: &Env) -> Client {
    let mut c = Client::new(env);
    c.initialize().await;
    c
}

fn init_body() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}}})
}

#[tokio::test]
async fn rejects_missing_and_bad_tokens() {
    let env = start().await;
    let mut c = Client::new(&env);
    c.token = None;
    let resp = c.request(&init_body()).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    c.token = Some("adt_not-a-real-token".into());
    let resp = c.request(&init_body()).send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let resp = c
        .request(&init_body())
        .header("Authorization", format!("Basic {}", env.token))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn rejects_foreign_origin_and_host() {
    let env = start().await;
    let c = Client::new(&env);
    let port = env.addr.port();

    let resp = c
        .request(&init_body())
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let resp = c
        .request(&init_body())
        .header("Host", format!("evil.example:{port}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Right host, wrong port.
    let resp = c
        .request(&init_body())
        .header("Host", format!("localhost:{}", port.wrapping_add(1)))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Local origins and localhost Host are accepted.
    let resp = c
        .request(&init_body())
        .header("Host", format!("localhost:{port}"))
        .header("Origin", format!("http://localhost:{port}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn lists_all_tools() {
    let env = start().await;
    let mut c = connected(&env).await;
    let r = c.rpc("tools/list", json!({})).await;
    let mut names: Vec<&str> = r["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "add_comment",
            "cancel_handoff",
            "claim_task",
            "complete_task",
            "create_task",
            "get_check_runs",
            "get_task",
            "list_launchers",
            "list_projects",
            "list_tasks",
            "propose_check",
            "release_task",
            "update_task",
            "withdraw_proposal",
        ]
    );
    for t in r["tools"].as_array().unwrap() {
        assert!(!t["description"].as_str().unwrap_or("").is_empty(), "{t}");
    }
    let propose = r["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "propose_check")
        .unwrap();
    let desc = propose["description"].as_str().unwrap();
    assert!(
        desc.contains("Every proposal, with or without a command")
            && desc.contains("waits for human approval in the app")
            && desc.contains("commands never run until approved")
            && desc.contains("only the check of its role"),
        "{desc}"
    );
}

#[tokio::test]
async fn agent_create_then_claim_human_only_is_refused() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call("create_task", json!({"title": "fix flaky test"}))
        .await;
    assert!(!err, "{text}");
    let task: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(task["agent_policy"], "human_only");

    let (err, text) = c.call("claim_task", json!({"task_id": task["id"]})).await;
    assert!(err);
    assert!(text.starts_with("Not allowed: "), "{text}");
    assert!(text.contains("human-only"), "{text}");
}

#[tokio::test]
async fn actor_name_comes_from_token() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "follow up", "due_at": "2026-12-01T10:00:00Z", "tags": ["x"]}),
        )
        .await;
    assert!(!err, "{text}");
    let id = serde_json::from_str::<Value>(&text).unwrap()["id"]
        .as_i64()
        .unwrap();
    let detail = env.svc.get_task(&Actor::Human, id).unwrap();
    assert_eq!(detail.task.created_by, Actor::Agent("claude-code".into()));
    assert_eq!(
        detail.task.due_at,
        Some(Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap())
    );
}

#[tokio::test]
async fn propose_check_lands_pending() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = env
        .svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: "deploy".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id;
    let check = json!({
        "command": "curl -sf http://localhost:8080/health",
        "working_dir": null,
        "schedule": {"type": "interval", "every_secs": 300},
        "conditions": [{"type": "exit_code", "op": "eq", "value": 0}],
        "combinator": "all",
        "notify_mode": "on_match",
        "timeout_secs": 30
    });
    let (err, text) = c
        .call("propose_check", json!({"task_id": id, "check": check}))
        .await;
    assert!(!err, "{text}");
    let stored = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .done
        .unwrap();
    assert_eq!(stored.approval, ApprovalState::Pending);
    assert_eq!(stored.proposed_by, Actor::Agent("claude-code".into()));

    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let detail: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(detail["checks"]["done"]["approval"], "pending");
    assert!(!text.contains("approved_hash"), "{text}");
}

#[tokio::test]
async fn errors_map_to_tool_errors() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c.call("get_task", json!({"task_id": 999})).await;
    assert!(err);
    assert_eq!(text, "Not found");

    let (err, text) = c.call("create_task", json!({"title": "  "})).await;
    assert!(err);
    assert!(text.starts_with("Invalid: "), "{text}");
}

#[tokio::test]
async fn shutdown_stops_server() {
    let env = start().await;
    env.shutdown.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let c = Client::new(&env);
    assert!(c.request(&init_body()).send().await.is_err());
}

#[tokio::test]
async fn agent_ok_claim_update_complete_flow() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = env
        .svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: "bump deps".into(),
                notes: String::new(),
                due_at: Some(Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap()),
                remind_at: None,
                project: Some("web".into()),
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id;

    let (err, text) = c
        .call("update_task", json!({"task_id": id, "notes": "x"}))
        .await;
    assert!(err && text.contains("claim"), "{text}");

    let (err, text) = c.call("claim_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let (err, text) = c
        .call(
            "update_task",
            json!({"task_id": id, "notes": "in progress", "due_at": null}),
        )
        .await;
    assert!(!err, "{text}");
    let t = env.svc.get_task(&Actor::Human, id).unwrap().task;
    assert_eq!(t.notes, "in progress");
    assert_eq!(t.due_at, None);
    assert_eq!(t.project.as_deref(), Some("web"), "omitted field unchanged");

    let (err, text) = c
        .call("list_tasks", json!({"claimed_by": "claude-code"}))
        .await;
    assert!(!err, "{text}");
    let listed: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);

    let check = json!({
        "command": null, "working_dir": null,
        "schedule": {"type": "interval", "every_secs": 3600},
        "conditions": [], "combinator": "all", "notify_mode": "always", "timeout_secs": 60
    });
    let (err, text) = c
        .call("propose_check", json!({"task_id": id, "check": check}))
        .await;
    assert!(!err, "{text}");
    let check_id = serde_json::from_str::<Value>(&text).unwrap()["id"].clone();
    let (err, text) = c
        .call("get_check_runs", json!({"check_id": check_id}))
        .await;
    assert!(!err, "{text}");
    assert_eq!(text, "[]");

    let (err, text) = c.call("complete_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let t = env.svc.get_task(&Actor::Human, id).unwrap().task;
    assert_eq!(t.status, Status::Done);
}

#[tokio::test]
async fn unknown_arguments_are_rejected_not_ignored() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c.call("create_task", json!({"title": "probe"})).await;
    assert!(!err, "{text}");
    let id = serde_json::from_str::<Value>(&text).unwrap()["id"].clone();

    for (tool, args, field) in [
        (
            "update_task",
            json!({"task_id": id, "bogus": true}),
            "bogus",
        ),
        (
            "create_task",
            json!({"title": "x", "agent_policy": "agent_ok"}),
            "agent_policy",
        ),
        ("claim_task", json!({"task_id": id, "force": true}), "force"),
    ] {
        let msg = c
            .rpc_msg("tools/call", json!({"name": tool, "arguments": args}))
            .await;
        let rendered = msg.to_string();
        let rejected =
            msg.get("error").is_some() || msg["result"]["isError"].as_bool() == Some(true);
        assert!(rejected, "{tool} accepted unknown `{field}`: {rendered}");
        assert!(
            rendered.contains(&format!("unknown field `{field}`")),
            "{tool}: error should name the field: {rendered}"
        );
    }
    // Nothing was created by the rejected create_task.
    let titles: Vec<String> = env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .into_iter()
        .map(|t| t.title)
        .collect();
    assert_eq!(titles, vec!["probe".to_string()]);
}

#[tokio::test]
async fn get_task_history_lists_only_changed_fields() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "probe", "notes": "long notes here"}),
        )
        .await;
    assert!(!err, "{text}");
    let id = serde_json::from_str::<Value>(&text).unwrap()["id"].clone();
    let (err, text) = c
        .call(
            "update_task",
            json!({"task_id": id, "source": {"repo_path": "~/x", "branch": null, "session_url": null, "note": null}}),
        )
        .await;
    assert!(!err, "{text}");

    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    let activity = v["activity"].as_array().unwrap();
    for e in activity {
        assert!(e.get("before").is_none() && e.get("after").is_none(), "{e}");
    }
    let updated = activity.iter().find(|e| e["action"] == "updated").unwrap();
    let changes = updated["changes"].as_object().unwrap();
    // Only what this update touched (plus the timestamp/lease bookkeeping).
    assert!(changes.contains_key("source"), "{updated}");
    assert!(!changes.contains_key("notes"), "{updated}");
    assert!(!changes.contains_key("title"), "{updated}");
    assert_eq!(changes["source"]["from"], Value::Null);
    assert_eq!(changes["source"]["to"]["repo_path"], "~/x");
    // Creation shows no field-by-field diff.
    let created = activity.iter().find(|e| e["action"] == "created").unwrap();
    assert!(created.get("changes").is_none(), "{created}");
}

#[tokio::test]
async fn create_task_without_check_returns_tip() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, blocks) = c
        .call_all("create_task", json!({"title": "wait for ci"}))
        .await;
    assert!(!err, "{blocks:?}");
    assert_eq!(blocks.len(), 2, "{blocks:?}");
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
    let (err, blocks) = c
        .call_all(
            "create_task",
            json!({"title": "wait for ci", "check": check}),
        )
        .await;
    assert!(!err, "{blocks:?}");
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    let id = serde_json::from_str::<Value>(&blocks[0]).unwrap()["id"]
        .as_i64()
        .unwrap();
    let cv: Value = serde_json::from_str(&blocks[1]).unwrap();
    assert_eq!(cv["approval"], "pending");
    assert!(!blocks[1].contains("approved_hash"), "{}", blocks[1]);
    let stored = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .done
        .unwrap();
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
    let (err, text) = c
        .call("create_task", json!({"title": "t", "check": check}))
        .await;
    assert!(err, "{text}");
    assert!(text.starts_with("Invalid: bad regex"), "{text}");
    assert!(env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn check_guidance_is_visible_to_agents() {
    let env = start().await;
    let mut c = connected(&env).await;
    let init = c.rpc("initialize", init_body()["params"].clone()).await;
    assert!(
        init["instructions"]
            .as_str()
            .unwrap()
            .contains("attach a check"),
        "{init}"
    );
    let r = c.rpc("tools/list", json!({})).await;
    let tool = |n: &str| {
        r["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == n)
            .unwrap()
            .clone()
    };
    assert!(tool("create_task")["inputSchema"]["properties"]["check"].is_object());
    assert!(tool("create_task")["description"]
        .as_str()
        .unwrap()
        .contains("check"));
    assert!(tool("propose_check")["description"]
        .as_str()
        .unwrap()
        .contains("gh pr checks 123"));
    let schema = tool("propose_check")["inputSchema"].to_string();
    assert!(schema.contains("at least 60"), "every_secs doc missing");
    assert!(
        schema.contains("not-matching to matching"),
        "notify_mode doc missing"
    );
}

#[tokio::test]
async fn check_docs_match_alert_and_exit_code_behavior() {
    let env = start().await;
    let mut c = connected(&env).await;
    let r = c.rpc("tools/list", json!({})).await;
    let schema = r.to_string();
    // on_match also notifies once on matching -> not-matching (checks/alert.rs).
    assert!(
        schema.contains("once when it stops matching"),
        "on_match recovery doc missing"
    );
    // exit_code None (timeout or failed start) counts as "not equal" (checks/condition.rs).
    assert!(
        schema.contains("timed out or failed to start"),
        "exit_code doc incomplete"
    );
}

fn agent_ok_task(env: &Env) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: "deploy".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

fn handoff_check() -> Value {
    json!({
        "command": "true",
        "working_dir": null,
        "schedule": {"type": "interval", "every_secs": 300},
        "conditions": [{"type": "exit_code", "op": "eq", "value": 0}],
        "combinator": "all",
        "notify_mode": "on_match_handoff",
        "timeout_secs": 30
    })
}

fn enable_launcher(env: &Env, name: &str) {
    let l = env
        .svc
        .list_launchers(&Actor::Human)
        .unwrap()
        .into_iter()
        .find(|l| l.name == name)
        .unwrap();
    env.svc
        .update_launcher(
            &Actor::Human,
            l.id,
            service::LauncherInput {
                project_id: None,
                needs_repo: false,
                name: l.name,
                command: l.command,
                working_dir: l.working_dir,
                timeout_secs: Some(l.timeout_secs),
                enabled: true,
            },
        )
        .unwrap();
}

#[tokio::test]
async fn propose_handoff_check_by_launcher_name() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "check": handoff_check(), "handoff_launcher": "code"}),
        )
        .await;
    assert!(!err, "{text}");
    let stored = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .ready
        .unwrap();
    assert_eq!(stored.approval, ApprovalState::Pending);
    assert!(stored.def.handoff_launcher_id.is_some());

    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let d: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(d["checks"]["ready"]["handoff_launcher"], "code");
    assert!(d["checks"]["ready"]["stopped_reason"].is_null());
    assert!(d.get("check").is_none(), "the old `check` field is gone");
    assert_eq!(d["handoff"]["state"], "none");
}

#[tokio::test]
async fn propose_with_unknown_launcher_errors() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    // Seeded launchers are disabled, so a real name is refused too.
    for name in ["nope", "code"] {
        let (err, text) = c
            .call(
                "propose_check",
                json!({"task_id": id, "check": handoff_check(), "handoff_launcher": name}),
            )
            .await;
        assert!(err);
        assert!(text.contains("unknown or disabled launcher"), "{text}");
    }
    assert!(env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .ready
        .is_none());
}

#[tokio::test]
async fn propose_with_raw_launcher_id_errors() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let mut check = handoff_check();
    check["handoff_launcher_id"] = json!(1);
    let (err, text) = c
        .call("propose_check", json!({"task_id": id, "check": check}))
        .await;
    assert!(err);
    assert!(
        text.contains("use handoff_launcher (a launcher name) instead of handoff_launcher_id"),
        "{text}"
    );
}

#[tokio::test]
async fn create_task_with_inline_handoff_check_by_launcher_name() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let (err, blocks) = c
        .call_all(
            "create_task",
            json!({"title": "ship it", "check": handoff_check(), "handoff_launcher": "code"}),
        )
        .await;
    assert!(!err, "{blocks:?}");
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    let id = serde_json::from_str::<Value>(&blocks[0]).unwrap()["id"]
        .as_i64()
        .unwrap();
    let cv: Value = serde_json::from_str(&blocks[1]).unwrap();
    assert_eq!(cv["approval"], "pending");
    assert_eq!(cv["handoff_launcher"], "code");
    let launcher = env
        .svc
        .list_launchers(&Actor::Human)
        .unwrap()
        .into_iter()
        .find(|l| l.name == "code")
        .unwrap();
    let stored = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .ready
        .unwrap();
    assert_eq!(stored.approval, ApprovalState::Pending);
    assert_eq!(stored.def.handoff_launcher_id, Some(launcher.id));
    assert_eq!(stored.proposed_by, Actor::Agent("claude-code".into()));
}

#[tokio::test]
async fn create_task_with_raw_launcher_id_errors() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let mut check = handoff_check();
    check["handoff_launcher_id"] = json!(1);
    let (err, text) = c
        .call("create_task", json!({"title": "t", "check": check}))
        .await;
    assert!(err, "{text}");
    assert!(
        text.contains("use handoff_launcher (a launcher name) instead of handoff_launcher_id"),
        "{text}"
    );
    assert!(env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn create_task_with_unknown_launcher_creates_nothing() {
    let env = start().await;
    let mut c = connected(&env).await;
    // Seeded launchers are disabled, so a real name is refused too.
    for name in ["nope", "code"] {
        let (err, text) = c
            .call(
                "create_task",
                json!({"title": "t", "check": handoff_check(), "handoff_launcher": name}),
            )
            .await;
        assert!(err, "{text}");
        assert!(
            text.contains(&format!("unknown or disabled launcher: {name}")),
            "{text}"
        );
    }
    assert!(env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn create_task_handoff_launcher_without_check_errors() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "t", "handoff_launcher": "code"}),
        )
        .await;
    assert!(err, "{text}");
    assert!(text.contains("handoff_launcher needs a check"), "{text}");
    assert!(env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn list_launchers_hides_disabled() {
    let env = start().await;
    let mut c = connected(&env).await;
    let (err, text) = c.call("list_launchers", json!({})).await;
    assert!(!err, "{text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!([]));
    enable_launcher(&env, "code");
    let (err, text) = c.call("list_launchers", json!({})).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert_eq!(v[0]["name"], "code");
    assert!(v[0]["command"].as_str().unwrap().contains("{id}"));
    assert!(v[0]["is_default"].is_boolean());
}

#[tokio::test]
async fn agent_cancels_handoff() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let (err, text) = c.call("cancel_handoff", json!({"task_id": id})).await;
    assert!(err, "nothing armed: {text}");
    // A human-approved hand-off check is armed; the agent can cancel it.
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "check": handoff_check(), "handoff_launcher": "code"}),
        )
        .await;
    assert!(!err, "{text}");
    let check = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .ready
        .unwrap();
    env.svc
        .approve_check(&Actor::Human, check.id, &check.current_hash())
        .unwrap();
    let (err, text) = c.call("cancel_handoff", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let stored = env
        .svc
        .get_task(&Actor::Human, id)
        .unwrap()
        .checks
        .ready
        .unwrap();
    assert_eq!(
        stored.stopped_reason,
        Some(dotic_core::checks::StopReason::Cancelled)
    );
    let (_, text) = c.call("get_task", json!({"task_id": id})).await;
    let d: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(d["checks"]["ready"]["stopped_reason"], "cancelled");
}

#[tokio::test]
async fn agent_cannot_set_handoff_fields_on_update_task() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let r = c
        .rpc_msg(
            "tools/call",
            json!({"name": "update_task", "arguments": {"task_id": id, "handoff_at": "2026-12-01T10:00:00Z"}}),
        )
        .await;
    let text = r.to_string();
    assert!(text.contains("handoff_at"), "{text}");
    assert_eq!(
        env.svc
            .get_task(&Actor::Human, id)
            .unwrap()
            .task
            .handoff
            .state,
        HandoffState::None
    );
}

#[tokio::test]
async fn launch_failure_reason_hidden_from_agents_on_human_only_tasks() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let tk = env
        .svc
        .hand_off(
            &Actor::Human,
            id,
            None,
            dotic_core::launchers::LaunchTrigger::Manual,
        )
        .unwrap();
    env.svc
        .finish_launch(
            tk.run_id,
            dotic_core::checks::RunOutput {
                exit_code: Some(1),
                stdout: String::new(),
                stderr: "secret-token-leak\n".into(),
                timed_out: false,
                truncated: false,
            },
            false,
        )
        .unwrap();
    let failed = |text: &str| -> Value {
        let d: Value = serde_json::from_str(text).unwrap();
        d["activity"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["action"] == "handoff_failed")
            .unwrap()
            .clone()
    };
    // Agent-ok: the reason is visible.
    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    assert_eq!(
        failed(&text)["changes"]["reason"]["to"],
        "secret-token-leak"
    );
    // Human-only: the entry stays, the reason is gone.
    env.svc
        .update_task(
            &Actor::Human,
            id,
            service::TaskPatch {
                agent_policy: Some(AgentPolicy::HumanOnly),
                ..Default::default()
            },
        )
        .unwrap();
    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    assert!(!text.contains("secret-token-leak"), "{text}");
    let e = failed(&text);
    assert!(e["changes"].get("reason").is_none(), "{e}");
    assert_eq!(e["changes"]["handoff"]["to"]["state"], "failed");
}

fn human_only_task(env: &Env, title: &str) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: title.into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::HumanOnly),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

const PENDING: &str = "Pending human approval \u{2014} NOT applied yet.";

#[tokio::test]
async fn update_human_only_returns_pending_text() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "old");
    let (err, texts) = c
        .call_all(
            "update_task",
            json!({"task_id": id, "title": "new", "notes": "n"}),
        )
        .await;
    assert!(!err, "{texts:?}");
    assert_eq!(texts.len(), 2);
    assert!(texts[0].starts_with(PENDING), "{}", texts[0]);
    assert!(
        texts[0].ends_with("now contains: title \u{2192} \"new\", notes (edited)."),
        "{}",
        texts[0]
    );
    let p: Value = serde_json::from_str(&texts[1]).unwrap();
    assert_eq!(p["state"], "open");
    assert_eq!(p["task_id"], id);
    let t = env.svc.get_task(&Actor::Human, id).unwrap().task;
    assert_eq!(t.title, "old", "nothing applied");
}

#[tokio::test]
async fn pending_text_lists_proposed_values() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = env
        .svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: "t".into(),
                notes: String::new(),
                due_at: Some(Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap()),
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::HumanOnly),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id;
    let (err, texts) = c
        .call_all(
            "update_task",
            json!({"task_id": id, "due_at": null, "remind_at": "2026-12-02T08:30:00Z",
                   "project": "web", "tags": ["a", "b"]}),
        )
        .await;
    assert!(!err, "{texts:?}");
    assert!(texts[0].starts_with(PENDING), "{}", texts[0]);
    assert!(
        texts[0].ends_with(
            "now contains: due_at \u{2192} none, remind_at \u{2192} 2026-12-02T08:30:00Z, \
             project \u{2192} \"web\", tags \u{2192} [\"a\",\"b\"]."
        ),
        "{}",
        texts[0]
    );
}

#[tokio::test]
async fn complete_human_only_returns_pending_text() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "t");
    let (err, texts) = c.call_all("complete_task", json!({"task_id": id})).await;
    assert!(!err, "{texts:?}");
    assert_eq!(texts.len(), 2);
    assert!(texts[0].starts_with(PENDING), "{}", texts[0]);
    assert!(
        texts[0].ends_with("now contains: status \u{2192} done."),
        "{}",
        texts[0]
    );
    let t = env.svc.get_task(&Actor::Human, id).unwrap().task;
    assert_eq!(t.status, Status::Open);
}

#[tokio::test]
async fn revert_returns_withdrawn_text() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "orig");
    let (_, texts) = c
        .call_all("update_task", json!({"task_id": id, "title": "other"}))
        .await;
    let pid = serde_json::from_str::<Value>(&texts[1]).unwrap()["id"].clone();
    let (err, texts) = c
        .call_all("update_task", json!({"task_id": id, "title": "orig"}))
        .await;
    assert!(!err, "{texts:?}");
    assert_eq!(
        texts[0],
        format!("Proposal #{pid} withdrawn: every field is back to the task's current value; nothing is pending.")
    );
    let p: Value = serde_json::from_str(&texts[1]).unwrap();
    assert_eq!(p["state"], "withdrawn");
}

#[tokio::test]
async fn get_task_shows_pending_proposal() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "t");
    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("pending_proposal").is_none() && v.get("last_decided_proposal").is_none());

    c.call("update_task", json!({"task_id": id, "notes": "hello"}))
        .await;
    let (_, text) = c.call("get_task", json!({"task_id": id})).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["pending_proposal"]["state"], "open");
    assert_eq!(v["pending_proposal"]["changes"]["notes"]["value"], "hello");
    assert_eq!(v["pending_proposal"]["stale_fields"], json!([]));
}

#[tokio::test]
async fn withdraw_proposal_tool() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "t");
    let (err, text) = c.call("withdraw_proposal", json!({"task_id": id})).await;
    assert!(err, "no proposal yet: {text}");

    c.call("update_task", json!({"task_id": id, "notes": "x"}))
        .await;
    let (err, text) = c.call("withdraw_proposal", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap()["state"],
        "withdrawn"
    );
    let (_, text) = c.call("get_task", json!({"task_id": id})).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(v.get("pending_proposal").is_none());
}

#[tokio::test]
async fn update_task_rejects_status_done() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = human_only_task(&env, "t");
    let msg = c
        .rpc_msg(
            "tools/call",
            json!({"name": "update_task", "arguments": {"task_id": id, "status": "done"}}),
        )
        .await;
    let rendered = msg.to_string();
    assert!(
        msg.get("error").is_some() || msg["result"]["isError"].as_bool() == Some(true),
        "{rendered}"
    );
    assert!(rendered.contains("unknown variant `done`"), "{rendered}");
}

fn mk_project(env: &Env, name: &str, repo: Option<&str>) -> i64 {
    env.svc
        .create_project(
            &Actor::Human,
            service::ProjectInput {
                name: name.into(),
                repo_path: repo.map(String::from),
                base_branch: repo.map(|_| "main".to_string()),
                extra_dirs: vec![],
                setup_command: None,
                setup_timeout_secs: None,
                default_launcher_id: None,
                review_agent_work: None,
            },
        )
        .unwrap()
        .id
}

fn mk_launcher(env: &Env, name: &str, project_id: Option<i64>, command: &str) -> i64 {
    env.svc
        .create_launcher(
            &Actor::Human,
            service::LauncherInput {
                project_id,
                needs_repo: project_id.is_some(),
                name: name.into(),
                command: command.into(),
                working_dir: None,
                timeout_secs: None,
                enabled: true,
            },
        )
        .unwrap()
        .id
}

fn task_in(env: &Env, project: Option<&str>) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            service::NewTask {
                title: "t".into(),
                notes: String::new(),
                due_at: None,
                remind_at: None,
                project: project.map(String::from),
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

#[tokio::test]
async fn list_projects_visible_to_agents() {
    let env = start().await;
    let a = mk_project(&env, "alpha", Some(env_repo()));
    mk_project(&env, "beta", None);
    mk_launcher(&env, "alpha-only", Some(a), "echo {id}");
    let mut c = connected(&env).await;
    let (err, text) = c.call("list_projects", json!({})).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    let alpha = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "alpha")
        .unwrap();
    assert_eq!(alpha["base_branch"], "main");
    assert!(alpha["repo_path"].is_string());
    assert_eq!(alpha["launchers"], json!(["alpha-only"]));
    let beta = v
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "beta")
        .unwrap();
    assert!(beta["repo_path"].is_null() && beta["base_branch"].is_null());
    assert_eq!(beta["launchers"], json!([]));
    let msg = c
        .rpc_msg(
            "tools/call",
            json!({"name": "list_projects", "arguments": {"bogus": 1}}),
        )
        .await;
    assert!(msg.to_string().contains("unknown field `bogus`"), "{msg}");
}

fn env_repo() -> &'static str {
    env!("CARGO_MANIFEST_DIR")
}

#[tokio::test]
async fn list_launchers_filtered_by_task() {
    let env = start().await;
    let a = mk_project(&env, "alpha", None);
    let b = mk_project(&env, "beta", None);
    mk_launcher(&env, "gen", None, "echo {id}");
    mk_launcher(&env, "in-a", Some(a), "echo {id}");
    mk_launcher(&env, "in-b", Some(b), "echo {id}");
    let ta = task_in(&env, Some("alpha"));
    let tn = task_in(&env, None);
    let mut c = connected(&env).await;
    let names = |text: &str| -> Vec<String> {
        let v: Value = serde_json::from_str(text).unwrap();
        let mut n: Vec<String> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l["name"].as_str().unwrap().to_string())
            .collect();
        n.sort();
        n
    };
    let (err, text) = c.call("list_launchers", json!({"task_id": ta})).await;
    assert!(!err, "{text}");
    assert_eq!(names(&text), ["gen", "in-a"]);
    let v: Value = serde_json::from_str(&text).unwrap();
    let in_a = v
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "in-a")
        .unwrap();
    assert_eq!(in_a["project"], "alpha");
    assert_eq!(in_a["needs_repo"], true);
    let gen = v
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "gen")
        .unwrap();
    assert!(gen["project"].is_null());
    assert_eq!(gen["needs_repo"], false);
    let (_, text) = c.call("list_launchers", json!({"task_id": tn})).await;
    assert_eq!(names(&text), ["gen"]);
    let (_, text) = c.call("list_launchers", json!({"project": "beta"})).await;
    assert_eq!(names(&text), ["gen", "in-b"]);
    let (_, text) = c.call("list_launchers", json!({})).await;
    assert_eq!(names(&text), ["gen", "in-a", "in-b"]);
    let (err, text) = c
        .call("list_launchers", json!({"task_id": ta, "project": "alpha"}))
        .await;
    assert!(err && text.contains("not both"), "{text}");
    let (err, text) = c.call("list_launchers", json!({"project": "nope"})).await;
    assert!(err && text.contains("unknown project"), "{text}");
    let msg = c
        .rpc_msg(
            "tools/call",
            json!({"name": "list_launchers", "arguments": {"bogus": 1}}),
        )
        .await;
    assert!(msg.to_string().contains("unknown field `bogus`"), "{msg}");
}

#[tokio::test]
async fn handoff_launcher_name_resolves_within_task_project() {
    let env = start().await;
    let a = mk_project(&env, "alpha", None);
    let b = mk_project(&env, "beta", None);
    let xa = mk_launcher(&env, "x", Some(a), "echo a {id}");
    let xb = mk_launcher(&env, "x", Some(b), "echo b {id}");
    let tb = task_in(&env, Some("beta"));
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": tb, "check": handoff_check(), "handoff_launcher": "x"}),
        )
        .await;
    assert!(!err, "{text}");
    let stored = env
        .svc
        .get_task(&Actor::Human, tb)
        .unwrap()
        .checks
        .ready
        .unwrap();
    assert_eq!(stored.def.handoff_launcher_id, Some(xb));
    assert_ne!(stored.def.handoff_launcher_id, Some(xa));
    // A launcher of another project is not reachable.
    mk_launcher(&env, "only-a", Some(a), "echo {id}");
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": tb, "check": handoff_check(), "handoff_launcher": "only-a"}),
        )
        .await;
    assert!(
        err && text.contains("unknown or disabled launcher"),
        "{text}"
    );
    // Inline check on create_task resolves in the named project.
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "n", "project": "alpha", "check": handoff_check(), "handoff_launcher": "x"}),
        )
        .await;
    assert!(!err, "{text}");
    let new_id = serde_json::from_str::<Value>(&text).unwrap()["id"]
        .as_i64()
        .unwrap();
    let stored = env
        .svc
        .get_task(&Actor::Human, new_id)
        .unwrap()
        .checks
        .ready
        .unwrap();
    assert_eq!(stored.def.handoff_launcher_id, Some(xa));
    // Without a project only General launchers resolve.
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "n2", "check": handoff_check(), "handoff_launcher": "x"}),
        )
        .await;
    assert!(
        err && text.contains("unknown or disabled launcher"),
        "{text}"
    );
}

#[tokio::test]
async fn agent_cannot_reach_project_mutations() {
    let env = start().await;
    let mut c = connected(&env).await;
    let r = c.rpc("tools/list", json!({})).await;
    for t in r["tools"].as_array().unwrap() {
        let n = t["name"].as_str().unwrap();
        for bad in [
            "create_project",
            "update_project",
            "delete_project",
            "create_launcher",
            "update_launcher",
            "delete_launcher",
            "copy_launcher",
        ] {
            assert_ne!(n, bad);
        }
    }
    let msg = c
        .rpc_msg(
            "tools/call",
            json!({"name": "create_project", "arguments": {"name": "x"}}),
        )
        .await;
    let rejected = msg.get("error").is_some() || msg["result"]["isError"].as_bool() == Some(true);
    assert!(rejected, "{msg}");
}

// ---- task lifecycle (Task 8) ----

const REVIEW_PR: &str =
    "Moved to Awaiting review (PR linked); the human or the PR merge will close it.";
const REVIEW_NO_PR: &str = "Moved to Awaiting review; the human will close it.";

async fn task_json(c: &mut Client, id: i64) -> Value {
    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    serde_json::from_str(&text).unwrap()
}

/// An agent-ok task claimed by the test agent through MCP.
async fn claimed_task(env: &Env, c: &mut Client) -> i64 {
    let id = agent_ok_task(env);
    let (err, text) = c.call("claim_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    id
}

#[tokio::test]
async fn create_with_blockers_and_pr() {
    let env = start().await;
    let mut c = connected(&env).await;
    let a = agent_ok_task(&env);
    let (err, texts) = c
        .call_all(
            "create_task",
            json!({"title": "follow up", "blocked_by_add": [format!("#{a}"), "o/r#5"],
                   "pr_url": "o/r#9", "review_required": true}),
        )
        .await;
    assert!(!err, "{texts:?}");
    let t: Value = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(t["pr_url"], "https://github.com/o/r/pull/9");
    assert_eq!(t["review_required"], true);
    let id = t["id"].as_i64().unwrap();
    let d = task_json(&mut c, id).await;
    assert_eq!(d["blocked"], true);
    let refs: Vec<&str> = d["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["ref"].as_str().unwrap())
        .collect();
    assert_eq!(refs, [format!("#{a}").as_str(), "o/r#5"]);
    assert_eq!(d["blockers"][0]["kind"], "task");
    assert_eq!(d["blockers"][1]["kind"], "pr");

    // A bad ref creates nothing.
    let before = env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .len();
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "x", "blocked_by_add": ["nonsense"]}),
        )
        .await;
    assert!(err, "{text}");
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "x", "blocked_by_add": ["#99999"]}),
        )
        .await;
    assert!(err, "{text}");
    let after = env
        .svc
        .list_tasks(&Actor::Human, Default::default())
        .unwrap()
        .len();
    assert_eq!(before, after);
}

#[tokio::test]
async fn update_remove_blocker_on_human_only_reports_pending() {
    let env = start().await;
    let mut c = connected(&env).await;
    let a = agent_ok_task(&env);
    let id = human_only_task(&env, "waits");
    let r = task_ref(a);
    env.svc.add_blockers(&Actor::Human, id, vec![r]).unwrap();
    let (err, texts) = c
        .call_all(
            "update_task",
            json!({"task_id": id, "blocked_by_remove": [format!("#{a}")]}),
        )
        .await;
    assert!(!err, "{texts:?}");
    assert!(texts[0].starts_with(PENDING), "{}", texts[0]);
    let d = task_json(&mut c, id).await;
    assert_eq!(
        d["blockers"].as_array().unwrap().len(),
        1,
        "nothing applied"
    );

    // Adding a blocker applies directly and returns the task.
    let (err, texts) = c
        .call_all(
            "update_task",
            json!({"task_id": id, "blocked_by_add": ["o/r#3"]}),
        )
        .await;
    assert!(!err, "{texts:?}");
    let t: Value = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(t["id"], id);
    assert_eq!(
        task_json(&mut c, id).await["blockers"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

fn task_ref(id: i64) -> dotic_core::prs::BlockerRef {
    dotic_core::prs::BlockerRef::Task(id)
}

#[tokio::test]
async fn complete_into_review_copy() {
    let env = start().await;
    let mut c = connected(&env).await;
    // With a PR linked.
    let id = claimed_task(&env, &mut c).await;
    let (err, text) = c
        .call("update_task", json!({"task_id": id, "pr_url": "o/r#7"}))
        .await;
    assert!(!err, "{text}");
    let (err, texts) = c.call_all("complete_task", json!({"task_id": id})).await;
    assert!(!err, "{texts:?}");
    assert_eq!(texts[0], REVIEW_PR);
    let t: Value = serde_json::from_str(&texts[1]).unwrap();
    assert_eq!(t["status"], "awaiting_review");
    assert_eq!(
        env.svc.get_task(&Actor::Human, id).unwrap().task.status,
        Status::AwaitingReview
    );

    // Review required, no PR.
    let id = claimed_task(&env, &mut c).await;
    let (err, text) = c
        .call(
            "update_task",
            json!({"task_id": id, "review_required": true}),
        )
        .await;
    assert!(!err, "{text}");
    let (err, texts) = c.call_all("complete_task", json!({"task_id": id})).await;
    assert!(!err, "{texts:?}");
    assert_eq!(texts[0], REVIEW_NO_PR);

    // A plain task completes as before.
    let id = claimed_task(&env, &mut c).await;
    let (err, texts) = c.call_all("complete_task", json!({"task_id": id})).await;
    assert!(!err, "{texts:?}");
    let t: Value = serde_json::from_str(&texts[0]).unwrap();
    assert_eq!(t["status"], "done");
}

fn gh(state: dotic_core::lifecycle::PrState) -> dotic_core::prs::GhPr {
    dotic_core::prs::GhPr {
        state,
        is_draft: false,
        merged_at: None,
    }
}

#[tokio::test]
async fn complete_reports_final_status_when_pr_already_settled() {
    use dotic_core::lifecycle::PrState;
    let env = start().await;
    let mut c = connected(&env).await;
    for (state, want) in [(PrState::Merged, "done"), (PrState::Closed, "open")] {
        let url = format!(
            "https://github.com/o/r/pull/{}",
            if want == "done" { 21 } else { 22 }
        );
        // A merge counts for the agent's link only if it came after it: the
        // PR merged mid-run (the clock stays at t0).
        let merged_at = (state == PrState::Merged)
            .then(|| Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap());
        env.svc
            .apply_pr_result(
                &url,
                Ok(dotic_core::prs::GhPr {
                    merged_at,
                    ..gh(state)
                }),
            )
            .unwrap();
        let id = claimed_task(&env, &mut c).await;
        let (err, text) = c
            .call("update_task", json!({"task_id": id, "pr_url": url}))
            .await;
        assert!(!err, "{text}");
        let (err, texts) = c.call_all("complete_task", json!({"task_id": id})).await;
        assert!(!err, "{texts:?}");
        if want == "done" {
            let t: Value = serde_json::from_str(&texts[0]).unwrap();
            assert_eq!(t["status"], "done", "{texts:?}");
        } else {
            // A cached closed state may be stale (reopened): the task waits
            // in review for a fresh poll.
            assert_eq!(texts[0], REVIEW_PR, "{texts:?}");
            let t: Value = serde_json::from_str(&texts[1]).unwrap();
            assert_eq!(t["status"], "awaiting_review");
            env.svc.apply_pr_result(&url, Ok(gh(state))).unwrap();
            let d = task_json(&mut c, id).await;
            assert_eq!(d["task"]["status"], "open", "{d}");
        }
    }
}

#[tokio::test]
async fn propose_check_role_default() {
    let env = start().await;
    enable_launcher(&env, "code");
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let plain = |mode: &str| {
        json!({"command": "true", "working_dir": null,
               "schedule": {"type": "interval", "every_secs": 300},
               "conditions": [], "combinator": "all", "notify_mode": mode, "timeout_secs": 30})
    };
    // Handoff mode defaults to ready.
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "check": handoff_check(), "handoff_launcher": "code"}),
        )
        .await;
    assert!(!err, "{text}");
    let d = task_json(&mut c, id).await;
    assert!(
        d["checks"]["ready"].is_object() && d["checks"]["done"].is_null(),
        "{d}"
    );
    // Anything else defaults to done, and leaves the ready check alone.
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "check": plain("on_match")}),
        )
        .await;
    assert!(!err, "{text}");
    let d = task_json(&mut c, id).await;
    assert!(
        d["checks"]["ready"].is_object() && d["checks"]["done"].is_object(),
        "{d}"
    );
    // on_match_complete is accepted for a done check.
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "check": plain("on_match_complete")}),
        )
        .await;
    assert!(!err, "{text}");
    assert_eq!(
        task_json(&mut c, id).await["checks"]["done"]["def"]["notify_mode"],
        "on_match_complete"
    );
    // An explicit role wins over the mode.
    let (err, text) = c
        .call(
            "propose_check",
            json!({"task_id": id, "role": "ready", "check": plain("on_match")}),
        )
        .await;
    assert!(!err, "{text}");
    let d = task_json(&mut c, id).await;
    assert_eq!(d["checks"]["ready"]["def"]["notify_mode"], "on_match");
    assert_eq!(
        d["checks"]["done"]["def"]["notify_mode"],
        "on_match_complete"
    );
}

#[tokio::test]
async fn get_task_shows_lifecycle_fields() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    let d = task_json(&mut c, id).await;
    assert_eq!(d["blocked"], false);
    assert_eq!(d["blockers"], json!([]));
    assert!(d["pr"].is_null());
    assert_eq!(d["review_required"], false);
    assert!(d["checks"]["ready"].is_null() && d["checks"]["done"].is_null());
    assert!(d.get("check").is_none());

    let blocker = agent_ok_task(&env);
    env.svc
        .add_blockers(&Actor::Human, id, vec![task_ref(blocker)])
        .unwrap();
    let url = "https://github.com/o/r/pull/12";
    env.svc
        .update_task(
            &Actor::Human,
            id,
            service::TaskPatch {
                pr_url: Some(Some(url.into())),
                review_required: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    let d = task_json(&mut c, id).await;
    assert_eq!(d["blocked"], true);
    assert_eq!(d["review_required"], true);
    assert_eq!(
        d["blockers"][0],
        json!({"kind": "task", "ref": format!("#{blocker}"), "state": "open", "cleared": false})
    );
    assert_eq!(d["pr"]["url"], url);
    assert_eq!(d["pr"]["state"], "unknown");
    assert!(d["pr"]["last_checked_at"].is_null() && d["pr"]["last_error"].is_null());
    assert!(d["pr"].get("is_draft").is_some());

    // The blocker completes: the blocker clears.
    env.svc.complete_task(&Actor::Human, blocker).unwrap();
    let d = task_json(&mut c, id).await;
    assert_eq!(d["blocked"], false);
    assert_eq!(d["blockers"][0]["cleared"], true);
    assert_eq!(d["blockers"][0]["state"], "done");
}

#[tokio::test]
async fn list_tasks_blocked_filter() {
    let env = start().await;
    let mut c = connected(&env).await;
    let a = agent_ok_task(&env);
    let b = agent_ok_task(&env);
    env.svc
        .add_blockers(&Actor::Human, b, vec![task_ref(a)])
        .unwrap();
    let ids = |text: &str| -> Vec<i64> {
        serde_json::from_str::<Value>(text)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect()
    };
    let (err, text) = c.call("list_tasks", json!({"blocked": true})).await;
    assert!(!err, "{text}");
    assert_eq!(ids(&text), [b]);
    let (_, text) = c.call("list_tasks", json!({"blocked": false})).await;
    assert_eq!(ids(&text), [a]);
    let (_, text) = c.call("list_tasks", json!({})).await;
    assert_eq!(ids(&text), [a, b]);
    // The status filter accepts awaiting_review.
    let (err, text) = c
        .call("list_tasks", json!({"status": ["awaiting_review"]}))
        .await;
    assert!(!err, "{text}");
    assert!(ids(&text).is_empty());
}

#[tokio::test]
async fn list_projects_shows_review_agent_work() {
    let env = start().await;
    mk_project(&env, "alpha", Some(env_repo()));
    mk_project(&env, "beta", None);
    let mut c = connected(&env).await;
    let (_, text) = c.call("list_projects", json!({})).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    let get = |n: &str| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(get("alpha")["review_agent_work"], true);
    assert_eq!(get("beta")["review_agent_work"], false);
}

#[tokio::test]
async fn unknown_args_still_rejected() {
    let env = start().await;
    let mut c = connected(&env).await;
    let id = agent_ok_task(&env);
    for (tool, args, field) in [
        (
            "create_task",
            json!({"title": "x", "blocked_by": ["#1"]}),
            "blocked_by",
        ),
        (
            "create_task",
            json!({"title": "x", "blocked_by_remove": ["#1"]}),
            "blocked_by_remove",
        ),
        (
            "update_task",
            json!({"task_id": id, "blocked": true}),
            "blocked",
        ),
        ("list_tasks", json!({"blockd": true}), "blockd"),
        (
            "propose_check",
            json!({"task_id": id, "check": handoff_check(), "roles": "ready"}),
            "roles",
        ),
    ] {
        let msg = c
            .rpc_msg("tools/call", json!({"name": tool, "arguments": args}))
            .await;
        let rendered = msg.to_string();
        let rejected =
            msg.get("error").is_some() || msg["result"]["isError"].as_bool() == Some(true);
        assert!(rejected, "{tool} accepted `{field}`: {rendered}");
        assert!(
            rendered.contains(&format!("unknown field `{field}`")),
            "{rendered}"
        );
    }
}

async fn start_with_owner(owner: &str) -> Env {
    let t0 = Utc.with_ymd_and_hms(2026, 11, 28, 9, 0, 0).unwrap();
    let clock = Arc::new(FakeClock::new(t0));
    let store = Arc::new(Store::open_in_memory().unwrap());
    let o = owner.to_string();
    let svc = Service::new(store.clone(), clock)
        .with_launch_mcp_dir(std::env::temp_dir())
        .with_branch_owner(Arc::new(move || Some(o.clone())));
    let (_, token) = create_token(&store, "claude-code", t0).unwrap();
    let shutdown = CancellationToken::new();
    let addr = serve_mcp(svc.clone(), store, 0, shutdown.clone())
        .await
        .unwrap();
    Env {
        addr,
        token,
        svc,
        shutdown,
    }
}

fn human_seed(env: &Env, title: &str, notes: &str, ticket: Option<&str>) -> i64 {
    env.svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: title.into(),
                notes: notes.into(),
                due_at: None,
                remind_at: None,
                project: Some("safari".into()),
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: ticket.map(String::from),
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id
}

const SAFARI_TITLE: &str = "Fix Safari login redirect loop";
const SAFARI_NOTES: &str = "LoginForm redirects back to /login after auth on Safari";

#[tokio::test]
async fn create_task_refusal_text() {
    let env = start().await;
    let id = human_seed(&env, SAFARI_TITLE, SAFARI_NOTES, Some("ABC-1"));
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": SAFARI_TITLE, "notes": SAFARI_NOTES, "project": "safari"}),
        )
        .await;
    assert!(!err, "{text}");
    assert!(text.starts_with("NOT created:"), "{text}");
    assert!(
        text.contains(&format!("#{id} {SAFARI_TITLE} (open, safari, ABC-1)")),
        "{text}"
    );
    assert!(
        text.ends_with("If your task is different work, call create_task again with the same arguments plus checked_duplicates: [ids]. If it is the same work, add a comment on that task instead (or propose edits to it)."),
        "{text}"
    );
    assert!(!text.contains("no project"), "{text}");
    let (_, list) = c.call("list_tasks", json!({})).await;
    assert_eq!(
        serde_json::from_str::<Value>(&list)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn create_task_with_checked_duplicates_creates() {
    let env = start().await;
    let id = human_seed(&env, SAFARI_TITLE, SAFARI_NOTES, None);
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": SAFARI_TITLE, "notes": SAFARI_NOTES, "project": "safari",
                "checked_duplicates": [id], "ticket": "abc-9", "out_of_scope": "billing"}),
        )
        .await;
    assert!(!err, "{text}");
    let t: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(t["ticket"], "ABC-9");
    assert_eq!(t["out_of_scope"], "billing");
}

#[tokio::test]
async fn invalid_branch_error_names_owner() {
    let env = start_with_owner("mbarrionuevo").await;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "t", "branch": "Bad Branch!"}),
        )
        .await;
    assert!(err, "{text}");
    assert!(text.contains("mbarrionuevo/"), "{text}");
    assert!(
        text.contains("mbarrionuevo/pds-1_fix-login-error"),
        "{text}"
    );
}

#[tokio::test]
async fn get_task_returns_fields() {
    let env = start_with_owner("mbarrionuevo").await;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": "Add retries", "ticket": "ABC-7", "out_of_scope": "no schema changes"}),
        )
        .await;
    assert!(!err, "{text}");
    let id = serde_json::from_str::<Value>(&text).unwrap()["id"]
        .as_i64()
        .unwrap();
    let (err, text) = c.call("get_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let t: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(t["task"]["ticket"], "ABC-7");
    assert_eq!(t["task"]["branch"], "mbarrionuevo/abc-7_add-retries");
    assert_eq!(t["task"]["out_of_scope"], "no schema changes");
}

#[tokio::test]
async fn update_new_fields_on_human_only_is_proposal() {
    let env = start_with_owner("mbarrionuevo").await;
    let mut c = connected(&env).await;
    let (_, text) = c
        .call(
            "create_task",
            json!({"title": "Add retries", "ticket": "ABC-7"}),
        )
        .await;
    let id = serde_json::from_str::<Value>(&text).unwrap()["id"]
        .as_i64()
        .unwrap();
    // Human-only: the edit is a proposal, nothing applied.
    let (err, text) = c
        .call("update_task", json!({"task_id": id, "ticket": ""}))
        .await;
    assert!(!err, "{text}");
    assert!(text.contains("Pending human approval"), "{text}");
}

#[tokio::test]
async fn list_tasks_ticket_filter() {
    let env = start().await;
    human_seed(&env, "one", "", Some("ABC-1"));
    let two = human_seed(&env, "two", "", Some("ABC-2"));
    let mut c = connected(&env).await;
    let (err, text) = c.call("list_tasks", json!({"ticket": "abc-2"})).await;
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    let ids: Vec<i64> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, vec![two]);
    let t = &v.as_array().unwrap()[0];
    assert_eq!(t["ticket"], "ABC-2");
    for k in ["branch", "out_of_scope"] {
        assert!(t.get(k).is_some(), "{k} missing: {t}");
    }
}

#[tokio::test]
async fn update_clears_ticket_and_branch_on_claimed_agent_ok_task() {
    let env = start_with_owner("mbarrionuevo").await;
    let id = human_seed(&env, "Add retries", "", Some("ABC-7"));
    let mut c = connected(&env).await;
    let (err, text) = c.call("claim_task", json!({"task_id": id})).await;
    assert!(!err, "{text}");
    let (_, text) = c.call("get_task", json!({"task_id": id})).await;
    let before: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(before["task"]["branch"], "mbarrionuevo/abc-7_add-retries");
    // Write a branch, then clear branch and ticket.
    let (err, text) = c
        .call(
            "update_task",
            json!({"task_id": id, "branch": "mbarrionuevo/ABC-7_custom"}),
        )
        .await;
    assert!(!err, "{text}");
    let (err, text) = c
        .call(
            "update_task",
            json!({"task_id": id, "ticket": "", "branch": ""}),
        )
        .await;
    assert!(!err, "{text}");
    let (_, text) = c.call("get_task", json!({"task_id": id})).await;
    let t: Value = serde_json::from_str(&text).unwrap();
    assert!(t["task"]["ticket"].is_null(), "{t}");
    assert_eq!(t["task"]["branch"], "mbarrionuevo/add-retries");
    assert_eq!(t["task"]["branch_generated"], true);
}

#[tokio::test]
async fn unknown_new_args_rejected() {
    let env = start().await;
    let mut c = connected(&env).await;
    let msg = c
        .rpc_msg(
            "tools/call",
            json!({"name": "create_task", "arguments": {"title": "t", "tickets": "x"}}),
        )
        .await;
    let blob = msg.to_string();
    assert!(blob.contains("unknown field"), "{blob}");
}

#[tokio::test]
async fn descriptions_mention_branch_generation() {
    let env = start().await;
    let mut c = connected(&env).await;
    let r = c.rpc("tools/list", json!({})).await;
    let desc = |name: &str| {
        r["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let d = desc("create_task");
    assert!(
        d.contains("when `branch` is omitted one is generated as {owner}/{ticket}_{slug} with the ticket lowercased"),
        "{d}"
    );
    assert!(desc("update_task").contains("{owner}/{ticket}_{slug} with the ticket lowercased"));
}

#[tokio::test]
async fn refusal_renders_missing_project_and_ticket() {
    let env = start().await;
    let id = env
        .svc
        .create_task(
            &Actor::Human,
            NewTask {
                title: SAFARI_TITLE.into(),
                notes: SAFARI_NOTES.into(),
                due_at: None,
                remind_at: None,
                project: None,
                tags: vec![],
                source: None,
                agent_policy: Some(AgentPolicy::AgentOk),
                review_required: None,
                ticket: None,
                branch: None,
                out_of_scope: String::new(),
            },
        )
        .unwrap()
        .id;
    let mut c = connected(&env).await;
    let (err, text) = c
        .call(
            "create_task",
            json!({"title": SAFARI_TITLE, "notes": SAFARI_NOTES}),
        )
        .await;
    assert!(!err, "{text}");
    assert!(
        text.contains(&format!("#{id} {SAFARI_TITLE} (open, no project)\n")),
        "{text}"
    );
}
