//! HTTP API: health, raw respond, OpenAI-compatible proxy, pack deploy, stats.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use spiderlily_core::{RulePack, SAFETY_PRIORITY_MIN};

use crate::state::{AppState, Tenant, unix_now};

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/respond", post(respond))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/packs", put(put_packs))
        .route("/v1/stats", get(stats))
        .with_state(state)
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(serde_json::json!({ "error": message.into() })),
    )
        .into_response()
}

fn bearer_key(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("authorization")?.to_str().ok()?;
    let (scheme, key) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let key = key.trim().to_string();
    if key.is_empty() {
        return None;
    }
    Some(key)
}

fn authed(state: &AppState, headers: &HeaderMap) -> Result<Arc<Tenant>, Response> {
    match bearer_key(headers) {
        Some(key) => match state.tenant_by_key(&key) {
            Some(tenant) => Ok(tenant),
            None => Err(json_error(StatusCode::UNAUTHORIZED, "invalid API key")),
        },
        None => Err(json_error(
            StatusCode::UNAUTHORIZED,
            "missing Authorization: Bearer <api_key> header",
        )),
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

// ---------------------------------------------------------------------------
// GET /health
// ---------------------------------------------------------------------------

async fn health(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok", "tenants_loaded": state.tenant_count() }))
}

// ---------------------------------------------------------------------------
// POST /v1/respond
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct RespondRequest {
    input: String,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    threshold: Option<f32>,
}

#[derive(Debug, Serialize)]
struct RespondBody {
    reply: Option<String>,
    confidence: f32,
    rule_id: Option<String>,
    escalate: bool,
    latency_us: u128,
}

async fn respond(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<RespondRequest>,
) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if let Some(t) = body.threshold {
        if !t.is_finite() || !(0.0..=1.0).contains(&t) {
            return json_error(StatusCode::BAD_REQUEST, "threshold must be within 0.0..=1.0");
        }
    }
    if body.input.trim().is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "input must not be empty");
    }
    let base = tenant.engine();
    // A per-request threshold override clones the engine (cheap, no
    // recompile) instead of mutating shared state.
    let overrode;
    let engine_ref: &spiderlily_core::Engine = if let Some(t) = body.threshold {
        overrode = base.as_ref().clone().with_threshold(t);
        &overrode
    } else {
        &base
    };
    respond_with(&state, &tenant, engine_ref, body).await
}

