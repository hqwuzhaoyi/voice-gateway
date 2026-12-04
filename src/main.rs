//! voice-gateway — OpenAI-compatible `/v1/audio/transcriptions` and `/v1/audio/speech`
//! endpoints backed by Gemini (multi-key credit-capped pool) with automatic fallback
//! to MiniMax (`asr-1.0` / `speech-2.8-turbo`), plus a dedicated LAN/Tailscale SQLite-backed
//! admin dashboard server (`:8092`).

mod admin;
mod gemini;
mod openai_upstream;
mod quota;
mod store;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::sync::{watch, Mutex};

use crate::admin::{admin_router, LoginRateLimiter};
use crate::gemini::GeminiError;
use crate::quota::{parse_gemini_keys, utc_year_month};
use crate::store::{EnvSeed, NewRequestLog, RuntimeConfig, Store};

/// Max upload accepted from clients (OpenAI caps transcriptions at 25 MB).
pub(crate) const MAX_BODY_BYTES: usize = 26 * 1024 * 1024;
const PROVIDER_HEADER: &str = "x-voice-provider";

#[derive(Clone)]
pub(crate) struct AppState {
    pub http: reqwest::Client,
    pub store: Store,
    /// Optional inbound bearer; when set, `:8091` clients must present it.
    pub bridge_key: Option<String>,
    /// Passphrase required to sign in to `:8092` admin UI (`ADMIN_PASSWORD`, fallback `GATEWAY_API_KEY`).
    pub admin_password: Option<String>,
    pub admin_auth_source: &'static str,
    pub started_at: Instant,
    pub login_limiter: Arc<Mutex<LoginRateLimiter>>,
}

#[derive(Debug)]
pub(crate) struct AudioUpload {
    pub filename: String,
    pub content_type: Option<String>,
    pub data: Bytes,
    pub model: Option<String>,
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub response_format: Option<String>,
    pub force_provider: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct TtsRequest {
    #[serde(default)]
    pub model: Option<String>,
    pub input: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub speed: Option<f64>,
    #[serde(default)]
    pub response_format: Option<String>,
}

pub(crate) struct TtsOutcome {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub provider: String,
    pub resolved_model: String,
    pub latency_ms: u64,
    pub cost_usd: f64,
    pub fallback_used: bool,
}

pub(crate) struct SttOutcome {
    pub body: Value,
    pub text: String,
    pub provider: String,
    pub resolved_model: String,
    pub latency_ms: u64,
    pub cost_usd: f64,
    pub fallback_used: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let minimax_key = env_non_empty("MINIMAX_API_KEY");
    let upstream_base = std::env::var("MINIMAX_API_BASE")
        .unwrap_or_else(|_| "https://api.minimaxi.com".to_string())
        .trim_end_matches('/')
        .to_string();
    let upstream_model = std::env::var("MINIMAX_MODEL").unwrap_or_else(|_| "asr-1.0".to_string());
    let tts_model =
        std::env::var("MINIMAX_TTS_MODEL").unwrap_or_else(|_| "speech-2.8-turbo".to_string());
    let default_voice =
        std::env::var("MINIMAX_VOICE").unwrap_or_else(|_| "female-shaonv".to_string());

    let gemini_keys_raw = std::env::var("GEMINI_KEYS").unwrap_or_default();
    let gemini_keys = parse_gemini_keys(&gemini_keys_raw)?;

    let gemini_base = std::env::var("GEMINI_API_BASE")
        .unwrap_or_else(|_| "https://generativelanguage.googleapis.com".to_string())
        .trim_end_matches('/')
        .to_string();
    let gemini_tts_model =
        std::env::var("GEMINI_TTS_MODEL").unwrap_or_else(|_| "gemini-3.8-flash-tts".to_string());
    let gemini_stt_model =
        std::env::var("GEMINI_STT_MODEL").unwrap_or_else(|_| "gemini-3.8-flash".to_string());
    let gemini_default_voice =
        std::env::var("GEMINI_TTS_VOICE").unwrap_or_else(|_| "Aoede".to_string());

    let openai_keys_raw = std::env::var("OPENAI_KEYS").unwrap_or_default();
    let mut openai_keys = parse_gemini_keys(&openai_keys_raw)?;
    if openai_keys.is_empty() {
        if let Some(single_key) = env_non_empty("OPENAI_API_KEY") {
            openai_keys.push(crate::quota::GeminiKeyConfig {
                name: "default".to_string(),
                api_key: single_key,
                monthly_limit_usd: 20.0,
            });
        }
    }
    let openai_base = std::env::var("OPENAI_API_BASE")
        .unwrap_or_else(|_| "https://api.openai.com/v1".to_string())
        .trim_end_matches('/')
        .to_string();
    let openai_tts_model =
        std::env::var("OPENAI_TTS_MODEL").unwrap_or_else(|_| "gpt-4o-mini-tts".to_string());
    let openai_stt_model =
        std::env::var("OPENAI_STT_MODEL").unwrap_or_else(|_| "gpt-4o-mini-transcribe".to_string());
    let openai_default_voice =
        std::env::var("OPENAI_TTS_VOICE").unwrap_or_else(|_| "coral".to_string());
    let routing_order =
        std::env::var("ROUTING_ORDER").unwrap_or_else(|_| "gemini,minimax,openai".to_string());

    let quota_file = env_non_empty("GEMINI_QUOTA_FILE").map(PathBuf::from);
    let db_path = PathBuf::from(
        env_non_empty("GATEWAY_DB_PATH").unwrap_or_else(|| "/data/gateway.db".to_string()),
    );

    let seed = EnvSeed {
        gemini_keys,
        gemini_api_base: gemini_base,
        gemini_tts_model,
        gemini_stt_model,
        gemini_default_voice,
        openai_keys,
        openai_api_base: openai_base,
        openai_tts_model,
        openai_stt_model,
        openai_default_voice,
        routing_order,
        minimax_api_key: minimax_key,
        minimax_api_base: upstream_base,
        minimax_stt_model: upstream_model,
        minimax_tts_model: tts_model,
        minimax_default_voice: default_voice,
        quota_file,
    };

    let store = Store::open_and_bootstrap(&db_path, seed)?;
    let cfg = store.runtime_config();
    if cfg.minimax_api_key.is_none()
        && !store.has_enabled_keys()
        && !store.has_enabled_openai_keys()
        && store.key_summaries().is_empty()
    {
        tracing::warn!(
            db = %db_path.display(),
            "no Gemini, OpenAI, or MiniMax keys configured yet; add keys via :8092 admin console"
        );
    } else {
        let summary: Vec<String> = store
            .key_summaries()
            .into_iter()
            .map(|(n, limit)| format!("{n} (${limit:.2}/mo)"))
            .collect();
        let openai_summary: Vec<String> = store
            .openai_key_summaries()
            .into_iter()
            .map(|(n, limit)| format!("{n} (${limit:.2}/mo)"))
            .collect();
        tracing::info!(
            db = %db_path.display(),
            gemini_keys = %summary.join(", "),
            openai_keys = %openai_summary.join(", "),
            routing_order = %cfg.routing_order.join(" -> "),
            tts_model = %cfg.gemini_tts_model,
            stt_model = %cfg.gemini_stt_model,
            openai_tts_model = %cfg.openai_tts_model,
            openai_stt_model = %cfg.openai_stt_model,
            "SQLite runtime store ready"
        );
    }

    let bridge_key = env_non_empty("GATEWAY_API_KEY");
    let explicit_admin_pass = env_non_empty("ADMIN_PASSWORD");
    let (admin_password, admin_auth_source) = match (&explicit_admin_pass, &bridge_key) {
        (Some(p), _) => (Some(p.clone()), "ADMIN_PASSWORD"),
        (None, Some(k)) => (Some(k.clone()), "GATEWAY_API_KEY"),
        (None, None) => (None, "none"),
    };

    let listen: SocketAddr = std::env::var("LISTEN_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8090".to_string())
        .parse()?;

    let admin_listen_raw = env_non_empty("ADMIN_LISTEN_ADDR");
    let admin_listen: Option<SocketAddr> = match admin_listen_raw.as_deref() {
        Some("disabled") | Some("none") => None,
        Some(addr) => Some(addr.parse()?),
        None => Some("0.0.0.0:8092".parse()?),
    };

    let static_dir = env_non_empty("ADMIN_STATIC_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let p = PathBuf::from("/usr/local/share/voice-gateway/web");
            if p.is_dir() {
                Some(p)
            } else {
                None
            }
        });

    let state = AppState {
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()?,
        store,
        bridge_key,
        admin_password,
        admin_auth_source,
        started_at: Instant::now(),
        login_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
    };

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    let api_app = router(state.clone());
    tracing::info!(%listen, "gateway listening");
    let api_listener = tokio::net::TcpListener::bind(listen).await?;

    if let Some(admin_addr) = admin_listen {
        let admin_app = admin_router(state, static_dir.clone());
        let admin_listener = tokio::net::TcpListener::bind(admin_addr).await?;
        tracing::info!(%admin_addr, static_dir = ?static_dir, auth_source = admin_auth_source, "admin server listening");

        let mut rx1 = shutdown_rx.clone();
        let mut rx2 = shutdown_rx;
        let srv1 = axum::serve(api_listener, api_app).with_graceful_shutdown(async move {
            let _ = rx1.wait_for(|v| *v).await;
        });
        let srv2 = axum::serve(admin_listener, admin_app).with_graceful_shutdown(async move {
            let _ = rx2.wait_for(|v| *v).await;
        });
        tokio::try_join!(srv1, srv2)?;
    } else {
        axum::serve(api_listener, api_app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.wait_for(|v| *v).await;
            })
            .await?;
    }

    Ok(())
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/audio/transcriptions", post(transcribe))
        .route("/v1/audio/translations", post(transcribe))
        .route("/v1/audio/speech", post(speech))
        .route("/v1/models", get(list_models))
        .route("/v1/quota", get(quota_status))
        .route("/healthz", get(health))
        .route("/", get(index))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    tracing::info!("shutting down");
}

async fn health() -> &'static str {
    "ok"
}

