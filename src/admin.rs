//! Dedicated LAN/Tailscale Admin API (`:8092`) and static dashboard server.
//! Never mounted on the public OpenAI gateway port (`:8091`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower_http::services::{ServeDir, ServeFile};

use crate::canonical::{
    normalize_audio_format, CanonicalSttRequest, CanonicalTtsRequest, ProtocolKind,
};
use crate::providers;
use crate::router_engine::{execute_canonical_stt, execute_canonical_tts};
use crate::store::{
    ChannelInput, ChannelPatch, LogQuery, RouteGroupInput, RouteGroupMember, SettingsPatch,
    StoreError,
};
use crate::{constant_time_eq, read_upload, wants_verbose, AppState, MAX_BODY_BYTES};

const SESSION_COOKIE_NAME: &str = "vg_admin_session";
const SESSION_TTL_SECS: i64 = 7 * 24 * 60 * 60;
const LOGIN_WINDOW: Duration = Duration::from_secs(60);
const MAX_LOGIN_FAILURES: usize = 8;

#[derive(Default)]
pub struct LoginRateLimiter {
    failures: VecDeque<Instant>,
}

impl LoginRateLimiter {
    fn is_blocked(&mut self, now: Instant) -> bool {
        self.prune(now);
        self.failures.len() >= MAX_LOGIN_FAILURES
    }

    fn record_failure(&mut self, now: Instant) {
        self.prune(now);
        self.failures.push_back(now);
    }

    fn reset(&mut self) {
        self.failures.clear();
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&front) = self.failures.front() {
            if now.saturating_duration_since(front) > LOGIN_WINDOW {
                self.failures.pop_front();
            } else {
                break;
            }
        }
    }
}

pub fn admin_router(state: AppState, static_dir: Option<PathBuf>) -> Router {
    let api = Router::new()
        .route("/healthz", get(admin_health))
        .route("/api/admin/auth/me", get(auth_me))
        .route("/api/admin/auth/login", post(auth_login))
        .route("/api/admin/auth/logout", post(auth_logout))
        .route("/api/admin/overview", get(overview))
        .route("/api/admin/keys", get(list_keys).post(create_key))
        .route("/api/admin/keys/reorder", put(reorder_keys))
        .route("/api/admin/keys/{id}", put(update_key).delete(delete_key))
        .route("/api/admin/keys/{id}/reset", post(reset_key))
        .route("/api/admin/keys/{id}/test", post(test_key))
        .route(
            "/api/admin/openai-keys",
            get(list_openai_keys).post(create_openai_key),
        )
        .route("/api/admin/openai-keys/reorder", put(reorder_openai_keys))
        .route(
            "/api/admin/openai-keys/{id}",
            put(update_openai_key).delete(delete_openai_key),
        )
        .route("/api/admin/openai-keys/{id}/reset", post(reset_openai_key))
        .route("/api/admin/openai-keys/{id}/test", post(test_openai_key))
        .route(
            "/api/admin/channels",
            get(list_channels).post(create_channel),
        )
        .route("/api/admin/channels/reorder", put(reorder_channels))
        .route(
            "/api/admin/channels/{id}",
            put(update_channel).delete(delete_channel),
        )
        .route("/api/admin/channels/{id}/reset", post(reset_channel))
        .route("/api/admin/channels/{id}/test", post(test_channel))
        .route("/api/admin/aliases", get(list_aliases).put(upsert_alias))
        .route("/api/admin/aliases/{alias}", delete(delete_alias))
        .route(
            "/api/admin/route-groups",
            get(list_route_groups).put(upsert_route_group),
        )
        .route("/api/admin/route-groups/{slug}", delete(delete_route_group))
        .route("/api/admin/providers/summary", get(providers_summary))
        .route(
            "/api/admin/providers/{protocol}/reset-ledger",
            post(reset_provider_ledger),
        )
        .route("/api/admin/gateway", get(get_gateway_info))
        .route("/api/admin/tokens", get(list_tokens).post(create_token))
        .route(
            "/api/admin/tokens/{id}",
            put(update_token).delete(delete_token),
        )
        .route("/api/admin/tokens/{id}/rotate", post(rotate_token))
        .route("/api/admin/tokens/{id}/reveal", post(reveal_token))
        .route("/api/admin/ledger/reset", post(reset_ledger))
        .route("/api/admin/settings", get(get_settings).put(put_settings))
        .route("/api/admin/minimax/test", post(test_minimax))
        .route("/api/admin/test/tts", post(test_tts))
        .route("/api/admin/test/stt", post(test_stt))
        .route("/api/admin/test/realtime", get(test_realtime_ws))
        .route("/api/admin/logs", get(list_logs))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state);

    match static_dir {
        Some(dir) if dir.is_dir() => {
            let index = dir.join("index.html");
            let serve = ServeDir::new(dir).fallback(ServeFile::new(index));
            api.fallback_service(serve)
        }
        _ => api,
    }
}

