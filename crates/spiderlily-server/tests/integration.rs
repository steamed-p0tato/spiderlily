//! End-to-end tests: auth, hot reload, OpenAI proxy + upstream forwarding.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use spiderlily_server::AppState;

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_data_dir(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "spiderlily-test-{}-{}-{}",
        case,
        std::process::id(),
        DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pack_hello() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "rules": [
            { "id": "greeting.hello", "domain": "greeting",
              "triggers": { "keywords": ["hello", "hi"] },
              "responses": ["Hello there!"] },
            { "id": "farewell.bye", "domain": "farewell",
              "triggers": { "keywords": ["bye"] },
              "responses": ["Bye!"] }
        ]
    })
}

fn auth_header(key: &str) -> String {
    format!("Bearer {key}")
}

struct TestServer {
    base: String,
    key: String,
    tenant_id: String,
    data_dir: PathBuf,
    client: reqwest::Client,
}

impl TestServer {
    async fn boot(data_dir: PathBuf, upstream: Option<String>) -> Self {
        let state = AppState::load(&data_dir).await.expect("load state");
        let (tenant_id, key) = state
            .create_tenant("acme", upstream, std::collections::HashMap::new(), None)
            .await
            .expect("create tenant");
        let app = spiderlily_server::routes::router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base: format!("http://127.0.0.1:{port}"),
            key,
            tenant_id,
            data_dir,
            client: reqwest::Client::new(),
        }
    }

    fn auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("Authorization", auth_header(&self.key))
    }

    async fn respond(&self, input: &str) -> (u16, serde_json::Value) {
        let r = self
            .auth(self.client.post(format!("{}/v1/respond", self.base)))
            .json(&serde_json::json!({ "input": input }))
            .send()
            .await
            .expect("respond");
        let status = r.status().as_u16();
        let body = r.json().await.expect("respond json");
        (status, body)
    }

    async fn deploy(&self, pack: &serde_json::Value) -> (u16, serde_json::Value) {
        let r = self
            .auth(self.client.put(format!("{}/v1/packs", self.base)))
            .header("Content-Type", "application/json")
            .body(serde_json::to_string(pack).unwrap())
            .send()
            .await
            .expect("deploy");
        let status = r.status().as_u16();
        let body = r.json().await.expect("deploy json");
        (status, body)
    }

    /// Deploy raw pack bytes with an explicit content type (JSON or `.lily`).
    async fn deploy_bytes(&self, bytes: Vec<u8>, content_type: &str) -> (u16, serde_json::Value) {
        let r = self
            .auth(self.client.put(format!("{}/v1/packs", self.base)))
            .header("Content-Type", content_type)
            .body(bytes)
            .send()
            .await
            .expect("deploy bytes");
        let status = r.status().as_u16();
        let body = r.json().await.expect("deploy json");
        (status, body)
    }

    async fn put_routes(&self, body: &serde_json::Value) -> (u16, serde_json::Value) {
        let r = self
            .auth(self.client.put(format!("{}/v1/routes", self.base)))
            .json(body)
            .send()
            .await
            .expect("put routes");
        let status = r.status().as_u16();
        let body = r.json().await.expect("routes json");
        (status, body)
    }

    async fn get_routes(&self) -> (u16, serde_json::Value) {
        let r = self
            .auth(self.client.get(format!("{}/v1/routes", self.base)))
            .send()
            .await
            .expect("get routes");
        let status = r.status().as_u16();
        let body = r.json().await.expect("routes json");
        (status, body)
    }

    async fn chat(&self, input: &str, headers: &[(&str, &str)]) -> reqwest::Response {
        let mut req = self
            .auth(self.client.post(format!("{}/v1/chat/completions", self.base)))
            .json(&chat_body(input));
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        req.send().await.expect("chat")
    }

    fn upstream_hits(upstream: &MockUpstream) -> usize {
        upstream.hits.load(Ordering::Relaxed)
    }
}

