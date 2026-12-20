//! Realtime WebSocket proxies for OpenAI, Gemini Live and DashScope.
//!
//! Authenticates inbound WebSocket clients (via standard `Authorization` / `x-goog-api-key` /
//! `api-key` / `?key=` or `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>` fallback),
//! resolves active provider channels in priority order, connects to the upstream
//! Realtime WebSocket BEFORE upgrading the client connection (supporting channel failover on
//! connect / HTTP 401 / 429 / 5xx errors), and bidirectionally forwards all WebSocket frames.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{
    CloseFrame as AxumCloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade,
};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::CloseFrame as TungCloseFrame;
use tokio_tungstenite::tungstenite::{Error as TungError, Message as TungMessage};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::canonical::ProtocolKind;
use crate::ingress::check_inbound_auth_multi;
use crate::providers::effective_base;
use crate::quota::utc_year_month;
use crate::store::{ChannelRecord, NewRequestLog};
use crate::{openai_error, AppState};

pub const DEFAULT_REALTIME_MODEL: &str = "gpt-realtime-2.1-mini";
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const WS_PROTOCOL_KEY_PREFIX: &str = "openai-insecure-api-key.";

type UpstreamWsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Inbound `GET /v1/realtime` handler.
pub async fn openai_realtime_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(raw_query): Query<Vec<(String, String)>>,
    ws_res: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    // 1. Authenticate inbound request BEFORE upgrading WebSocket.
    let client_token_id = match authenticate_realtime_inbound(&state, &headers, &raw_query) {
        Ok(tid) => tid,
        Err(resp) => return resp,
    };

    connect_and_upgrade_realtime(state, headers, raw_query, ws_res, client_token_id, None).await
}

pub const GEMINI_LIVE_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

pub const DASHSCOPE_PATH: &str = "/api-ws/v1/realtime";
pub const DASHSCOPE_MODEL: &str = "qwen3-asr-flash-realtime";

pub async fn gemini_live_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    live_ws(state, headers, query, ws, ProtocolKind::Gemini).await
}

pub async fn dashscope_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    live_ws(state, headers, query, ws, ProtocolKind::DashScope).await
}

async fn live_ws(
    state: AppState,
    headers: HeaderMap,
    query: Vec<(String, String)>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    protocol: ProtocolKind,
) -> Response {
    let params = query.iter().cloned().collect();
    let token = match check_inbound_auth_multi(&state, &headers, Some(&params)) {
        Ok(token) => token,
        Err(resp) => return resp,
    };
    connect_and_upgrade(state, headers, query, ws, token, None, protocol).await
}

/// Shared upstream connect-before-upgrade Realtime WebSocket handler used by both `:8091 /v1/realtime`
/// and `:8092 /api/admin/test/realtime`.
pub async fn connect_and_upgrade_realtime(
    state: AppState,
    headers: HeaderMap,
    raw_query: Vec<(String, String)>,
    ws_res: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    client_token_id: Option<i64>,
    force_channel_id: Option<i64>,
) -> Response {
    connect_and_upgrade(
        state,
        headers,
        raw_query,
        ws_res,
        client_token_id,
        force_channel_id,
        ProtocolKind::OpenAi,
    )
    .await
}