async fn admin_health() -> &'static str {
    "ok"
}

fn sha256_hex(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

#[allow(clippy::result_large_err)]
fn generate_session_token() -> Result<String, Response> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| {
        api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to generate session token: {e}"),
        )
    })?;
    Ok(hex::encode(buf))
}

fn extract_cookie_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let mut kv = part.trim().splitn(2, '=');
        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
            if k.trim() == SESSION_COOKIE_NAME {
                let token = v.trim();
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

#[allow(clippy::result_large_err)]
fn require_admin_session(state: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    let Some(token) = extract_cookie_token(headers) else {
        return Err(api_error(StatusCode::UNAUTHORIZED, "authentication required"));
    };
    let hash = sha256_hex(&token);
    if !state.store.verify_session(&hash) {
        return Err(api_error(StatusCode::UNAUTHORIZED, "session expired or invalid"));
    }
    Ok(hash)
}

fn api_error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": { "message": msg.into() } }))).into_response()
}

fn store_err_response(err: StoreError) -> Response {
    match err {
        StoreError::NotFound(m) => api_error(StatusCode::NOT_FOUND, m),
        StoreError::Conflict(m) => api_error(StatusCode::CONFLICT, m),
        StoreError::Validation(m) => api_error(StatusCode::BAD_REQUEST, m),
        StoreError::Internal(e) => api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn auth_me(State(state): State<AppState>, headers: HeaderMap) -> Json<Value> {
    let authenticated = extract_cookie_token(&headers)
        .map(|t| state.store.verify_session(&sha256_hex(&t)))
        .unwrap_or(false);
    Json(json!({
        "authenticated": authenticated,
        "auth_configured": state.admin_password.is_some(),
        "auth_source": state.admin_auth_source,
    }))
}

#[derive(Deserialize)]
struct LoginRequest {
    password: String,
}

async fn auth_login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Response {
    let Some(expected) = state.admin_password.as_deref() else {
        return api_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "ADMIN_PASSWORD or GATEWAY_API_KEY is not configured",
        );
    };

    {
        let mut limiter = state.login_limiter.lock().await;
        if limiter.is_blocked(Instant::now()) {
            return api_error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many failed login attempts, please wait 60s",
            );
        }
    }

    if !constant_time_eq(req.password.as_bytes(), expected.as_bytes()) {
        let mut limiter = state.login_limiter.lock().await;
        limiter.record_failure(Instant::now());
        return api_error(StatusCode::UNAUTHORIZED, "invalid passphrase");
    }

    {
        let mut limiter = state.login_limiter.lock().await;
        limiter.reset();
    }

    let token = match generate_session_token() {
        Ok(t) => t,
        Err(resp) => return resp,
    };
    let hash = sha256_hex(&token);
    if let Err(e) = state.store.create_session(&hash, SESSION_TTL_SECS) {
        return api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }

    let cookie = format!(
        "{SESSION_COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={SESSION_TTL_SECS}"
    );
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

async fn auth_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = extract_cookie_token(&headers) {
        state.store.delete_session(&sha256_hex(&token));
    }
    let clear_cookie = format!("{SESSION_COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    let mut resp = (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    if let Ok(val) = HeaderValue::from_str(&clear_cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    resp
}

async fn overview(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let uptime = state.started_at.elapsed().as_secs();
    (StatusCode::OK, Json(state.store.overview_stats(uptime))).into_response()
}

async fn list_keys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(json!({ "keys": state.store.list_keys_with_usage() })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct CreateKeyReq {
    name: String,
    api_key: String,
    monthly_limit_usd: f64,
    #[serde(default = "default_true")]
    enabled: bool,
}

fn default_true() -> bool {
    true
}

async fn create_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateKeyReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state
        .store
        .create_key(&req.name, &req.api_key, req.monthly_limit_usd, req.enabled)
    {
        Ok(k) => (StatusCode::CREATED, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct UpdateKeyReq {
    name: Option<String>,
    api_key: Option<String>,
    monthly_limit_usd: Option<f64>,
    enabled: Option<bool>,
}

async fn update_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<UpdateKeyReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.update_key(
        id,
        req.name,
        req.api_key,
        req.monthly_limit_usd,
        req.enabled,
    ) {
        Ok(k) => (StatusCode::OK, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_key(id) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct ReorderReq {
    ids: Vec<i64>,
}

async fn reorder_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ReorderReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reorder_keys(&req.ids) {
        Ok(keys) => (StatusCode::OK, Json(json!({ "keys": keys }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize, Default)]
struct ResetKeyReq {
    #[serde(default)]
    clear_spend: bool,
}

async fn reset_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    req: Option<Json<ResetKeyReq>>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let clear_spend = req.map(|r| r.clear_spend).unwrap_or(false);
    match state.store.reset_key_usage(id, clear_spend) {
        Ok(k) => (StatusCode::OK, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn test_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let (name, api_key) = match state.store.get_key_secret_and_name(id) {
        Ok(v) => v,
        Err(e) => return store_err_response(e),
    };
    let cfg = state.store.runtime_config();
    match crate::gemini::probe_key(&state.http, &cfg.gemini_api_base, &api_key, &cfg.gemini_tts_model)
        .await
    {
        Ok(latency_ms) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "key": name,
                "model": cfg.gemini_tts_model,
                "latency_ms": latency_ms,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::OK,
            Json(json!({
                "ok": false,
                "key": name,
                "model": cfg.gemini_tts_model,
                "error": err,
            })),
        )
            .into_response(),
    }
}

async fn list_openai_keys(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(json!({ "keys": state.store.list_openai_keys_with_usage() })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct CreateOpenAiKeyReq {
    name: String,
    api_key: String,
    #[serde(default)]
    api_base: String,
    monthly_limit_usd: f64,
    #[serde(default = "default_true")]
    enabled: bool,
}

async fn create_openai_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateOpenAiKeyReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.create_openai_key(
        &req.name,
        &req.api_key,
        &req.api_base,
        req.monthly_limit_usd,
        req.enabled,
    ) {
        Ok(k) => (StatusCode::CREATED, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct UpdateOpenAiKeyReq {
    name: Option<String>,
    api_key: Option<String>,
    api_base: Option<String>,
    monthly_limit_usd: Option<f64>,
    enabled: Option<bool>,
}

async fn update_openai_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<UpdateOpenAiKeyReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.update_openai_key(
        id,
        req.name,
        req.api_key,
        req.api_base,
        req.monthly_limit_usd,
        req.enabled,
    ) {
        Ok(k) => (StatusCode::OK, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_openai_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_openai_key(id) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn reorder_openai_keys(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ReorderReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reorder_openai_keys(&req.ids) {
        Ok(keys) => (StatusCode::OK, Json(json!({ "keys": keys }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn reset_openai_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    req: Option<Json<ResetKeyReq>>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let clear_spend = req.map(|r| r.clear_spend).unwrap_or(false);
    match state.store.reset_openai_key_usage(id, clear_spend) {
        Ok(k) => (StatusCode::OK, Json(json!({ "key": k }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn test_openai_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let (name, api_key, key_base) = match state.store.get_openai_key_secret(id) {
        Ok(v) => v,
        Err(e) => return store_err_response(e),
    };
    let cfg = state.store.runtime_config();
    let effective_base = if key_base.trim().is_empty() {
        cfg.openai_api_base.clone()
    } else {
        key_base
    };
    match crate::openai_upstream::probe_key(&state.http, &effective_base, &api_key).await {
        Ok(latency_ms) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "key": name,
                "base": effective_base,
                "latency_ms": latency_ms,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::OK,
            Json(json!({
                "ok": false,
                "key": name,
                "base": effective_base,
                "error": err,
            })),
        )
            .into_response(),
    }
}

async fn reset_ledger(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reset_month_ledger() {
        Ok(month) => (StatusCode::OK, Json(json!({ "ok": true, "month": month }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn get_settings(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (StatusCode::OK, Json(state.store.get_settings_masked())).into_response()
}

async fn put_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(patch): Json<SettingsPatch>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.update_settings(patch) {
        Ok(s) => (StatusCode::OK, Json(s)).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn test_minimax(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let cfg = state.store.runtime_config();
    let Some(minimax_key) = cfg.minimax_api_key.as_deref() else {
        return (
            StatusCode::OK,
            Json(json!({ "ok": false, "error": "MiniMax API key is not configured" })),
        )
            .into_response();
    };

    let url = format!("{}/v1/t2a_v2", cfg.minimax_api_base);
    let body = crate::build_t2a_body(
        &cfg.minimax_tts_model,
        "连接测试",
        Some(&cfg.minimax_default_voice),
        Some(1.0),
        &cfg.minimax_default_voice,
        "mp3",
    );
    let started = Instant::now();
    let resp = match state
        .http
        .post(&url)
        .bearer_auth(minimax_key)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::OK,
                Json(json!({ "ok": false, "error": format!("request failed: {e}") })),
            )
                .into_response();
        }
    };
    let status = resp.status();
    let latency_ms = started.elapsed().as_millis() as u64;
    let payload: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::OK,
                Json(json!({
                    "ok": false,
                    "latency_ms": latency_ms,
                    "error": format!("HTTP {status}: invalid JSON ({e})")
                })),
            )
                .into_response();
        }
    };
    let code = payload
        .get("base_resp")
        .and_then(|b| b.get("status_code"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if !status.is_success() || code != 0 {
        let msg = payload
            .get("base_resp")
            .and_then(|b| b.get("status_msg"))
            .and_then(Value::as_str)
            .unwrap_or("upstream error");
        return (
            StatusCode::OK,
            Json(json!({
                "ok": false,
                "latency_ms": latency_ms,
                "error": format!("HTTP {} / code {}: {}", status.as_u16(), code, msg)
            })),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "latency_ms": latency_ms,
            "model": cfg.minimax_tts_model,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct AdminTestTtsReq {
    input: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    voice: Option<String>,
    #[serde(default)]
    speed: Option<f64>,
    #[serde(default)]
    response_format: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
    #[serde(default)]
    force_provider: Option<String>,
    #[serde(default)]
    force_channel_id: Option<i64>,
}

async fn test_tts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<AdminTestTtsReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    if req.input.trim().is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "'input' is required");
    }
    let format = match normalize_audio_format(req.response_format.as_deref()) {
        Ok(f) => f,
        Err(msg) => return api_error(StatusCode::BAD_REQUEST, msg),
    };
    let force_proto = req
        .force_provider
        .as_deref()
        .and_then(ProtocolKind::from_str_loose);
    let canonical = CanonicalTtsRequest {
        text: req.input,
        instructions: req.instructions,
        requested_model: req.model,
        voice: req.voice,
        speed: req.speed,
        format,
        inbound_protocol: ProtocolKind::OpenAi,
        client_token_id: None,
    };
    match execute_canonical_tts(&state, canonical, force_proto, req.force_channel_id).await {
        Ok(outcome) => {
            let mut resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, outcome.content_type)],
                Bytes::from(outcome.bytes),
            )
                .into_response();
            insert_header(&mut resp, "x-voice-provider", &outcome.provider);
            insert_header(&mut resp, "x-voice-model", &outcome.resolved_model);
            insert_header(&mut resp, "x-voice-latency-ms", &outcome.latency_ms.to_string());
            insert_header(&mut resp, "x-voice-cost-usd", &format!("{:.6}", outcome.cost_usd));
            insert_header(
                &mut resp,
                "x-voice-fallback",
                if outcome.fallback_used { "true" } else { "false" },
            );
            resp
        }
        Err((status, msg)) => api_error(status, msg),
    }
}

async fn test_stt(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let upload = match read_upload(multipart).await {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let verbose = wants_verbose(&headers, upload.response_format.as_deref());
    let force_proto = upload
        .force_provider
        .as_deref()
        .and_then(ProtocolKind::from_str_loose);
    let req = CanonicalSttRequest {
        audio: upload.data,
        filename: upload.filename,
        content_type: upload.content_type,
        requested_model: upload.model,
        language: upload.language,
        prompt: upload.prompt,
        verbose,
        response_format: upload.response_format,
        inbound_protocol: ProtocolKind::OpenAi,
        client_token_id: None,
    };
    match execute_canonical_stt(&state, req, force_proto, None).await {
        Ok(outcome) => (
            StatusCode::OK,
            Json(json!({
                "text": outcome.text,
                "provider": outcome.provider,
                "model": outcome.resolved_model,
                "latency_ms": outcome.latency_ms,
                "cost_usd": outcome.cost_usd,
                "fallback_used": outcome.fallback_used,
            })),
        )
            .into_response(),
        Err((status, msg)) => api_error(status, msg),
    }
}

async fn test_realtime_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(raw_query): Query<Vec<(String, String)>>,
    ws_res: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let force_channel_id = raw_query
        .iter()
        .find(|(k, _)| k == "channel_id")
        .and_then(|(_, v)| v.trim().parse::<i64>().ok());

    crate::realtime::connect_and_upgrade_realtime(
        state,
        headers,
        raw_query,
        ws_res,
        None,
        force_channel_id,
    )
    .await
}

// ---------------------------------------------------------------------------
// Unified Channels & Model Aliases Admin Handlers
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CreateChannelReq {
    name: String,
    protocol: String,
    api_key: String,
    #[serde(default)]
    api_base: String,
    #[serde(default)]
    tts_model: String,
    #[serde(default)]
    stt_model: String,
    #[serde(default)]
    default_voice: String,
    #[serde(default = "default_caps")]
    capabilities: String,
    #[serde(default)]
    monthly_limit_usd: f64,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    extra_json: String,
}

fn default_caps() -> String {
    "tts,stt".to_string()
}

#[derive(Deserialize)]
struct UpdateChannelReq {
    name: Option<String>,
    protocol: Option<String>,
    api_key: Option<String>,
    api_base: Option<String>,
    tts_model: Option<String>,
    stt_model: Option<String>,
    default_voice: Option<String>,
    capabilities: Option<String>,
    monthly_limit_usd: Option<f64>,
    enabled: Option<bool>,
    extra_json: Option<String>,
}

async fn list_channels(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(json!({ "channels": state.store.list_channels_with_usage() })),
    )
        .into_response()
}

async fn create_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateChannelReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.create_channel(ChannelInput {
        name: req.name,
        protocol: req.protocol,
        api_key: req.api_key,
        api_base: req.api_base,
        tts_model: req.tts_model,
        stt_model: req.stt_model,
        default_voice: req.default_voice,
        capabilities: req.capabilities,
        monthly_limit_usd: req.monthly_limit_usd,
        enabled: req.enabled,
        extra_json: req.extra_json,
    }) {
        Ok(channel) => (StatusCode::CREATED, Json(json!({ "channel": channel }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn update_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<UpdateChannelReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.update_channel(
        id,
        ChannelPatch {
            name: req.name,
            protocol: req.protocol,
            api_key: req.api_key,
            api_base: req.api_base,
            tts_model: req.tts_model,
            stt_model: req.stt_model,
            default_voice: req.default_voice,
            capabilities: req.capabilities,
            monthly_limit_usd: req.monthly_limit_usd,
            enabled: req.enabled,
            extra_json: req.extra_json,
        },
    ) {
        Ok(channel) => (StatusCode::OK, Json(json!({ "channel": channel }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_channel(id) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn reorder_channels(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<ReorderReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reorder_channels(&req.ids) {
        Ok(channels) => (StatusCode::OK, Json(json!({ "channels": channels }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn reset_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    req: Option<Json<ResetKeyReq>>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let clear_spend = req.map(|r| r.clear_spend).unwrap_or(false);
    match state.store.reset_channel_usage(id, clear_spend) {
        Ok(channel) => (StatusCode::OK, Json(json!({ "channel": channel }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn test_channel(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let ch = match state.store.get_channel_secret(id) {
        Ok(c) => c,
        Err(e) => return store_err_response(e),
    };
    let cfg = state.store.runtime_config();
    match providers::probe_channel(&state.http, &ch, &cfg).await {
        Ok((target, latency_ms)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "channel": ch.name,
                "protocol": ch.protocol.as_str(),
                "target": target,
                "latency_ms": latency_ms,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::OK,
            Json(json!({
                "ok": false,
                "channel": ch.name,
                "protocol": ch.protocol.as_str(),
                "error": err,
            })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct UpsertAliasReq {
    alias: String,
    target_protocol: String,
    target_model: String,
    #[serde(default)]
    target_voice: Option<String>,
    #[serde(default = "default_true")]
    enabled: bool,
}

async fn list_aliases(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(json!({ "aliases": state.store.list_model_aliases() })),
    )
        .into_response()
}

async fn upsert_alias(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertAliasReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.upsert_model_alias(
        &req.alias,
        &req.target_protocol,
        &req.target_model,
        req.target_voice.as_deref(),
        req.enabled,
    ) {
        Ok(alias) => (StatusCode::OK, Json(json!({ "alias": alias }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_alias(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(alias): Path<String>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_model_alias(&alias) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

// ---------------------------------------------------------------------------
// Route Groups & Per-Provider Summary / Ledger Reset Handlers
// ---------------------------------------------------------------------------

fn default_strategy() -> String {
    "priority".to_string()
}

#[derive(Deserialize)]
struct UpsertRouteGroupReq {
    slug: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default = "default_strategy")]
    strategy: String,
    #[serde(default = "default_true")]
    fallback_enabled: bool,
    #[serde(default)]
    members: Vec<RouteGroupMember>,
    #[serde(default = "default_true")]
    enabled: bool,
}

async fn list_route_groups(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    (
        StatusCode::OK,
        Json(json!({ "groups": state.store.list_route_groups() })),
    )
        .into_response()
}

async fn upsert_route_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<UpsertRouteGroupReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.upsert_route_group(RouteGroupInput {
        slug: req.slug,
        name: req.name,
        description: req.description,
        strategy: req.strategy,
        fallback_enabled: req.fallback_enabled,
        members: req.members,
        enabled: req.enabled,
    }) {
        Ok(group) => (StatusCode::OK, Json(json!({ "group": group }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_route_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_route_group(&slug) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn providers_summary(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let (month, pricing_year, providers) = state.store.providers_summary();
    (
        StatusCode::OK,
        Json(json!({
            "month": month,
            "pricing_year": pricing_year,
            "providers": providers,
        })),
    )
        .into_response()
}

async fn reset_provider_ledger(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(protocol): Path<String>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reset_provider_month_ledger(&protocol) {
        Ok((proto, month)) => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "protocol": proto,
                "month": month,
            })),
        )
            .into_response(),
        Err(e) => store_err_response(e),
    }
}

// ---------------------------------------------------------------------------
// Gateway Overview, Client Tokens & Models Catalog
// ---------------------------------------------------------------------------

async fn get_gateway_info(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let cfg = state.store.runtime_config();
    let channels = state.store.list_channels_with_usage();
    let active_channels = channels.iter().filter(|c| c.enabled && !c.exhausted).count();
    let models = crate::build_gateway_models_catalog(&state.store);
    let tokens = match state.store.list_gateway_tokens() {
        Ok(t) => t,
        Err(e) => return store_err_response(e),
    };
    (
        StatusCode::OK,
        Json(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_secs": state.started_at.elapsed().as_secs(),
            "listen_port": state.listen_port,
            "gateway_public_url": cfg.gateway_public_url,
            "env_key_configured": state.bridge_key.is_some(),
            "routing_order": cfg.routing_order,
            "protocols": ["openai", "gemini", "minimax", "xiaomi_mimo"],
            "active_channels": active_channels,
            "total_channels": channels.len(),
            "models": models,
            "tokens": tokens,
        })),
    )
        .into_response()
}

async fn list_tokens(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.list_gateway_tokens() {
        Ok(tokens) => (StatusCode::OK, Json(json!({ "tokens": tokens }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct CreateTokenReq {
    name: String,
    #[serde(default)]
    note: String,
}

async fn create_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateTokenReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.create_gateway_token(&req.name, &req.note) {
        Ok((token, secret)) => (
            StatusCode::CREATED,
            Json(json!({
                "token": token,
                "secret": secret,
            })),
        )
            .into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct UpdateTokenReq {
    name: Option<String>,
    note: Option<String>,
    enabled: Option<bool>,
}

async fn update_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<UpdateTokenReq>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state
        .store
        .update_gateway_token(id, req.name, req.note, req.enabled)
    {
        Ok(token) => (StatusCode::OK, Json(json!({ "token": token }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn rotate_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.rotate_gateway_token(id) {
        Ok((token, secret)) => (
            StatusCode::OK,
            Json(json!({
                "token": token,
                "secret": secret,
            })),
        )
            .into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn reveal_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.reveal_gateway_token(id) {
        Ok(secret) => (StatusCode::OK, Json(json!({ "secret": secret }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

async fn delete_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    match state.store.delete_gateway_token(id) {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Err(e) => store_err_response(e),
    }
}

#[derive(Deserialize)]
struct LogsParams {
    limit: Option<usize>,
    offset: Option<usize>,
    kind: Option<String>,
    provider: Option<String>,
    status: Option<String>,
    q: Option<String>,
}

async fn list_logs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<LogsParams>,
) -> Response {
    if let Err(resp) = require_admin_session(&state, &headers) {
        return resp;
    }
    let query = LogQuery {
        limit: params.limit.unwrap_or(50),
        offset: params.offset.unwrap_or(0),
        kind: params.kind,
        provider: params.provider,
        status: params.status,
        q: params.q,
    };
    match state.store.query_logs(&query) {
        Ok((total, items)) => (
            StatusCode::OK,
            Json(json!({
                "total": total,
                "limit": query.limit.clamp(1, 200),
                "offset": query.offset,
                "items": items,
            })),
        )
            .into_response(),
        Err(e) => store_err_response(e),
    }
}

fn insert_header(resp: &mut Response, name: &'static str, value: &str) {
    if let (Ok(hn), Ok(hv)) = (
        HeaderName::from_bytes(name.as_bytes()),
        HeaderValue::from_str(value),
    ) {
        resp.headers_mut().insert(hn, hv);
    }
}