async fn respond_with(
    state: &AppState,
    tenant: &Tenant,
    engine: &spiderlily_core::Engine,
    body: RespondRequest,
) -> Response {
    use std::sync::atomic::Ordering;
    let (session_id, mut session) = match tenant.checkout(body.session_id.as_deref()) {
        Some((id, s)) => (Some(id), s),
        None => (None, spiderlily_core::SessionMemory::new()),
    };
    let resp = engine.respond(&mut session, &body.input);
    if let Some(id) = session_id {
        tenant.checkin(&id, session);
    }
    let safety = !resp.escalate
        && resp
            .rule_id
            .as_deref()
            .and_then(|id| engine.rule_priority(id))
            .is_some_and(|p| p >= SAFETY_PRIORITY_MIN);
    if resp.escalate {
        tenant.escalations.fetch_add(1, Ordering::Relaxed);
    } else {
        tenant.hits.fetch_add(1, Ordering::Relaxed);
        if safety {
            tenant.safety_overrides.fetch_add(1, Ordering::Relaxed);
        }
    }
    if resp.escalate {
        state.log_escalation(&tenant.id, &body.input, resp.confidence).await;
    }
    (
        StatusCode::OK,
        Json(RespondBody {
            reply: resp.reply,
            confidence: resp.confidence,
            rule_id: resp.rule_id,
            escalate: resp.escalate,
            latency_us: resp.latency_us,
        }),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// POST /v1/chat/completions (OpenAI-compatible)
// ---------------------------------------------------------------------------

fn last_user_message(body: &serde_json::Value) -> Option<String> {
    let messages = body.get("messages")?.as_array()?;
    messages.iter().rev().find_map(|m| {
        if m.get("role")?.as_str()? != "user" {
            return None;
        }
        match m.get("content")? {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Array(parts) => {
                let text: Vec<&str> = parts
                    .iter()
                    .filter_map(|p| p.get("text")?.as_str())
                    .collect();
                if text.is_empty() {
                    None
                } else {
                    Some(text.join(" "))
                }
            }
            _ => None,
        }
    })
}

fn estimate_tokens(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

fn new_completion_id() -> String {
    use rand::RngCore;
    let mut buf = [0u8; 8];
    rand::rng().fill_bytes(&mut buf);
    format!(
        "chatcmpl-{}",
        buf.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

fn openai_hit(model: &str, reply: &str, prompt: &str, rule_id: &str, latency_us: u128) -> Response {
    let completion_tokens = estimate_tokens(reply);
    let prompt_tokens = estimate_tokens(prompt);
    let body = serde_json::json!({
        "id": new_completion_id(),
        "object": "chat.completion",
        "created": unix_now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": reply },
            "finish_reason": "stop",
        }],
        "usage": {
            "prompt_tokens": prompt_tokens,
            "completion_tokens": completion_tokens,
            "total_tokens": prompt_tokens + completion_tokens,
        },
    });
    (
        StatusCode::OK,
        [
            ("X-Spiderlily-Hit", "true".to_string()),
            ("X-Spiderlily-Rule", rule_id.to_string()),
            ("X-Spiderlily-Latency-Us", latency_us.to_string()),
        ],
        Json(body),
    )
        .into_response()
}

async fn chat_completions(State(state): State<Arc<AppState>>, headers: HeaderMap, req: Request) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let body_bytes = match axum::body::to_bytes(req.into_body(), 256 * 1024).await {
        Ok(b) => b,
        Err(_) => return json_error(StatusCode::BAD_REQUEST, "cannot read request body"),
    };
    let body: serde_json::Value = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")),
    };
    let input = match last_user_message(&body) {
        Some(text) if !text.trim().is_empty() => text,
        _ => {
            return json_error(
                StatusCode::BAD_REQUEST,
                "no role:\"user\" message with text content found",
            )
        }
    };
    let model = body.get("model").and_then(|m| m.as_str()).unwrap_or("spiderlily");
    let session_id = header(&headers, "x-session-id")
        .map(str::to_string)
        .or_else(|| body.get("user").and_then(|u| u.as_str()).map(str::to_string));

    let engine = tenant.engine();
    let (sid, mut session) = match tenant.checkout(session_id.as_deref()) {
        Some((id, s)) => (Some(id), s),
        None => (None, spiderlily_core::SessionMemory::new()),
    };
    let resp = engine.respond(&mut session, &input);
    if let Some(id) = sid {
        tenant.checkin(&id, session);
    }

    use std::sync::atomic::Ordering;
    if !resp.escalate {
        tenant.hits.fetch_add(1, Ordering::Relaxed);
        let safety = resp
            .rule_id
            .as_deref()
            .and_then(|id| engine.rule_priority(id))
            .is_some_and(|p| p >= SAFETY_PRIORITY_MIN);
        if safety {
            tenant.safety_overrides.fetch_add(1, Ordering::Relaxed);
        }
        let rule = resp.rule_id.as_deref().unwrap_or("-");
        let reply = resp.reply.as_deref().unwrap_or("");
        return openai_hit(model, reply, &input, rule, resp.latency_us);
    }

    tenant.escalations.fetch_add(1, Ordering::Relaxed);
    state.log_escalation(&tenant.id, &input, resp.confidence).await;

    let upstream_url = header(&headers, "x-upstream-url")
        .map(str::to_string)
        .or_else(|| tenant.upstream_url.read().expect("upstream lock").clone());
    let upstream_key = header(&headers, "x-upstream-key").map(str::to_string);

    match upstream_url {
        Some(mut url) if !url.trim().is_empty() => {
            url = url.trim_end_matches('/').to_string();
            let mut fwd = state.http_client().post(format!("{url}/v1/chat/completions")).body(body_bytes.to_vec());
            if let Some(key) = upstream_key {
                if !key.trim().is_empty() {
                    fwd = fwd.bearer_auth(key.trim());
                }
            }
            match fwd.send().await {
                Ok(up) => {
                    let status = StatusCode::from_u16(up.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
                    let bytes = up.bytes().await.unwrap_or_default();
                    (
                        status,
                        [
                            ("X-Spiderlily-Hit", "false".to_string()),
                            ("Content-Type", "application/json".to_string()),
                        ],
                        bytes.to_vec(),
                    )
                        .into_response()
                }
                Err(e) => json_error(StatusCode::BAD_GATEWAY, format!("upstream request failed: {e}")),
            }
        }
        _ => (
            StatusCode::OK,
            Json(serde_json::json!({
                "object": "spiderlily.escalation",
                "escalated": true,
                "rule_id": resp.rule_id,
                "confidence": resp.confidence,
                "message": "No confident rule matched and no upstream is configured for this tenant.",
            })),
        )
            .into_response(),
    }
}

// ---------------------------------------------------------------------------
// PUT /v1/packs — validate, compile, persist, hot-swap.
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct DeployReport {
    status: &'static str,
    rules: usize,
    load_ms: f64,
}

async fn put_packs(State(state): State<Arc<AppState>>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let pack: RulePack = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid rule pack JSON: {e}")),
    };
    let started = std::time::Instant::now();
    let engine = match spiderlily_core::Engine::from_pack(pack) {
        Ok(e) => e,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("rule pack rejected: {e}")),
    };
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;
    let rules = engine.rule_count();
    // Persist the exact bytes the operator sent (canonical JSON), so a
    // restart keeps serving the new pack.
    let stored: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => unreachable!("pack body parsed successfully above"),
    };
    let stored = serde_json::to_string_pretty(&stored).unwrap_or_default();
    let path = state.pack_path(&tenant.id);
    if let Err(e) = tokio::fs::write(&path, stored).await {
        return json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot persist pack to {}: {e}", path.display()),
        );
    }
    // Validate + compile already succeeded: atomic swap, no dropped requests.
    tenant.hot_swap(engine);
    (
        StatusCode::OK,
        Json(DeployReport { status: "deployed", rules, load_ms }),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// GET /v1/stats
// ---------------------------------------------------------------------------

async fn stats(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    use std::sync::atomic::Ordering;
    let hits = tenant.hits.load(Ordering::Relaxed);
    let escalations = tenant.escalations.load(Ordering::Relaxed);
    let total = hits + escalations;
    let hit_rate = if total == 0 { 0.0 } else { hits as f64 / total as f64 };
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "tenant_id": tenant.id,
            "rules": tenant.engine().rule_count(),
            "hits": hits,
            "escalations": escalations,
            "safety_overrides": tenant.safety_overrides.load(Ordering::Relaxed),
            "hit_rate": hit_rate,
        })),
    )
        .into_response()
}