async fn connect_and_upgrade(
    state: AppState,
    headers: HeaderMap,
    mut raw_query: Vec<(String, String)>,
    ws_res: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    client_token_id: Option<i64>,
    force_channel_id: Option<i64>,
    protocol: ProtocolKind,
) -> Response {
    let started = Instant::now();

    // 2. Ensure this is a valid WebSocket upgrade request after auth succeeds.
    let ws = match ws_res {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };

    if protocol != ProtocolKind::OpenAi {
        raw_query.retain(|(k, _)| !matches!(k.as_str(), "key" | "channel_id"));
    }
    let (resolved_query, requested_model) = match protocol {
        ProtocolKind::DashScope => {
            let model = raw_query
                .iter()
                .find(|(k, _)| k == "model")
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| {
                    raw_query.push(("model".into(), DASHSCOPE_MODEL.into()));
                    DASHSCOPE_MODEL.into()
                });
            (raw_query, model)
        }
        ProtocolKind::Gemini => {
            // The model is carried in the setup frame, not the handshake.
            (raw_query, "gemini-live".into())
        }
        _ => resolve_realtime_query(&raw_query),
    };

    let (_, current_month) = utc_year_month(SystemTime::now());
    let cfg = state.store.runtime_config();
    let mut channels = state
        .store
        .active_channels_for_protocol(protocol, &current_month);
    if let Some(cid) = force_channel_id {
        channels.retain(|ch| ch.id == cid);
    }

    if channels.is_empty() {
        let msg = if force_channel_id.is_some() {
            "requested OpenAI channel is not active"
        } else if protocol == ProtocolKind::DashScope {
            "no active DashScope channel configured for realtime"
        } else if protocol == ProtocolKind::Gemini {
            "no active Gemini channel configured for realtime"
        } else {
            "no active OpenAI channel configured for realtime"
        };
        tracing::warn!(model = %requested_model, force_channel_id = ?force_channel_id, "realtime rejected: {msg}");
        let trace_json = serde_json::json!([{
            "step": "realtime_ws",
            "provider": protocol.as_str(),
            "key": Value::Null,
            "status": "error",
            "detail": msg,
            "ms": started.elapsed().as_millis() as u64,
        }])
        .to_string();
        state.store.record_request(NewRequestLog {
            kind: "realtime".into(),
            status_code: StatusCode::SERVICE_UNAVAILABLE.as_u16(),
            provider: protocol.as_str().into(),
            key_name: None,
            requested_model: Some(requested_model),
            resolved_model: None,
            voice: None,
            format: Some("websocket".into()),
            latency_ms: started.elapsed().as_millis() as u64,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            fallback_used: false,
            rate_limited: false,
            error_msg: Some(msg.into()),
            trace_json: Some(trace_json),
        });
        return openai_error(StatusCode::SERVICE_UNAVAILABLE, msg);
    }

    // 5. Try candidate channels in priority order BEFORE upgrading inbound WS.
    let client_beta = match protocol {
        ProtocolKind::DashScope => Some(HeaderValue::from_static("realtime=v1")),
        ProtocolKind::OpenAi => headers.get("openai-beta").cloned(),
        _ => None,
    };
    let client_wants_realtime_proto = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .any(|p| p.trim() == "realtime");

    let mut last_err = format!("no {protocol} realtime upstream succeeded");
    let mut rate_limited = false;
    let mut connected: Option<(ChannelRecord, UpstreamWsStream, bool)> = None;

    for (idx, ch) in channels.iter().enumerate() {
        let base_url = effective_base(ch, &cfg);
        let ws_url = match build_ws_url(protocol, base_url, &resolved_query) {
            Ok(u) => u,
            Err(err) => {
                tracing::warn!(channel = %ch.name, error = %err, "invalid realtime base_url");
                last_err = format!("channel {} invalid base_url: {err}", ch.name);
                continue;
            }
        };

        let upstream_req = match build_upstream_handshake_request(&ws_url, ch, client_beta.as_ref())
        {
            Ok(req) => req,
            Err(err) => {
                tracing::warn!(channel = %ch.name, error = %err, "failed to build upstream realtime request");
                last_err = format!("channel {} request error: {err}", ch.name);
                continue;
            }
        };

        tracing::debug!(
            channel = %ch.name,
            priority = ch.priority,
            protocol = %protocol,
            has_beta = client_beta.is_some(),
            "connecting to realtime upstream"
        );

        match tokio::time::timeout(
            UPSTREAM_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async(upstream_req),
        )
        .await
        {
            Ok(Ok((upstream_ws, _upstream_resp))) => {
                connected = Some((ch.clone(), upstream_ws, idx > 0));
                break;
            }
            Ok(Err(TungError::Http(resp))) => {
                let status = resp.status();
                let body_snippet = resp
                    .body()
                    .as_deref()
                    .filter(|_| protocol == ProtocolKind::OpenAi)
                    .map(|b| {
                        String::from_utf8_lossy(b)
                            .chars()
                            .take(240)
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                let lower = body_snippet.to_lowercase();
                let depleted = protocol == ProtocolKind::OpenAi
                    && (status == StatusCode::PAYMENT_REQUIRED
                        || lower.contains("insufficient_quota")
                        || lower.contains("billing_hard_limit_reached")
                        || lower.contains("account_deactivated")
                        || lower.contains("hard_limit_reached"));
                if depleted {
                    tracing::warn!(channel = %ch.name, status = %status, detail = %body_snippet, "OpenAI realtime channel depleted, marking exhausted");
                    state.store.mark_channel_exhausted(&current_month, ch.id);
                } else {
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        rate_limited = true;
                    }
                    tracing::warn!(channel = %ch.name, status = %status, detail = %body_snippet, "realtime upstream HTTP failure");
                }
                last_err = if body_snippet.is_empty() {
                    format!("{protocol} realtime HTTP {}", status.as_u16())
                } else {
                    format!(
                        "{protocol} realtime HTTP {}: {body_snippet}",
                        status.as_u16()
                    )
                };
            }
            Ok(Err(err)) => {
                tracing::warn!(channel = %ch.name, error = %err, "realtime upstream connect error");
                last_err = format!("{protocol} realtime connect error: {err}");
            }
            Err(_) => {
                tracing::warn!(channel = %ch.name, "realtime upstream connect timed out");
                last_err = format!("{protocol} realtime upstream connect timed out");
            }
        }
    }

    let Some((channel, upstream_ws, fallback_used)) = connected else {
        let status = StatusCode::BAD_GATEWAY;
        let trace_json = serde_json::json!([{
            "step": "realtime_ws",
            "provider": protocol.as_str(),
            "key": Value::Null,
            "status": "error",
            "detail": &last_err,
            "ms": started.elapsed().as_millis() as u64,
        }])
        .to_string();
        state.store.record_request(NewRequestLog {
            kind: "realtime".into(),
            status_code: status.as_u16(),
            provider: protocol.as_str().into(),
            key_name: None,
            requested_model: Some(requested_model),
            resolved_model: None,
            voice: None,
            format: Some("websocket".into()),
            latency_ms: started.elapsed().as_millis() as u64,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            fallback_used: false,
            rate_limited,
            error_msg: Some(last_err.clone()),
            trace_json: Some(trace_json),
        });
        return openai_error(status, last_err);
    };

    tracing::info!(
        channel = %channel.name,
        model = %requested_model,
        fallback_used,
        connect_ms = started.elapsed().as_millis() as u64,
        "realtime upstream connected, upgrading client"
    );

    let ws = if client_wants_realtime_proto {
        ws.protocols(["realtime"])
    } else {
        ws
    };

    ws.on_upgrade(move |client_ws| {
        proxy_realtime_ws(
            state,
            channel,
            client_token_id,
            requested_model,
            current_month,
            fallback_used,
            rate_limited,
            started,
            client_ws,
            upstream_ws,
        )
    })
}

/// Authenticate inbound WebSocket request using `check_inbound_auth_multi` plus
/// `Sec-WebSocket-Protocol: openai-insecure-api-key.<key>` fallback if no explicit
/// `Authorization` / `x-goog-api-key` / `api-key` / `?key=` was supplied.
#[allow(clippy::result_large_err)]
pub fn authenticate_realtime_inbound(
    state: &AppState,
    headers: &HeaderMap,
    raw_query: &[(String, String)],
) -> Result<Option<i64>, Response> {
    let query_map: HashMap<String, String> = raw_query.iter().cloned().collect();

    let has_explicit_auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer ") || v.starts_with("bearer "))
        || headers.contains_key("x-goog-api-key")
        || headers.contains_key("api-key")
        || query_map
            .get("key")
            .is_some_and(|s| !s.trim().is_empty());

    if !has_explicit_auth {
        if let Some(ws_key) = extract_ws_protocol_api_key(headers) {
            if let Ok(val) = HeaderValue::from_str(&format!("Bearer {ws_key}")) {
                let mut auth_headers = headers.clone();
                auth_headers.insert(header::AUTHORIZATION, val);
                return check_inbound_auth_multi(state, &auth_headers, Some(&query_map));
            }
            return Err(openai_error(
                StatusCode::UNAUTHORIZED,
                "invalid or missing API key",
            ));
        }
    }

    check_inbound_auth_multi(state, headers, Some(&query_map))
}