#[tokio::test]
async fn health_is_public_and_auth_is_enforced() {
    let dir = temp_data_dir("auth");
    let srv = TestServer::boot(dir, None).await;

    let health: serde_json::Value = srv
        .client
        .get(format!("{}/health", srv.base))
        .send()
        .await
        .expect("health")
        .json()
        .await
        .expect("health json");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["tenants_loaded"], 1);

    // No key -> 401.
    let r = srv
        .client
        .post(format!("{}/v1/respond", srv.base))
        .json(&serde_json::json!({ "input": "hi" }))
        .send()
        .await
        .expect("no-key");
    assert_eq!(r.status().as_u16(), 401);

    // Wrong key -> 401.
    let r = srv
        .client
        .post(format!("{}/v1/respond", srv.base))
        .header("Authorization", "Bearer sl_live_wrong")
        .json(&serde_json::json!({ "input": "hi" }))
        .send()
        .await
        .expect("bad-key");
    assert_eq!(r.status().as_u16(), 401);

    // Right key -> 200 (placeholder pack answers hi).
    let (status, body) = srv.respond("hi").await;
    assert_eq!(status, 200);
    assert!(!body["escalate"].as_bool().unwrap());
}

#[tokio::test]
async fn packs_hot_reload_and_rejections_keep_live_pack() {
    let dir = temp_data_dir("hotreload");
    let srv = TestServer::boot(dir, None).await;

    // Deploy a real pack.
    let (status, body) = srv.deploy(&pack_hello()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "deployed");
    assert_eq!(body["rules"], 2);
    assert!(body["load_ms"].as_f64().unwrap() >= 0.0);

    // New rules are live without restart.
    let (status, body) = srv.respond("bye").await;
    assert_eq!(status, 200);
    assert_eq!(body["rule_id"], "farewell.bye");
    assert_eq!(body["reply"], "Bye!");

    // Malformed JSON -> 400, live pack untouched.
    let r = srv
        .auth(srv.client.put(format!("{}/v1/packs", srv.base)))
        .header("Content-Type", "application/json")
        .body("{not json")
        .send()
        .await
        .expect("bad json");
    assert_eq!(r.status().as_u16(), 400);

    // Schema-valid but unloadable pack (duplicate ids) -> 400.
    let dup = serde_json::json!({
        "version": 1,
        "rules": [
            { "id": "x.y", "domain": "d", "responses": ["a"] },
            { "id": "x.y", "domain": "d", "responses": ["b"] }
        ]
    });
    let (status, _) = srv.deploy(&dup).await;
    assert_eq!(status, 400);

    // Live pack still answers after both rejections.
    let (status, body) = srv.respond("hello").await;
    assert_eq!(status, 200);
    assert_eq!(body["rule_id"], "greeting.hello");
    assert_eq!(body["reply"], "Hello there!");

    // Persisted pack survives a reboot: reload state from the same dir.
    let state2 = AppState::load(&srv.data_dir).await.expect("reload");
    assert_eq!(state2.tenant_count(), 1);
}

/// Mock upstream: records bodies, returns a canned OpenAI response.
struct MockUpstream {
    base: String,
    hits: Arc<AtomicUsize>,
    seen: Arc<std::sync::Mutex<Vec<String>>>,
}

