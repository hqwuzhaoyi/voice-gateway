//! voice-gateway — OpenAI-compatible `/v1/audio/transcriptions` and `/v1/audio/speech`
//! endpoints backed by Gemini (multi-key credit-capped pool) with automatic fallback
//! to MiniMax (`asr-1.0` / `speech-2.8-turbo`), plus a dedicated LAN/Tailscale SQLite-backed
//! admin dashboard server (`:8092`).

mod admin;
mod canonical;
mod gemini;
mod ingress;
mod openai_upstream;
mod providers;
mod quota;
mod realtime;
mod router_engine;
mod store;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::sync::{watch, Mutex};

use crate::admin::{admin_router, LoginRateLimiter};
use crate::canonical::ProtocolKind;
use crate::quota::parse_gemini_keys;
use crate::store::{EnvSeed, Store};

/// Max upload accepted from clients (OpenAI caps transcriptions at 25 MB).
pub(crate) const MAX_BODY_BYTES: usize = 26 * 1024 * 1024;
pub(crate) const PROVIDER_HEADER: &str = "x-voice-provider";

#[derive(Clone)]
pub(crate) struct AppState {
    pub http: reqwest::Client,
    pub store: Store,
    /// Public gateway listen port (e.g. `8091`).
    pub listen_port: u16,
    /// Optional inbound bearer/key; when set, `:8091` clients must present it.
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
    let openai_tts_model = env_non_empty("OPENAI_TTS_MODEL").unwrap_or_default();
    let openai_stt_model =
        std::env::var("OPENAI_STT_MODEL").unwrap_or_else(|_| "gpt-transcribe".to_string());
    let openai_default_voice =
        std::env::var("OPENAI_TTS_VOICE").unwrap_or_else(|_| "coral".to_string());

    let mimo_keys_raw = std::env::var("XIAOMI_MIMO_KEYS").unwrap_or_default();
    let mut xiaomi_mimo_keys = parse_gemini_keys(&mimo_keys_raw)?;
    if xiaomi_mimo_keys.is_empty() {
        if let Some(single_key) = env_non_empty("MIMO_API_KEY").or_else(|| env_non_empty("XIAOMI_MIMO_API_KEY")) {
            xiaomi_mimo_keys.push(crate::quota::GeminiKeyConfig {
                name: "mimo-default".to_string(),
                api_key: single_key,
                monthly_limit_usd: 0.0,
            });
        }
    }
    let xiaomi_mimo_api_base = std::env::var("XIAOMI_MIMO_API_BASE")
        .unwrap_or_else(|_| "https://api.xiaomimimo.com/v1".to_string())
        .trim_end_matches('/')
        .to_string();
    let xiaomi_mimo_tts_model =
        std::env::var("XIAOMI_MIMO_TTS_MODEL").unwrap_or_else(|_| "mimo-v2.5-tts".to_string());
    let xiaomi_mimo_stt_model =
        std::env::var("XIAOMI_MIMO_STT_MODEL").unwrap_or_else(|_| "mimo-v2.6-pro".to_string());
    let xiaomi_mimo_default_voice =
        std::env::var("XIAOMI_MIMO_TTS_VOICE").unwrap_or_else(|_| "冰糖".to_string());

    let routing_order = std::env::var("ROUTING_ORDER")
        .unwrap_or_else(|_| "gemini,minimax,openai,xiaomi_mimo".to_string());
    let gateway_public_url = env_non_empty("GATEWAY_PUBLIC_URL")
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_default();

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
        xiaomi_mimo_keys,
        xiaomi_mimo_api_base,
        xiaomi_mimo_tts_model,
        xiaomi_mimo_stt_model,
        xiaomi_mimo_default_voice,
        routing_order,
        minimax_api_key: minimax_key,
        minimax_api_base: upstream_base,
        minimax_stt_model: upstream_model,
        minimax_tts_model: tts_model,
        minimax_default_voice: default_voice,
        gateway_public_url,
        quota_file,
    };

    let store = Store::open_and_bootstrap(&db_path, seed)?;
    let cfg = store.runtime_config();
    if cfg.minimax_api_key.is_none()
        && !store.has_enabled_keys()
        && !store.has_enabled_openai_keys()
        && !store.has_enabled_protocol(ProtocolKind::XiaomiMimo)
        && !store.has_enabled_protocol(ProtocolKind::DashScope)
        && store.key_summaries().is_empty()
    {
        tracing::warn!(
            db = %db_path.display(),
            "no Gemini, OpenAI, MiniMax, or Xiaomi MiMo channels configured yet; add channels via :8092 admin console"
        );
    } else {
        let channels = store.list_channels_with_usage();
        let active_cnt = channels.iter().filter(|c| c.enabled && !c.exhausted).count();
        tracing::info!(
            db = %db_path.display(),
            channels = channels.len(),
            active_channels = active_cnt,
            routing_order = %cfg.routing_order.join(" -> "),
            gemini_tts_model = %cfg.gemini_tts_model,
            openai_stt_model = %cfg.openai_stt_model,
            xiaomi_mimo_tts_model = %cfg.xiaomi_mimo_tts_model,
            "SQLite universal voice-gateway store ready"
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
        listen_port: listen.port(),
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
        // OpenAI Audio compatible
        .route("/v1/audio/transcriptions", post(ingress::openai_transcribe))
        .route("/v1/audio/translations", post(ingress::openai_transcribe))
        .route("/v1/audio/speech", post(ingress::openai_speech))
        .route("/v1/audio/voices", get(ingress::openai_list_voices))
        .route("/v1/audio/speech/voices", get(ingress::openai_list_voices))
        .route("/v1/models", get(ingress::openai_list_models))
        .route("/v1/realtime", get(realtime::openai_realtime_ws))
        .route(realtime::DASHSCOPE_PATH, get(realtime::dashscope_ws))
        .route(realtime::GEMINI_LIVE_PATH, get(realtime::gemini_live_ws))
        // Gemini native (:generateContent / :streamGenerateContent)
        .route("/v1beta/models/{model_action}", post(ingress::gemini_models_action))
        // MiniMax native (t2a_v2 + speech_to_text)
        .route("/v1/t2a_v2", post(ingress::minimax_t2a_v2))
        .route("/v1/speech_to_text", post(ingress::minimax_stt))
        // Xiaomi MiMo & OpenAI Chat Audio (/v1/chat/completions)
        .route("/v1/chat/completions", post(ingress::chat_completions_audio))
        // Quota & health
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
        "protocols": ["openai", "gemini", "minimax", "xiaomi_mimo", "dashscope"],
        "endpoints": [
            "/v1/audio/transcriptions",
            "/v1/audio/translations",
            "/v1/audio/speech",
            "/v1/audio/voices",
            "/v1/audio/speech/voices",
            "/v1/models",
            "/v1/realtime",
            realtime::GEMINI_LIVE_PATH,
            realtime::DASHSCOPE_PATH,
            "/v1beta/models/{model}:generateContent",
            "/v1beta/models/{model}:streamGenerateContent",
            "/v1/t2a_v2",
            "/v1/speech_to_text",
            "/v1/chat/completions",
            "/v1/quota"
        ],
        "routing_order": cfg.routing_order,
        "gemini_tts_model": cfg.gemini_tts_model,
        "gemini_stt_model": cfg.gemini_stt_model,
        "openai_tts_model": if canonical::is_deprecated_openai_tts_model(&cfg.openai_tts_model) {
            ""
        } else {
            &cfg.openai_tts_model
        },
        "openai_stt_model": cfg.openai_stt_model,
        "xiaomi_mimo_tts_model": cfg.xiaomi_mimo_tts_model,
        "xiaomi_mimo_stt_model": cfg.xiaomi_mimo_stt_model,
        "openai_pool_configured": state.store.has_enabled_openai_keys(),
        "xiaomi_mimo_pool_configured": state.store.has_enabled_protocol(ProtocolKind::XiaomiMimo),
        "minimax_fallback_configured": cfg.minimax_api_key.is_some()
            || state.store.has_enabled_protocol(ProtocolKind::MiniMax),
    }))
}

pub(crate) fn build_gateway_models_catalog(store: &Store) -> Vec<Value> {
    struct CatalogEntry {
        id: String,
        owned_by: String,
        protocol: &'static str,
        capabilities: &'static [&'static str],
        alias_target: String,
        note: String,
    }
    let entry = |id: &str,
                 owned_by: &str,
                 protocol: &'static str,
                 capabilities: &'static [&'static str],
                 note: &str| CatalogEntry {
        id: id.to_string(),
        owned_by: owned_by.to_string(),
        protocol,
        capabilities,
        alias_target: String::new(),
        note: note.to_string(),
    };

    let cfg = store.runtime_config();
    let aliases = store.list_model_aliases();

    let mut entries = vec![
        entry("tts-1", "voice-gateway", "voice-gateway", &["tts", "sse"], "标准通用 TTS（按优先级链路路由）"),
        entry("whisper-1", "voice-gateway", "voice-gateway", &["stt"], "标准通用 STT（按优先级链路路由）"),
        entry("gpt-transcribe", "openai", "openai", &["stt"], "OpenAI 语音转写"),
        entry("gpt-4o-mini-transcribe", "openai", "openai", &["stt"], "OpenAI 轻量语音转写"),
        entry("gpt-4o-transcribe", "openai", "openai", &["stt"], "OpenAI 高精度语音转写"),
        entry(realtime::DASHSCOPE_MODEL, "aliyun", "dashscope", &["realtime"], "阿里云百炼实时语音识别"),
        entry("gpt-realtime-2.1-mini", "openai", "openai", &["realtime", "ws", "tts", "stt"], "OpenAI Realtime WebSocket 默认实时语音/转写模型"),
        entry("gpt-realtime", "openai", "openai", &["realtime", "ws", "tts", "stt"], "OpenAI Realtime 全双工实时语音模型"),
        entry(&cfg.gemini_tts_model, "google", "gemini", &["tts", "sse"], "Gemini 默认语音合成"),
        entry(&cfg.gemini_stt_model, "google", "gemini", &["stt"], "Gemini 默认语音理解"),
        entry(&cfg.openai_stt_model, "openai", "openai", &["stt"], "OpenAI 全局默认 STT"),
        entry(&cfg.minimax_tts_model, "minimax", "minimax", &["tts", "sse"], "MiniMax T2A v2 合成"),
        entry(&cfg.minimax_stt_model, "minimax", "minimax", &["stt"], "MiniMax ASR 识别"),
        entry(&cfg.xiaomi_mimo_tts_model, "xiaomi_mimo", "xiaomi_mimo", &["tts", "sse"], "小米 MiMo 语音合成"),
        entry("mimo-v2.5-tts", "xiaomi_mimo", "xiaomi_mimo", &["tts", "sse"], "小米 MiMo v2.5 TTS（支持 SSE）"),
        entry("mimo-v2.5-tts-voicedesign", "xiaomi_mimo", "xiaomi_mimo", &["tts", "sse"], "小米 MiMo 音色风格控制"),
        entry("mimo-v2.5-asr", "xiaomi_mimo", "xiaomi_mimo", &["stt"], "小米 MiMo ASR 识别"),
        entry(&cfg.xiaomi_mimo_stt_model, "xiaomi_mimo", "xiaomi_mimo", &["stt"], "小米 MiMo Multimodal STT"),
    ];

    let custom_openai_tts = cfg.openai_tts_model.trim();
    if !custom_openai_tts.is_empty()
        && !crate::canonical::is_deprecated_openai_tts_model(custom_openai_tts)
        && store.has_enabled_protocol_with_capability(ProtocolKind::OpenAi, "tts")
    {
        entries.push(entry(
            custom_openai_tts,
            "openai",
            "openai",
            &["tts", "sse"],
            "OpenAI 兼容中转站 TTS",
        ));
    }

    for alias in aliases {
        if alias.enabled {
            let owned_by = format!("alias:{}", alias.target_protocol);
            let target = if alias.target_voice.trim().is_empty() {
                format!("{} / {}", alias.target_protocol, alias.target_model)
            } else {
                format!(
                    "{} / {} · {}",
                    alias.target_protocol, alias.target_model, alias.target_voice
                )
            };
            entries.push(CatalogEntry {
                id: alias.alias,
                owned_by,
                protocol: "alias",
                capabilities: &["tts", "stt", "sse"],
                alias_target: target.clone(),
                note: format!("别名映射 → {target}"),
            });
        }
    }

    for g in store.list_route_groups() {
        if g.enabled && !g.is_default {
            let member_chain = g
                .members
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.protocol.as_str())
                .collect::<Vec<_>>()
                .join(" → ");
            entries.push(CatalogEntry {
                id: g.slug,
                owned_by: "group".to_string(),
                protocol: "group",
                capabilities: &["tts", "stt", "sse"],
                alias_target: member_chain,
                note: format!("路由组 · {}", g.name),
            });
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut data = Vec::new();
    for item in entries {
        if item.id.trim().is_empty() || !seen.insert(item.id.clone()) {
            continue;
        }
        data.push(json!({
            "id": item.id,
            "object": "model",
            "created": 0,
            "owned_by": item.owned_by,
            "protocol": item.protocol,
            "capabilities": item.capabilities,
            "alias_target": item.alias_target,
            "note": item.note,
        }));
    }
    data
}