fn extract_ws_protocol_api_key(headers: &HeaderMap) -> Option<String> {
    for val in headers.get_all(header::SEC_WEBSOCKET_PROTOCOL) {
        let Ok(s) = val.to_str() else {
            continue;
        };
        for part in s.split(',') {
            let trimmed = part.trim();
            if let Some(key) = trimmed.strip_prefix(WS_PROTOCOL_KEY_PREFIX) {
                let key = key.trim();
                if !key.is_empty() {
                    return Some(key.to_string());
                }
            }
        }
    }
    None
}

/// Filter inbound query parameters (`key` and internal `channel_id` are stripped so gateway
/// secrets or admin routing flags are not leaked upstream) and default to `model=gpt-realtime-2.1-mini`
/// when neither `model` nor `intent` is provided. Returns `(resolved_query_pairs, display_model_or_intent)`.
pub fn resolve_realtime_query(raw_query: &[(String, String)]) -> (Vec<(String, String)>, String) {
    let mut filtered: Vec<(String, String)> = raw_query
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "key" | "channel_id"))
        .cloned()
        .collect();

    let model_val = filtered
        .iter()
        .find(|(k, v)| k == "model" && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string());
    let intent_val = filtered
        .iter()
        .find(|(k, v)| k == "intent" && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string());

    let display_model = if let Some(m) = model_val {
        m
    } else if let Some(intent) = intent_val {
        format!("intent:{intent}")
    } else {
        filtered.retain(|(k, _)| k != "model");
        filtered.push(("model".to_string(), DEFAULT_REALTIME_MODEL.to_string()));
        DEFAULT_REALTIME_MODEL.to_string()
    };

    (filtered, display_model)
}

fn websocket_base(raw: &str) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(raw).map_err(|e| format!("invalid URL: {e}"))?;
    let ws_scheme = match url.scheme().to_ascii_lowercase().as_str() {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        other => return Err(format!("unsupported scheme '{other}'")),
    };
    url.set_scheme(ws_scheme)
        .map_err(|_| format!("failed to set scheme '{ws_scheme}'"))?;

    Ok(url)
}

fn build_ws_url(
    protocol: ProtocolKind,
    base: &str,
    query: &[(String, String)],
) -> Result<String, String> {
    let path = match protocol {
        ProtocolKind::OpenAi => return build_upstream_realtime_ws_url(base, query),
        ProtocolKind::DashScope => DASHSCOPE_PATH,
        ProtocolKind::Gemini => GEMINI_LIVE_PATH,
        _ => return Err("unsupported realtime protocol".into()),
    };
    let mut url = websocket_base(base)?;
    let prefix = url.path().trim_end_matches('/').trim_end_matches(path);
    url.set_path(&format!("{prefix}{path}"));
    let params: Vec<_> = url
        .query_pairs()
        .into_owned()
        .filter(|(k, _)| k != "key" && !(protocol == ProtocolKind::DashScope && k == "model"))
        .collect();
    url.set_query(None);
    if !params.is_empty() || !query.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(params.iter().chain(query));
    }
    Ok(url.to_string())
}

/// Build the upstream WebSocket URL from a channel's `base_url` and query pairs:
/// - `https://` -> `wss://`, `http://` -> `ws://` (`wss://`/`ws://` preserved)
/// - Normalizes trailing slashes and `/v1` suffix so both `https://api.openai.com`
///   and `https://api.openai.com/v1` (or `https://proxy.example.com/openai/v1`)
///   resolve cleanly to `.../v1/realtime?<query>`.
pub fn build_upstream_realtime_ws_url(
    base_url: &str,
    query_params: &[(String, String)],
) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let raw = if trimmed.is_empty() {
        "https://api.openai.com/v1"
    } else {
        trimmed
    };

    let mut url = websocket_base(raw)?;
    let clean_path = url.path().trim_end_matches('/');
    let target_path = if clean_path.ends_with("/v1/realtime") {
        clean_path.to_string()
    } else if clean_path.ends_with("/v1") {
        format!("{clean_path}/realtime")
    } else {
        format!("{clean_path}/v1/realtime")
    };
    url.set_path(&target_path);

    url.set_query(None);
    if !query_params.is_empty() {
        url.query_pairs_mut()
            .extend_pairs(query_params.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }

    Ok(url.to_string())
}

fn build_upstream_handshake_request(
    ws_url: &str,
    channel: &ChannelRecord,
    openai_beta: Option<&HeaderValue>,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    let mut req = ws_url
        .into_client_request()
        .map_err(|e| format!("into_client_request failed: {e}"))?;

    let api_key = channel.api_key.trim();
    if channel.protocol == ProtocolKind::Gemini {
        let value =
            HeaderValue::from_str(api_key).map_err(|e| format!("invalid api_key header: {e}"))?;
        req.headers_mut().insert("x-goog-api-key", value);
        return Ok(req);
    }
    let auth_val = HeaderValue::from_str(&format!("Bearer {api_key}"))
        .map_err(|e| format!("invalid api_key header: {e}"))?;
    req.headers_mut().insert(header::AUTHORIZATION, auth_val);

    if let Some(beta) = openai_beta {
        req.headers_mut()
            .insert(HeaderName::from_static("openai-beta"), beta.clone());
    }

    Ok(req)
}

