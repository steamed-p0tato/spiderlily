//! HTTP API: health, raw respond, OpenAI-compatible proxy, pack deploy, stats.

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use spiderlily_core::{RulePack, ToolCall, SAFETY_PRIORITY_MIN};

use crate::report;
use crate::state::{AppState, Tenant, unix_now};

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/respond", post(respond))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/packs", put(put_packs))
        .route("/v1/routes", put(put_routes).get(get_routes))
        .route("/v1/stats", get(stats))
        .route("/v1/report", get(get_report))
        .with_state(state)
}

/// GET /v1/report -> the tenant's repeat-traffic truth:
/// {total, repeatable, share_pct, entries: <path>} (the money view's raw data).
async fn get_report(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let path = state.escalations_path(&tenant.id);
    if !path.is_file() {
        return json_error(StatusCode::NOT_FOUND, "no escalation log for this tenant yet");
    }
    match report::repeatable_share_from_path(&path) {
        Ok(share) => {
            let body = serde_json::json!({
                "tenant_id": tenant.id,
                "total": share.total,
                "repeatable": share.repeatable,
                "share_pct": share.share_pct,
            });
            (
                StatusCode::OK,
                [("content-type", "application/json")],
                serde_json::to_string(&body).unwrap_or_default(),
            )
                .into_response()
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, format!("cannot read escalation log: {e}")),
    }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call: Option<ToolCall>,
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
            tool_call: resp.tool_call,
        }),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// POST /v1/chat/completions (OpenAI-compatible)
// ---------------------------------------------------------------------------

fn last_message_role(body: &serde_json::Value) -> Option<&str> {
    body.get("messages")?
        .as_array()?
        .last()?
        .get("role")?
        .as_str()
}

/// The trailing tool message's (tool_call_id, content) — T7.
fn last_tool_message(body: &serde_json::Value) -> Option<(String, String)> {
    let last = body.get("messages")?.as_array()?.last()?;
    if last.get("role")?.as_str()? != "tool" {
        return None;
    }
    let call_id = last.get("tool_call_id")?.as_str()?.to_string();
    let content = match last.get("content")? {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    Some((call_id, content))
}

/// The tool name that produced `call_id`, recovered from the assistant
/// message carrying the matching `tool_calls` entry — T7.
fn assistant_tool_name(body: &serde_json::Value, call_id: &str) -> Option<String> {
    let messages = body.get("messages")?.as_array()?;
    for m in messages {
        let Some(tcs) = m.get("tool_calls").and_then(|t| t.as_array()) else {
            continue; // messages without tool_calls are normal
        };
        for tc in tcs {
            if tc.get("id").and_then(|i| i.as_str()) == Some(call_id) {
                return tc
                    .pointer("/function/name")
                    .and_then(|n| n.as_str())
                    .map(str::to_string);
            }
        }
    }
    None
}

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

fn openai_tool_call(
    model: &str,
    tool_call: &ToolCall,
    prompt: &str,
    rule_id: &str,
    latency_us: u128,
) -> Response {
    let arguments =
        serde_json::to_string(&tool_call.arguments).unwrap_or_else(|_| "{}".to_string());
    let prompt_tokens = estimate_tokens(prompt);
    let completion_tokens = estimate_tokens(&tool_call.name) + estimate_tokens(&arguments);
    let body = serde_json::json!({
        "id": new_completion_id(),
        "object": "chat.completion",
        "created": unix_now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": serde_json::Value::Null,
                "tool_calls": [{
                    "id": tool_call.id,
                    "type": "function",
                    "function": {
                        "name": tool_call.name,
                        "arguments": arguments,
                    },
                }],
            },
            "finish_reason": "tool_calls",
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
            ("X-Spiderlily-Tool", tool_call.name.clone()),
            ("X-Spiderlily-Latency-Us", latency_us.to_string()),
        ],
        Json(body),
    )
        .into_response()
}

fn chat_upstream_url(headers: &HeaderMap, tenant: &Tenant, domain: Option<&str>) -> Option<String> {
    header(headers, "x-upstream-url")
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .or_else(|| tenant.resolve_route(domain))
}