async fn index(State(state): State<AppState>) -> Json<Value> {
    let cfg = state.store.runtime_config();
    Json(json!({
        "service": "voice-gateway",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": [
            "/v1/audio/transcriptions",
            "/v1/audio/translations",
            "/v1/audio/speech",
            "/v1/models",
            "/v1/quota"
        ],
        "routing_order": cfg.routing_order,
        "gemini_tts_model": cfg.gemini_tts_model,
        "gemini_stt_model": cfg.gemini_stt_model,
        "openai_tts_model": cfg.openai_tts_model,
        "openai_stt_model": cfg.openai_stt_model,
        "openai_pool_configured": state.store.has_enabled_openai_keys(),
        "minimax_fallback_configured": cfg.minimax_api_key.is_some(),
    }))
}

async fn list_models(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_inbound_auth(&state, &headers) {
        return resp;
    }
    let cfg = state.store.runtime_config();
    let mut entries: Vec<(&str, &str)> = vec![
        ("tts-1", "voice-gateway"),
        ("tts-1-hd", "openai"),
        ("whisper-1", "voice-gateway"),
        ("gpt-4o-mini-tts", "openai"),
        ("gpt-4o-mini-transcribe", "openai"),
        ("gpt-4o-transcribe", "openai"),
        (&cfg.gemini_tts_model, "google"),
        (&cfg.gemini_stt_model, "google"),
        (&cfg.openai_tts_model, "openai"),
        (&cfg.openai_stt_model, "openai"),
        (&cfg.minimax_tts_model, "minimax"),
        (&cfg.minimax_stt_model, "minimax"),
    ];
    let mut seen = std::collections::HashSet::new();
    let mut data = Vec::new();
    for (id, owned_by) in entries.drain(..) {
        if id.trim().is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        data.push(json!({
            "id": id,
            "object": "model",
            "created": 0,
            "owned_by": owned_by,
        }));
    }
    (StatusCode::OK, Json(json!({ "object": "list", "data": data }))).into_response()
}

async fn quota_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_inbound_auth(&state, &headers) {
        return resp;
    }
    (StatusCode::OK, Json(state.store.quota_snapshot())).into_response()
}

/// Extract `file` plus optional OpenAI multipart fields (`model`, `language`,
/// `prompt`, `response_format`).
#[allow(clippy::result_large_err)]
pub(crate) async fn read_upload(mut multipart: Multipart) -> Result<AudioUpload, Response> {
    let mut file: Option<(String, Option<String>, Bytes)> = None;
    let mut model = None;
    let mut language = None;
    let mut prompt = None;
    let mut response_format = None;
    let mut force_provider = None;

    while let Some(field) = multipart.next_field().await.map_err(|e| {
        openai_error(
            StatusCode::BAD_REQUEST,
            format!("invalid multipart body: {e}"),
        )
    })? {
        match field.name() {
            Some("file") => {
                let filename = field.file_name().unwrap_or("audio").to_string();
                let content_type = field.content_type().map(str::to_string);
                let data = field.bytes().await.map_err(|e| {
                    openai_error(StatusCode::BAD_REQUEST, format!("failed to read file: {e}"))
                })?;
                if data.is_empty() {
                    return Err(openai_error(StatusCode::BAD_REQUEST, "file part is empty"));
                }
                file = Some((filename, content_type, data));
            }
            Some("model") => model = read_optional_field(field).await,
            Some("language") => language = read_optional_field(field).await,
            Some("prompt") => prompt = read_optional_field(field).await,
            Some("response_format") => response_format = read_optional_field(field).await,
            Some("force_provider") => force_provider = read_optional_field(field).await,
            _ => {}
        }
    }

    let Some((filename, content_type, data)) = file else {
        return Err(openai_error(
            StatusCode::BAD_REQUEST,
            "multipart field 'file' is required (as OpenAI's /v1/audio/transcriptions)",
        ));
    };

    Ok(AudioUpload {
        filename,
        content_type,
        data,
        model,
        language,
        prompt,
        response_format,
        force_provider,
    })
}

async fn read_optional_field(field: axum::extract::multipart::Field<'_>) -> Option<String> {
    field
        .text()
        .await
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn is_forced_minimax_model(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = m.to_ascii_lowercase();
    lower.starts_with("speech-") || lower.starts_with("asr-") || lower.starts_with("minimax")
}

fn is_explicit_openai_model(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = m.to_ascii_lowercase();
    lower.starts_with("openai/")
        || lower == "tts-1-hd"
        || (lower.starts_with("gpt-4o") && (lower.contains("tts") || lower.contains("transcribe")))
}

fn is_explicit_gemini_model(model: Option<&str>) -> bool {
    model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|m| m.to_ascii_lowercase().starts_with("gemini-"))
}

fn select_gemini_model(requested: Option<&str>, default_model: &str) -> String {
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) if m.to_ascii_lowercase().starts_with("gemini-") => m.to_string(),
        _ => default_model.to_string(),
    }
}

fn select_openai_model(requested: Option<&str>, default_model: &str) -> String {
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) if is_explicit_openai_model(Some(m)) => {
            m.strip_prefix("openai/")
                .or_else(|| m.strip_prefix("OPENAI/"))
                .unwrap_or(m)
                .trim()
                .to_string()
        }
        _ => default_model.to_string(),
    }
}

fn resolve_provider_order(
    requested_model: Option<&str>,
    routing_order: &[String],
    force_provider: Option<&str>,
    fallback_enabled: bool,
) -> Vec<String> {
    if let Some(p) = force_provider.map(str::trim).filter(|s| !s.is_empty()) {
        return vec![p.to_ascii_lowercase()];
    }
    if is_forced_minimax_model(requested_model) {
        return vec!["minimax".to_string()];
    }
    if is_explicit_openai_model(requested_model) {
        return vec!["openai".to_string()];
    }
    if is_explicit_gemini_model(requested_model) {
        if !fallback_enabled {
            return vec!["gemini".to_string()];
        }
        let mut order = vec!["gemini".to_string()];
        for p in routing_order {
            if p != "gemini" && !order.contains(p) {
                order.push(p.clone());
            }
        }
        return order;
    }
    if fallback_enabled {
        routing_order.to_vec()
    } else {
        routing_order.first().cloned().into_iter().collect()
    }
}

struct ProviderRunCtx {
    started: Instant,
    trace: Vec<Value>,
    rate_limited: bool,
    all_exhausted: bool,
    any_key_attempted: bool,
    last_err: Option<String>,
    last_status: Option<StatusCode>,
}

impl ProviderRunCtx {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            trace: Vec::new(),
            rate_limited: false,
            all_exhausted: false,
            any_key_attempted: false,
            last_err: None,
            last_status: None,
        }
    }
}

fn with_provider_header(mut resp: Response, provider: &str) -> Response {
    if let Ok(val) = HeaderValue::from_str(provider) {
        resp.headers_mut()
            .insert(HeaderName::from_static(PROVIDER_HEADER), val);
    }
    resp
}

fn trace_step(
    step: &str,
    provider: &str,
    key: Option<&str>,
    status: &str,
    detail: &str,
    ms: u64,
) -> Value {
    json!({
        "step": step,
        "provider": provider,
        "key": key,
        "status": status,
        "detail": detail,
        "ms": ms,
    })
}