fn push_voice(out: &mut Vec<String>, seen: &mut std::collections::HashSet<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return;
    }
    if seen.insert(trimmed.to_string()) {
        out.push(trimmed.to_string());
    }
}

fn protocol_prebuilt_voices(proto: ProtocolKind) -> &'static [&'static str] {
    match proto {
        ProtocolKind::Gemini => crate::gemini::GEMINI_PREBUILT_VOICES,
        ProtocolKind::MiniMax => crate::providers::minimax::MINIMAX_PREBUILT_VOICES,
        ProtocolKind::DashScope => &[],
        ProtocolKind::XiaomiMimo => crate::providers::xiaomi_mimo::MIMO_VOICES,
        ProtocolKind::OpenAi => crate::openai_upstream::OPENAI_PREBUILT_VOICES,
    }
}

fn canonicalize_protocol_voice(proto: ProtocolKind, raw: &str) -> &str {
    let trimmed = raw.trim();
    protocol_prebuilt_voices(proto)
        .iter()
        .copied()
        .find(|v| v.eq_ignore_ascii_case(trimmed))
        .unwrap_or(trimmed)
}

fn protocol_global_default_voice(proto: ProtocolKind, cfg: &store::RuntimeConfig) -> &str {
    let configured = match proto {
        ProtocolKind::Gemini => cfg.gemini_default_voice.trim(),
        ProtocolKind::OpenAi => cfg.openai_default_voice.trim(),
        ProtocolKind::MiniMax => cfg.minimax_default_voice.trim(),
        ProtocolKind::DashScope => "",
        ProtocolKind::XiaomiMimo => cfg.xiaomi_mimo_default_voice.trim(),
    };
    if configured.is_empty() {
        proto.default_voice()
    } else {
        configured
    }
}

fn ordered_enabled_group_members(
    store: &Store,
    group: &store::AdminRouteGroupView,
    current_month: &str,
) -> Vec<(ProtocolKind, Option<String>)> {
    let mut members: Vec<(usize, ProtocolKind, Option<String>)> = group
        .members
        .iter()
        .enumerate()
        .filter(|(_, m)| m.enabled)
        .filter_map(|(idx, m)| {
            let pk = ProtocolKind::from_http(&m.protocol)?;
            let voice = {
                let trimmed = m.voice.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            };
            Some((idx, pk, voice))
        })
        .collect();

    if group.strategy == "quota_first" && members.len() > 1 {
        let ratios = store.protocol_best_remaining_ratios("tts", current_month);
        members.sort_by(|(idx_a, pa, _), (idx_b, pb, _)| {
            let ra = ratios.get(pa).copied().unwrap_or(-1.0);
            let rb = ratios.get(pb).copied().unwrap_or(-1.0);
            rb.partial_cmp(&ra)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| idx_a.cmp(idx_b))
        });
    }

    members
        .into_iter()
        .map(|(_, pk, voice)| (pk, voice))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn append_protocol_voices(
    out: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
    proto: ProtocolKind,
    store: &Store,
    cfg: &store::RuntimeConfig,
    current_month: &str,
    preferred_voice: Option<&str>,
    prefer_group_voice_over_channel: bool,
) {
    let active_chs = store.eligible_channels(proto, "tts", 0.0, current_month);
    if prefer_group_voice_over_channel {
        if let Some(pv) = preferred_voice.map(str::trim).filter(|s| !s.is_empty()) {
            push_voice(out, seen, canonicalize_protocol_voice(proto, pv));
        }
        for ch in &active_chs {
            let dv = ch.default_voice.trim();
            if !dv.is_empty() {
                push_voice(out, seen, canonicalize_protocol_voice(proto, dv));
            }
        }
    } else {
        if let Some(first_ch) = active_chs.first() {
            let dv = first_ch.default_voice.trim();
            if !dv.is_empty() {
                push_voice(out, seen, canonicalize_protocol_voice(proto, dv));
            }
        }
        if let Some(pv) = preferred_voice.map(str::trim).filter(|s| !s.is_empty()) {
            push_voice(out, seen, canonicalize_protocol_voice(proto, pv));
        }
        let global_def = protocol_global_default_voice(proto, cfg);
        push_voice(out, seen, canonicalize_protocol_voice(proto, global_def));
        for ch in active_chs.iter().skip(1) {
            let dv = ch.default_voice.trim();
            if !dv.is_empty() {
                push_voice(out, seen, canonicalize_protocol_voice(proto, dv));
            }
        }
    }
    let global_def = protocol_global_default_voice(proto, cfg);
    push_voice(out, seen, canonicalize_protocol_voice(proto, global_def));
    for v in protocol_prebuilt_voices(proto) {
        push_voice(out, seen, v);
    }
}

fn resolve_explicit_model_protocol(
    raw_model: &str,
    cfg: &store::RuntimeConfig,
) -> Option<ProtocolKind> {
    let trimmed = raw_model.trim();
    if trimmed.is_empty()
        || crate::canonical::is_deprecated_openai_tts_model(trimmed)
        || trimmed.eq_ignore_ascii_case("whisper-1")
    {
        return None;
    }
    if router_engine::is_explicit_mimo_model(Some(trimmed)) {
        return Some(ProtocolKind::XiaomiMimo);
    }
    if router_engine::is_explicit_minimax_model(Some(trimmed)) {
        return Some(ProtocolKind::MiniMax);
    }
    if router_engine::is_explicit_openai_model(Some(trimmed))
        || trimmed.to_ascii_lowercase().starts_with("gpt-realtime")
    {
        return Some(ProtocolKind::OpenAi);
    }
    if router_engine::is_explicit_gemini_model(Some(trimmed)) {
        return Some(ProtocolKind::Gemini);
    }
    if !cfg.gemini_tts_model.trim().is_empty()
        && trimmed.eq_ignore_ascii_case(cfg.gemini_tts_model.trim())
    {
        return Some(ProtocolKind::Gemini);
    }
    if !cfg.minimax_tts_model.trim().is_empty()
        && trimmed.eq_ignore_ascii_case(cfg.minimax_tts_model.trim())
    {
        return Some(ProtocolKind::MiniMax);
    }
    if !cfg.xiaomi_mimo_tts_model.trim().is_empty()
        && trimmed.eq_ignore_ascii_case(cfg.xiaomi_mimo_tts_model.trim())
    {
        return Some(ProtocolKind::XiaomiMimo);
    }
    let custom_oai = cfg.openai_tts_model.trim();
    if !custom_oai.is_empty()
        && !crate::canonical::is_deprecated_openai_tts_model(custom_oai)
        && trimmed.eq_ignore_ascii_case(custom_oai)
    {
        return Some(ProtocolKind::OpenAi);
    }
    None
}