async fn forward_to_upstream(
    state: &AppState,
    mut url: String,
    upstream_key: Option<String>,
    body_bytes: Vec<u8>,
) -> Response {
    url = url.trim_end_matches('/').to_string();
    let mut fwd = state
        .http_client()
        .post(format!("{url}/v1/chat/completions"))
        .body(body_bytes);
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

async fn chat_completions(State(state): State<Arc<AppState>>, headers: HeaderMap, req: Request) -> Response {
    use std::sync::atomic::Ordering;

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
    let upstream_key = header(&headers, "x-upstream-key").map(str::to_string);

    // Tool-result continuation: the client is returning the output of a tool
    // we asked for. Never pattern-match raw tool output as user text — send
    // the whole conversation straight to the upstream LLM (or return a clean
    // escalation payload when no upstream is configured).
    //
    // T7: BEFORE forwarding, store the result in the session slot
    // `tool_result_<tool>` so context-gated branch rules can fire engine-side
    // on later turns (required_context on that slot), no upstream needed.
    if last_message_role(&body) == Some("tool") {
        let session_id = header(&headers, "x-session-id")
            .map(str::to_string)
            .or_else(|| body.get("user").and_then(|u| u.as_str()).map(str::to_string));
        if let Some(session_id) = session_id {
            if let Some((call_id, content)) = last_tool_message(&body) {
                if let Some(tool_name) = assistant_tool_name(&body, &call_id) {
                    if let Some((sid, mut session)) = tenant.checkout(Some(&session_id)) {
                        let mut text = content;
                        text.truncate(2048);
                        session.slots.insert(format!("tool_result_{tool_name}"), text);
                        tenant.checkin(&sid, session);
                    }
                }
            }
        }
        tenant.escalations.fetch_add(1, Ordering::Relaxed);
        return match chat_upstream_url(&headers, &tenant, None) {
            Some(url) if !url.trim().is_empty() => {
                forward_to_upstream(&state, url, upstream_key, body_bytes.to_vec()).await
            }
            _ => (
                StatusCode::OK,
                Json(serde_json::json!({
                    "object": "spiderlily.escalation",
                    "escalated": true,
                    "rule_id": null,
                    "confidence": 0.0,
                    "tool_continuation": true,
                    "message": "Tool result continuation requires an upstream LLM; no upstream is configured for this tenant.",
                })),
            )
                .into_response(),
        };
    }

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
    // Resolve the escalation domain before checking the session back in:
    // the probe reads the post-turn session without mutating it.
    let domain = if resp.escalate && tenant.has_domain_routes() {
        engine.candidate_domain(&session, &input)
    } else {
        None
    };
    if let Some(id) = sid {
        tenant.checkin(&id, session);
    }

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
        if let Some(tc) = &resp.tool_call {
            return openai_tool_call(model, tc, &input, rule, resp.latency_us);
        }
        let reply = resp.reply.as_deref().unwrap_or("");
        return openai_hit(model, reply, &input, rule, resp.latency_us);
    }

    tenant.escalations.fetch_add(1, Ordering::Relaxed);
    state.log_escalation(&tenant.id, &input, resp.confidence).await;

    // Deterministic escalation routing. Precedence:
    //   1. per-request `X-Upstream-URL` header override,
    //   2. per-domain route for the turn's best-match domain,
    //   3. tenant default route,
    //   4. legacy per-tenant upstream URL,
    //   5. clean escalation payload (no upstream configured).
    // The domain probe above only runs when the tenant configured domain
    // routes, so tenants without them pay nothing extra.
    match chat_upstream_url(&headers, &tenant, domain.as_deref()) {
        Some(url) if !url.trim().is_empty() => {
            forward_to_upstream(&state, url, upstream_key, body_bytes.to_vec()).await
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
    // Sniff the format: `LILY` magic loads as a compiled pack, anything
    // else parses as JSON. Threshold/seed always reset to defaults — the
    // pack carries matching behavior, not tuning.
    let started = std::time::Instant::now();
    let is_lily = spiderlily_core::is_lily_bytes(&body);
    let engine = if is_lily {
        match spiderlily_core::Engine::from_lily_bytes(&body) {
            Ok(e) => e,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid .lily pack: {e}")),
        }
    } else {
        let pack: RulePack = match serde_json::from_slice(&body) {
            Ok(p) => p,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid rule pack JSON: {e}")),
        };
        match spiderlily_core::Engine::from_pack(pack) {
            Ok(e) => e,
            Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("rule pack rejected: {e}")),
        }
    };
    let load_ms = started.elapsed().as_secs_f64() * 1000.0;
    let rules = engine.rule_count();
    // Persist the uploaded bytes in their own format: canonical pretty JSON
    // for JSON uploads, byte-identical for `.lily`. The other format's file
    // is removed so a restart loads exactly what was deployed.
    let stored = if is_lily {
        body.to_vec()
    } else {
        let value: serde_json::Value = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(_) => unreachable!("pack body parsed successfully above"),
        };
        serde_json::to_string_pretty(&value).unwrap_or_default().into_bytes()
    };
    if let Err(msg) = state.persist_pack(&tenant.id, is_lily, &stored).await {
        return json_error(StatusCode::INTERNAL_SERVER_ERROR, msg);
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
// PUT /v1/routes + GET /v1/routes — per-domain escalation routing.
// ---------------------------------------------------------------------------

/// Upper bound on domain routes per tenant (abuse cap; lookup is a hash map).
const MAX_ROUTES: usize = 256;

fn validate_route_url(url: &str) -> Result<String, String> {
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err("route URL must not be empty".to_string());
    }
    if url.len() > 2048 {
        return Err("route URL is too long (max 2048 chars)".to_string());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("route URL must start with http:// or https://: {url}"));
    }
    Ok(url)
}