#[allow(clippy::too_many_arguments)]
async fn proxy_realtime_ws(
    state: AppState,
    channel: ChannelRecord,
    client_token_id: Option<i64>,
    requested_model: String,
    current_month: String,
    fallback_used: bool,
    rate_limited: bool,
    started: Instant,
    client_ws: WebSocket,
    upstream_ws: UpstreamWsStream,
) {
    let (mut client_tx, mut client_rx) = client_ws.split();
    let (mut upstream_tx, mut upstream_rx) = upstream_ws.split();

    let mut frames_c2u: u64 = 0;
    let mut frames_u2c: u64 = 0;
    let mut input_tokens: u64 = 0;
    let mut output_tokens: u64 = 0;
    let mut session_err: Option<String> = None;

    loop {
        tokio::select! {
            client_msg = client_rx.next() => {
                match client_msg {
                    Some(Ok(msg)) => {
                        frames_c2u += 1;
                        let is_close = matches!(msg, AxumMessage::Close(_));
                        let mapped = axum_to_tung_msg(msg);
                        if let Err(e) = upstream_tx.send(mapped).await {
                            session_err = Some(format!("upstream send error: {e}"));
                            break;
                        }
                        if is_close {
                            let _ = upstream_tx.flush().await;
                            let _ = client_tx.close().await;
                            break;
                        }
                    }
                    Some(Err(e)) => {
                        session_err = Some(format!("client ws error: {e}"));
                        let _ = upstream_tx.send(TungMessage::Close(None)).await;
                        let _ = upstream_tx.close().await;
                        break;
                    }
                    None => {
                        let _ = upstream_tx.send(TungMessage::Close(None)).await;
                        let _ = upstream_tx.close().await;
                        break;
                    }
                }
            }
            upstream_msg = upstream_rx.next() => {
                match upstream_msg {
                    Some(Ok(msg)) => {
                        frames_u2c += 1;
                        if let TungMessage::Text(ref txt) = msg {
                            let (in_tok, out_tok) = extract_usage_tokens(txt.as_str());
                            input_tokens = input_tokens.saturating_add(in_tok);
                            output_tokens = output_tokens.saturating_add(out_tok);
                        }
                        let is_close = matches!(msg, TungMessage::Close(_));
                        let mapped = tung_to_axum_msg(msg);
                        if let Err(e) = client_tx.send(mapped).await {
                            session_err = Some(format!("client send error: {e}"));
                            let _ = upstream_tx.close().await;
                            break;
                        }
                        if is_close {
                            let _ = client_tx.flush().await;
                            let _ = upstream_tx.close().await;
                            break;
                        }
                    }
                    Some(Err(e)) => {
                        session_err = Some(format!("upstream ws error: {e}"));
                        let _ = client_tx.send(AxumMessage::Close(None)).await;
                        let _ = client_tx.close().await;
                        break;
                    }
                    None => {
                        let _ = client_tx.send(AxumMessage::Close(None)).await;
                        let _ = client_tx.close().await;
                        break;
                    }
                }
            }
        }
    }

    let duration_ms = started.elapsed().as_millis() as u64;
    tracing::info!(
        channel = %channel.name,
        model = %requested_model,
        duration_ms,
        frames_c2u,
        frames_u2c,
        input_tokens,
        output_tokens,
        error = ?session_err,
        "realtime session ended"
    );

    state.store.record_channel_spend(
        &current_month,
        channel.id,
        0.0,
        input_tokens,
        output_tokens,
    );
    if let Some(tid) = client_token_id {
        state
            .store
            .record_token_usage(tid, input_tokens, output_tokens, 0.0);
    }
    let trace_json = serde_json::json!([{
        "step": "realtime_ws",
        "provider": channel.protocol.as_str(),
        "key": &channel.name,
        "status": if session_err.is_some() { "error" } else { "ok" },
        "detail": format!("model={requested_model} frames_c2u={frames_c2u} frames_u2c={frames_u2c}"),
        "ms": duration_ms,
    }])
    .to_string();
    state.store.record_request(NewRequestLog {
        kind: "realtime".into(),
        status_code: 101,
        provider: format!("{}:{}", channel.protocol, channel.name),
        key_name: Some(channel.name),
        requested_model: Some(requested_model.clone()),
        resolved_model: Some(requested_model),
        voice: None,
        format: Some("websocket".into()),
        latency_ms: duration_ms,
        input_tokens,
        output_tokens,
        cost_usd: 0.0,
        fallback_used,
        rate_limited,
        error_msg: session_err,
        trace_json: Some(trace_json),
    });
}

fn axum_to_tung_msg(msg: AxumMessage) -> TungMessage {
    match msg {
        AxumMessage::Text(t) => TungMessage::Text(t.as_str().into()),
        AxumMessage::Binary(b) => TungMessage::Binary(b),
        AxumMessage::Ping(b) => TungMessage::Ping(b),
        AxumMessage::Pong(b) => TungMessage::Pong(b),
        AxumMessage::Close(frame) => TungMessage::Close(frame.map(|f| TungCloseFrame {
            code: f.code.into(),
            reason: f.reason.as_str().into(),
        })),
    }
}

fn tung_to_axum_msg(msg: TungMessage) -> AxumMessage {
    match msg {
        TungMessage::Text(t) => AxumMessage::Text(t.as_str().into()),
        TungMessage::Binary(b) => AxumMessage::Binary(b),
        TungMessage::Ping(b) => AxumMessage::Ping(b),
        TungMessage::Pong(b) => AxumMessage::Pong(b),
        TungMessage::Close(frame) => AxumMessage::Close(frame.map(|f| AxumCloseFrame {
            code: f.code.into(),
            reason: f.reason.as_str().into(),
        })),
        TungMessage::Frame(_) => AxumMessage::Binary(axum::body::Bytes::new()),
    }
}

