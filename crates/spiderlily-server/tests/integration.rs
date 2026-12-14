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
            .create_tenant("acme", upstream)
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