pub(crate) fn build_gateway_voices_catalog(
    store: &Store,
    provider: Option<&str>,
    model: Option<&str>,
) -> Vec<String> {
    let cfg = store.runtime_config();
    let (_, current_month) = crate::quota::utc_year_month(std::time::SystemTime::now());
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Some(proto) = provider.and_then(ProtocolKind::from_http) {
        append_protocol_voices(
            &mut out,
            &mut seen,
            proto,
            store,
            &cfg,
            &current_month,
            None,
            false,
        );
        return out;
    }

    if let Some(raw_model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(alias) = store.resolve_model_alias(Some(raw_model)) {
            if let Some(tp) = ProtocolKind::from_http(&alias.target_protocol) {
                let target_voice = {
                    let trimmed = alias.target_voice.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                };
                append_protocol_voices(
                    &mut out,
                    &mut seen,
                    tp,
                    store,
                    &cfg,
                    &current_month,
                    target_voice,
                    true,
                );
                return out;
            }
        }

        if let Some(group) = store.resolve_route_group(Some(raw_model)) {
            if !group.is_default {
                let members = ordered_enabled_group_members(store, &group, &current_month);
                let mut active = Vec::new();
                let mut enabled_exhausted = Vec::new();
                for (proto, voice) in &members {
                    if !store
                        .eligible_channels(*proto, "tts", 0.0, &current_month)
                        .is_empty()
                    {
                        active.push((*proto, voice.clone()));
                    } else if store.has_enabled_protocol_with_capability(*proto, "tts") {
                        enabled_exhausted.push((*proto, voice.clone()));
                    }
                }
                let chosen: Vec<(ProtocolKind, Option<String>)> =
                    if !active.is_empty() || !enabled_exhausted.is_empty() {
                        active.into_iter().chain(enabled_exhausted).collect()
                    } else {
                        members
                    };
                for (proto, voice) in &chosen {
                    append_protocol_voices(
                        &mut out,
                        &mut seen,
                        *proto,
                        store,
                        &cfg,
                        &current_month,
                        voice.as_deref(),
                        true,
                    );
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }

        if let Some(proto) = resolve_explicit_model_protocol(raw_model, &cfg) {
            append_protocol_voices(
                &mut out,
                &mut seen,
                proto,
                store,
                &cfg,
                &current_month,
                None,
                false,
            );
            return out;
        }
    }

    let ordered_members: Vec<(ProtocolKind, Option<String>)> =
        if let Some(default_group) = store.resolve_route_group(Some("default")) {
            let group_members = ordered_enabled_group_members(store, &default_group, &current_month);
            if group_members.is_empty() {
                cfg.routing_order
                    .iter()
                    .filter_map(|s| ProtocolKind::from_http(s))
                    .map(|p| (p, None))
                    .collect()
            } else {
                group_members
            }
        } else {
            cfg.routing_order
                .iter()
                .filter_map(|s| ProtocolKind::from_http(s))
                .map(|p| (p, None))
                .collect()
        };

    let mut active_protos = Vec::new();
    let mut enabled_exhausted_protos = Vec::new();
    for (proto, voice) in &ordered_members {
        if !store
            .eligible_channels(*proto, "tts", 0.0, &current_month)
            .is_empty()
        {
            active_protos.push((*proto, voice.clone()));
        } else if store.has_enabled_protocol_with_capability(*proto, "tts") {
            enabled_exhausted_protos.push((*proto, voice.clone()));
        }
    }

    if active_protos.is_empty() && enabled_exhausted_protos.is_empty() {
        for proto_str in crate::canonical::HTTP_PROTOCOLS {
            if let Some(proto) = ProtocolKind::from_http(proto_str) {
                if ordered_members.iter().any(|(p, _)| *p == proto) {
                    continue;
                }
                if !store
                    .eligible_channels(proto, "tts", 0.0, &current_month)
                    .is_empty()
                {
                    active_protos.push((proto, None));
                } else if store.has_enabled_protocol_with_capability(proto, "tts") {
                    enabled_exhausted_protos.push((proto, None));
                }
            }
        }
    }

    for (proto, voice) in active_protos.into_iter().chain(enabled_exhausted_protos) {
        append_protocol_voices(
            &mut out,
            &mut seen,
            proto,
            store,
            &cfg,
            &current_month,
            voice.as_deref(),
            false,
        );
    }

    if out.is_empty() {
        let mut fallback_protos: Vec<(ProtocolKind, Option<String>)> = ordered_members
            .into_iter()
            .filter(|(p, _)| *p != ProtocolKind::OpenAi)
            .collect();
        if fallback_protos.is_empty() {
            fallback_protos = vec![
                (ProtocolKind::Gemini, None),
                (ProtocolKind::MiniMax, None),
                (ProtocolKind::XiaomiMimo, None),
            ];
        }
        for (proto, voice) in fallback_protos {
            append_protocol_voices(
                &mut out,
                &mut seen,
                proto,
                store,
                &cfg,
                &current_month,
                voice.as_deref(),
                false,
            );
        }
    }

    out
}

async fn quota_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = ingress::check_inbound_auth_multi(&state, &headers, None) {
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
pub(crate) fn map_upstream_body(status: u16, body: &str, verbose: bool) -> Result<Value, String> {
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

pub(crate) fn openai_error(status: StatusCode, error: impl Into<providers::UpstreamError>) -> Response {
    let error = error.into();
    let mut body = json!({
        "message": error.message,
        "type": error.error_type.as_deref().unwrap_or("invalid_request_error")
    });
    if let Some(code) = error.code {
        body["code"] = code;
    }
    (status, Json(json!({"error": body}))).into_response()
}

// ---------------- TTS helpers ----------------

const OPENAI_VOICES: &[&str] = &[
    "alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx", "sage",
    "shimmer", "verse",
];

/// Mirror the production Hermes wrapper's voice mapping: empty -> default,
/// Gemini/OpenAI voice names -> default MiniMax voice, preserve mixed-case system
/// or cloned MiniMax voice IDs containing `_` or `-`, lowercase standard `female-*`/
/// `male-*` shapes, and prefix `female-` for bare shorthands.
pub(crate) fn normalize_voice(voice: Option<&str>, default: &str) -> String {
    let fallback = default.trim();
    let Some(raw) = voice.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback.to_string();
    };
    let lower = raw.to_ascii_lowercase();
    if gemini::is_gemini_prebuilt_voice(raw) || OPENAI_VOICES.contains(&lower.as_str()) {
        return fallback.to_string();
    }
    if lower.starts_with("female-")
        || lower.starts_with("male-")
        || lower == "presenter_female"
        || lower == "audiobook_female_1"
    {
        return lower;
    }
    if raw.contains('_') || raw.contains('-') {
        return raw.to_string();
    }
    format!("female-{lower}")
}

/// MiniMax t2a_v2 cannot emit opus; opus requests are synthesized as mp3 upstream
/// and transcoded to Ogg/Opus locally before being served.
pub(crate) fn upstream_t2a_format(requested: &str) -> &str {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::{utc_year_month, GeminiKeyConfig};
    use crate::store::{LogQuery, SettingsPatch};
    use axum::body::Body;
    use axum::http::header;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::SystemTime;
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
            openai_tts_model: String::new(),
            openai_stt_model: "gpt-4o-mini-transcribe".into(),
            openai_default_voice: "coral".into(),
            xiaomi_mimo_keys: Vec::new(),
            xiaomi_mimo_api_base: "http://127.0.0.1:1".into(),
            xiaomi_mimo_tts_model: "mimo-v2.5-tts".into(),
            xiaomi_mimo_stt_model: "mimo-v2.6-pro".into(),
            xiaomi_mimo_default_voice: "冰糖".into(),
            routing_order: "gemini,minimax,openai,xiaomi_mimo".into(),
            minimax_api_key: Some("k".into()),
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
        assert!(ids.contains(&"gpt-transcribe"));
        assert!(ids.contains(&"mimo-v2.5-asr"));
        assert!(ids.contains(&"gpt-realtime-2.1-mini"));
        assert!(!ids.contains(&"tts-1-hd"));
        assert!(!ids.contains(&"gpt-4o-mini-tts"));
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
                                assert_eq!(body["model"], "relay-tts-v1");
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
            .create_channel(crate::store::ChannelInput {
                name: "oai-1".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-1".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-2".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-2".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 15.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        let app = router(state.clone());

        // 1. Explicit openai/relay-tts-v1 targets OpenAI compat relay & maps Gemini voice "Aoede" -> "coral";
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
                        r#"{"model":"openai/relay-tts-v1","voice":"Aoede","input":"hello world","response_format":"mp3"}"#,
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
                        r#"{"model":"openai/relay-tts-v1","input":"trigger-429","response_format":"mp3"}"#,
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

    #[tokio::test]
    async fn xiaomi_mimo_outbound_sync_stream_and_stt_plus_cross_protocol_ingress() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let upstream = Router::new().route(
            "/v1/chat/completions",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                assert_eq!(headers.get("authorization").unwrap(), "Bearer mimo-secret-k");
                // Detect STT input_audio vs TTS messages
                let is_stt = body
                    .pointer("/messages/0/content")
                    .and_then(Value::as_array)
                    .is_some();
                if is_stt {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "id": "cmpl-stt",
                            "object": "chat.completion",
                            "model": "mimo-v2.6-pro",
                            "choices": [{
                                "index": 0,
                                "message": { "role": "assistant", "content": "小米音频理解转写成功" },
                                "finish_reason": "stop"
                            }],
                            "usage": { "prompt_tokens": 80, "completion_tokens": 12 }
                        })),
                    )
                        .into_response();
                }

                let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
                if is_stream {
                    let c1 = json!({
                        "id": "c1",
                        "object": "chat.completion.chunk",
                        "choices": [{ "index": 0, "delta": { "role": "assistant", "audio": { "data": BASE64.encode(b"PCM_CHUNK_1") } }, "finish_reason": null }]
                    });
                    let c2 = json!({
                        "id": "c1",
                        "object": "chat.completion.chunk",
                        "choices": [{ "index": 0, "delta": { "role": "assistant", "audio": { "data": BASE64.encode(b"PCM_CHUNK_2") } }, "finish_reason": null }]
                    });
                    let c3 = json!({
                        "id": "c1",
                        "object": "chat.completion.chunk",
                        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }],
                        "usage": { "prompt_tokens": 15, "completion_tokens": 20 }
                    });
                    let sse_body = format!(
                        "data: {c1}\n\ndata: {c2}\n\ndata: {c3}\n\ndata: [DONE]\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        sse_body,
                    )
                        .into_response()
                } else {
                    assert_eq!(body["audio"]["voice"], "茉莉");
                    let wav = dummy_wav_bytes();
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": "cmpl-tts",
                            "object": "chat.completion",
                            "model": body["model"],
                            "choices": [{
                                "index": 0,
                                "message": {
                                    "role": "assistant",
                                    "content": null,
                                    "audio": { "data": BASE64.encode(wav) }
                                },
                                "finish_reason": "stop"
                            }],
                            "usage": { "prompt_tokens": 10, "completion_tokens": 15 }
                        })),
                    )
                        .into_response()
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "mimo-primary".into(),
                protocol: "xiaomi_mimo".into(),
                api_key: "mimo-secret-k".into(),
                api_base: format!("http://{addr}/v1"),
                tts_model: "mimo-v2.5-tts".into(),
                stt_model: "mimo-v2.6-pro".into(),
                default_voice: "冰糖".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 20.0,
                enabled: true,
                extra_json: "{}".into(),
            })
            .unwrap();

        let app = router(state.clone());

        // 1. OpenAI inbound -> explicit mimo-v2.5-tts sync
        let r_oai = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"mimo-v2.5-tts","voice":"茉莉","input":"你好小米","response_format":"wav","instructions":"温柔语气"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_oai.status(), StatusCode::OK);
        assert_eq!(
            r_oai.headers().get(PROVIDER_HEADER).unwrap(),
            "xiaomi_mimo:mimo-primary"
        );

        // 2. Gemini native inbound (:streamGenerateContent) with x-goog-api-key -> cross-routed to MiMo SSE!
        let r_gem_sse = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1beta/models/mimo-v2.5-tts:streamGenerateContent")
                    .header("x-goog-api-key", "bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"contents":[{"parts":[{"text":"测试流式跨协议"}]}],"generationConfig":{"responseModalities":["AUDIO"],"speechConfig":{"voiceConfig":{"prebuiltVoiceConfig":{"voiceName":"茉莉"}}}}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_gem_sse.status(), StatusCode::OK);
        assert_eq!(
            r_gem_sse.headers().get(PROVIDER_HEADER).unwrap(),
            "xiaomi_mimo:mimo-primary"
        );
        let gem_sse_bytes = r_gem_sse.into_body().collect().await.unwrap().to_bytes();
        let gem_sse_text = std::str::from_utf8(&gem_sse_bytes).unwrap();
        assert!(gem_sse_text.contains(&BASE64.encode(b"PCM_CHUNK_1")));
        assert!(gem_sse_text.contains(&BASE64.encode(b"PCM_CHUNK_2")));

        // 3. MiniMax native inbound (/v1/t2a_v2 stream=true) -> cross-routed to MiMo SSE hex chunks!
        let r_mm_sse = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/t2a_v2")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"mimo-v2.5-tts","text":"你好MiniMax协议","stream":true,"voice_setting":{"voice_id":"茉莉"},"audio_setting":{"format":"pcm"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_mm_sse.status(), StatusCode::OK);
        let mm_sse_text =
            String::from_utf8(r_mm_sse.into_body().collect().await.unwrap().to_bytes().to_vec())
                .unwrap();
        assert!(mm_sse_text.contains(&hex::encode(b"PCM_CHUNK_1")));
        assert!(mm_sse_text.contains("\"status\":2"));

        // 4. OpenAI stream_format="sse" -> MiMo upstream -> speech.audio.delta + speech.audio.done
        let r_oai_sse = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"mimo-v2.5-tts","input":"hello sse","stream_format":"sse","response_format":"pcm"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_oai_sse.status(), StatusCode::OK);
        let oai_sse_text =
            String::from_utf8(r_oai_sse.into_body().collect().await.unwrap().to_bytes().to_vec())
                .unwrap();
        assert!(oai_sse_text.contains("event: speech.audio.delta"));
        assert!(oai_sse_text.contains("event: speech.audio.done"));

        // 5. Xiaomi MiMo inbound Chat Completions input_audio STT (using api-key header)
        let r_mimo_stt = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("api-key", "bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "model": "mimo-v2.6-pro",
                            "messages": [{
                                "role": "user",
                                "content": [
                                    { "type": "input_audio", "input_audio": { "data": format!("data:audio/wav;base64,{}", BASE64.encode(dummy_wav_bytes())) } },
                                    { "type": "text", "text": "Transcribe" }
                                ]
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_mimo_stt.status(), StatusCode::OK);
        let stt_v: Value = serde_json::from_slice(
            &r_mimo_stt.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(
            stt_v["choices"][0]["message"]["content"],
            "小米音频理解转写成功"
        );
    }

    #[tokio::test]
    async fn sse_pre_first_chunk_failover_and_alias_routing() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let upstream = Router::new().route(
            "/v1/audio/speech",
            post(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth == "Bearer sk-rate-limited" {
                    (
                        StatusCode::TOO_MANY_REQUESTS,
                        Json(json!({ "error": { "type": "rate_limit_exceeded", "message": "busy" } })),
                    )
                        .into_response()
                } else {
                    let e1 = json!({ "type": "speech.audio.delta", "audio": BASE64.encode(b"FAILOVER_CHUNK") });
                    let e2 = json!({ "type": "speech.audio.done", "usage": { "input_tokens": 5, "output_tokens": 9 } });
                    let body = format!(
                        "event: speech.audio.delta\ndata: {e1}\n\nevent: speech.audio.done\ndata: {e2}\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        body,
                    )
                        .into_response()
                }
            }),
        );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                openai_api_base: Some(format!("http://{addr}/v1")),
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-busy".into(),
                protocol: "openai".into(),
                api_key: "sk-rate-limited".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-ok".into(),
                protocol: "openai".into(),
                api_key: "sk-ok".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        // Register model alias: "my-custom-alias" -> openai:relay-tts-sse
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

        let alias_resp = admin_app
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/aliases")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"alias":"my-custom-alias","target_protocol":"openai","target_model":"relay-tts-sse","target_voice":"coral","enabled":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(alias_resp.status(), StatusCode::OK);

        // Chat Completions inbound with alias + stream=true -> fails over past oai-busy (429) to oai-ok before streaming!
        let app = router(state);
        let r = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"my-custom-alias","messages":[{"role":"assistant","content":"hi"}],"stream":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers().get(PROVIDER_HEADER).unwrap(), "openai:oai-ok");
        let text =
            String::from_utf8(r.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(text.contains(&BASE64.encode(b"FAILOVER_CHUNK")));
        assert!(text.contains("data: [DONE]"));
    }

    #[tokio::test]
    async fn gateway_tokens_auth_usage_attribution_and_revocation() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = Router::new().route(
            "/v1/audio/speech",
            post(|| async {
                (
                    StatusCode::OK,
                    [("content-type", "audio/mpeg")],
                    b"FAKE_MP3_TOKEN_TEST".to_vec(),
                )
            }),
        );
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                openai_api_base: Some(format!("http://{addr}/v1")),
                gateway_public_url: Some("https://voice-gateway.example.com/".into()),
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-1".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-test".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();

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

        // Create client token via :8092
        let create_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/tokens")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"name":"Memos","note":"notes app"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let create_json: Value =
            serde_json::from_slice(&create_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let token_id = create_json["token"]["id"].as_i64().unwrap();
        let secret = create_json["secret"].as_str().unwrap().to_string();
        assert!(secret.starts_with("sk-vg-"));

        // GET /api/admin/gateway and /api/admin/tokens never leak plaintext secret
        let gw_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/gateway")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gw_resp.status(), StatusCode::OK);
        let gw_text =
            String::from_utf8(gw_resp.into_body().collect().await.unwrap().to_bytes().to_vec())
                .unwrap();
        assert!(!gw_text.contains(&secret));
        let gw_json: Value = serde_json::from_str(&gw_text).unwrap();
        assert_eq!(
            gw_json["gateway_public_url"],
            "https://voice-gateway.example.com"
        );
        assert_eq!(gw_json["tokens"][0]["name"], "Memos");

        // Reveal endpoint returns the secret
        let reveal_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/api/admin/tokens/{token_id}/reveal"))
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reveal_resp.status(), StatusCode::OK);
        let reveal_json: Value =
            serde_json::from_slice(&reveal_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(reveal_json["secret"], secret);

        // Inbound gateway calls with DB token + legacy GATEWAY_API_KEY both work
        let app = router(state.clone());
        let models_resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/models")
                    .header("authorization", format!("Bearer {secret}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(models_resp.status(), StatusCode::OK);

        let speech_resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", format!("Bearer {secret}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"openai/relay-tts","input":"hello token usage","voice":"coral"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(speech_resp.status(), StatusCode::OK);

        let legacy_resp = app
            .clone()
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
        assert_eq!(legacy_resp.status(), StatusCode::OK);

        // Token usage incremented
        let list_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/tokens")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list_json: Value =
            serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(list_json["tokens"][0]["today_requests"], 1);
        assert_eq!(list_json["tokens"][0]["month_requests"], 1);
        assert_eq!(list_json["tokens"][0]["total_requests"], 1);

        // Disable token -> 401
        let disable_resp = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri(format!("/api/admin/tokens/{token_id}"))
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"enabled":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(disable_resp.status(), StatusCode::OK);

        let blocked_resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/models")
                    .header("authorization", format!("Bearer {secret}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(blocked_resp.status(), StatusCode::UNAUTHORIZED);

        // Delete token -> 401
        let del_resp = admin_app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/admin/tokens/{token_id}"))
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);

        let after_del = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/models")
                    .header("authorization", format!("Bearer {secret}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(after_del.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn route_groups_admin_api_models_catalog_and_member_defaults() {
        let recorded_tts_bodies: Arc<std::sync::Mutex<Vec<Value>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded_stt_models: Arc<std::sync::Mutex<Vec<String>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let tts_cap = recorded_tts_bodies.clone();
        let stt_cap = recorded_stt_models.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = Router::new()
            .route(
                "/v1/audio/speech",
                post(move |Json(body): Json<Value>| {
                    let cap = tts_cap.clone();
                    async move {
                        cap.lock().unwrap().push(body);
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "audio/mpeg")],
                            b"OAI_MP3".to_vec(),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/v1/audio/transcriptions",
                post(move |mut multipart: Multipart| {
                    let cap = stt_cap.clone();
                    async move {
                        let mut model_seen = String::new();
                        while let Some(field) = multipart.next_field().await.unwrap() {
                            if field.name() == Some("model") {
                                model_seen = field.text().await.unwrap_or_default();
                            }
                        }
                        cap.lock().unwrap().push(model_seen);
                        (
                            StatusCode::OK,
                            Json(json!({ "text": "route group stt ok", "duration": 1.0 })),
                        )
                            .into_response()
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-rg".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-rg".into(),
                api_base: format!("http://{addr}/v1"),
                tts_model: "relay-tts-default".into(),
                stt_model: "gpt-transcribe".into(),
                default_voice: "coral".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 20.0,
                enabled: true,
                extra_json: "{}".into(),
            })
            .unwrap();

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

        // 1. List route groups returns built-in default
        let list_r = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/route-groups")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_r.status(), StatusCode::OK);
        let list_v: Value =
            serde_json::from_slice(&list_r.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(list_v["groups"][0]["slug"], "default");
        assert_eq!(list_v["groups"][0]["is_default"], true);

        // 2. Deleting default group is rejected with 400
        let del_def = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri("/api/admin/route-groups/default")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_def.status(), StatusCode::BAD_REQUEST);

        // 3. Upsert custom route group `story-cn` + one disabled group `hidden-grp`
        let put_custom = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/route-groups")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "slug": "story-cn",
                            "name": "中文播客组",
                            "description": "使用 sage 音色和指定指令",
                            "strategy": "priority",
                            "fallback_enabled": true,
                            "enabled": true,
                            "members": [{
                                "protocol": "openai",
                                "tts_model": "relay-tts-hd",
                                "stt_model": "gpt-4o-transcribe",
                                "voice": "sage",
                                "instructions": "温柔讲故事语气",
                                "enabled": true
                            }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_custom.status(), StatusCode::OK);

        let put_disabled = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/route-groups")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "slug": "hidden-grp",
                            "name": "隐藏组",
                            "strategy": "priority",
                            "fallback_enabled": true,
                            "enabled": false,
                            "members": [{ "protocol": "openai", "enabled": true }]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_disabled.status(), StatusCode::OK);

        // 4. Gateway catalog & /v1/models expose enabled custom group, not disabled/default
        let gw_r = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/gateway")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let gw_v: Value =
            serde_json::from_slice(&gw_r.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let models = gw_v["models"].as_array().unwrap();
        let story_entry = models.iter().find(|m| m["id"] == "story-cn").unwrap();
        assert_eq!(story_entry["protocol"], "group");
        assert_eq!(story_entry["owned_by"], "group");
        assert_eq!(story_entry["capabilities"], json!(["tts", "stt", "sse"]));
        assert_eq!(story_entry["note"], "路由组 · 中文播客组");
        assert!(!models.iter().any(|m| m["id"] == "hidden-grp"));
        assert!(!models.iter().any(|m| m["id"] == "default"));

        let app = router(state.clone());
        let v1_models_r = app
            .clone()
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
        let v1_models_v: Value =
            serde_json::from_slice(&v1_models_r.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let v1_story = v1_models_v["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == "story-cn")
            .unwrap();
        assert_eq!(v1_story["owned_by"], "group");

        // 5. TTS using route group slug applies member tts_model, voice, instructions when unset
        let tts_default = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"group/story-cn","input":"从前有座山"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tts_default.status(), StatusCode::OK);

        // 6. TTS with explicit voice & instructions preserves client's values
        let tts_override = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"story-cn","input":"你好","voice":"alloy","instructions":"兴奋语气"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tts_override.status(), StatusCode::OK);

        {
            let calls = recorded_tts_bodies.lock().unwrap();
            assert_eq!(calls.len(), 2);
            assert_eq!(calls[0]["model"], "relay-tts-hd");
            assert_eq!(calls[0]["voice"], "sage");
            assert_eq!(calls[0]["instructions"], "温柔讲故事语气");

            assert_eq!(calls[1]["model"], "relay-tts-hd");
            assert_eq!(calls[1]["voice"], "alloy");
            assert_eq!(calls[1]["instructions"], "兴奋语气");
        }

        // 7. STT using route group slug applies member stt_model
        let boundary = "BOUNDARY_RG";
        let mut stt_body = Vec::new();
        stt_body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
                .as_bytes(),
        );
        stt_body.extend_from_slice(&dummy_wav_bytes());
        stt_body.extend_from_slice(
            format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nstory-cn\r\n--{boundary}--\r\n")
                .as_bytes(),
        );
        let stt_r = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(stt_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stt_r.status(), StatusCode::OK);
        assert_eq!(
            recorded_stt_models.lock().unwrap().as_slice(),
            &["gpt-4o-transcribe".to_string()]
        );

        // 8. Delete custom route group works
        let del_custom = admin_app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri("/api/admin/route-groups/story-cn")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_custom.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn route_group_quota_first_and_provider_summary_reset_api() {
        let fail_gemini = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_gem_flag = fail_gemini.clone();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let pcm_bytes = vec![0u8; 4800];
        let upstream = Router::new()
            .route(
                "/v1beta/models/{model_action}",
                post(move || {
                    let pcm = pcm_bytes.clone();
                    let fail = fail_gem_flag.load(Ordering::SeqCst);
                    async move {
                        if fail {
                            return (
                                StatusCode::BAD_GATEWAY,
                                Json(json!({ "error": { "message": "upstream err" } })),
                            )
                                .into_response();
                        }
                        (
                            StatusCode::OK,
                            Json(json!({
                                "candidates": [{
                                    "content": {
                                        "parts": [{
                                            "inlineData": {
                                                "mimeType": "audio/pcm;rate=24000",
                                                "data": BASE64.encode(&pcm)
                                            }
                                        }]
                                    }
                                }],
                                "usageMetadata": {
                                    "promptTokenCount": 12,
                                    "candidatesTokenCount": 34
                                }
                            })),
                        )
                            .into_response()
                    }
                }),
            )
            .route(
                "/v1/audio/speech",
                post(|| async move {
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "audio/mpeg")],
                        b"OAI_OK".to_vec(),
                    )
                        .into_response()
                }),
            )
            .route(
                "/v1/t2a_v2",
                post(|| async move {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "base_resp": { "status_code": 0, "status_msg": "success" },
                            "data": { "audio": hex::encode(b"MM_OK") }
                        })),
                    )
                        .into_response()
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        let (_, current_month) = utc_year_month(SystemTime::now());
        state
            .store
            .update_settings(SettingsPatch {
                gemini_api_base: Some(format!("http://{addr}")),
                openai_api_base: Some(format!("http://{addr}/v1")),
                minimax_api_base: Some(format!("http://{addr}")),
                minimax_api_key: Some("".into()), // start without minimax enabled
                ..Default::default()
            })
            .unwrap();

        let oai_ch = state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-capped".into(),
                protocol: "openai".into(),
                api_key: "sk-oai".into(),
                api_base: format!("http://{addr}/v1"),
                tts_model: "relay-tts".into(),
                capabilities: "tts,stt".into(),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let gem_ch = state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "gem-capped".into(),
                protocol: "gemini".into(),
                api_key: "AIza-gem".into(),
                api_base: format!("http://{addr}"),
                monthly_limit_usd: 10.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        // OpenAI has 20% remaining ($8/$10 spent), Gemini has 90% remaining ($1/$10 spent)
        state.store.record_channel_spend(&current_month, oai_ch.id, 8.0, 10, 20);
        state.store.record_channel_spend(&current_month, gem_ch.id, 1.0, 10, 20);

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

        // 1. quota_first with members [openai, gemini] picks Gemini (90% > 20%)
        admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/route-groups")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "slug": "quota-grp",
                            "name": "余量优先",
                            "strategy": "quota_first",
                            "fallback_enabled": false,
                            "enabled": true,
                            "members": [
                                { "protocol": "openai", "enabled": true },
                                { "protocol": "gemini", "enabled": true }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let app = router(state.clone());
        let r1 = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"quota-grp","input":"hi","response_format":"wav"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get(PROVIDER_HEADER).unwrap(), "gemini:gem-capped");

        // 2. With fallback_enabled = false, if Gemini fails upstream, it MUST NOT fall back to OpenAI
        fail_gemini.store(true, Ordering::SeqCst);
        let r_no_fb = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"quota-grp","input":"hi","response_format":"wav"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_no_fb.status(), StatusCode::BAD_GATEWAY);
        fail_gemini.store(false, Ordering::SeqCst);

        // 3. Adding uncapped (monthly_limit_usd = 0) MiniMax channel places MiniMax (1.0) ahead of 90% Gemini & 20% OpenAI
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "mm-uncapped".into(),
                protocol: "minimax".into(),
                api_key: "mm-k".into(),
                api_base: format!("http://{addr}"),
                monthly_limit_usd: 0.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/api/admin/route-groups")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "slug": "quota-grp",
                            "name": "余量优先",
                            "strategy": "quota_first",
                            "fallback_enabled": true,
                            "enabled": true,
                            "members": [
                                { "protocol": "openai", "enabled": true },
                                { "protocol": "gemini", "enabled": true },
                                { "protocol": "minimax", "enabled": true }
                            ]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let r2 = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model":"quota-grp","input":"hi","response_format":"mp3"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get(PROVIDER_HEADER).unwrap(), "minimax:mm-uncapped");

        // 4. GET /api/admin/providers/summary returns accurate per-provider spend & catalogs
        let sum_r = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/providers/summary")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sum_r.status(), StatusCode::OK);
        let sum_v: Value =
            serde_json::from_slice(&sum_r.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(sum_v["month"], current_month);
        let provs = sum_v["providers"].as_array().unwrap();
        assert_eq!(provs.len(), 4);
        let gem_sum = provs.iter().find(|p| p["protocol"] == "gemini").unwrap();
        assert!(gem_sum["spent_usd"].as_f64().unwrap() > 1.0);
        assert!(gem_sum["voices"].as_array().unwrap().len() >= 30);

        // 5. POST /api/admin/providers/gemini/reset-ledger resets ONLY Gemini, keeping OpenAI's $8.0 spend
        let reset_r = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/providers/gemini/reset-ledger")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reset_r.status(), StatusCode::OK);
        let reset_v: Value =
            serde_json::from_slice(&reset_r.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(reset_v["ok"], true);
        assert_eq!(reset_v["protocol"], "gemini");
        assert_eq!(reset_v["month"], current_month);

        let sum_after_r = admin_app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/providers/summary")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let sum_after_v: Value = serde_json::from_slice(
            &sum_after_r.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        let after_provs = sum_after_v["providers"].as_array().unwrap();
        let gem_after = after_provs.iter().find(|p| p["protocol"] == "gemini").unwrap();
        let oai_after = after_provs.iter().find(|p| p["protocol"] == "openai").unwrap();
        assert_eq!(gem_after["spent_usd"].as_f64().unwrap(), 0.0);
        assert_eq!(gem_after["requests"].as_u64().unwrap(), 0);
        assert!((oai_after["spent_usd"].as_f64().unwrap() - 8.0).abs() < 1e-6);
        assert_eq!(oai_after["requests"].as_u64().unwrap(), 1);
    }

    #[tokio::test]
    async fn legacy_openai_tts_models_route_via_default_chain_to_active_provider() {
        let oai_speech_calls = Arc::new(AtomicUsize::new(0));
        let oai_calls_srv = Arc::clone(&oai_speech_calls);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = Router::new()
            .route(
                "/v1/audio/speech",
                post(move || {
                    let calls = Arc::clone(&oai_calls_srv);
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::NOT_FOUND,
                            Json(json!({ "error": { "message": "model retired" } })),
                        )
                    }
                }),
            )
            .route(
                "/v1/t2a_v2",
                post(|| async {
                    Json(json!({
                        "base_resp": { "status_code": 0, "status_msg": "success" },
                        "data": { "audio": hex::encode(b"MM_FALLBACK_OK") }
                    }))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_base: Some(format!("http://{addr}")),
                openai_api_base: Some(format!("http://{addr}/v1")),
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-official".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-stt-only".into(),
                capabilities: "stt".into(),
                monthly_limit_usd: 20.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();

        let app = router(state);
        for legacy_model in [
            "tts-1",
            "tts-1-hd",
            "gpt-4o-mini-tts",
            "gpt-4o-mini-tts-2025-12-15",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/v1/audio/speech")
                        .header("authorization", "Bearer bridge-key")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "model": legacy_model,
                                "voice": "coral",
                                "input": "兼容老模型请求",
                                "response_format": "mp3"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "model={legacy_model}");
            assert_eq!(
                resp.headers().get(PROVIDER_HEADER).unwrap(),
                "minimax"
            );
        }
        assert_eq!(oai_speech_calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn openai_stt_only_channel_skips_tts_without_429_and_keeps_stt_and_realtime() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use tokio_tungstenite::tungstenite::Message as TungMessage;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = Router::new().route(
            "/v1/audio/transcriptions",
            post(|| async { Json(json!({ "text": "openai stt still ok", "duration": 1.0 })) }),
        );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let ws_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = ws_listener.local_addr().unwrap();
        let ws_srv = tokio::spawn(async move {
            let (stream, _) = ws_listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let (mut tx, mut rx) = ws.split();
            tx.send(TungMessage::Text(
                r#"{"type":"session.created","session":{"model":"gpt-realtime-2.1-mini"}}"#
                    .into(),
            ))
            .await
            .unwrap();
            let _ = rx.next().await;
        });

        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_key: Some(String::new()),
                openai_api_base: Some(format!("http://{addr}/v1")),
                ..Default::default()
            })
            .unwrap();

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

        // Create OpenAI channel omitting `capabilities` -> defaults to `"stt"`
        let created = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/admin/channels")
                    .header("cookie", &cookie)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "name": "oai-official",
                            "protocol": "openai",
                            "api_key": "sk-oai-official",
                            "enabled": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::CREATED);
        let created_json: Value =
            serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(created_json["channel"]["capabilities"], "stt");
        let oai_id = created_json["channel"]["id"].as_i64().unwrap();

        let app = router(state.clone());
        for m in ["openai/custom-tts", "tts-1"] {
            let r_tts = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/v1/audio/speech")
                        .header("authorization", "Bearer bridge-key")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({ "model": m, "input": "hello", "response_format": "mp3" })
                                .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r_tts.status(), StatusCode::BAD_GATEWAY);
            assert_ne!(r_tts.status(), StatusCode::TOO_MANY_REQUESTS);
        }

        // OpenAI STT still works
        let boundary = "BOUNDARY_OAI_STT";
        let mut stt_body = Vec::new();
        stt_body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n")
                .as_bytes(),
        );
        stt_body.extend_from_slice(&dummy_wav_bytes());
        stt_body.extend_from_slice(
            format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\ngpt-transcribe\r\n--{boundary}--\r\n")
                .as_bytes(),
        );
        let r_stt = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/transcriptions")
                    .header("authorization", "Bearer bridge-key")
                    .header(
                        "content-type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(Body::from(stt_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_stt.status(), StatusCode::OK);
        assert_eq!(r_stt.headers().get(PROVIDER_HEADER).unwrap(), "openai:oai-official");

        // OpenAI Realtime WS still works on an `stt`-only channel
        state
            .store
            .update_channel(
                oai_id,
                crate::store::ChannelPatch {
                    api_base: Some(format!("http://{ws_addr}/v1")),
                    ..Default::default()
                },
            )
            .unwrap();
        let gw_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_addr = gw_listener.local_addr().unwrap();
        let gw_task = tokio::spawn(async move {
            axum::serve(gw_listener, app).await.unwrap();
        });
        let mut ws_req = format!("ws://{gw_addr}/v1/realtime?model=gpt-realtime-2.1-mini")
            .into_client_request()
            .unwrap();
        ws_req.headers_mut().insert(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_static("Bearer bridge-key"),
        );
        let (client_ws, _) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
        let (mut c_tx, mut c_rx) = client_ws.split();
        let first = c_rx.next().await.unwrap().unwrap();
        assert!(matches!(first, TungMessage::Text(t) if t.contains("session.created")));
        c_tx.send(TungMessage::Close(None)).await.unwrap();
        let _ = ws_srv.await;
        gw_task.abort();
    }

    #[tokio::test]
    async fn models_catalog_and_provider_summary_hide_legacy_openai_tts_and_allow_compat_relay() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = Router::new().route(
            "/v1/audio/speech",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["model"], "kokoro-relay-v1");
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "audio/mpeg")],
                    b"RELAY_MP3".to_vec(),
                )
            }),
        );
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });

        let state = test_state();
        // Simulate legacy setting holding `gpt-4o-mini-tts`
        state
            .store
            .update_settings(SettingsPatch {
                openai_tts_model: Some("gpt-4o-mini-tts".into()),
                ..Default::default()
            })
            .unwrap();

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

        let app = router(state.clone());
        let v1_models = app
            .clone()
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
        let v1_json: Value =
            serde_json::from_slice(&v1_models.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let ids: Vec<&str> = v1_json["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(ids.contains(&"tts-1"));
        assert!(ids.contains(&"gpt-transcribe"));
        assert!(ids.contains(&"mimo-v2.5-asr"));
        assert!(ids.contains(&"gpt-realtime-2.1-mini"));
        assert!(!ids.contains(&"tts-1-hd"));
        assert!(!ids.contains(&"gpt-4o-mini-tts"));

        let sum_r = admin_app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/providers/summary")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let sum_json: Value =
            serde_json::from_slice(&sum_r.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let oai_sum = sum_json["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["protocol"] == "openai")
            .unwrap();
        let oai_model_ids: Vec<&str> = oai_sum["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(!oai_model_ids.contains(&"tts-1-hd"));
        assert!(!oai_model_ids.contains(&"gpt-4o-mini-tts"));
        assert!(oai_model_ids.contains(&"gpt-transcribe"));
        assert!(oai_model_ids.contains(&"gpt-realtime-2.1-mini"));

        // Configure TTS-enabled compatible relay with custom non-deprecated model
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-relay".into(),
                protocol: "openai".into(),
                api_key: "sk-relay".into(),
                api_base: format!("http://{addr}/v1"),
                capabilities: "tts,stt".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .update_settings(SettingsPatch {
                openai_tts_model: Some("kokoro-relay-v1".into()),
                ..Default::default()
            })
            .unwrap();

        let v1_relay = app
            .clone()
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
        let v1_relay_json: Value =
            serde_json::from_slice(&v1_relay.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let relay_ids: Vec<&str> = v1_relay_json["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(relay_ids.contains(&"kokoro-relay-v1"));

        let sum_relay = admin_app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/api/admin/providers/summary")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let sum_relay_json: Value =
            serde_json::from_slice(&sum_relay.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let oai_relay_sum = sum_relay_json["providers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["protocol"] == "openai")
            .unwrap();
        assert!(oai_relay_sum["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == "kokoro-relay-v1"));

        let speech_resp = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/audio/speech")
                    .header("authorization", "Bearer bridge-key")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"model":"openai/kokoro-relay-v1","input":"hi relay","voice":"coral"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(speech_resp.status(), StatusCode::OK);
        assert_eq!(speech_resp.headers().get(PROVIDER_HEADER).unwrap(), "openai:oai-relay");
    }

    #[test]
    fn normalize_voice_preserves_mixed_case_and_cloned_ids() {
        // Mixed-case MiniMax system voices and cloned voice IDs containing `_` or `-` keep original case
        assert_eq!(
            normalize_voice(Some("English_Graceful_Lady"), "female-shaonv"),
            "English_Graceful_Lady"
        );
        assert_eq!(
            normalize_voice(Some("  moss_audio_1234  "), "female-shaonv"),
            "moss_audio_1234"
        );
        assert_eq!(
            normalize_voice(Some("Chinese (Mandarin)_Lyrical_Voice"), "female-shaonv"),
            "Chinese (Mandarin)_Lyrical_Voice"
        );
        assert_eq!(
            normalize_voice(Some("Custom-Clone-01"), "female-shaonv"),
            "Custom-Clone-01"
        );

        // Empty / Gemini / 13 OpenAI voices still fall back to default.trim() without altering default's case
        assert_eq!(
            normalize_voice(None, "  English_Graceful_Lady "),
            "English_Graceful_Lady"
        );
        assert_eq!(
            normalize_voice(Some("   "), "moss_audio_1234"),
            "moss_audio_1234"
        );
        assert_eq!(
            normalize_voice(Some("alloy"), "female-shaonv"),
            "female-shaonv"
        );
        assert_eq!(
            normalize_voice(Some("nova"), "female-shaonv"),
            "female-shaonv"
        );
        assert_eq!(
            normalize_voice(Some("Aoede"), "female-shaonv"),
            "female-shaonv"
        );
        assert_eq!(
            normalize_voice(Some("aoede"), "English_Graceful_Lady"),
            "English_Graceful_Lady"
        );

        // Standard MiniMax shapes and bare shorthands preserve existing normalization
        assert_eq!(
            normalize_voice(Some("shaonv"), "female-shaonv"),
            "female-shaonv"
        );
        assert_eq!(
            normalize_voice(Some("Tianmei"), "female-shaonv"),
            "female-tianmei"
        );
        assert_eq!(
            normalize_voice(Some("FEMALE-Tianmei"), "female-shaonv"),
            "female-tianmei"
        );
        assert_eq!(
            normalize_voice(Some("male-qn-jingying"), "female-shaonv"),
            "male-qn-jingying"
        );
        assert_eq!(
            normalize_voice(Some("PRESENTER_FEMALE"), "female-shaonv"),
            "presenter_female"
        );
        assert_eq!(
            normalize_voice(Some("Audiobook_Female_1"), "female-shaonv"),
            "audiobook_female_1"
        );
    }

    #[tokio::test]
    async fn audio_voices_endpoints_auth_index_routing_and_filters() {
        let state = test_state();
        let app = router(state.clone());

        // 1. GET / index endpoints include both new voice discovery paths
        let idx_resp = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(idx_resp.status(), StatusCode::OK);
        let idx_json: Value =
            serde_json::from_slice(&idx_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let endpoints: Vec<&str> = idx_json["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(endpoints.contains(&"/v1/audio/voices"));
        assert!(endpoints.contains(&"/v1/audio/speech/voices"));

        // 2. Auth enforcement (missing and wrong key -> 401 on both routes)
        for path in ["/v1/audio/voices", "/v1/audio/speech/voices"] {
            let unauth = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

            let wrong = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(path)
                        .header("authorization", "Bearer wrong-key")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        }

        // 3. Equivalent responses on /v1/audio/voices and /v1/audio/speech/voices (Bearer & ?key=)
        let r_main = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_main.status(), StatusCode::OK);
        let j_main: Value =
            serde_json::from_slice(&r_main.into_body().collect().await.unwrap().to_bytes())
                .unwrap();

        let r_alias = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/speech/voices?key=bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_alias.status(), StatusCode::OK);
        let j_alias: Value =
            serde_json::from_slice(&r_alias.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(j_main, j_alias);

        let mm_only: Vec<String> = serde_json::from_value(j_main["voices"].clone()).unwrap();
        assert!(!mm_only.is_empty());
        assert_eq!(mm_only[0], "female-shaonv");
        assert!(mm_only.contains(&"female-yujie".to_string()));
        assert!(!mm_only.contains(&"Aoede".to_string()));
        assert!(!mm_only.contains(&"coral".to_string()));
        assert!(!mm_only.contains(&"冰糖".to_string()));
        let uniq: std::collections::HashSet<&str> = mm_only.iter().map(String::as_str).collect();
        assert_eq!(uniq.len(), mm_only.len());
        assert!(mm_only.iter().all(|v| !v.is_empty() && v.len() <= 256));

        // 4. Add Gemini active key + official OpenAI (stt-only) + verify OpenAI stays excluded while Gemini leads
        let state_multi = test_state_with_keys(vec![GeminiKeyConfig {
            name: "gem-1".into(),
            api_key: "k-gem".into(),
            monthly_limit_usd: 10.0,
        }]);
        state_multi
            .store
            .update_settings(SettingsPatch {
                gemini_default_voice: Some("Kore".into()),
                ..Default::default()
            })
            .unwrap();
        state_multi
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-stt-only".into(),
                protocol: "openai".into(),
                api_key: "sk-oai".into(),
                capabilities: "stt".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let app_multi = router(state_multi.clone());
        let r_multi = app_multi
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_multi: Value =
            serde_json::from_slice(&r_multi.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let v_multi: Vec<String> = serde_json::from_value(j_multi["voices"].clone()).unwrap();
        assert_eq!(v_multi[0], "Kore");
        assert!(v_multi.contains(&"Aoede".to_string()));
        assert!(v_multi.contains(&"female-shaonv".to_string()));
        assert!(!v_multi.contains(&"coral".to_string()));
        let uniq_multi: std::collections::HashSet<&str> =
            v_multi.iter().map(String::as_str).collect();
        assert_eq!(uniq_multi.len(), v_multi.len());

        // 5. Compatible OpenAI relay with `tts` capability enabled appends OpenAI voices
        state_multi
            .store
            .create_channel(crate::store::ChannelInput {
                name: "oai-tts-relay".into(),
                protocol: "openai".into(),
                api_key: "sk-relay".into(),
                capabilities: "tts,stt".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let r_relay = app_multi
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_relay: Value =
            serde_json::from_slice(&r_relay.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let v_relay: Vec<String> = serde_json::from_value(j_relay["voices"].clone()).unwrap();
        assert_eq!(v_relay[0], "Kore");
        assert!(v_relay.contains(&"coral".to_string()));
        assert!(v_relay.contains(&"alloy".to_string()));

        // 6. Query filters: ?provider=... and ?model=... (direct model, tts-1 fallback, alias, custom route group)
        for (uri, expected_first, expected_member) in [
            ("/v1/audio/voices?provider=minimax", "female-shaonv", "male-qn-jingying"),
            ("/v1/audio/voices?provider=gemini", "Kore", "Aoede"),
            ("/v1/audio/voices?provider=xiaomi_mimo", "冰糖", "茉莉"),
            ("/v1/audio/voices?provider=openai", "coral", "alloy"),
            ("/v1/audio/voices?model=speech-2.8-turbo", "female-shaonv", "female-yujie"),
            ("/v1/audio/voices?model=gemini-3.8-flash-tts", "Kore", "Aoede"),
            ("/v1/audio/voices?model=mimo-v2.5-tts", "冰糖", "Mia"),
            ("/v1/audio/voices?model=tts-1", "Kore", "female-shaonv"),
        ] {
            let resp = app_multi
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(uri)
                        .header("authorization", "Bearer bridge-key")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "failed uri: {uri}");
            let body: Value =
                serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            let voices: Vec<String> = serde_json::from_value(body["voices"].clone()).unwrap();
            assert_eq!(voices[0], expected_first, "uri: {uri}");
            assert!(voices.contains(&expected_member.to_string()), "uri: {uri}");
        }

        // Alias filter preserves target_voice case as first element
        state_multi
            .store
            .upsert_model_alias(
                "narrator-en",
                "minimax",
                "speech-2.8-turbo",
                Some("English_Graceful_Lady"),
                true,
            )
            .unwrap();
        let r_alias_filter = app_multi
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices?model=narrator-en")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_alias_filter: Value = serde_json::from_slice(
            &r_alias_filter.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        let v_alias_filter: Vec<String> =
            serde_json::from_value(j_alias_filter["voices"].clone()).unwrap();
        assert_eq!(v_alias_filter[0], "English_Graceful_Lady");
        assert!(v_alias_filter.contains(&"female-shaonv".to_string()));

        // Custom route group filter (`cn-fast` and `group/cn-fast`)
        state_multi
            .store
            .upsert_route_group(crate::store::RouteGroupInput {
                slug: "cn-fast".into(),
                name: "CN Fast".into(),
                description: String::new(),
                strategy: "priority".into(),
                fallback_enabled: true,
                members: vec![
                    crate::store::RouteGroupMember {
                        protocol: "xiaomi_mimo".into(),
                        tts_model: String::new(),
                        stt_model: String::new(),
                        voice: "茉莉".into(),
                        instructions: String::new(),
                        enabled: true,
                    },
                    crate::store::RouteGroupMember {
                        protocol: "minimax".into(),
                        tts_model: String::new(),
                        stt_model: String::new(),
                        voice: String::new(),
                        instructions: String::new(),
                        enabled: true,
                    },
                ],
                enabled: true,
            })
            .unwrap();

        // While xiaomi_mimo has no channel, custom group prefers active minimax member first
        let r_grp_unavail = app_multi
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices?model=cn-fast")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_grp_unavail: Value = serde_json::from_slice(
            &r_grp_unavail.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        let v_grp_unavail: Vec<String> =
            serde_json::from_value(j_grp_unavail["voices"].clone()).unwrap();
        assert_eq!(v_grp_unavail[0], "female-shaonv");

        // Once xiaomi_mimo channel is active, custom group member voice ("茉莉") leads
        state_multi
            .store
            .create_channel(crate::store::ChannelInput {
                name: "mimo-cn".into(),
                protocol: "xiaomi_mimo".into(),
                api_key: "sk-mimo".into(),
                capabilities: "tts,stt".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        for group_uri in [
            "/v1/audio/voices?model=cn-fast",
            "/v1/audio/voices?model=group/cn-fast",
        ] {
            let r_grp = app_multi
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(group_uri)
                        .header("authorization", "Bearer bridge-key")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let j_grp: Value =
                serde_json::from_slice(&r_grp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            let v_grp: Vec<String> = serde_json::from_value(j_grp["voices"].clone()).unwrap();
            assert_eq!(v_grp[0], "茉莉", "uri: {group_uri}");
            assert!(v_grp.contains(&"female-shaonv".to_string()));
        }

        // 7. Channel-level custom MiniMax cloned voice becomes primary voice when MiniMax leads
        let mm_ch_id = state
            .store
            .list_channels_with_usage()
            .into_iter()
            .find(|c| c.protocol == "minimax")
            .unwrap()
            .id;
        state
            .store
            .update_channel(
                mm_ch_id,
                crate::store::ChannelPatch {
                    default_voice: Some("moss_audio_1234".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let r_cloned = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let j_cloned: Value =
            serde_json::from_slice(&r_cloned.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let v_cloned: Vec<String> = serde_json::from_value(j_cloned["voices"].clone()).unwrap();
        assert_eq!(v_cloned[0], "moss_audio_1234");
        assert!(v_cloned.contains(&"female-shaonv".to_string()));

        // 8. Zero configured TTS channels still returns non-empty fallback list starting with Aoede
        let empty_seed = EnvSeed {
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
            routing_order: "gemini,minimax,openai,xiaomi_mimo".into(),
            minimax_api_key: None,
            minimax_api_base: "http://127.0.0.1:1".into(),
            minimax_stt_model: "asr-1.0".into(),
            minimax_tts_model: "speech-2.8-turbo".into(),
            minimax_default_voice: "female-shaonv".into(),
            gateway_public_url: String::new(),
            quota_file: None,
        };
        let empty_state = AppState {
            http: reqwest::Client::new(),
            store: Store::open_in_memory(empty_seed).unwrap(),
            listen_port: 8091,
            bridge_key: Some("bridge-key".into()),
            admin_password: Some("admin-secret".into()),
            admin_auth_source: "ADMIN_PASSWORD",
            started_at: Instant::now(),
            login_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
        };
        let r_empty = router(empty_state)
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/v1/audio/voices")
                    .header("authorization", "Bearer bridge-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_empty.status(), StatusCode::OK);
        let j_empty: Value =
            serde_json::from_slice(&r_empty.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let v_empty: Vec<String> = serde_json::from_value(j_empty["voices"].clone()).unwrap();
        assert!(!v_empty.is_empty());
        assert_eq!(v_empty[0], "Aoede");
        assert!(v_empty.contains(&"female-shaonv".to_string()));
        assert!(v_empty.contains(&"冰糖".to_string()));
    }

    #[tokio::test]
    async fn minimax_audio_download_octet_stream_falls_back_to_format_mime() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let audio_url = format!("http://{addr}/audio/clip");
        let wav_payload = dummy_wav_bytes();
        let wav_for_srv = wav_payload.clone();

        let upstream = Router::new()
            .route(
                "/v1/t2a_v2",
                post(move |Json(body): Json<Value>| {
                    let audio_url = audio_url.clone();
                    async move {
                        assert_eq!(
                            body["voice_setting"]["voice_id"],
                            "English_Graceful_Lady"
                        );
                        Json(json!({
                            "data": { "audio": audio_url },
                            "base_resp": { "status_code": 0 }
                        }))
                    }
                }),
            )
            .route(
                "/audio/clip",
                get(move || {
                    let bytes = wav_for_srv.clone();
                    async move {
                        (
                            [(header::CONTENT_TYPE, "application/octet-stream")],
                            Bytes::from(bytes),
                        )
                    }
                }),
            );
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

        for (fmt, expected_ct) in [("wav", "audio/wav"), ("flac", "audio/flac")] {
            let req = axum::http::Request::builder()
                .method("POST")
                .uri("/v1/audio/speech")
                .header("authorization", "Bearer bridge-key")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({
                        "model": "tts-1",
                        "voice": "English_Graceful_Lady",
                        "input": "Hello world",
                        "response_format": fmt
                    }))
                    .unwrap(),
                ))
                .unwrap();
            let resp = app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(resp.headers().get(PROVIDER_HEADER).unwrap(), "minimax");
            assert_eq!(
                resp.headers().get(header::CONTENT_TYPE).unwrap(),
                expected_ct
            );
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&bytes[..], &wav_payload[..]);
        }
    }

    async fn mock_base(upstream: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        format!("http://{addr}")
    }

    fn chat_request(body: Value) -> axum::http::Request<Body> {
        axum::http::Request::post("/v1/chat/completions")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn chat_requires_audio_intent_before_synthesis() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let base = mock_base(Router::new().route(
            "/v1/t2a_v2",
            post(move || {
                count.fetch_add(1, Ordering::SeqCst);
                async { Json(json!({"data":{"audio":"41424344"},"base_resp":{"status_code":0}})) }
            }),
        ))
        .await;
        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                minimax_api_base: Some(base),
                ..Default::default()
            })
            .unwrap();
        let app = router(state);
        let mut body =
            json!({"model":"gpt-4.1-mini","messages":[{"role":"user","content":"Reply with: ok"}]});
        let resp = app
            .clone()
            .oneshot(chat_request(body.clone()))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let error: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(error["error"]["code"], "unsupported_text_chat");
        for options in [
            json!({"audio":{}}),
            json!({"modalities":["audio"]}),
            json!({"model":"tts-1"}),
        ] {
            let mut request = body.clone();
            request
                .as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            let resp = app.clone().oneshot(chat_request(request)).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
        }
        body["messages"][0]["content"] = json!([{"type":"input_audio"}]);
        body["audio"] = json!({});
        assert_eq!(
            app.oneshot(chat_request(body)).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    fn transcription_request(model: &str) -> axum::http::Request<Body> {
        let body = format!("--B\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxxxx\r\n--B--\r\n");
        axum::http::Request::post("/v1/audio/transcriptions")
            .header("authorization", "Bearer bridge-key")
            .header("content-type", "multipart/form-data; boundary=B")
            .body(Body::from(body))
            .unwrap()
    }

    fn audio_chat(model: &str) -> Value {
        json!({"model":model,"messages":[{"role":"user","content":[
            {"type":"input_audio","input_audio":{"data":format!("data:audio/wav;base64,{}",BASE64.encode(dummy_wav_bytes()))}}
        ]}]})
    }

    async fn gemini_only(upstream: Router) -> AppState {
        let state = test_state_with_keys(vec![GeminiKeyConfig {
            name: "test".into(),
            api_key: "mock".into(),
            monthly_limit_usd: 10.0,
        }]);
        state
            .store
            .update_settings(SettingsPatch {
                gemini_api_base: Some(mock_base(upstream).await),
                minimax_api_key: Some(String::new()),
                fallback_enabled: Some(true),
                ..Default::default()
            })
            .unwrap();
        state
    }

    #[tokio::test]
    async fn explicit_stt_respects_fallback_to_gemini() {
        let state = gemini_only(Router::new().route(
            "/v1beta/models/gemini-3.8-flash:generateContent",
            post(|| async {
                Json(json!({"candidates":[{"content":{"parts":[{"text":"hello"}]}}]}))
            }),
        ))
        .await;
        let app = router(state.clone());
        for enabled in [false, true] {
            state
                .store
                .update_settings(SettingsPatch {
                    fallback_enabled: Some(enabled),
                    ..Default::default()
                })
                .unwrap();
            for req in [
                transcription_request("gpt-4o-mini-transcribe"),
                chat_request(audio_chat("mimo-v2.5-asr")),
                transcription_request("asr-1.0"),
            ] {
                let resp = app.clone().oneshot(req).await.unwrap();
                if enabled {
                    assert_eq!(resp.status(), StatusCode::OK);
                    assert_eq!(resp.headers()[PROVIDER_HEADER], "gemini:test");
                } else {
                    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
                }
            }
        }
    }

    #[tokio::test]
    async fn index_hides_retired_tts() {
        let state = test_state();
        state
            .store
            .update_settings(crate::store::SettingsPatch {
                openai_tts_model: Some("gpt-4o-mini-tts".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(index(State(state)).await.0["openai_tts_model"], "");
    }

    #[test]
    fn channel_model_passthrough_is_opt_in() {
        let state = test_state();
        add_stt_channel(&state, "openai", "http://localhost");
        let cfg = state.store.runtime_config();
        let mut ch = state
            .store
            .active_channels_for_protocol(ProtocolKind::OpenAi, "2026-12")
            .remove(0);
        ch.stt_model = "gpt-transcribe".into();
        for model in ["glm-asr-2512", "step-asr", "whisper-1"] {
            ch.extra_json = r#"{"passthrough_models":false}"#.into();
            assert_eq!(
                providers::effective_stt_model(&ch, &cfg, Some(model)),
                "gpt-transcribe"
            );
            ch.extra_json = r#"{"passthrough_models":true}"#.into();
            assert_eq!(
                providers::effective_stt_model(&ch, &cfg, Some(model)),
                model
            );
        }
        assert_eq!(
            providers::effective_stt_model(&ch, &cfg, Some(" ")),
            "gpt-transcribe"
        );
        assert_eq!(
            providers::effective_tts_model(&ch, &cfg, Some("custom-voice")),
            "custom-voice"
        );
    }

    #[tokio::test]
    async fn passthrough_models_survive_default_group_routing() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let base = mock_base(Router::new().route(
            "/v1/audio/transcriptions",
            post(move |mut fields: Multipart| {
                let tx = tx.clone();
                async move {
                    while let Some(field) = fields.next_field().await.unwrap() {
                        if field.name() == Some("model") {
                            tx.send(field.text().await.unwrap()).unwrap();
                        }
                    }
                    Json(json!({"text":"ok"}))
                }
            }),
        ))
        .await;
        let state = test_state();
        state
            .store
            .update_settings(SettingsPatch {
                routing_order: Some(vec!["openai".into()]),
                ..Default::default()
            })
            .unwrap();
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "relay".into(),
                protocol: "openai".into(),
                api_key: "secret".into(),
                api_base: base,
                extra_json: r#"{"passthrough_models":true}"#.into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let app = router(state);
        for model in ["glm-asr-2512", "step-asr", "whisper-1"] {
            let resp = app
                .clone()
                .oneshot(transcription_request(model))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(rx.try_recv().unwrap(), model);
        }
    }

    fn add_stt_channel(state: &AppState, protocol: &str, base: &str) {
        state
            .store
            .create_channel(crate::store::ChannelInput {
                name: "mock-stt".into(),
                protocol: protocol.into(),
                api_key: "mock".into(),
                api_base: base.into(),
                tts_model: String::new(),
                stt_model: String::new(),
                default_voice: String::new(),
                capabilities: "stt".into(),
                monthly_limit_usd: 20.0,
                enabled: true,
                extra_json: "{}".into(),
            })
            .unwrap();
    }

    #[tokio::test]
    async fn mimo_native_asr_language_and_multimodal_prompt() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let base = mock_base(Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                tx.send(body).unwrap();
                async { Json(json!({"choices":[{"message":{"content":"hello"}}]})) }
            }),
        ))
        .await;
        let state = test_state();
        add_stt_channel(&state, "xiaomi_mimo", &base);
        let app = router(state);
        for (model, language) in [
            ("mimo-v2.5-asr", "zh"),
            ("mimo-v2.5-asr", "auto"),
            ("mimo-v2.5-asr", " "),
            ("mimo-v2.6-pro", "en"),
        ] {
            let mut body = audio_chat(model);
            body["asr_options"] = json!({"language":language});
            let resp = app.clone().oneshot(chat_request(body)).await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let sent = rx.try_recv().unwrap();
            assert_eq!(sent["model"], model);
            let parts = sent["messages"][0]["content"].as_array().unwrap();
            assert_eq!(parts[0]["type"], "input_audio");
            if model == "mimo-v2.6-pro" {
                assert_eq!(parts[1]["type"], "text");
                assert!(parts[1]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Primary language: en"));
            } else {
                assert_eq!(parts.len(), 1);
                if language == "zh" {
                    assert_eq!(sent["asr_options"]["language"], "zh");
                } else {
                    assert!(sent.get("asr_options").is_none());
                }
            }
        }
    }

    #[tokio::test]
    async fn decisive_stt_failure_preserves_client_errors() {
        for status in [400, 401, 403, 404, 429, 503] {
            let base = mock_base(Router::new().route("/v1/audio/transcriptions",post(move || async move {
                (StatusCode::from_u16(status).unwrap(),Json(json!({"error":{"message":"no speech found","type":"provider_error","code":"no_speech"}})))
            }))).await;
            let state = test_state();
            state
                .store
                .update_settings(SettingsPatch {
                    minimax_api_key: Some(String::new()),
                    ..Default::default()
                })
                .unwrap();
            add_stt_channel(&state, "openai", &base);
            let resp = router(state)
                .oneshot(transcription_request("gpt-4o-mini-transcribe"))
                .await
                .unwrap();
            assert_eq!(
                resp.status().as_u16(),
                if status < 500 { status } else { 502 }
            );
            if status < 500 {
                let body: Value =
                    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                        .unwrap();
                assert_eq!(
                    body["error"],
                    json!({"message":"no speech found","type":"provider_error","code":"no_speech"})
                );
            }
        }
    }

    #[tokio::test]
    async fn gemini_silent_stt_after_unauthorized_primary() {
        for (candidate, expected) in [
            (json!({"finishReason":"STOP"}), 200),
            (json!({"content":{"parts":[]}}), 200),
            (json!({"finishReason":"SAFETY","content":{"parts":[]}}), 502),
        ] {
            let state = gemini_only(Router::new().route(
                "/v1beta/models/gemini-3.8-flash:generateContent",
                post(move || {
                    let candidate = candidate.clone();
                    async move { Json(json!({"candidates":[candidate]})) }
                }),
            ))
            .await;
            let base = mock_base(Router::new().route(
                "/v1/audio/transcriptions",
                post(|| async {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error":{"message":"invalid key"}})),
                    )
                }),
            ))
            .await;
            add_stt_channel(&state, "openai", &base);
            let resp = router(state)
                .oneshot(transcription_request("gpt-4o-mini-transcribe"))
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), expected);
            if expected == 200 {
                let body: Value =
                    serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes())
                        .unwrap();
                assert_eq!(body, json!({"text":""}));
            }
        }
    }

    #[tokio::test]
    async fn minimax_stt_preserves_quota_and_rejects_malformed_errors() {
        for (payload, expected) in [
            (
                r#"{"base_resp":{"status_code":1008,"status_msg":"balance"}} "#,
                429,
            ),
            ("<html>broken</html>", 502),
        ] {
            let base = mock_base(Router::new().route(
                "/v1/speech_to_text",
                post(move || async move { (StatusCode::FORBIDDEN, payload) }),
            ))
            .await;
            let state = test_state();
            state
                .store
                .update_settings(SettingsPatch {
                    minimax_api_base: Some(base),
                    ..Default::default()
                })
                .unwrap();
            let resp = router(state)
                .oneshot(transcription_request("asr-1.0"))
                .await
                .unwrap();
            assert_eq!(resp.status().as_u16(), expected);
        }
    }
}