fn normalize_routes(routes: &HashMap<String, String>) -> Result<HashMap<String, String>, String> {
    if routes.len() > MAX_ROUTES {
        return Err(format!("too many routes (max {MAX_ROUTES})"));
    }
    let mut out = HashMap::with_capacity(routes.len());
    for (domain, url) in routes {
        let domain = domain.trim().to_lowercase();
        if domain.is_empty() {
            return Err("route domain must not be empty".to_string());
        }
        if domain.len() > 64 {
            return Err(format!("route domain is too long (max 64 chars): {domain}"));
        }
        out.insert(domain, validate_route_url(url)?);
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct RoutesBody {
    /// Full replacement for the domain table when present; absent keeps it.
    #[serde(default)]
    routes: Option<HashMap<String, String>>,
    /// Catch-all upstream when present; absent keeps it. An empty string
    /// clears it (explicit JSON `null` is indistinguishable from "absent"
    /// for nested options, so `""` is the documented clear sentinel).
    #[serde(default)]
    default_route: Option<Option<String>>,
}

async fn put_routes(State(state): State<Arc<AppState>>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let tenant = match authed(&state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let req: RoutesBody = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, format!("invalid routes JSON: {e}")),
    };
    let (current_routes, current_default, _) = tenant.route_table();
    let routes = match req.routes {
        Some(r) => match normalize_routes(&r) {
            Ok(n) => n,
            Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
        },
        None => current_routes,
    };
    let default_route = match req.default_route {
        Some(opt) => match opt {
            Some(url) if url.trim().is_empty() => None, // "" clears the default
            Some(url) => match validate_route_url(&url) {
                Ok(u) => Some(u),
                Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
            },
            None => None, // unreachable from JSON (`null` folds to outer `None`)
        },
        None => current_default,
    };
    match state.set_tenant_routes(&tenant.id, routes.clone(), default_route.clone()).await {
        Ok(_) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "ok",
                "routes": routes.len(),
                "default_route": default_route,
            })),
        )
            .into_response(),
        Err(msg) => json_error(StatusCode::INTERNAL_SERVER_ERROR, msg),
    }
}

async fn get_routes(State(_state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let tenant = match authed(&_state, &headers) {
        Ok(t) => t,
        Err(e) => return e,
    };
    let (routes, default_route, upstream_url) = tenant.route_table();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "routes": routes,
            "default_route": default_route,
            "upstream_url": upstream_url,
        })),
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