fn extract_usage_tokens(text: &str) -> (u64, u64) {
    if !text.contains("\"usage\"") {
        return (0, 0);
    }
    let Ok(val) = serde_json::from_str::<Value>(text) else {
        return (0, 0);
    };
    let usage = val
        .pointer("/response/usage")
        .or_else(|| val.get("usage"));
    let Some(u) = usage else {
        return (0, 0);
    };
    let in_tok = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
    let out_tok = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
    (in_tok, out_tok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::LoginRateLimiter;
    use crate::router;
    use crate::store::{ChannelInput, EnvSeed, Store};
    use axum::body::Body;
    use futures_util::{SinkExt, StreamExt};
    use http_body_util::BodyExt;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;
    use tokio_tungstenite::tungstenite::handshake::server::{
        ErrorResponse, Request as ServerReq, Response as ServerResp,
    };
    use tokio_tungstenite::{accept_hdr_async, connect_async};
    use tower::util::ServiceExt;

    fn test_state_for_realtime() -> AppState {
        let seed = EnvSeed {
            gemini_keys: Vec::new(),
            gemini_api_base: "http://127.0.0.1:1".into(),
            gemini_tts_model: "gemini-3.8-flash-tts".into(),
            gemini_stt_model: "gemini-3.8-flash".into(),
            gemini_default_voice: "Aoede".into(),
            openai_keys: Vec::new(),
            openai_api_base: "http://127.0.0.1:1".into(),
            openai_tts_model: String::new(),
            openai_stt_model: "gpt-4o-mini-transcribe".into(),
            openai_default_voice: "coral".into(),
            xiaomi_mimo_keys: Vec::new(),
            xiaomi_mimo_api_base: "http://127.0.0.1:1".into(),
            xiaomi_mimo_tts_model: "mimo-v2.5-tts".into(),
            xiaomi_mimo_stt_model: "mimo-v2.6-pro".into(),
            xiaomi_mimo_default_voice: "冰糖".into(),
            routing_order: "openai".into(),
            minimax_api_key: None,
            minimax_api_base: "http://127.0.0.1:1".into(),
            minimax_stt_model: "asr-1.0".into(),
            minimax_tts_model: "speech-2.8-turbo".into(),
            minimax_default_voice: "female-shaonv".into(),
            gateway_public_url: String::new(),
            quota_file: None,
        };
        let store = Store::open_in_memory(seed).unwrap();
        AppState {
            http: reqwest::Client::new(),
            store,
            listen_port: 8091,
            bridge_key: Some("bridge-secret".into()),
            admin_password: Some("admin-secret".into()),
            admin_auth_source: "ADMIN_PASSWORD",
            started_at: Instant::now(),
            login_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
        }
    }

    #[test]
    fn upstream_ws_url_builder_variants() {
        let (default_q, default_model) = resolve_realtime_query(&[]);
        assert_eq!(default_model, "gpt-realtime-2.1-mini");
        assert_eq!(
            default_q,
            vec![("model".to_string(), "gpt-realtime-2.1-mini".to_string())]
        );

        assert_eq!(
            build_upstream_realtime_ws_url("https://api.openai.com", &default_q).unwrap(),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("https://api.openai.com/", &default_q).unwrap(),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("https://api.openai.com/v1", &default_q).unwrap(),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("https://api.openai.com/v1/", &default_q).unwrap(),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("http://127.0.0.1:8080", &default_q).unwrap(),
            "ws://127.0.0.1:8080/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("http://127.0.0.1:8080/v1/", &default_q).unwrap(),
            "ws://127.0.0.1:8080/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("https://proxy.example.com/openai/v1", &default_q)
                .unwrap(),
            "wss://proxy.example.com/openai/v1/realtime?model=gpt-realtime-2.1-mini"
        );
        assert_eq!(
            build_upstream_realtime_ws_url("https://proxy.example.com/openai", &default_q).unwrap(),
            "wss://proxy.example.com/openai/v1/realtime?model=gpt-realtime-2.1-mini"
        );

        // Preserve intent without injecting default model, and strip gateway ?key= & ?channel_id=
        let (intent_q, disp) = resolve_realtime_query(&[
            ("intent".into(), "transcription".into()),
            ("language".into(), "zh".into()),
            ("key".into(), "gw-secret".into()),
            ("channel_id".into(), "42".into()),
        ]);
        assert_eq!(disp, "intent:transcription");
        assert_eq!(
            build_upstream_realtime_ws_url("https://api.openai.com/v1", &intent_q).unwrap(),
            "wss://api.openai.com/v1/realtime?intent=transcription&language=zh"
        );
    }

    #[tokio::test]
    async fn unauthorized_request_rejected_with_401_before_upgrade() {
        let app = router(test_state_for_realtime());

        // Plain HTTP request without auth
        let resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/v1/realtime")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&body_bytes).unwrap();
        assert!(json["error"]["message"].as_str().is_some());

        // Valid auth when no OpenAI channels are configured -> HTTP 503 OpenAI JSON error
        let no_ch_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let no_ch_addr = no_ch_listener.local_addr().unwrap();
        let no_ch_app = app.clone();
        let no_ch_srv = tokio::spawn(async move {
            axum::serve(no_ch_listener, no_ch_app).await.unwrap();
        });
        let mut req_503 = format!("ws://{no_ch_addr}/v1/realtime")
            .into_client_request()
            .unwrap();
        req_503.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer bridge-secret"),
        );
        let err_503 = connect_async(req_503).await.unwrap_err();
        let TungError::Http(resp_503) = err_503 else {
            panic!("expected HTTP 503 error, got {err_503:?}");
        };
        assert_eq!(resp_503.status(), StatusCode::SERVICE_UNAVAILABLE);
        let json_503: Value =
            serde_json::from_slice(resp_503.body().as_deref().unwrap()).unwrap();
        assert!(json_503["error"]["message"].as_str().is_some());
        no_ch_srv.abort();

        // WebSocket upgrade headers with wrong Sec-WebSocket-Protocol key
        let resp_ws = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/v1/realtime")
                    .header(header::CONNECTION, "Upgrade")
                    .header(header::UPGRADE, "websocket")
                    .header(header::SEC_WEBSOCKET_VERSION, "13")
                    .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                    .header(
                        header::SEC_WEBSOCKET_PROTOCOL,
                        "realtime, openai-insecure-api-key.wrong-key",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_ws.status(), StatusCode::UNAUTHORIZED);
    }

    #[allow(clippy::result_large_err)]
    #[tokio::test]
    async fn end_to_end_realtime_ws_proxy_round_trip_and_failover() {
        // Channel 1 (priority 0): mock server that rejects handshake with HTTP 503 to verify failover.
        let fail_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fail_addr = fail_listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((stream, _)) = fail_listener.accept().await {
                let _ = accept_hdr_async(stream, |_req: &ServerReq, _resp: ServerResp| {
                    let err_resp = axum::http::Response::builder()
                        .status(StatusCode::SERVICE_UNAVAILABLE)
                        .body(Some("upstream overloaded".to_string()))
                        .unwrap();
                    Err(ErrorResponse::from(err_resp))
                })
                .await;
            }
        });

        // Channel 2 (priority 1): healthy mock OpenAI Realtime WS server.
        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();

        let captured_auth: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let captured_uri: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let captured_beta: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let closed_cleanly: Arc<StdMutex<bool>> = Arc::new(StdMutex::new(false));

        let auth_clone = captured_auth.clone();
        let uri_clone = captured_uri.clone();
        let beta_clone = captured_beta.clone();
        let closed_clone = closed_cleanly.clone();

        let server_task = tokio::spawn(async move {
            let (stream, _) = mock_listener.accept().await.unwrap();
            let ws = accept_hdr_async(stream, |req: &ServerReq, resp: ServerResp| {
                *uri_clone.lock().unwrap() = Some(req.uri().to_string());
                *auth_clone.lock().unwrap() = req
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToString::to_string);
                *beta_clone.lock().unwrap() = req
                    .headers()
                    .get("openai-beta")
                    .and_then(|v| v.to_str().ok())
                    .map(ToString::to_string);
                Ok(resp)
            })
            .await
            .unwrap();

            let (mut tx, mut rx) = ws.split();
            // Send initial session.created event
            tx.send(TungMessage::Text(
                r#"{"type":"session.created","session":{"model":"gpt-realtime-2.1-mini"}}"#
                    .into(),
            ))
            .await
            .unwrap();

            while let Some(msg) = rx.next().await {
                match msg {
                    Ok(TungMessage::Text(txt)) => {
                        let echo = format!(
                            r#"{{"type":"response.done","echo":{},"response":{{"usage":{{"input_tokens":11,"output_tokens":7}}}}}}"#,
                            txt.as_str()
                        );
                        tx.send(TungMessage::Text(echo.into())).await.unwrap();
                    }
                    Ok(TungMessage::Close(_)) => {
                        *closed_clone.lock().unwrap() = true;
                        let _ = tx.send(TungMessage::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        // Boot real gateway router on ephemeral port
        let state = test_state_for_realtime();
        state
            .store
            .create_channel(ChannelInput {
                name: "oai-primary-down".into(),
                protocol: "openai".into(),
                api_key: "sk-down-key".into(),
                api_base: format!("http://{fail_addr}"),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(ChannelInput {
                name: "oai-backup-ok".into(),
                protocol: "openai".into(),
                api_key: "sk-real-channel-key".into(),
                api_base: format!("http://{mock_addr}/v1"),
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        let gw_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let gw_state = state.clone();
        let gw_task = tokio::spawn(async move {
            axum::serve(gw_listener, router(gw_state)).await.unwrap();
        });

        // Connect using Sec-WebSocket-Protocol fallback auth (without Authorization header)
        let client_url = format!("ws://{gw_addr}/v1/realtime?model=gpt-realtime-2.1-mini");
        let mut client_req = client_url.into_client_request().unwrap();
        client_req.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            HeaderValue::from_static("realtime, openai-insecure-api-key.bridge-secret"),
        );

        let (client_ws, _resp) = connect_async(client_req).await.unwrap();
        let (mut c_tx, mut c_rx) = client_ws.split();

        // Receive session.created from mock upstream
        let first = c_rx.next().await.unwrap().unwrap();
        let TungMessage::Text(first_txt) = first else {
            panic!("expected text frame, got {first:?}");
        };
        assert!(first_txt.contains("session.created"));

        // Send a client JSON event and verify round-trip
        c_tx.send(TungMessage::Text(
            r#"{"type":"response.create"}"#.into(),
        ))
        .await
        .unwrap();

        let second = c_rx.next().await.unwrap().unwrap();
        let TungMessage::Text(second_txt) = second else {
            panic!("expected text frame, got {second:?}");
        };
        let parsed: Value = serde_json::from_str(second_txt.as_str()).unwrap();
        assert_eq!(parsed["type"], "response.done");
        assert_eq!(parsed["echo"]["type"], "response.create");

        // Close cleanly and verify propagation
        c_tx.send(TungMessage::Close(None)).await.unwrap();
        let _ = server_task.await;

        assert_eq!(
            captured_auth.lock().unwrap().as_deref(),
            Some("Bearer sk-real-channel-key")
        );
        assert_eq!(
            captured_uri.lock().unwrap().as_deref(),
            Some("/v1/realtime?model=gpt-realtime-2.1-mini")
        );
        // OpenAI-Beta was NOT sent by client, so it must NOT be forwarded
        assert_eq!(captured_beta.lock().unwrap().as_deref(), None);
        assert!(*closed_cleanly.lock().unwrap());

        // Give proxy task a tick to flush request log & usage
        tokio::time::sleep(Duration::from_millis(50)).await;
        let channels = state.store.list_channels_with_usage();
        let backup = channels
            .iter()
            .find(|c| c.name == "oai-backup-ok")
            .unwrap();
        assert_eq!(backup.input_tokens, 11);
        assert_eq!(backup.output_tokens, 7);

        gw_task.abort();
    }

    #[allow(clippy::result_large_err)]
    #[tokio::test]
    async fn admin_realtime_ws_requires_auth_and_supports_channel_pinning() {
        let state = test_state_for_realtime();
        let admin_app = crate::admin::admin_router(state.clone(), None);

        // Unauthenticated GET /api/admin/test/realtime -> 401
        let unauth_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/admin/test/realtime")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // Prepare 2 active OpenAI channels; channel 2 will be pinned explicitly via ?channel_id=.
        let ch1 = state
            .store
            .create_channel(ChannelInput {
                name: "oai-first".into(),
                protocol: "openai".into(),
                api_key: "sk-first".into(),
                api_base: "http://127.0.0.1:1".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = mock_listener.local_addr().unwrap();
        let captured_uri: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let captured_auth: Arc<StdMutex<Option<String>>> = Arc::new(StdMutex::new(None));
        let uri_clone = captured_uri.clone();
        let auth_clone = captured_auth.clone();

        let server_task = tokio::spawn(async move {
            let (stream, _) = mock_listener.accept().await.unwrap();
            let ws = accept_hdr_async(stream, |req: &ServerReq, resp: ServerResp| {
                *uri_clone.lock().unwrap() = Some(req.uri().to_string());
                *auth_clone.lock().unwrap() = req
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(ToString::to_string);
                Ok(resp)
            })
            .await
            .unwrap();
            let (mut tx, mut rx) = ws.split();
            tx.send(TungMessage::Text(r#"{"type":"session.created"}"#.into()))
                .await
                .unwrap();
            while let Some(msg) = rx.next().await {
                match msg {
                    Ok(TungMessage::Text(txt)) => {
                        let echo = format!(r#"{{"type":"response.done","echo":{}}}"#, txt.as_str());
                        tx.send(TungMessage::Text(echo.into())).await.unwrap();
                    }
                    Ok(TungMessage::Close(_)) => {
                        let _ = tx.send(TungMessage::Close(None)).await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        let ch2 = state
            .store
            .create_channel(ChannelInput {
                name: "oai-second".into(),
                protocol: "openai".into(),
                api_key: "sk-second".into(),
                api_base: format!("http://{mock_addr}/v1"),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        assert_ne!(ch1.id, ch2.id);

        // Authenticate against /api/admin/auth/login to obtain session cookie
        let login_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"password":"admin-secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login_resp.status(), StatusCode::OK);
        let cookie_pair = login_resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        // Serve admin_router and connect via WS with the session cookie and ?channel_id=<ch2.id>
        let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_addr = admin_listener.local_addr().unwrap();
        let admin_srv = tokio::spawn(async move {
            axum::serve(admin_listener, admin_app).await.unwrap();
        });

        let client_url = format!(
            "ws://{admin_addr}/api/admin/test/realtime?model=gpt-realtime-2.1-mini&channel_id={}",
            ch2.id
        );
        let mut req = client_url.into_client_request().unwrap();
        req.headers_mut()
            .insert(header::COOKIE, HeaderValue::from_str(&cookie_pair).unwrap());

        let (client_ws, _) = connect_async(req).await.unwrap();
        let (mut c_tx, mut c_rx) = client_ws.split();
        let first = c_rx.next().await.unwrap().unwrap();
        assert!(matches!(first, TungMessage::Text(t) if t.contains("session.created")));
        c_tx.send(TungMessage::Text(r#"{"type":"ping"}"#.into()))
            .await
            .unwrap();
        let second = c_rx.next().await.unwrap().unwrap();
        assert!(matches!(second, TungMessage::Text(t) if t.contains("response.done")));
        c_tx.send(TungMessage::Close(None)).await.unwrap();
        let _ = server_task.await;

        assert_eq!(
            captured_auth.lock().unwrap().as_deref(),
            Some("Bearer sk-second")
        );
        // channel_id must be stripped before reaching upstream
        assert_eq!(
            captured_uri.lock().unwrap().as_deref(),
            Some("/v1/realtime?model=gpt-realtime-2.1-mini")
        );

        tokio::time::sleep(Duration::from_millis(50)).await;
        let (total, items) = state
            .store
            .query_logs(&crate::store::LogQuery {
                limit: 5,
                kind: Some("realtime".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status_code, 101);
        assert_eq!(items[0].provider, "openai:oai-second");

        admin_srv.abort();
    }

    async fn live_gateway(protocol: &str, path: &str, query: &str) -> UpstreamWsStream {
        let state = test_state_for_realtime();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}{path}", listener.local_addr().unwrap());
        let app = router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for (key, status) in [("wrong", 401), ("bridge-secret", 503)] {
            let mut request = url.as_str().into_client_request().unwrap();
            if protocol == "dashscope" {
                request.headers_mut().insert(
                    header::AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {key}")).unwrap(),
                );
            } else {
                request
                    .headers_mut()
                    .insert("x-goog-api-key", HeaderValue::from_str(key).unwrap());
            }
            let err = connect_async(request).await.unwrap_err();
            assert!(
                matches!(err,TungError::Http(ref r) if r.status()==status),
                "{err:?}"
            );
        }
        let mock = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = mock.local_addr().unwrap();
        for name in ["reject", "backup"] {
            state
                .store
                .create_channel(ChannelInput {
                    name: name.into(),
                    protocol: protocol.into(),
                    api_key: "channel-secret".into(),
                    api_base: format!("http://{addr}/{name}/"),
                    enabled: true,
                    ..Default::default()
                })
                .unwrap();
        }
        let dash = protocol == "dashscope";
        let expected = if dash && query.is_empty() {
            "lang=zh&model=qwen3-asr-flash-realtime".to_string()
        } else {
            format!("lang=zh{query}")
        };
        let path = path.to_owned();
        let server = tokio::spawn(async move {
            let (first, _) = mock.accept().await.unwrap();
            #[allow(clippy::result_large_err)]
            let _ = accept_hdr_async(first, |req: &ServerReq, _: ServerResp| {
                assert_eq!(req.uri().path(), format!("/reject{path}"));
                Err(axum::http::Response::builder()
                    .status(StatusCode::SERVICE_UNAVAILABLE)
                    .body(None)
                    .unwrap())
            })
            .await;
            let (stream, _) = mock.accept().await.unwrap();
            #[allow(clippy::result_large_err)]
            let mut ws = accept_hdr_async(stream, |req: &ServerReq, resp: ServerResp| {
                assert_eq!(req.uri().path(), format!("/backup{path}"));
                assert_eq!(req.uri().query(), Some(expected.as_str()));
                if dash {
                    assert_eq!(
                        req.headers()[header::AUTHORIZATION],
                        "Bearer channel-secret"
                    );
                    assert_eq!(req.headers()["openai-beta"], "realtime=v1");
                    assert!(!req.headers().contains_key("x-goog-api-key"));
                } else {
                    assert_eq!(req.headers()["x-goog-api-key"], "channel-secret");
                    assert!(!req.headers().contains_key(header::AUTHORIZATION));
                }
                Ok(resp)
            })
            .await
            .unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_close() {
                    break;
                }
                ws.send(msg).await.unwrap();
            }
        });
        let mut request = format!("{url}?lang=zh{query}&key=bridge-secret")
            .into_client_request()
            .unwrap();
        if dash {
            request.headers_mut().insert(
                header::AUTHORIZATION,
                HeaderValue::from_static("Bearer bridge-secret"),
            );
        } else {
            request
                .headers_mut()
                .insert("x-goog-api-key", HeaderValue::from_static("bridge-secret"));
        }
        let (ws, _) = connect_async(request).await.unwrap();
        assert!(!server.is_finished());
        ws
    }

    async fn check_live_frames(mut ws: UpstreamWsStream, frames: &[&str]) {
        for frame in frames
            .iter()
            .map(|s| TungMessage::text(*s))
            .chain([TungMessage::binary(vec![0, 255, 1])])
        {
            ws.send(frame.clone()).await.unwrap();
            assert_eq!(ws.next().await.unwrap().unwrap(), frame);
        }
        ws.close(None).await.unwrap();
    }

    #[tokio::test]
    async fn gemini_live_auth_failover_and_frames() {
        let ws = live_gateway(
            "gemini",
            "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent",
            "",
        )
        .await;
        check_live_frames(
            ws,
            &[
                r#"{"setup":{"model":"models/gemini-3.5-transcribe-live"}}"#,
                r#"{"realtimeInput":{"audio":{"data":"AQI=","mimeType":"audio/pcm;rate=16000"}}}"#,
                r#"{"realtimeInput":{"audioStreamEnd":true}}"#,
                r#"{"serverContent":{"interimInputTranscription":{"text":"he"}}}"#,
                r#"{"serverContent":{"inputTranscription":{"text":"hello"},"turnComplete":true}}"#,
            ],
        )
        .await;
    }

    #[test]
    fn gemini_live_url_preserves_relay_configuration() {
        for base in [
            "https://generativelanguage.googleapis.com/",
            "wss://generativelanguage.googleapis.com",
        ] {
            assert_eq!(
                build_ws_url(ProtocolKind::Gemini, base, &[]).unwrap(),
                format!("wss://generativelanguage.googleapis.com{GEMINI_LIVE_PATH}")
            );
        }
        assert_eq!(
            build_ws_url(
                ProtocolKind::Gemini,
                "https://relay.example/prefix/?key=old&tenant=1",
                &[("lang".into(), "zh".into())]
            )
            .unwrap(),
            format!("wss://relay.example/prefix{GEMINI_LIVE_PATH}?tenant=1&lang=zh")
        );
    }

    #[tokio::test]
    async fn gemini_live_all_channels_fail_before_upgrade() {
        let state = test_state_for_realtime();
        state
            .store
            .create_channel(ChannelInput {
                name: "invalid-base".into(),
                protocol: "gemini".into(),
                api_key: "channel-secret".into(),
                api_base: "invalid".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await.unwrap() });
        let err = connect_async(format!("ws://{addr}{GEMINI_LIVE_PATH}?key=bridge-secret"))
            .await
            .unwrap_err();
        let TungError::Http(resp) = err else {
            panic!("{err}")
        };
        assert_eq!(resp.status(), 502);
        let json: Value = serde_json::from_slice(resp.body().as_ref().unwrap()).unwrap();
        assert!(json["error"]["message"].is_string());
    }

    #[tokio::test]
    async fn dashscope_auth_failover_and_frames() {
        for query in ["", "&model=qwen3-asr-flash-realtime", "&model=custom"] {
            let ws = live_gateway("dashscope", "/api-ws/v1/realtime", query).await;
            check_live_frames(ws,&[
            r#"{"type":"session.update","session":{"modalities":["text"]}}"#,
            r#"{"type":"input_audio_buffer.append","audio":"AQI="}"#,
            r#"{"type":"conversation.item.input_audio_transcription.text","text":"hello","stash":" there"}"#,
            r#"{"type":"session.finish"}"#,
            r#"{"type":"session.finished"}"#,
        ]).await;
        }
    }

    #[test]
    fn dashscope_channel_is_realtime_only() {
        let state = test_state_for_realtime();
        let store = &state.store;
        let cfg = store.runtime_config();
        let view = store
            .create_channel(ChannelInput {
                name: "bailian".into(),
                protocol: "dashscope".into(),
                api_key: "secret".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let ch = store.get_channel_secret(view.id).unwrap();
        assert_eq!(ch.capabilities, "realtime");
        assert_eq!(effective_base(&ch, &cfg), "https://dashscope.aliyuncs.com");
        store
            .update_channel(
                view.id,
                crate::store::ChannelPatch {
                    capabilities: Some("tts,stt".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        for cap in ["tts", "stt"] {
            assert!(store
                .eligible_channels(ch.protocol, cap, 0.0, "2026-12")
                .is_empty());
        }
        assert_eq!(store.runtime_config().routing_order, cfg.routing_order);
        assert!(!cfg.routing_order.iter().any(|p| p == "dashscope"));
        assert!(crate::store::validate_routing_order(&["dashscope".into()]).is_err());
        let model = crate::build_gateway_models_catalog(store)
            .into_iter()
            .find(|m| m["id"] == "qwen3-asr-flash-realtime")
            .unwrap();
        assert_eq!(model["capabilities"], serde_json::json!(["realtime"]));
    }
}
