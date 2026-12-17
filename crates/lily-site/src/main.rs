//! lily-site — the landing page's backend.
//!
//! Three jobs, one SQLite file:
//!   POST /v1/event        the page's beacons (view, copy_command, demo_run, console_state...)
//!   POST  /v1/leads       email capture ("get the benchmark report")
//!   GET  /v1/demo?q=      the LIVE console endpoint: the query runs through the real
//!                         engine (packs/ui-demo/ui-pack.json) and comes back in the
//!                         ui-pack response shape with the measured latency.
//!
//! The same SQLite file is what tools/site_mcp.py serves to the agent over MCP,
//! locally or from the VPS: the funnel is readable from anywhere.

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub struct AppState {
    pub db: Mutex<Connection>,
    pub engine: spiderlily_core::Engine,
    pub trees: Value,
}

fn init_db(path: &str) -> Connection {
    let conn = Connection::open(path).expect("open site db");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS events(
             id INTEGER PRIMARY KEY,
             ts INTEGER NOT NULL,
             e TEXT NOT NULL,
             session TEXT,
             page TEXT,
             meta TEXT);
         CREATE INDEX IF NOT EXISTS events_e_ts ON events(e, ts);
         CREATE TABLE IF NOT EXISTS leads(
             id INTEGER PRIMARY KEY,
             ts INTEGER NOT NULL,
             email TEXT NOT NULL,
             source TEXT);
         CREATE INDEX IF NOT EXISTS leads_ts ON leads(ts);",
    )
    .expect("create schema");
    conn
}

#[derive(Deserialize)]
struct EventIn {
    e: String,
    t: Option<i64>,
    s: Option<String>,
    p: Option<String>,
    meta: Option<Value>,
}