impl MockUpstream {
    async fn start() -> Self {
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let hits2 = hits.clone();
        let seen2 = seen.clone();
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |body: String| {
                let hits = hits2.clone();
                let seen = seen2.clone();
                async move {
                    hits.fetch_add(1, Ordering::Relaxed);
                    seen.lock().unwrap().push(body);
                    axum::Json(serde_json::json!({
                        "id": "chatcmpl-mock",
                        "object": "chat.completion",
                        "created": 1,
                        "model": "mock-1",
                        "choices": [{ "index": 0,
                            "message": { "role": "assistant", "content": "upstream says hi" },
                            "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": 1, "completion_tokens": 3, "total_tokens": 4 }
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind upstream");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { base: format!("http://127.0.0.1:{port}"), hits, seen }
    }
}

fn chat_body(input: &str) -> serde_json::Value {
    serde_json::json!({
        "model": "test-model",
        "messages": [
            { "role": "system", "content": "be nice" },
            { "role": "user", "content": input }
        ]
    })
}

#[tokio::test]
async fn chat_proxy_hit_and_miss_forwarding() {
    let upstream = MockUpstream::start().await;
    let dir = temp_data_dir("proxy");
    let srv = TestServer::boot(dir, Some(upstream.base.clone())).await;
    let (status, _) = srv.deploy(&pack_hello()).await;
    assert_eq!(status, 200);

    // Hit: answered locally, flagged, never touches upstream.
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .json(&chat_body("hi there"))
        .send()
        .await
        .expect("hit");
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "true");
    assert_eq!(r.headers().get("x-spiderlily-rule").unwrap(), "greeting.hello");
    assert!(r.headers().contains_key("x-spiderlily-latency-us"));
    let body: serde_json::Value = r.json().await.expect("hit json");
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["content"], "Hello there!");
    assert_eq!(body["choices"][0]["message"]["role"], "assistant");
    assert_eq!(upstream.hits.load(Ordering::Relaxed), 0, "hits must not forward");

    // Miss: forwarded to upstream with the original body, flagged false.
    let gibberish = "zzqxj wobblefnord quux";
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .header("X-Session-Id", "sess-1")
        .json(&chat_body(gibberish))
        .send()
        .await
        .expect("miss");
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "false");
    let body: serde_json::Value = r.json().await.expect("miss json");
    assert_eq!(body["choices"][0]["message"]["content"], "upstream says hi");
    assert_eq!(upstream.hits.load(Ordering::Relaxed), 1, "miss must forward once");
    let forwarded: Vec<String> = upstream.seen.lock().unwrap().clone();
    assert_eq!(forwarded.len(), 1);
    let fwd: serde_json::Value = serde_json::from_str(&forwarded[0]).expect("forwarded body is JSON");
    assert_eq!(fwd["messages"][1]["content"], gibberish, "original body forwarded");

    // Escalation was logged to disk.
    let log_path = srv.data_dir.join("escalations").join(format!("{}.jsonl", srv.tenant_id));
    let log = std::fs::read_to_string(&log_path).expect("escalation log exists");
    let entry: HashMap<String, serde_json::Value> = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(entry["query"], gibberish);
    assert_eq!(entry["escalated"], true);

    // Stats reflect the hit and the miss.
    let r = srv
        .auth(srv.client.get(format!("{}/v1/stats", srv.base)))
        .send()
        .await
        .expect("stats");
    assert_eq!(r.status().as_u16(), 200);
    let stats: serde_json::Value = r.json().await.expect("stats json");
    assert_eq!(stats["tenant_id"], srv.tenant_id);
    assert_eq!(stats["rules"], 2);
    assert_eq!(stats["hits"], 1);
    assert_eq!(stats["escalations"], 1);
    assert!((stats["hit_rate"].as_f64().unwrap() - 0.5).abs() < 1e-9);

    // Miss without any upstream configured -> clean escalation payload, 200.
    let dir2 = temp_data_dir("proxy-no-upstream");
    let srv2 = TestServer::boot(dir2, None).await;
    let (status, _) = srv2.deploy(&pack_hello()).await;
    assert_eq!(status, 200);
    let r = srv2
        .auth(srv2.client.post(format!("{}/v1/chat/completions", srv2.base)))
        .json(&chat_body("zzqxj wobblefnord quux"))
        .send()
        .await
        .expect("miss no upstream");
    assert_eq!(r.status().as_u16(), 200);
    let body: serde_json::Value = r.json().await.expect("escalation json");
    assert_eq!(body["object"], "spiderlily.escalation");
    assert_eq!(body["escalated"], true);
}

#[tokio::test]
async fn packs_accept_lily_binary_and_persist_format() {
    use spiderlily_core::Engine;
    let dir = temp_data_dir("lily");
    let srv = TestServer::boot(dir, None).await;
    let packs = || srv.data_dir.join("packs");
    let json_file = || packs().join(format!("{}.json", srv.tenant_id));
    let lily_file = || packs().join(format!("{}.lily", srv.tenant_id));

    // JSON deploy persists as `.json`.
    let (status, body) = srv.deploy(&pack_hello()).await;
    assert_eq!(status, 200, "{body}");
    assert!(json_file().is_file());
    assert!(!lily_file().is_file());

    // Compiled `.lily` upload deploys, persists as `.lily`, and drops the
    // stale `.json` so a restart loads exactly what was deployed.
    let engine =
        Engine::from_pack_json(&serde_json::to_string(&pack_hello()).unwrap()).expect("pack compiles");
    let bytes = engine.to_lily_bytes().expect("compile");
    assert!(spiderlily_core::is_lily_bytes(&bytes));
    let (status, body) = srv.deploy_bytes(bytes.clone(), "application/octet-stream").await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["rules"], 2);
    assert!(lily_file().is_file(), "compiled pack persisted");
    assert!(!json_file().is_file(), "stale JSON pack removed");

    // Live answers work and survive a reboot from the `.lily` file.
    let (status, body) = srv.respond("bye").await;
    assert_eq!(status, 200);
    assert_eq!(body["rule_id"], "farewell.bye");
    let state2 = AppState::load(&srv.data_dir).await.expect("reload");
    assert_eq!(state2.tenant_count(), 1);

    // Re-deploying JSON switches persistence back to `.json`.
    let (status, _) = srv.deploy(&pack_hello()).await;
    assert_eq!(status, 200);
    assert!(json_file().is_file());
    assert!(!lily_file().is_file());

    // Corrupt `.lily` bytes are rejected; the live pack is untouched.
    let mut bad = bytes;
    let last = bad.len() - 1;
    bad[last] ^= 0xFF;
    let (status, _) = srv.deploy_bytes(bad, "application/octet-stream").await;
    assert_eq!(status, 400);
    let (status, body) = srv.respond("hello").await;
    assert_eq!(status, 200);
    assert_eq!(body["rule_id"], "greeting.hello");
}

/// Pack where the billing rule is a live candidate that can never clear the
/// default threshold (`confidence_weight` 0.5): "invoice …" inputs escalate
/// *with* a billing candidate, gibberish escalates with none.
fn pack_routing() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "rules": [
            { "id": "greeting.hello", "domain": "greeting",
              "triggers": { "keywords": ["hello", "hi"] },
              "responses": ["Hello there!"] },
            { "id": "billing.invoice", "domain": "billing",
              "triggers": { "keywords": ["invoice"] },
              "confidence_weight": 0.5,
              "responses": ["Invoice noted."] }
        ]
    })
}