async fn transcribe(
    State(state): State<AppState>,
    headers: HeaderMap,
    multipart: Multipart,
) -> Response {
    if let Err(resp) = check_inbound_auth(&state, &headers) {
        return resp;
    }

    let upload = match read_upload(multipart).await {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let verbose = wants_verbose(&headers, upload.response_format.as_deref());
    match execute_stt(&state, upload, verbose, None).await {
        Ok(outcome) => with_provider_header(
            (StatusCode::OK, Json(outcome.body)).into_response(),
            &outcome.provider,
        ),
        Err((status, msg)) => openai_error(status, msg),
    }
}

pub(crate) async fn execute_stt(
    state: &AppState,
    upload: AudioUpload,
    verbose: bool,
    force_provider: Option<&str>,
) -> Result<SttOutcome, (StatusCode, String)> {
    let cfg = state.store.runtime_config();
    let requested_model = upload.model.clone();
    let providers = resolve_provider_order(
        requested_model.as_deref(),
        &cfg.routing_order,
        force_provider,
        cfg.fallback_enabled,
    );

    tracing::info!(
        filename = %upload.filename,
        content_type = upload.content_type.as_deref().unwrap_or("unknown"),
        bytes = upload.data.len(),
        model = requested_model.as_deref().unwrap_or("default"),
        chain = %providers.join("->"),
        "transcription request"
    );

    let mut ctx = ProviderRunCtx::new();
    let explicit_force = force_provider.is_some();

    for (idx, provider_kind) in providers.iter().enumerate() {
        let is_fallback = idx > 0 && !explicit_force;
        let outcome = match provider_kind.as_str() {
            "gemini" => {
                try_gemini_stt(state, &cfg, &upload, verbose, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            "openai" => {
                try_openai_stt(state, &cfg, &upload, verbose, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            "minimax" => {
                try_minimax_stt(state, &cfg, &upload, verbose, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            _ => None,
        };
        if let Some(res) = outcome {
            return res;
        }
    }

    let status = if ctx.all_exhausted
        && (!ctx.any_key_attempted || ctx.last_status != Some(StatusCode::BAD_GATEWAY))
    {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        ctx.last_status.unwrap_or(StatusCode::BAD_GATEWAY)
    };
    let msg = ctx
        .last_err
        .unwrap_or_else(|| "no configured STT provider succeeded".to_string());
    state.store.record_request(NewRequestLog {
        kind: "stt".into(),
        status_code: status.as_u16(),
        provider: "none".into(),
        key_name: None,
        requested_model,
        resolved_model: None,
        voice: None,
        format: upload.response_format.clone(),
        latency_ms: ctx.started.elapsed().as_millis() as u64,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        fallback_used: false,
        rate_limited: ctx.rate_limited,
        error_msg: Some(msg.clone()),
        trace_json: Some(json!(ctx.trace).to_string()),
    });
    Err((status, msg))
}

async fn try_gemini_stt(
    state: &AppState,
    cfg: &RuntimeConfig,
    upload: &AudioUpload,
    verbose: bool,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<SttOutcome, (StatusCode, String)>> {
    if !state.store.has_enabled_keys() {
        return None;
    }
    let model = select_gemini_model(requested_model.as_deref(), &cfg.gemini_stt_model);
    let (utc_year, current_month) = utc_year_month(SystemTime::now());
    let est = gemini::estimate_stt_cost_usd(upload.data.len(), &model, utc_year);
    let candidates = state.store.eligible_gemini_keys(est, &current_month);
    if candidates.is_empty() {
        ctx.all_exhausted = true;
        tracing::warn!("all Gemini keys reached monthly credit cap");
        ctx.trace.push(trace_step(
            "preflight",
            "gemini",
            None,
            "skipped",
            "all active keys exhausted or disabled",
            ctx.started.elapsed().as_millis() as u64,
        ));
        return None;
    }

    let mut attempt_in_provider = false;
    for key_cfg in candidates {
        attempt_in_provider = true;
        ctx.any_key_attempted = true;
        let step_start = Instant::now();
        match gemini::transcribe(
            &state.http,
            &cfg.gemini_api_base,
            &key_cfg.api_key,
            &model,
            &upload.data,
            &upload.filename,
            upload.content_type.as_deref(),
            upload.language.as_deref(),
            upload.prompt.as_deref(),
            utc_year,
        )
        .await
        {
            Ok(res) => {
                state.store.record_gemini_spend(
                    &current_month,
                    &key_cfg.name,
                    res.charge.cost_usd,
                    res.charge.input_tokens,
                    res.charge.output_tokens,
                );
                let total_ms = ctx.started.elapsed().as_millis() as u64;
                ctx.trace.push(trace_step(
                    "stt",
                    "gemini",
                    Some(&key_cfg.name),
                    "ok",
                    &format!("model={model}"),
                    step_start.elapsed().as_millis() as u64,
                ));
                let fallback_used = is_fallback || (attempt_in_provider && ctx.rate_limited);
                let provider = format!("gemini:{}", key_cfg.name);
                state.store.record_request(NewRequestLog {
                    kind: "stt".into(),
                    status_code: 200,
                    provider: provider.clone(),
                    key_name: Some(key_cfg.name.clone()),
                    requested_model: requested_model.clone(),
                    resolved_model: Some(model.clone()),
                    voice: None,
                    format: upload.response_format.clone(),
                    latency_ms: total_ms,
                    input_tokens: res.charge.input_tokens,
                    output_tokens: res.charge.output_tokens,
                    cost_usd: res.charge.cost_usd,
                    fallback_used,
                    rate_limited: ctx.rate_limited,
                    error_msg: None,
                    trace_json: Some(json!(ctx.trace).to_string()),
                });
                tracing::info!(
                    key = %key_cfg.name,
                    model = %model,
                    cost_usd = res.charge.cost_usd,
                    "transcription served by gemini"
                );
                let body = if verbose {
                    json!({
                        "task": "transcribe",
                        "language": upload.language,
                        "duration": 0.0,
                        "text": res.text,
                        "segments": [],
                    })
                } else {
                    json!({ "text": res.text })
                };
                return Some(Ok(SttOutcome {
                    body,
                    text: res.text,
                    provider,
                    resolved_model: model,
                    latency_ms: total_ms,
                    cost_usd: res.charge.cost_usd,
                    fallback_used,
                }));
            }
            Err(GeminiError::QuotaDepleted(msg)) => {
                tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini key depleted, marking exhausted");
                state.store.mark_key_exhausted(&current_month, &key_cfg.name);
                ctx.trace.push(trace_step(
                    "stt",
                    "gemini",
                    Some(&key_cfg.name),
                    "quota_depleted",
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
            }
            Err(GeminiError::TooLarge) => {
                tracing::warn!(bytes = upload.data.len(), "audio too large for Gemini inline STT");
                let msg = "audio too large for Gemini inline STT".to_string();
                ctx.trace.push(trace_step(
                    "stt",
                    "gemini",
                    Some(&key_cfg.name),
                    "too_large",
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
                ctx.last_status = Some(StatusCode::BAD_GATEWAY);
                break;
            }
            Err(GeminiError::Upstream(msg)) => {
                if msg.contains("HTTP 429") {
                    ctx.rate_limited = true;
                }
                tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini STT failed");
                ctx.trace.push(trace_step(
                    "stt",
                    "gemini",
                    Some(&key_cfg.name),
                    if msg.contains("HTTP 429") { "rate_limited" } else { "error" },
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
                ctx.last_status = Some(StatusCode::BAD_GATEWAY);
            }
        }
    }
    if attempt_in_provider && state.store.eligible_gemini_keys(est, &current_month).is_empty() {
        ctx.all_exhausted = true;
    }
    None
}

async fn try_openai_stt(
    state: &AppState,
    cfg: &RuntimeConfig,
    upload: &AudioUpload,
    verbose: bool,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<SttOutcome, (StatusCode, String)>> {
    if !state.store.has_enabled_openai_keys() {
        return None;
    }
    let model = select_openai_model(requested_model.as_deref(), &cfg.openai_stt_model);
    let (_, current_month) = utc_year_month(SystemTime::now());
    let est = openai_upstream::estimate_stt_cost_usd(upload.data.len(), &model);
    let candidates = state.store.eligible_openai_keys(est, &current_month);
    if candidates.is_empty() {
        ctx.all_exhausted = true;
        tracing::warn!("all OpenAI keys reached monthly credit cap");
        ctx.trace.push(trace_step(
            "preflight",
            "openai",
            None,
            "skipped",
            "all active keys exhausted or disabled",
            ctx.started.elapsed().as_millis() as u64,
        ));
        return None;
    }

    let mut attempt_in_provider = false;
    for key_cfg in candidates {
        attempt_in_provider = true;
        ctx.any_key_attempted = true;
        let base = if key_cfg.api_base.trim().is_empty() {
            &cfg.openai_api_base
        } else {
            &key_cfg.api_base
        };
        let step_start = Instant::now();
        match openai_upstream::transcribe(
            &state.http,
            base,
            &key_cfg.api_key,
            &model,
            &upload.data,
            &upload.filename,
            upload.content_type.as_deref(),
            upload.language.as_deref(),
            upload.prompt.as_deref(),
            verbose,
        )
        .await
        {
            Ok(res) => {
                state.store.record_openai_spend(
                    &current_month,
                    &key_cfg.name,
                    res.charge.cost_usd,
                    res.charge.input_tokens,
                    res.charge.output_tokens,
                );
                let total_ms = ctx.started.elapsed().as_millis() as u64;
                ctx.trace.push(trace_step(
                    "stt",
                    "openai",
                    Some(&key_cfg.name),
                    "ok",
                    &format!("model={model}"),
                    step_start.elapsed().as_millis() as u64,
                ));
                let fallback_used = is_fallback || (attempt_in_provider && ctx.rate_limited);
                let provider = format!("openai:{}", key_cfg.name);
                state.store.record_request(NewRequestLog {
                    kind: "stt".into(),
                    status_code: 200,
                    provider: provider.clone(),
                    key_name: Some(key_cfg.name.clone()),
                    requested_model: requested_model.clone(),
                    resolved_model: Some(model.clone()),
                    voice: None,
                    format: upload.response_format.clone(),
                    latency_ms: total_ms,
                    input_tokens: res.charge.input_tokens,
                    output_tokens: res.charge.output_tokens,
                    cost_usd: res.charge.cost_usd,
                    fallback_used,
                    rate_limited: ctx.rate_limited,
                    error_msg: None,
                    trace_json: Some(json!(ctx.trace).to_string()),
                });
                tracing::info!(
                    key = %key_cfg.name,
                    model = %model,
                    cost_usd = res.charge.cost_usd,
                    "transcription served by openai"
                );
                return Some(Ok(SttOutcome {
                    body: res.body,
                    text: res.text,
                    provider,
                    resolved_model: model,
                    latency_ms: total_ms,
                    cost_usd: res.charge.cost_usd,
                    fallback_used,
                }));
            }
            Err(openai_upstream::OpenAiError::QuotaDepleted(msg)) => {
                tracing::warn!(key = %key_cfg.name, error = %msg, "OpenAI key depleted, marking exhausted");
                state
                    .store
                    .mark_openai_key_exhausted(&current_month, &key_cfg.name);
                ctx.trace.push(trace_step(
                    "stt",
                    "openai",
                    Some(&key_cfg.name),
                    "quota_depleted",
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
            }
            Err(openai_upstream::OpenAiError::Upstream(msg)) => {
                if msg.contains("HTTP 429") {
                    ctx.rate_limited = true;
                }
                tracing::warn!(key = %key_cfg.name, error = %msg, "OpenAI STT failed");
                ctx.trace.push(trace_step(
                    "stt",
                    "openai",
                    Some(&key_cfg.name),
                    if msg.contains("HTTP 429") { "rate_limited" } else { "error" },
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
                ctx.last_status = Some(StatusCode::BAD_GATEWAY);
            }
        }
    }
    if attempt_in_provider && state.store.eligible_openai_keys(est, &current_month).is_empty() {
        ctx.all_exhausted = true;
    }
    None
}

async fn try_minimax_stt(
    state: &AppState,
    cfg: &RuntimeConfig,
    upload: &AudioUpload,
    verbose: bool,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<SttOutcome, (StatusCode, String)>> {
    let minimax_key = cfg.minimax_api_key.as_deref()?;
    let step_start = Instant::now();
    match transcribe_minimax(&state.http, cfg, minimax_key, upload, verbose).await {
        Ok(value) => {
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let total_ms = ctx.started.elapsed().as_millis() as u64;
            ctx.trace.push(trace_step(
                "stt",
                "minimax",
                None,
                "ok",
                &format!("model={}", cfg.minimax_stt_model),
                step_start.elapsed().as_millis() as u64,
            ));
            state.store.record_request(NewRequestLog {
                kind: "stt".into(),
                status_code: 200,
                provider: "minimax".into(),
                key_name: None,
                requested_model: requested_model.clone(),
                resolved_model: Some(cfg.minimax_stt_model.clone()),
                voice: None,
                format: upload.response_format.clone(),
                latency_ms: total_ms,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
                fallback_used: is_fallback,
                rate_limited: ctx.rate_limited,
                error_msg: None,
                trace_json: Some(json!(ctx.trace).to_string()),
            });
            Some(Ok(SttOutcome {
                body: value,
                text,
                provider: "minimax".into(),
                resolved_model: cfg.minimax_stt_model.clone(),
                latency_ms: total_ms,
                cost_usd: 0.0,
                fallback_used: is_fallback,
            }))
        }
        Err((status, msg)) => {
            ctx.trace.push(trace_step(
                "stt",
                "minimax",
                None,
                "error",
                &msg,
                step_start.elapsed().as_millis() as u64,
            ));
            ctx.last_err = Some(msg);
            ctx.last_status = Some(status);
            None
        }
    }
}

async fn transcribe_minimax(
    http: &reqwest::Client,
    cfg: &RuntimeConfig,
    minimax_key: &str,
    upload: &AudioUpload,
    verbose: bool,
) -> Result<Value, (StatusCode, String)> {
    let part = reqwest::multipart::Part::bytes(upload.data.to_vec())
        .file_name(upload.filename.clone())
        .mime_str(
            upload
                .content_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
        )
        .expect("static mime string");
    let form = reqwest::multipart::Form::new()
        .text("model", cfg.minimax_stt_model.clone())
        .part("file", part);

    let url = format!("{}/v1/speech_to_text", cfg.minimax_api_base);
    let resp = http
        .post(&url)
        .bearer_auth(minimax_key)
        .multipart(form)
        .send()
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "upstream request failed");
            (StatusCode::BAD_GATEWAY, format!("upstream request failed: {e}"))
        })?;

    let status = resp.status();
    let body = resp.text().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            format!("upstream read failed: {e}"),
        )
    })?;

    match map_upstream_body(status.as_u16(), &body, verbose) {
        Ok(value) => Ok(value),
        Err(err) => {
            tracing::warn!(upstream_status = status.as_u16(), error = %err, "upstream error");
            Err((StatusCode::BAD_GATEWAY, err))
        }
    }
}

#[allow(clippy::result_large_err)]
fn check_inbound_auth(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let Some(expected) = state.bridge_key.as_deref() else {
        return Ok(());
    };
    let got = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    match got {
        Some(k) if constant_time_eq(k.as_bytes(), expected.as_bytes()) => Ok(()),
        _ => Err(openai_error(
            StatusCode::UNAUTHORIZED,
            "invalid or missing API key",
        )),
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn wants_verbose(headers: &HeaderMap, form_response_format: Option<&str>) -> bool {
    if form_response_format == Some("verbose_json") {
        return true;
    }
    headers
        .get("x-response-format")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "verbose_json")
        .unwrap_or(false)
}

/// Map MiniMax `/v1/speech_to_text` response into an OpenAI-style response.
fn map_upstream_body(status: u16, body: &str, verbose: bool) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(body)
        .map_err(|e| format!("upstream returned non-JSON body (HTTP {status}): {e}"))?;

    if let Some(base) = parsed.get("base_resp") {
        let code = base.get("status_code").and_then(Value::as_i64).unwrap_or(0);
        if code != 0 {
            let msg = base
                .get("status_msg")
                .and_then(Value::as_str)
                .unwrap_or("unknown upstream error");
            return Err(format!("minimax error {code}: {msg}"));
        }
    }

    let text = parsed
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("upstream response has no 'text' field (HTTP {status})"))?;

    if verbose {
        let duration = parsed
            .get("duration")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        Ok(json!({
            "task": "transcribe",
            "language": null,
            "duration": duration,
            "text": text,
            "segments": [],
        }))
    } else {
        Ok(json!({ "text": text }))
    }
}

fn openai_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({
            "error": { "message": message.into(), "type": "invalid_request_error" }
        })),
    )
        .into_response()
}

// ---------------- TTS: OpenAI /v1/audio/speech -> Gemini (credit-capped) / MiniMax ----------------

const OPENAI_VOICES: &[&str] = &[
    "alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx", "sage",
    "shimmer", "verse",
];

/// Mirror the production Hermes wrapper's voice mapping: empty -> default,
/// Gemini/OpenAI voice names -> default MiniMax voice, prefix `female-`
/// unless already a known MiniMax voice id shape.
fn normalize_voice(voice: Option<&str>, default: &str) -> String {
    let v = voice
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .unwrap_or_else(|| default.to_string());
    if gemini::is_gemini_prebuilt_voice(&v) || OPENAI_VOICES.contains(&v.as_str()) {
        return default.to_string();
    }
    if v.starts_with("female-")
        || v.starts_with("male-")
        || v == "presenter_female"
        || v == "audiobook_female_1"
    {
        v
    } else {
        format!("female-{}", v)
    }
}

const TTS_FORMATS: &[&str] = &["mp3", "wav", "flac", "pcm", "opus"];

/// MiniMax t2a_v2 cannot emit opus; opus requests are synthesized as mp3 upstream
/// and transcoded to Ogg/Opus locally before being served.
fn upstream_t2a_format(requested: &str) -> &str {
    if requested == "opus" {
        "mp3"
    } else {
        requested
    }
}

pub(crate) fn build_t2a_body(
    model: &str,
    input: &str,
    voice: Option<&str>,
    speed: Option<f64>,
    default_voice: &str,
    format: &str,
) -> Value {
    json!({
        "model": model,
        "text": input,
        "stream": false,
        "language_boost": "auto",
        "output_format": "url",
        "voice_setting": {
            "voice_id": normalize_voice(voice, default_voice),
            "speed": speed.unwrap_or(1.0).clamp(0.5, 2.0),
            "vol": 1,
            "pitch": 0,
        },
        "audio_setting": {
            "sample_rate": 32000,
            "bitrate": 128000,
            "format": format,
            "channel": 1,
        },
    })
}

async fn speech(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<TtsRequest>,
) -> Response {
    if let Err(resp) = check_inbound_auth(&state, &headers) {
        return resp;
    }
    match execute_tts(&state, req, None).await {
        Ok(outcome) => {
            let resp = (
                StatusCode::OK,
                [(header::CONTENT_TYPE, outcome.content_type)],
                Bytes::from(outcome.bytes),
            )
                .into_response();
            with_provider_header(resp, &outcome.provider)
        }
        Err((status, msg)) => openai_error(status, msg),
    }
}

pub(crate) async fn execute_tts(
    state: &AppState,
    req: TtsRequest,
    force_provider: Option<&str>,
) -> Result<TtsOutcome, (StatusCode, String)> {
    if req.input.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "'input' is required".into()));
    }
    let format = match req.response_format.as_deref().map(str::to_lowercase) {
        None => "mp3".to_string(),
        Some(f) if TTS_FORMATS.contains(&f.as_str()) => f,
        Some(f) => {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("unsupported response_format '{f}' (supported: mp3, wav, flac, pcm, opus)"),
            ));
        }
    };

    let cfg = state.store.runtime_config();
    let requested_model = req.model.clone();
    let providers = resolve_provider_order(
        requested_model.as_deref(),
        &cfg.routing_order,
        force_provider,
        cfg.fallback_enabled,
    );

    tracing::info!(
        bytes = req.input.len(),
        model = requested_model.as_deref().unwrap_or("default"),
        voice = req.voice.as_deref().unwrap_or("default"),
        format = %format,
        chain = %providers.join("->"),
        "speech request"
    );

    let mut ctx = ProviderRunCtx::new();
    let explicit_force = force_provider.is_some();

    for (idx, provider_kind) in providers.iter().enumerate() {
        let is_fallback = idx > 0 && !explicit_force;
        let outcome = match provider_kind.as_str() {
            "gemini" => {
                try_gemini_tts(state, &cfg, &req, &format, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            "openai" => {
                try_openai_tts(state, &cfg, &req, &format, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            "minimax" => {
                try_minimax_tts(state, &cfg, &req, &format, &requested_model, is_fallback, &mut ctx)
                    .await
            }
            _ => None,
        };
        if let Some(res) = outcome {
            return res;
        }
    }

    let status = if ctx.all_exhausted && ctx.last_status != Some(StatusCode::BAD_GATEWAY) {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        ctx.last_status.unwrap_or(StatusCode::BAD_GATEWAY)
    };
    let msg = ctx
        .last_err
        .unwrap_or_else(|| "no configured TTS provider succeeded".to_string());
    state.store.record_request(NewRequestLog {
        kind: "tts".into(),
        status_code: status.as_u16(),
        provider: "none".into(),
        key_name: None,
        requested_model,
        resolved_model: None,
        voice: req.voice.clone(),
        format: Some(format),
        latency_ms: ctx.started.elapsed().as_millis() as u64,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        fallback_used: false,
        rate_limited: ctx.rate_limited,
        error_msg: Some(msg.clone()),
        trace_json: Some(json!(ctx.trace).to_string()),
    });
    Err((status, msg))
}

async fn try_gemini_tts(
    state: &AppState,
    cfg: &RuntimeConfig,
    req: &TtsRequest,
    format: &str,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<TtsOutcome, (StatusCode, String)>> {
    if !state.store.has_enabled_keys() {
        return None;
    }
    let model = select_gemini_model(requested_model.as_deref(), &cfg.gemini_tts_model);
    let voice_name = gemini::resolve_gemini_voice(req.voice.as_deref(), &cfg.gemini_default_voice);
    let (utc_year, current_month) = utc_year_month(SystemTime::now());
    let est = gemini::estimate_tts_cost_usd(req.input.chars().count(), &model, utc_year);
    let candidates = state.store.eligible_gemini_keys(est, &current_month);
    if candidates.is_empty() {
        ctx.all_exhausted = true;
        tracing::warn!("all Gemini keys reached monthly credit cap");
        ctx.trace.push(trace_step(
            "preflight",
            "gemini",
            None,
            "skipped",
            "all active keys exhausted or disabled",
            ctx.started.elapsed().as_millis() as u64,
        ));
        return None;
    }

    let mut attempt_in_provider = false;
    for key_cfg in candidates {
        attempt_in_provider = true;
        ctx.any_key_attempted = true;
        let step_start = Instant::now();
        match gemini::synthesize(
            &state.http,
            &cfg.gemini_api_base,
            &key_cfg.api_key,
            &model,
            &req.input,
            &voice_name,
            utc_year,
        )
        .await
        {
            Ok(audio) => {
                state.store.record_gemini_spend(
                    &current_month,
                    &key_cfg.name,
                    audio.charge.cost_usd,
                    audio.charge.input_tokens,
                    audio.charge.output_tokens,
                );
                let (out_bytes, ct) =
                    match gemini::transcode_audio(&audio.bytes, &audio.mime_type, format).await {
                        Ok(v) => v,
                        Err(e) => {
                            let msg = format!("audio transcode failed: {e}");
                            tracing::error!(error = %e, "gemini audio transcode failed");
                            ctx.trace.push(trace_step(
                                "transcode",
                                "gemini",
                                Some(&key_cfg.name),
                                "error",
                                &msg,
                                step_start.elapsed().as_millis() as u64,
                            ));
                            state.store.record_request(NewRequestLog {
                                kind: "tts".into(),
                                status_code: 502,
                                provider: format!("gemini:{}", key_cfg.name),
                                key_name: Some(key_cfg.name.clone()),
                                requested_model: requested_model.clone(),
                                resolved_model: Some(model),
                                voice: Some(voice_name),
                                format: Some(format.to_string()),
                                latency_ms: ctx.started.elapsed().as_millis() as u64,
                                input_tokens: audio.charge.input_tokens,
                                output_tokens: audio.charge.output_tokens,
                                cost_usd: audio.charge.cost_usd,
                                fallback_used: is_fallback,
                                rate_limited: ctx.rate_limited,
                                error_msg: Some(msg.clone()),
                                trace_json: Some(json!(ctx.trace).to_string()),
                            });
                            return Some(Err((StatusCode::BAD_GATEWAY, msg)));
                        }
                    };
                let total_ms = ctx.started.elapsed().as_millis() as u64;
                ctx.trace.push(trace_step(
                    "tts",
                    "gemini",
                    Some(&key_cfg.name),
                    "ok",
                    &format!("model={model} voice={voice_name} format={format}"),
                    step_start.elapsed().as_millis() as u64,
                ));
                let fallback_used = is_fallback || (attempt_in_provider && ctx.rate_limited);
                let provider = format!("gemini:{}", key_cfg.name);
                state.store.record_request(NewRequestLog {
                    kind: "tts".into(),
                    status_code: 200,
                    provider: provider.clone(),
                    key_name: Some(key_cfg.name.clone()),
                    requested_model: requested_model.clone(),
                    resolved_model: Some(model.clone()),
                    voice: Some(voice_name.clone()),
                    format: Some(format.to_string()),
                    latency_ms: total_ms,
                    input_tokens: audio.charge.input_tokens,
                    output_tokens: audio.charge.output_tokens,
                    cost_usd: audio.charge.cost_usd,
                    fallback_used,
                    rate_limited: ctx.rate_limited,
                    error_msg: None,
                    trace_json: Some(json!(ctx.trace).to_string()),
                });
                tracing::info!(
                    key = %key_cfg.name,
                    model = %model,
                    voice = %voice_name,
                    cost_usd = audio.charge.cost_usd,
                    bytes = out_bytes.len(),
                    "speech served by gemini"
                );
                return Some(Ok(TtsOutcome {
                    bytes: out_bytes,
                    content_type: ct.to_string(),
                    provider,
                    resolved_model: model,
                    latency_ms: total_ms,
                    cost_usd: audio.charge.cost_usd,
                    fallback_used,
                }));
            }
            Err(GeminiError::QuotaDepleted(msg)) => {
                tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini key depleted, marking exhausted");
                state.store.mark_key_exhausted(&current_month, &key_cfg.name);
                ctx.trace.push(trace_step(
                    "tts",
                    "gemini",
                    Some(&key_cfg.name),
                    "quota_depleted",
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
            }
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("HTTP 429") {
                    ctx.rate_limited = true;
                }
                tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini TTS failed");
                ctx.trace.push(trace_step(
                    "tts",
                    "gemini",
                    Some(&key_cfg.name),
                    if msg.contains("HTTP 429") { "rate_limited" } else { "error" },
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
                ctx.last_status = Some(StatusCode::BAD_GATEWAY);
            }
        }
    }
    if attempt_in_provider && state.store.eligible_gemini_keys(est, &current_month).is_empty() {
        ctx.all_exhausted = true;
    }
    None
}

async fn try_openai_tts(
    state: &AppState,
    cfg: &RuntimeConfig,
    req: &TtsRequest,
    format: &str,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<TtsOutcome, (StatusCode, String)>> {
    if !state.store.has_enabled_openai_keys() {
        return None;
    }
    let model = select_openai_model(requested_model.as_deref(), &cfg.openai_tts_model);
    let voice_name = openai_upstream::resolve_openai_voice(req.voice.as_deref(), &cfg.openai_default_voice);
    let (_, current_month) = utc_year_month(SystemTime::now());
    let est = openai_upstream::estimate_tts_cost_usd(req.input.chars().count(), &model);
    let candidates = state.store.eligible_openai_keys(est, &current_month);
    if candidates.is_empty() {
        ctx.all_exhausted = true;
        tracing::warn!("all OpenAI keys reached monthly credit cap");
        ctx.trace.push(trace_step(
            "preflight",
            "openai",
            None,
            "skipped",
            "all active keys exhausted or disabled",
            ctx.started.elapsed().as_millis() as u64,
        ));
        return None;
    }

    let mut attempt_in_provider = false;
    for key_cfg in candidates {
        attempt_in_provider = true;
        ctx.any_key_attempted = true;
        let base = if key_cfg.api_base.trim().is_empty() {
            &cfg.openai_api_base
        } else {
            &key_cfg.api_base
        };
        let step_start = Instant::now();
        match openai_upstream::synthesize(
            &state.http,
            base,
            &key_cfg.api_key,
            &model,
            &req.input,
            &voice_name,
            req.speed,
            format,
        )
        .await
        {
            Ok(audio) => {
                state.store.record_openai_spend(
                    &current_month,
                    &key_cfg.name,
                    audio.charge.cost_usd,
                    audio.charge.input_tokens,
                    audio.charge.output_tokens,
                );
                let total_ms = ctx.started.elapsed().as_millis() as u64;
                ctx.trace.push(trace_step(
                    "tts",
                    "openai",
                    Some(&key_cfg.name),
                    "ok",
                    &format!("model={model} voice={voice_name} format={format}"),
                    step_start.elapsed().as_millis() as u64,
                ));
                let fallback_used = is_fallback || (attempt_in_provider && ctx.rate_limited);
                let provider = format!("openai:{}", key_cfg.name);
                state.store.record_request(NewRequestLog {
                    kind: "tts".into(),
                    status_code: 200,
                    provider: provider.clone(),
                    key_name: Some(key_cfg.name.clone()),
                    requested_model: requested_model.clone(),
                    resolved_model: Some(model.clone()),
                    voice: Some(voice_name.clone()),
                    format: Some(format.to_string()),
                    latency_ms: total_ms,
                    input_tokens: audio.charge.input_tokens,
                    output_tokens: audio.charge.output_tokens,
                    cost_usd: audio.charge.cost_usd,
                    fallback_used,
                    rate_limited: ctx.rate_limited,
                    error_msg: None,
                    trace_json: Some(json!(ctx.trace).to_string()),
                });
                tracing::info!(
                    key = %key_cfg.name,
                    model = %model,
                    voice = %voice_name,
                    cost_usd = audio.charge.cost_usd,
                    bytes = audio.bytes.len(),
                    "speech served by openai"
                );
                return Some(Ok(TtsOutcome {
                    bytes: audio.bytes,
                    content_type: audio.content_type,
                    provider,
                    resolved_model: model,
                    latency_ms: total_ms,
                    cost_usd: audio.charge.cost_usd,
                    fallback_used,
                }));
            }
            Err(openai_upstream::OpenAiError::QuotaDepleted(msg)) => {
                tracing::warn!(key = %key_cfg.name, error = %msg, "OpenAI key depleted, marking exhausted");
                state
                    .store
                    .mark_openai_key_exhausted(&current_month, &key_cfg.name);
                ctx.trace.push(trace_step(
                    "tts",
                    "openai",
                    Some(&key_cfg.name),
                    "quota_depleted",
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
            }
            Err(openai_upstream::OpenAiError::Upstream(msg)) => {
                if msg.contains("HTTP 429") {
                    ctx.rate_limited = true;
                }
                tracing::warn!(key = %key_cfg.name, error = %msg, "OpenAI TTS failed");
                ctx.trace.push(trace_step(
                    "tts",
                    "openai",
                    Some(&key_cfg.name),
                    if msg.contains("HTTP 429") { "rate_limited" } else { "error" },
                    &msg,
                    step_start.elapsed().as_millis() as u64,
                ));
                ctx.last_err = Some(msg);
                ctx.last_status = Some(StatusCode::BAD_GATEWAY);
            }
        }
    }
    if attempt_in_provider && state.store.eligible_openai_keys(est, &current_month).is_empty() {
        ctx.all_exhausted = true;
    }
    None
}

async fn try_minimax_tts(
    state: &AppState,
    cfg: &RuntimeConfig,
    req: &TtsRequest,
    format: &str,
    requested_model: &Option<String>,
    is_fallback: bool,
    ctx: &mut ProviderRunCtx,
) -> Option<Result<TtsOutcome, (StatusCode, String)>> {
    let minimax_key = cfg.minimax_api_key.as_deref()?;
    let resolved_mm_voice = normalize_voice(req.voice.as_deref(), &cfg.minimax_default_voice);
    let step_start = Instant::now();
    match speech_minimax(&state.http, cfg, minimax_key, req, format).await {
        Ok((bytes, ct)) => {
            let total_ms = ctx.started.elapsed().as_millis() as u64;
            ctx.trace.push(trace_step(
                "tts",
                "minimax",
                None,
                "ok",
                &format!("model={} voice={resolved_mm_voice} format={format}", cfg.minimax_tts_model),
                step_start.elapsed().as_millis() as u64,
            ));
            state.store.record_request(NewRequestLog {
                kind: "tts".into(),
                status_code: 200,
                provider: "minimax".into(),
                key_name: None,
                requested_model: requested_model.clone(),
                resolved_model: Some(cfg.minimax_tts_model.clone()),
                voice: Some(resolved_mm_voice),
                format: Some(format.to_string()),
                latency_ms: total_ms,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
                fallback_used: is_fallback,
                rate_limited: ctx.rate_limited,
                error_msg: None,
                trace_json: Some(json!(ctx.trace).to_string()),
            });
            Some(Ok(TtsOutcome {
                bytes,
                content_type: ct,
                provider: "minimax".into(),
                resolved_model: cfg.minimax_tts_model.clone(),
                latency_ms: total_ms,
                cost_usd: 0.0,
                fallback_used: is_fallback,
            }))
        }
        Err((status, msg)) => {
            ctx.trace.push(trace_step(
                "tts",
                "minimax",
                None,
                "error",
                &msg,
                step_start.elapsed().as_millis() as u64,
            ));
            ctx.last_err = Some(msg);
            ctx.last_status = Some(status);
            None
        }
    }
}

async fn speech_minimax(
    http: &reqwest::Client,
    cfg: &RuntimeConfig,
    minimax_key: &str,
    req: &TtsRequest,
    format: &str,
) -> Result<(Vec<u8>, String), (StatusCode, String)> {
    let body = build_t2a_body(
        &cfg.minimax_tts_model,
        &req.input,
        req.voice.as_deref(),
        req.speed,
        &cfg.minimax_default_voice,
        upstream_t2a_format(format),
    );
    let url = format!("{}/v1/t2a_v2", cfg.minimax_api_base);
    let resp = http
        .post(&url)
        .bearer_auth(minimax_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "t2a_v2 request failed");
            (StatusCode::BAD_GATEWAY, format!("upstream request failed: {e}"))
        })?;
    let status = resp.status();
    let payload: Value = resp.json().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            format!("upstream returned non-JSON body (HTTP {status}): {e}"),
        )
    })?;

    if let Some(base) = payload.get("base_resp") {
        let code = base.get("status_code").and_then(Value::as_i64).unwrap_or(0);
        if code != 0 {
            let msg = base
                .get("status_msg")
                .and_then(Value::as_str)
                .unwrap_or("unknown upstream error");
            tracing::warn!(code, "minimax t2a_v2 error");
            return Err((StatusCode::BAD_GATEWAY, format!("minimax error {code}: {msg}")));
        }
    }

    let audio_url = payload
        .get("data")
        .and_then(|d| d.get("audio"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| {
            tracing::warn!("t2a_v2 parse failure: no 'data.audio' URL");
            (
                StatusCode::BAD_GATEWAY,
                "upstream response has no 'data.audio' URL".to_string(),
            )
        })?;

    let audio = match http.get(&audio_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("audio download failed with HTTP {}", r.status()),
            ));
        }
        Err(e) => {
            return Err((
                StatusCode::BAD_GATEWAY,
                format!("audio download failed: {e}"),
            ));
        }
    };
    let content_type = audio
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| gemini::content_type_for(format).to_string());
    let bytes = audio.bytes().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            format!("audio read failed: {e}"),
        )
    })?;

    if format == "opus" {
        let (opus_bytes, ct) = gemini::transcode_audio(&bytes, "audio/mpeg", "opus")
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "opus transcode failed");
                (StatusCode::BAD_GATEWAY, format!("opus transcode failed: {e}"))
            })?;
        tracing::info!(bytes = opus_bytes.len(), "speech served (transcoded opus)");
        return Ok((opus_bytes, ct.to_string()));
    }

    tracing::info!(bytes = bytes.len(), "speech served");
    Ok((bytes.to_vec(), content_type))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::GeminiKeyConfig;
    use crate::store::{LogQuery, SettingsPatch};
    use axum::body::Body;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tower::util::ServiceExt;

    fn test_state_with_keys(keys: Vec<GeminiKeyConfig>) -> AppState {
        let seed = EnvSeed {
            gemini_keys: keys,
            gemini_api_base: "http://127.0.0.1:1".into(),
            gemini_tts_model: "gemini-3.8-flash-tts".into(),
            gemini_stt_model: "gemini-3.8-flash".into(),
            gemini_default_voice: "Aoede".into(),
            openai_keys: Vec::new(),
            openai_api_base: "http://127.0.0.1:1".into(),
            openai_tts_model: "gpt-4o-mini-tts".into(),
            openai_stt_model: "gpt-4o-mini-transcribe".into(),
            openai_default_voice: "coral".into(),
            routing_order: "gemini,minimax,openai".into(),
            minimax_api_key: Some("k".into()),
            minimax_api_base: "http://127.0.0.1:1".into(),
            minimax_stt_model: "asr-1.0".into(),
            minimax_tts_model: "speech-2.8-turbo".into(),
            minimax_default_voice: "female-shaonv".into(),
            quota_file: None,
        };
        let store = Store::open_in_memory(seed).unwrap();
        AppState {
            http: reqwest::Client::new(),
            store,
            bridge_key: Some("bridge-key".into()),
            admin_password: Some("admin-secret".into()),
            admin_auth_source: "ADMIN_PASSWORD",
            started_at: Instant::now(),
            login_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
        }
    }

    fn test_state() -> AppState {
        test_state_with_keys(Vec::new())
    }

    /// Minimal valid 44-byte PCM WAV container (1 sample silence @ 24kHz mono 16-bit).
    fn dummy_wav_bytes() -> Vec<u8> {
        let mut wav = Vec::with_capacity(46);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(38u32).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&(16u32).to_le_bytes());
        wav.extend_from_slice(&(1u16).to_le_bytes()); // PCM
        wav.extend_from_slice(&(1u16).to_le_bytes()); // mono
        wav.extend_from_slice(&(24000u32).to_le_bytes());
        wav.extend_from_slice(&(48000u32).to_le_bytes());
        wav.extend_from_slice(&(2u16).to_le_bytes());
        wav.extend_from_slice(&(16u16).to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(2u32).to_le_bytes());
        wav.extend_from_slice(&[0u8, 0u8]);
        wav
    }

    #[tokio::test]
    async fn maps_success_to_openai_shape() {
        let body = r#"{"text":"你好，世界","duration":2.8,"trace_id":"t"}"#;
        let v = map_upstream_body(200, body, false).unwrap();
        assert_eq!(v["text"], "你好，世界");
        assert!(v.get("duration").is_none());
    }

    #[tokio::test]
    async fn maps_verbose_shape() {
        let body = r#"{"text":"hi","duration":1.5}"#;
        let v = map_upstream_body(200, body, true).unwrap();
        assert_eq!(v["task"], "transcribe");
        assert_eq!(v["duration"], 1.5);
    }

    #[tokio::test]
    async fn surfaces_base_resp_errors() {
        let body = r#"{"base_resp":{"status_code":1004,"status_msg":"invalid api key"}}"#;
        let err = map_upstream_body(200, body, false).unwrap_err();
        assert!(err.contains("minimax error 1004"), "got: {err}");
    }

    #[tokio::test]
    async fn rejects_body_without_text() {
        let err = map_upstream_body(200, r#"{"foo":1}"#, false).unwrap_err();
        assert!(err.contains("no 'text' field"));
    }

    #[tokio::test]
    async fn missing_file_part_is_400() {
        let state = test_state();
        let app = router(state);
        let body =
            "--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n--B--\r\n";
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/transcriptions")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("'file' is required")
        );
    }

    #[tokio::test]
    async fn end_to_end_with_mock_upstream() {
        let upstream = Router::new().route(
            "/v1/speech_to_text",
            post(|headers: HeaderMap, mut mp: Multipart| async move {
                assert_eq!(
                    headers.get("authorization").unwrap(),
                    "Bearer minimax-secret"
                );
                let mut got_model = None;
                let mut got_audio: Option<usize> = None;
                while let Some(f) = mp.next_field().await.unwrap() {
                    match f.name() {
                        Some("model") => got_model = Some(f.text().await.unwrap()),
                        Some("file") => {
                            got_audio = Some(f.bytes().await.unwrap().len());
                        }
                        _ => {}
                    }
                }
                assert_eq!(got_model.as_deref(), Some("asr-1.0"));
                assert!(got_audio.unwrap_or(0) > 0);
                Json(json!({"text":"mock 转写结果","duration":1.0}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("minimax-secret".into()),
                ..Default::default()
            })
            .unwrap();
        let app = router(state);

        let body = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxxxx\r\n--B--\r\n";
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/transcriptions")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["text"], "mock 转写结果");
    }

    #[tokio::test]
    async fn rejects_bad_inbound_key() {
        let state = test_state();
        let app = router(state);
        let body = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\n\r\nx\r\n--B--\r\n";
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/transcriptions")
            .header("authorization", "Bearer wrong")
            .header("content-type", "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn voice_normalization_matches_wrapper() {
        assert_eq!(normalize_voice(None, "female-shaonv"), "female-shaonv");
        assert_eq!(normalize_voice(Some(""), "female-shaonv"), "female-shaonv");
        assert_eq!(
            normalize_voice(Some("shaonv"), "female-shaonv"),
            "female-shaonv"
        );
        assert_eq!(
            normalize_voice(Some("FEMALE-Tianmei"), "female-shaonv"),
            "female-tianmei"
        );
        assert_eq!(
            normalize_voice(Some("male-qn-qingse"), "female-shaonv"),
            "male-qn-qingse"
        );
        assert_eq!(
            normalize_voice(Some("presenter_female"), "female-shaonv"),
            "presenter_female"
        );
        assert_eq!(normalize_voice(Some("Aoede"), "female-shaonv"), "female-shaonv");
        assert_eq!(normalize_voice(Some("Kore"), "female-shaonv"), "female-shaonv");
        assert_eq!(normalize_voice(Some("nova"), "female-shaonv"), "female-shaonv");
        assert_eq!(normalize_voice(Some("alloy"), "female-shaonv"), "female-shaonv");
    }

    #[test]
    fn t2a_body_shape() {
        let body = build_t2a_body(
            "speech-2.8-turbo",
            "你好",
            Some("shaonv"),
            Some(1.5),
            "d",
            "mp3",
        );
        assert_eq!(body["model"], "speech-2.8-turbo");
        assert_eq!(body["voice_setting"]["voice_id"], "female-shaonv");
        assert_eq!(body["voice_setting"]["speed"], 1.5);
        assert_eq!(body["audio_setting"]["format"], "mp3");
        assert_eq!(body["output_format"], "url");
    }

    #[tokio::test]
    async fn end_to_end_speech_with_mock_upstream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let audio_url = format!("http://{addr}/audio/x.mp3");
        let upstream = Router::new()
            .route(
                "/v1/t2a_v2",
                post(move |Json(body): Json<Value>| {
                    let audio_url = audio_url.clone();
                    async move {
                        assert_eq!(body["model"], "speech-2.8-turbo");
                        assert_eq!(body["voice_setting"]["voice_id"], "female-shaonv");
                        Json(json!({"data": {"audio": audio_url}, "base_resp": {"status_code": 0}}))
                    }
                }),
            )
            .route(
                "/audio/x.mp3",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "audio/mpeg")],
                        Bytes::from_static(b"ID3DATA"),
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let mut state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("minimax-secret".into()),
                ..Default::default()
            })
            .unwrap();
        state.bridge_key = None;
        let app = router(state);
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/speech")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&json!({
                    "model": "tts-1",
                    "voice": "shaonv",
                    "input": "你好世界",
                    "response_format": "mp3"
                }))
                .unwrap(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
        let ct = resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&bytes[..], b"ID3DATA");
        assert!(ct.starts_with("audio/"));
    }

    #[tokio::test]
    async fn speech_rejects_empty_input() {
        let app = router(test_state());
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/speech")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"input":"  "}"#))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn speech_rejects_bad_format() {
        let app = router(test_state());
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/speech")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"input":"hi","response_format":"aiff"}"#))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn opus_requests_synthesize_as_mp3_upstream() {
        assert_eq!(upstream_t2a_format("opus"), "mp3");
        assert_eq!(upstream_t2a_format("wav"), "wav");
        assert_eq!(upstream_t2a_format("mp3"), "mp3");
    }

    #[tokio::test]
    async fn gemini_tts_rollover_and_minimax_fallback() {
        let wav_b64 = BASE64.encode(dummy_wav_bytes());
        let gemini_calls = Arc::new(AtomicUsize::new(0));
        let gemini_calls_srv = Arc::clone(&gemini_calls);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let audio_url = format!("http://{addr}/audio/mm.mp3");

        let upstream = Router::new()
            .route(
                "/v1beta/models/gemini-3.8-flash-tts:generateContent",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let wav_b64 = wav_b64.clone();
                    let calls = Arc::clone(&gemini_calls_srv);
                    async move {
                        calls.fetch_add(1, Ordering::Relaxed);
                        assert_eq!(
                            body["generationConfig"]["speechConfig"]["voiceConfig"]
                                ["prebuiltVoiceConfig"]["voiceName"],
                            "Aoede"
                        );
                        let key = headers
                            .get("x-goog-api-key")
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .to_string();
                        assert!(key == "k-ultra" || key == "k-pro");
                        // Charge 500k audio out tokens (~$4.50 in 2026) so ultra ($0.01 limit) exhausts on 1st call
                        (
                            StatusCode::OK,
                            Json(json!({
                                "candidates": [{
                                    "content": {
                                        "parts": [{
                                            "inlineData": {
                                                "mimeType": "audio/wav",
                                                "data": wav_b64
                                            }
                                        }]
                                    }
                                }],
                                "usageMetadata": {
                                    "promptTokenCount": 100,
                                    "candidatesTokenCount": 500_000,
                                    "promptTokensDetails": [{"modality": "TEXT", "tokenCount": 100}],
                                    "candidatesTokensDetails": [{"modality": "AUDIO", "tokenCount": 500_000}]
                                }
                            })),
                        )
                    }
                }),
            )
            .route(
                "/v1/t2a_v2",
                post(move || {
                    let audio_url = audio_url.clone();
                    async move {
                        Json(json!({"data": {"audio": audio_url}, "base_resp": {"status_code": 0}}))
                    }
                }),
            )
            .route(
                "/audio/mm.mp3",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "audio/mpeg")],
                        Bytes::from_static(b"MM_FALLBACK"),
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state_with_keys(vec![
            GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "k-ultra".into(),
                monthly_limit_usd: 0.01,
            },
            GeminiKeyConfig {
                name: "pro".into(),
                api_key: "k-pro".into(),
                monthly_limit_usd: 0.01,
            },
        ]);
        state
            .store
            .update_settings(SettingsPatch {
                gemini_api_base: Some(format!("http://{addr}")),
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("mm-secret".into()),
                ..Default::default()
            })
            .unwrap();
        let app = router(state.clone());

        // 1st call -> hits ultra, gets wav
        let r1 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"input":"hi","voice":"shaonv","response_format":"wav"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get(PROVIDER_HEADER).unwrap(), "gemini:ultra");

        // 2nd call -> ultra exhausted, rolls over to pro
        let r2 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"input":"hi","response_format":"wav"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get(PROVIDER_HEADER).unwrap(), "gemini:pro");

        // 3rd call -> both exhausted, falls back to MiniMax
        let r3 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"input":"hi","response_format":"mp3"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r3.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
        let b3 = r3.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&b3[..], b"MM_FALLBACK");
        assert_eq!(gemini_calls.load(Ordering::Relaxed), 2);

        // Request logs captured all 3 calls
        let (total_logs, _) = state.store.query_logs(&LogQuery { limit: 10, ..Default::default() }).unwrap();
        assert_eq!(total_logs, 3);

        // 4th: quota endpoint requires auth and leaks no keys
        let unauth_q = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/quota")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_q.status(), StatusCode::UNAUTHORIZED);

        let q = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/quota")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(q.status(), StatusCode::OK);
        let q_bytes = q.into_body().collect().await.unwrap().to_bytes();
        let q_text = String::from_utf8(q_bytes.to_vec()).unwrap();
        assert!(!q_text.contains("k-ultra"));
        assert!(!q_text.contains("k-pro"));
        let q_json: Value = serde_json::from_str(&q_text).unwrap();
        assert_eq!(q_json["keys"][0]["exhausted"], true);
        assert_eq!(q_json["keys"][1]["exhausted"], true);
    }

    #[tokio::test]
    async fn gemini_stt_primary_and_402_fallback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let upstream = Router::new()
            .route(
                "/v1beta/models/gemini-3.8-flash:generateContent",
                post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(
                        body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
                        "low"
                    );
                    let key = headers.get("x-goog-api-key").unwrap().to_str().unwrap();
                    if key == "k-ultra" {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "candidates": [{
                                    "content": {
                                        "parts": [
                                            {"thought": true, "text": "internal thought"},
                                            {"text": "你好语音"}
                                        ]
                                    }
                                }],
                                "usageMetadata": {
                                    "promptTokenCount": 500,
                                    "candidatesTokenCount": 10,
                                    "thoughtsTokenCount": 40
                                }
                            })),
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::PAYMENT_REQUIRED,
                            Json(json!({"error": {"status": "RESOURCE_EXHAUSTED", "message": "prepayment credits depleted"}})),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/v1/speech_to_text",
                post(|| async { Json(json!({"text": "minimax 兜底", "duration": 1.0})) }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state_with_keys(vec![
            GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "k-ultra".into(),
                monthly_limit_usd: 38.0,
            },
            GeminiKeyConfig {
                name: "pro".into(),
                api_key: "k-pro".into(),
                monthly_limit_usd: 9.5,
            },
        ]);
        state
            .store
            .update_settings(SettingsPatch {
                gemini_api_base: Some(format!("http://{addr}")),
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("mm-secret".into()),
                ..Default::default()
            })
            .unwrap();
        let app = router(state.clone());

        let mp_body = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.ogg\"\r\nContent-Type: audio/ogg\r\n\r\nOggSxxxx\r\n--B--\r\n";

        // 1st STT -> gemini:ultra succeeds and filters thought part
        let r1 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "multipart/form-data; boundary=B")
                    .body(Body::from(mp_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get(PROVIDER_HEADER).unwrap(), "gemini:ultra");
        let v1: Value =
            serde_json::from_slice(&r1.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(v1["text"], "你好语音");

        // Exhaust ultra manually -> next call hits pro (402) then falls back to MiniMax
        let (_, ym) = utc_year_month(SystemTime::now());
        state.store.mark_key_exhausted(&ym, "ultra");
        let r2 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "multipart/form-data; boundary=B")
                    .body(Body::from(mp_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
        let v2: Value =
            serde_json::from_slice(&r2.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(v2["text"], "minimax 兜底");

        // Explicit asr-1.0 bypasses Gemini even if ultra were active
        let mm_mp = "--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nasr-1.0\r\n--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.ogg\"\r\n\r\nOggSxxxx\r\n--B--\r\n";
        let r3 = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "multipart/form-data; boundary=B")
                    .body(Body::from(mm_mp))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r3.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
    }

    #[tokio::test]
    async fn explicit_minimax_speech_model_bypasses_gemini() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let audio_url = format!("http://{addr}/audio/x.mp3");
        let upstream = Router::new()
            .route(
                "/v1/t2a_v2",
                post(move || {
                    let audio_url = audio_url.clone();
                    async move {
                        Json(json!({"data": {"audio": audio_url}, "base_resp": {"status_code": 0}}))
                    }
                }),
            )
            .route(
                "/audio/x.mp3",
                get(|| async { ([(header::CONTENT_TYPE, "audio/mpeg")], Bytes::from_static(b"MM")) }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state_with_keys(vec![GeminiKeyConfig {
            name: "ultra".into(),
            api_key: "k-ultra".into(),
            monthly_limit_usd: 38.0,
        }]);
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("mm-secret".into()),
                ..Default::default()
            })
            .unwrap();
        let app = router(state);
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/v1/audio/speech")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"model":"speech-2.8-turbo","input":"hi","response_format":"mp3"}"#,
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
    }

    #[tokio::test]
    async fn gemini_429_falls_back_without_marking_exhausted() {
        use std::sync::atomic::AtomicBool;

        let wav_b64 = BASE64.encode(dummy_wav_bytes());
        let return_429 = Arc::new(AtomicBool::new(true));
        let return_429_srv = Arc::clone(&return_429);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let audio_url = format!("http://{addr}/audio/mm.mp3");

        let upstream = Router::new()
            .route(
                "/v1beta/models/gemini-3.8-flash-tts:generateContent",
                post(move || {
                    let wav_b64 = wav_b64.clone();
                    let rate_limited = return_429_srv.load(Ordering::Relaxed);
                    async move {
                        if rate_limited {
                            (
                                StatusCode::TOO_MANY_REQUESTS,
                                Json(json!({
                                    "error": {
                                        "code": 429,
                                        "message": "You exceeded your current quota, please check your plan and billing details. For more information on this error, head to: https://aistudio.google.com/docs/rate-limits.",
                                        "status": "RESOURCE_EXHAUSTED"
                                    }
                                })),
                            )
                                .into_response()
                        } else {
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "candidates": [{
                                        "content": {
                                            "parts": [{
                                                "inlineData": {
                                                    "mimeType": "audio/wav",
                                                    "data": wav_b64
                                                }
                                            }]
                                        }
                                    }],
                                    "usageMetadata": {
                                        "promptTokenCount": 10,
                                        "candidatesTokenCount": 20
                                    }
                                })),
                            )
                                .into_response()
                        }
                    }
                }),
            )
            .route(
                "/v1/t2a_v2",
                post(move |Json(body): Json<Value>| {
                    let audio_url = audio_url.clone();
                    async move {
                        assert_eq!(body["voice_setting"]["voice_id"], "female-shaonv");
                        Json(json!({"data": {"audio": audio_url}, "base_resp": {"status_code": 0}}))
                    }
                }),
            )
            .route(
                "/audio/mm.mp3",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "audio/mpeg")],
                        Bytes::from_static(b"MM_OK"),
                    )
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state_with_keys(vec![
            GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "k-ultra".into(),
                monthly_limit_usd: 38.0,
            },
            GeminiKeyConfig {
                name: "pro".into(),
                api_key: "k-pro".into(),
                monthly_limit_usd: 9.5,
            },
        ]);
        state
            .store
            .update_settings(SettingsPatch {
                gemini_api_base: Some(format!("http://{addr}")),
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("mm-secret".into()),
                ..Default::default()
            })
            .unwrap();
        let app = router(state);

        // 1st call: both Gemini keys hit 429 -> falls back to MiniMax with Aoede mapped to female-shaonv
        let r1 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"gemini-3.8-flash-tts","voice":"Aoede","input":"hi","response_format":"mp3"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get(PROVIDER_HEADER).unwrap(), "minimax");

        // Verify neither ultra nor pro was marked exhausted
        let q = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/quota")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let q_json: Value =
            serde_json::from_slice(&q.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(q_json["keys"][0]["exhausted"], false);
        assert_eq!(q_json["keys"][1]["exhausted"], false);

        // Flip Gemini back to 200 OK -> ultra immediately serves the next request
        return_429.store(false, Ordering::Relaxed);
        let r2 = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"gemini-3.8-flash-tts","voice":"Aoede","input":"hi","response_format":"wav"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get(PROVIDER_HEADER).unwrap(), "gemini:ultra");
    }

    #[tokio::test]
    async fn admin_isolation_auth_and_hot_reload() {
        let state = test_state_with_keys(vec![GeminiKeyConfig {
            name: "ultra".into(),
            api_key: "AIzaSecretUltra9999".into(),
            monthly_limit_usd: 38.0,
        }]);
        let api_app = router(state.clone());
        let admin_app = admin_router(state.clone(), None);

        // :8091 never serves /api/admin/*
        let api_admin = api_app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(api_admin.status(), StatusCode::NOT_FOUND);

        // :8092 rejects unauthenticated requests with 401
        let unauth = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/overview")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Login with wrong password fails
        let bad_login = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"wrong"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);

        // Login with valid password returns HttpOnly SameSite=Lax cookie
        let good_login = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"admin-secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(good_login.status(), StatusCode::OK);
        let set_cookie = good_login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(set_cookie.contains("HttpOnly"));
        assert!(!set_cookie.contains("Secure"));
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

        // Authenticated GET /api/admin/keys hides full secret
        let keys_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/keys")
                    .header("cookie", &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(keys_resp.status(), StatusCode::OK);
        let keys_text =
            String::from_utf8(keys_resp.into_body().collect().await.unwrap().to_bytes().to_vec())
                .unwrap();
        assert!(!keys_text.contains("AIzaSecretUltra9999"));
        assert!(keys_text.contains("••••9999"));

        // Logout invalidates session
        let logout = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/logout")
                    .header("cookie", &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(logout.status(), StatusCode::OK);

        let after_logout = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/overview")
                    .header("cookie", &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);

        // Re-login and test hot-reload add + reorder + settings update -> reflected in :8091 /v1/quota
        let relogin = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"admin-secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie2 = relogin
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        let created = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/keys")
                    .header("cookie", &cookie2)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"name":"pro","api_key":"AIzaSecretPro7777","monthly_limit_usd":9.5,"enabled":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let created_json: Value = serde_json::from_slice(
            &created.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        let pro_id = created_json["key"]["id"].as_i64().unwrap();

        let keys_now = state.store.list_keys_with_usage();
        let ultra_id = keys_now.iter().find(|k| k.name == "ultra").unwrap().id;
        let reorder = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/keys/reorder")
                    .header("cookie", &cookie2)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "ids": [pro_id, ultra_id] }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reorder.status(), StatusCode::OK);

        let quota_now = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/quota")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let qv: Value = serde_json::from_slice(
            &quota_now.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(qv["keys"][0]["name"], "pro");
        assert_eq!(qv["keys"][1]["name"], "ultra");
    }

    #[tokio::test]
    async fn models_endpoint_requires_auth_and_lists_all_providers() {
        let state = test_state();
        let app = router(state);

        let unauth = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/models")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let authed = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/models")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&authed.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["object"], "list");
        let ids: Vec<&str> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(ids.contains(&"tts-1"));
        assert!(ids.contains(&"whisper-1"));
        assert!(ids.contains(&"gpt-4o-mini-tts"));
        assert!(ids.contains(&"gemini-3.8-flash-tts"));
        assert!(ids.contains(&"speech-2.8-turbo"));
    }

    #[tokio::test]
    async fn openai_tts_stt_rollover_rate_limit_and_routing_order() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let speech_calls = Arc::new(AtomicUsize::new(0));
        let speech_calls_srv = Arc::clone(&speech_calls);

        let upstream = Router::new()
            .route(
                "/v1/audio/speech",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let calls = Arc::clone(&speech_calls_srv);
                    async move {
                        calls.fetch_add(1, Ordering::Relaxed);
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        if auth == "Bearer sk-oai-1" {
                            (
                                StatusCode::TOO_MANY_REQUESTS,
                                Json(json!({
                                    "error": {
                                        "message": "You exceeded your current quota, check billing",
                                        "type": "insufficient_quota",
                                        "code": "insufficient_quota"
                                    }
                                })),
                            )
                                .into_response()
                        } else if auth == "Bearer sk-oai-2" {
                            if body["input"] == "trigger-429" {
                                (
                                    StatusCode::TOO_MANY_REQUESTS,
                                    Json(json!({
                                        "error": {
                                            "message": "Rate limit reached for requests per min",
                                            "type": "rate_limit_exceeded",
                                            "code": "rate_limit_exceeded"
                                        }
                                    })),
                                )
                                    .into_response()
                            } else {
                                assert_eq!(body["voice"], "coral");
                                (
                                    StatusCode::OK,
                                    [(header::CONTENT_TYPE, "audio/mpeg")],
                                    Bytes::from_static(b"OAI_MP3"),
                                )
                                    .into_response()
                            }
                        } else {
                            (StatusCode::UNAUTHORIZED, "bad key").into_response()
                        }
                    }
                }),
            )
            .route(
                "/v1/audio/transcriptions",
                post(|headers: HeaderMap, mut mp: Multipart| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(auth, "Bearer sk-oai-2");
                    let mut got_model = None;
                    while let Some(f) = mp.next_field().await.unwrap() {
                        if f.name() == Some("model") {
                            got_model = Some(f.text().await.unwrap());
                        }
                    }
                    assert_eq!(got_model.as_deref(), Some("gpt-4o-mini-transcribe"));
                    Json(json!({
                        "text": "openai 语音识别成功",
                        "usage": { "type": "tokens", "input_tokens": 120, "output_tokens": 25 }
                    }))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state_with_keys(vec![GeminiKeyConfig {
            name: "gem1".into(),
            api_key: "AIzaGem1".into(),
            monthly_limit_usd: 20.0,
        }]);
        state
            .store
            .update_settings(SettingsPatch {
                openai_api_base: Some(format!("http://{addr}/v1")),
                minimax_api_key: None,
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_openai_key("oai-1", "sk-oai-1", "", 10.0, true)
            .unwrap();
        state
            .store
            .create_openai_key("oai-2", "sk-oai-2", "", 15.0, true)
            .unwrap();

        let app = router(state.clone());

        // 1. Explicit gpt-4o-mini-tts bypasses Gemini & maps Gemini voice "Aoede" -> "coral";
        //    oai-1 returns insufficient_quota (marked exhausted) -> rolls over to oai-2.
        let r1 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"gpt-4o-mini-tts","voice":"Aoede","input":"hello world","response_format":"mp3"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get(PROVIDER_HEADER).unwrap(), "openai:oai-2");
        assert_eq!(speech_calls.load(Ordering::Relaxed), 2);

        let keys = state.store.list_openai_keys_with_usage();
        assert!(keys.iter().find(|k| k.name == "oai-1").unwrap().exhausted);
        let k2 = keys.iter().find(|k| k.name == "oai-2").unwrap();
        assert!(!k2.exhausted);
        assert!(k2.spent_usd > 0.0);

        // 2. Transient 429 rate_limit_exceeded on oai-2 must NOT mark oai-2 exhausted
        let r2 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"openai/tts-1","input":"trigger-429","response_format":"mp3"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::BAD_GATEWAY);
        let keys_after_429 = state.store.list_openai_keys_with_usage();
        assert!(!keys_after_429.iter().find(|k| k.name == "oai-2").unwrap().exhausted);

        // 3. Hot-reload routing_order = "openai,gemini,minimax" -> default whisper-1 routes directly to OpenAI
        state
            .store
            .update_settings(SettingsPatch {
                routing_order: Some(vec!["openai".into(), "gemini".into(), "minimax".into()]),
                ..Default::default()
            })
            .unwrap();
        let stt_body = "--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxxxx\r\n--B--\r\n";
        let r3 = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "multipart/form-data; boundary=B")
                    .body(Body::from(stt_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r3.headers().get(PROVIDER_HEADER).unwrap(), "openai:oai-2");
        let v: Value = serde_json::from_slice(&r3.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(v["text"], "openai 语音识别成功");
    }

    #[tokio::test]
    async fn admin_openai_keys_crud_reorder_and_quota_visibility() {
        let state = test_state();
        let admin_app = admin_router(state.clone(), None);

        let login = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/auth/login")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"password":"admin-secret"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();

        let created1 = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/openai-keys")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"name":"official","api_key":"sk-proj-secret-9999","api_base":"","monthly_limit_usd":30.0,"enabled":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created1.status(), StatusCode::CREATED);
        let c1_bytes = created1.into_body().collect().await.unwrap().to_bytes();
        let c1_text = std::str::from_utf8(&c1_bytes).unwrap();
        assert!(!c1_text.contains("sk-proj-secret-9999"));
        let c1_json: Value = serde_json::from_slice(&c1_bytes).unwrap();
        let id1 = c1_json["key"]["id"].as_i64().unwrap();

        let created2 = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/openai-keys")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"name":"relay","api_key":"sk-relay-secret-8888","api_base":"https://relay.example.com/v1","monthly_limit_usd":15.0,"enabled":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created2.status(), StatusCode::CREATED);
        let c2_json: Value =
            serde_json::from_slice(&created2.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let id2 = c2_json["key"]["id"].as_i64().unwrap();

        let reorder = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/openai-keys/reorder")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(json!({ "ids": [id2, id1] }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reorder.status(), StatusCode::OK);

        let quota = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/quota")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let qv: Value =
            serde_json::from_slice(&quota.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(qv["openai_keys"][0]["name"], "relay");
        assert_eq!(qv["openai_keys"][1]["name"], "official");
    }
}