async fn post_event(State(st): State<Arc<AppState>>, Json(body): Json<EventIn>) -> Response {
    if body.e.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "missing event name").into_response();
    }
    let ts = body.t.unwrap_or_else(now_ms);
    let meta = body.meta.unwrap_or(Value::Null).to_string();
    let res = st.db.lock().unwrap().execute(
        "INSERT INTO events(ts, e, session, page, meta) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![ts, body.e.trim(), body.s, body.p, meta],
    );
    match res {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct LeadIn {
    email: String,
    source: Option<String>,
}

/// An email is accepted when it has one @ with non-empty local and domain parts.
/// Anything else is a 400 — a wrong capture must fail loudly, never pollute the list.
fn email_ok(e: &str) -> bool {
    let e = e.trim();
    if e.chars().any(char::is_whitespace) {
        return false;
    }
    let mut parts = e.split('@');
    let local = parts.next().unwrap_or("");
    let domain = parts.next().unwrap_or("");
    let extra = parts.next();
    !local.is_empty() && domain.contains('.') && extra.is_none()
}

async fn post_lead(State(st): State<Arc<AppState>>, Json(body): Json<LeadIn>) -> Response {
    if !email_ok(&body.email) {
        return (StatusCode::BAD_REQUEST, "not an email").into_response();
    }
    let res = st.db.lock().unwrap().execute(
        "INSERT INTO leads(ts, email, source) VALUES (?1, ?2, ?3)",
        rusqlite::params![now_ms(), body.email.trim().to_lowercase(), body.source],
    );
    match res {
        Ok(_) => (StatusCode::CREATED, Json(json!({"ok": true}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Substitute {slot} placeholders in the sidecar trees with the engine's slot values.
fn hydrate(v: &Value, slots: &[(String, String)]) -> Value {
    match v {
        Value::String(s) => {
            let mut out = s.clone();
            for (k, val) in slots {
                out = out.replace(&format!("{{{}}}", k), val);
            }
            Value::String(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| hydrate(x, slots)).collect()),
        Value::Object(o) => {
            let mut m = serde_json::Map::new();
            for (k, x) in o {
                m.insert(k.clone(), hydrate(x, slots));
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

async fn get_demo(State(st): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>) -> Response {
    let query = q.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "missing q").into_response();
    }
    let mut session = spiderlily_core::SessionMemory::new();
    let resp = st.engine.respond(&mut session, &query);
    let slots: Vec<(String, String)> = session
        .slots
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let (rule_part, fallback_part) = (
        st.trees.get("rules").cloned().unwrap_or(Value::Null),
        st.trees.get("fallback").cloned().unwrap_or(Value::Null),
    );
    let matched = resp.rule_id.as_deref().and_then(|id| rule_part.get(id));
    let mut out = match matched {
        Some(part) => {
            let mut o = part.clone();
            o["id"] = json!(resp.rule_id.as_deref().unwrap_or("ui.unknown"));
            o["latency_us"] = json!(resp.latency_us);
            if let Some(r) = &resp.reply {
                o["reply"] = json!(r);
            }
            o
        }
        None => fallback_part,
    };
    if let Some(obj) = out.as_object_mut() {
        let ui = obj.get("ui").cloned().unwrap_or(Value::Null);
        obj.insert("ui".into(), hydrate(&ui, &slots));
        let slot_obj: serde_json::Map<String, Value> =
            slots.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        obj.insert("slots".into(), Value::Object(slot_obj));
        obj.insert("q".into(), json!(query));
    }
    let _ = st.db.lock().unwrap().execute(
        "INSERT INTO events(ts, e, session, page, meta) VALUES (?1, 'demo_serve', NULL, NULL, ?2)",
        rusqlite::params![now_ms(), json!({"q": query, "id": out.get("id")}).to_string()],
    );
    Json(out).into_response()
}

async fn health() -> impl IntoResponse {
    Json(json!({"ok": true, "service": "lily-site"}))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/event", post(post_event))
        .route("/v1/leads", post(post_lead))
        .route("/v1/demo", get(get_demo))
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state)
}

#[tokio::main]
async fn main() {
    let db_path = std::env::var("LILY_SITE_DB").unwrap_or_else(|_| "lily-site.db".into());
    let pack_path =
        std::env::var("LILY_UI_PACK").unwrap_or_else(|_| "packs/ui-demo/ui-pack.json".into());
    let trees_path =
        std::env::var("LILY_UI_TREES").unwrap_or_else(|_| "packs/ui-demo/ui-trees.json".into());

    let pack_json = std::fs::read_to_string(&pack_path)
        .unwrap_or_else(|e| panic!("read {pack_path}: {e}"));
    let engine = spiderlily_core::Engine::from_pack_json(&pack_json)
        .unwrap_or_else(|e| panic!("engine from {pack_path}: {e}"));
    let trees: Value = serde_json::from_str(
        &std::fs::read_to_string(&trees_path).unwrap_or_else(|e| panic!("read {trees_path}: {e}")),
    )
    .expect("parse ui-trees.json");

    let state = Arc::new(AppState { db: Mutex::new(init_db(&db_path)), engine, trees });
    let port: u16 = std::env::var("LILY_SITE_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8090);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
        .await
        .unwrap_or_else(|e| panic!("bind :{port}: {e}"));
    eprintln!("lily-site on http://127.0.0.1:{port}  db={db_path}");
    axum::serve(listener, build_router(state)).await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    fn test_state() -> (Arc<AppState>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = init_db(dir.path().join("t.db").to_str().unwrap());
        let pack = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packs/ui-demo/ui-pack.json"
        ))
        .unwrap();
        let trees = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../packs/ui-demo/ui-trees.json"
            ))
            .unwrap(),
        )
        .unwrap();
        (
            Arc::new(AppState {
                db: Mutex::new(db),
                engine: spiderlily_core::Engine::from_pack_json(&pack).unwrap(),
                trees,
            }),
            dir,
        )
    }

    async fn body_json(resp: Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    #[tokio::test]
    async fn health_ok() {
        let (st, _d) = test_state();
        let resp = build_router(st)
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn event_inserts_row_and_rejects_empty_name() {
        let (st, _d) = test_state();
        let resp = build_router(st.clone())
            .oneshot(
                Request::post("/v1/event")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"e":"copy_command","s":"abc","meta":{"which":"bench"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let n: i64 = st
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM events WHERE e='copy_command'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);

        let bad = build_router(st)
            .oneshot(
                Request::post("/v1/event")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"e":"  "}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn lead_validates_email() {
        let (st, _d) = test_state();
        let ok = build_router(st.clone())
            .oneshot(
                Request::post("/v1/leads")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"email":"Dev@Example.com","source":"close-report"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::CREATED);
        let stored: String = st
            .db
            .lock()
            .unwrap()
            .query_row("SELECT email FROM leads", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored, "dev@example.com");

        for wrong in [r#"{"email":"nope"}"#, r#"{"email":"a@b"}"#, r#"{"email":"x@y@z"}"#] {
            let bad = build_router(st.clone())
                .oneshot(
                    Request::post("/v1/leads")
                        .header("content-type", "application/json")
                        .body(Body::from(wrong))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST, "accepted {wrong}");
        }
    }

    #[tokio::test]
    async fn demo_hit_runs_the_real_engine() {
        let (st, _d) = test_state();
        let resp = build_router(st)
            .oneshot(
                Request::get("/v1/demo?q=cancel%20my%20order%201234")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_json(resp).await;
        assert_eq!(v["id"], "ui.order.cancel");
        assert_eq!(v["tone"], "det");
        assert!(v["latency_us"].as_u64().unwrap() > 0, "latency must be measured");
        assert_eq!(v["slots"]["order_id"], "1234");
        assert!(!v["ui"]["tree"]["props"]["title"].as_str().unwrap().is_empty());
    }

    #[tokio::test]
    async fn demo_miss_returns_the_fallback_and_a_refusal_stays_a_rule() {
        let (st, _d) = test_state();
        let miss = body_json(
            build_router(st.clone())
                .oneshot(
                    Request::get("/v1/demo?q=what%20is%20the%20meaning%20of%20life")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(miss["id"], "ui.fallback");
        assert_eq!(miss["tone"], "model");

        let refuse = body_json(
            build_router(st)
                .oneshot(
                    Request::get("/v1/demo?q=what%20is%20my%20account%20balance")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(refuse["id"], "ui.refuse.account");
        assert_eq!(refuse["tone"], "refuse");
    }

    #[test]
    fn email_ok_matches_intent() {
        assert!(email_ok("a@b.co") && email_ok("  long.local+tag@sub.domain.io  "));
        assert!(!email_ok("") && !email_ok("@x.io") && !email_ok("a@") && !email_ok("a b@c.io"));
    }
}