#[tokio::test]
async fn escalation_routing_follows_precedence() {
    let domain_up = MockUpstream::start().await;
    let default_up = MockUpstream::start().await;
    let legacy_up = MockUpstream::start().await;
    let header_up = MockUpstream::start().await;
    let dir = temp_data_dir("routes");
    let srv = TestServer::boot(dir, Some(legacy_up.base.clone())).await;
    let (status, _) = srv.deploy(&pack_routing()).await;
    assert_eq!(status, 200);

    // Local hits never touch any upstream.
    let r = srv.chat("hello", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "true");

    // Configure domain + default routes.
    let (status, body) = srv
        .put_routes(&serde_json::json!({
            "routes": { "billing": domain_up.base },
            "default_route": default_up.base,
        }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["routes"], 1);
    let (status, body) = srv.get_routes().await;
    assert_eq!(status, 200);
    assert_eq!(body["routes"]["billing"], domain_up.base);
    assert_eq!(body["default_route"], default_up.base);
    assert_eq!(body["upstream_url"], legacy_up.base);

    // 1. Domain route: escalated billing turn -> billing upstream.
    let r = srv.chat("invoice status please", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "false");
    let _: serde_json::Value = r.json().await.expect("domain forward json");
    assert_eq!(TestServer::upstream_hits(&domain_up), 1, "domain route must fire");
    assert_eq!(TestServer::upstream_hits(&default_up), 0);
    assert_eq!(TestServer::upstream_hits(&legacy_up), 0);

    // 2. Default route: no-candidate gibberish -> default upstream.
    let r = srv.chat("zzqxj wobblefnord quux", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    let _: serde_json::Value = r.json().await.expect("default forward json");
    assert_eq!(TestServer::upstream_hits(&default_up), 1, "default route must fire");
    assert_eq!(TestServer::upstream_hits(&domain_up), 1);

    // 3. Header override beats the default route.
    let r = srv
        .chat("zzqxj wobblefnord quux", &[("X-Upstream-URL", header_up.base.as_str())])
        .await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(TestServer::upstream_hits(&header_up), 1, "header override must win");
    assert_eq!(TestServer::upstream_hits(&default_up), 1, "default must not fire on override");

    // 4. Invalid routes are rejected; the live table is untouched.
    let (status, _) = srv
        .put_routes(&serde_json::json!({ "routes": { "billing": "not-a-url" } }))
        .await;
    assert_eq!(status, 400);
    let r = srv.chat("invoice status please", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(TestServer::upstream_hits(&domain_up), 2, "live table untouched by bad PUT");

    // 5. Clearing the table falls back to the legacy tenant upstream.
    let (status, body) = srv
        .put_routes(&serde_json::json!({ "routes": {}, "default_route": "" }))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = srv.get_routes().await;
    assert_eq!(status, 200);
    assert!(body["routes"].as_object().unwrap().is_empty());
    assert!(body["default_route"].is_null());
    let r = srv.chat("zzqxj wobblefnord quux", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(TestServer::upstream_hits(&legacy_up), 1, "legacy upstream is the last resort");

    // 6. Routing survives a reboot (tenants.json round-trip).
    let state2 = AppState::load(&srv.data_dir).await.expect("reload");
    assert_eq!(state2.tenant_count(), 1);
}

fn pack_tool() -> serde_json::Value {
    serde_json::json!({
        "version": 1,
        "rules": [
            {
                "id": "orders.tool",
                "domain": "orders",
                "priority": 3000,
                "triggers": {
                    "phrases": ["track my order"],
                    "regex": ["\\bord\\s*[0-9]{5}\\b"]
                },
                "slot_extractors": [
                    { "slot": "order_id", "pattern": "(?:ord\\s+)?([0-9]{5})", "group": 1 }
                ],
                "responses": [],
                "tool_call": {
                    "name": "get_order_status",
                    "arguments": { "order_id": "{order_id}" },
                    "required_slots": ["order_id"],
                    "missing_slot_reply": "Which order id?"
                }
            }
        ]
    })
}

#[tokio::test]
async fn chat_completions_emits_openai_tool_call_for_tool_rule() {
    let dir = temp_data_dir("tool-call");
    let srv = TestServer::boot(dir, None).await;
    let (status, body) = srv.deploy(&pack_tool()).await;
    assert_eq!(status, 200, "{body}");

    // Missing slot: normal reply, no tool call.
    let r = srv.chat("track my order", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "true");
    let body: serde_json::Value = r.json().await.expect("missing json");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert_eq!(body["choices"][0]["message"]["content"], "Which order id?");
    assert!(body["choices"][0]["message"].get("tool_calls").is_none());

    // Slot present -> OpenAI tool_calls shape + X-Spiderlily-Tool header.
    let r = srv.chat("track my order ORD-12345", &[]).await;
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "true");
    assert_eq!(r.headers().get("x-spiderlily-rule").unwrap(), "orders.tool");
    assert_eq!(r.headers().get("x-spiderlily-tool").unwrap(), "get_order_status");
    assert!(r.headers().contains_key("x-spiderlily-latency-us"));
    let body: serde_json::Value = r.json().await.expect("tool json");
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
    assert!(body["choices"][0]["message"]["content"].is_null());
    let calls = body["choices"][0]["message"]["tool_calls"]
        .as_array()
        .expect("tool_calls array");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["type"], "function");
    assert!(calls[0]["id"].as_str().unwrap().starts_with("call_sl_"));
    assert_eq!(calls[0]["function"]["name"], "get_order_status");
    let args: serde_json::Value =
        serde_json::from_str(calls[0]["function"]["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args["order_id"], "12345");

    // /v1/respond includes tool_call when Some and omits it when None.
    let (status, body) = srv.respond("track my order ORD-12345").await;
    assert_eq!(status, 200);
    assert_eq!(body["tool_call"]["name"], "get_order_status");
    let (status, body) = srv.respond("track my order").await;
    assert_eq!(status, 200);
    assert!(body.get("tool_call").is_none(), "tool_call omitted when None: {body}");
}

#[tokio::test]
async fn chat_completions_tool_result_continuation_forwards_upstream() {
    let upstream = MockUpstream::start().await;
    let dir = temp_data_dir("tool-cont");
    let srv = TestServer::boot(dir, Some(upstream.base.clone())).await;
    let (status, body) = srv.deploy(&pack_tool()).await;
    assert_eq!(status, 200, "{body}");

    let tool_msgs = serde_json::json!({
        "model": "test-model",
        "messages": [
            { "role": "user", "content": "track my order ORD-12345" },
            { "role": "assistant", "content": null, "tool_calls": [{
                "id": "call_sl_deadbeef",
                "type": "function",
                "function": { "name": "get_order_status", "arguments": "{\"order_id\":\"12345\"}" }
            }]},
            { "role": "tool", "tool_call_id": "call_sl_deadbeef", "content": "{\"status\":\"shipped\"}" }
        ]
    });
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .json(&tool_msgs)
        .send()
        .await
        .expect("tool continuation");
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "false");
    let body: serde_json::Value = r.json().await.expect("continuation json");
    assert_eq!(body["choices"][0]["message"]["content"], "upstream says hi");
    assert_eq!(TestServer::upstream_hits(&upstream), 1, "role:tool must forward once");
    let forwarded: Vec<String> = upstream.seen.lock().unwrap().clone();
    let fwd: serde_json::Value = serde_json::from_str(&forwarded[0]).unwrap();
    assert_eq!(fwd["messages"][2]["role"], "tool", "original body forwarded");
    assert_eq!(fwd["messages"][2]["content"], "{\"status\":\"shipped\"}");

    // Without an upstream configured -> clean escalation payload, not a 400
    // about a missing user message.
    let dir2 = temp_data_dir("tool-cont-none");
    let srv2 = TestServer::boot(dir2, None).await;
    let r = srv2
        .auth(srv2.client.post(format!("{}/v1/chat/completions", srv2.base)))
        .json(&tool_msgs)
        .send()
        .await
        .expect("tool continuation no upstream");
    assert_eq!(r.status().as_u16(), 200);
    let body: serde_json::Value = r.json().await.expect("continuation escalation json");
    assert_eq!(body["object"], "spiderlily.escalation");
    assert_eq!(body["escalated"], true);
}

#[tokio::test]
async fn tool_result_continuation_writes_session_slot_for_branch_rules() {
    // T7: a tool-result continuation must write the result into a session
    // slot `tool_result_<tool>` so a follow-up rule gated on that slot can
    // fire ENGINE-SIDE (branch on prior tool output, no upstream needed).
    let dir = temp_data_dir("t7-slot");
    let srv = TestServer::boot(dir, None).await; // no upstream: continuation escalates
    let pack = serde_json::json!({
        "version": 1,
        "rules": [
            { "id": "orders.tool", "domain": "orders", "priority": 2000,
              "triggers": { "phrases": ["track my order"],
                            "regex": ["\\bord\\s*[0-9]{5}\\b"] },
              "slot_extractors": [
                  { "slot": "order_id", "pattern": "(?:ord\\s+)?([0-9]{5})", "group": 1 }],
              "responses": [],
              "tool_call": { "name": "get_order_status",
                             "arguments": { "order_id": "{order_id}" },
                             "required_slots": ["order_id"],
                             "missing_slot_reply": "Which order id?" } },
            { "id": "orders.result-note", "domain": "orders",
              "required_context": { "slots": ["tool_result_get_order_status"] },
              "triggers": { "keywords": ["status"] },
              "responses": ["Latest tool reading: {tool_result_get_order_status}"] }
        ]
    });
    assert_eq!(srv.deploy(&pack).await.0, 200);

    // Step 1: emit the tool call on a named session.
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .header("X-Session-Id", "sess-t7")
        .json(&chat_body("track my order ORD-12345"))
        .send()
        .await
        .expect("step1");
    assert_eq!(r.status().as_u16(), 200);
    let body: serde_json::Value = r.json().await.expect("step1 json");
    let call_id = body["choices"][0]["message"]["tool_calls"][0]["id"]
        .as_str()
        .expect("tool call id")
        .to_string();

    // Step 2: continuation with the tool result (no upstream: escalation JSON).
    let continuation = serde_json::json!({
        "model": "test-model",
        "messages": [
            { "role": "user", "content": "track my order ORD-12345" },
            { "role": "assistant", "content": null, "tool_calls": [
                { "id": call_id, "type": "function",
                  "function": { "name": "get_order_status",
                                "arguments": "{\"order_id\":\"12345\"}" } } ] },
            { "role": "tool", "tool_call_id": call_id,
              "content": "status: shipped, eta 2026-12-18" }
        ]
    });
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .header("X-Session-Id", "sess-t7")
        .json(&continuation)
        .send()
        .await
        .expect("step2");
    assert_eq!(r.status().as_u16(), 200);

    // Step 3: the branch rule now fires ENGINE-SIDE from the stored slot.
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .header("X-Session-Id", "sess-t7")
        .json(&chat_body("what is my status"))
        .send()
        .await
        .expect("step3");
    assert_eq!(r.headers().get("x-spiderlily-hit").unwrap(), "true");
    assert_eq!(r.headers().get("x-spiderlily-rule").unwrap(), "orders.result-note");
    let body: serde_json::Value = r.json().await.expect("step3 json");
    let content = body["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(content.contains("shipped, eta 2026-12-18"), "got: {content}");

    // Anti-copy: without the continuation, the branch rule must NOT fire
    // (fresh session: escalation payload, no hit header, no result rule).
    let r = srv
        .auth(srv.client.post(format!("{}/v1/chat/completions", srv.base)))
        .header("X-Session-Id", "sess-t7-other")
        .json(&chat_body("what is my status"))
        .send()
        .await
        .expect("anti");
    let anti: serde_json::Value = r.json().await.expect("anti json");
    assert_eq!(anti["object"], "spiderlily.escalation");
    assert_ne!(anti["rule_id"], "orders.result-note");
}
