//! voice-gateway — OpenAI-compatible `/v1/audio/transcriptions` and `/v1/audio/speech`
//! endpoints backed by Gemini (multi-key credit-capped pool) with automatic fallback
//! to MiniMax (`asr-1.0` / `speech-2.8-turbo`).

mod gemini;
mod quota;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::SystemTime;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::gemini::GeminiError;
use crate::quota::{parse_gemini_keys, utc_year_month, QuotaTracker};

/// Max upload accepted from clients (OpenAI caps transcriptions at 25 MB).
const MAX_BODY_BYTES: usize = 26 * 1024 * 1024;
const PROVIDER_HEADER: &str = "x-voice-provider";

#[derive(Clone)]
struct AppState {
    http: reqwest::Client,
    upstream_base: String,
    upstream_model: String,
    tts_model: String,
    default_voice: String,
    minimax_key: Option<String>,
    gemini_base: String,
    gemini_tts_model: String,
    gemini_stt_model: String,
    gemini_default_voice: String,
    quota: QuotaTracker,
    /// Optional inbound bearer; when set, clients must present it.
    bridge_key: Option<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let minimax_key = std::env::var("MINIMAX_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
    if minimax_key.is_none() && gemini_keys.is_empty() {
        anyhow::bail!("at least one of GEMINI_KEYS or MINIMAX_API_KEY must be configured");
    }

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
    let quota_file = std::env::var("GEMINI_QUOTA_FILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let quota = QuotaTracker::load(gemini_keys, quota_file.clone());
    if quota.has_keys() {
        let summary: Vec<String> = quota
            .key_configs()
            .iter()
            .map(|k| format!("{} (${:.2}/mo)", k.name, k.monthly_limit_usd))
            .collect();
        tracing::info!(
            keys = %summary.join(", "),
            quota_file = ?quota_file,
            tts_model = %gemini_tts_model,
            stt_model = %gemini_stt_model,
            "configured Gemini credit-capped key pool"
        );
    }

    let bridge_key = std::env::var("GATEWAY_API_KEY")
        .ok()
        .filter(|k| !k.is_empty());
    let listen: SocketAddr = std::env::var("LISTEN_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8090".to_string())
        .parse()?;

    let state = AppState {
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()?,
        upstream_base,
        upstream_model,
        tts_model,
        default_voice,
        minimax_key,
        gemini_base,
        gemini_tts_model,
        gemini_stt_model,
        gemini_default_voice,
        quota,
        bridge_key,
    };

    let app = router(state);
    tracing::info!(%listen, "listening");
    let listener = tokio::net::TcpListener::bind(listen).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/v1/audio/transcriptions", post(transcribe))
        .route("/v1/audio/translations", post(transcribe))
        .route("/v1/audio/speech", post(speech))
        .route("/v1/quota", get(quota_status))
        .route("/healthz", get(health))
        .route("/", get(index))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}

async fn health() -> &'static str {
    "ok"
}

async fn index(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "service": "voice-gateway",
        "version": env!("CARGO_PKG_VERSION"),
        "endpoints": ["/v1/audio/transcriptions", "/v1/audio/translations", "/v1/audio/speech", "/v1/quota"],
        "gemini_tts_model": state.gemini_tts_model,
        "gemini_stt_model": state.gemini_stt_model,
        "minimax_fallback_configured": state.minimax_key.is_some(),
    }))
}

async fn quota_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_inbound_auth(&state, &headers) {
        return resp;
    }
    (StatusCode::OK, Json(state.quota.snapshot().await)).into_response()
}

#[derive(Debug)]
struct AudioUpload {
    filename: String,
    content_type: Option<String>,
    data: Bytes,
    model: Option<String>,
    language: Option<String>,
    prompt: Option<String>,
    response_format: Option<String>,
}

/// Extract `file` plus optional OpenAI multipart fields (`model`, `language`,
/// `prompt`, `response_format`).
#[allow(clippy::result_large_err)]
async fn read_upload(mut multipart: Multipart) -> Result<AudioUpload, Response> {
    let mut file: Option<(String, Option<String>, Bytes)> = None;
    let mut model = None;
    let mut language = None;
    let mut prompt = None;
    let mut response_format = None;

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

fn select_gemini_model(requested: Option<&str>, default_model: &str) -> String {
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) if m.to_ascii_lowercase().starts_with("gemini-") => m.to_string(),
        _ => default_model.to_string(),
    }
}

fn with_provider_header(mut resp: Response, provider: &str) -> Response {
    if let Ok(val) = HeaderValue::from_str(provider) {
        resp.headers_mut()
            .insert(HeaderName::from_static(PROVIDER_HEADER), val);
    }
    resp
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
    tracing::info!(
        filename = %upload.filename,
        content_type = upload.content_type.as_deref().unwrap_or("unknown"),
        bytes = upload.data.len(),
        model = upload.model.as_deref().unwrap_or("default"),
        "transcription request"
    );

    let force_minimax = is_forced_minimax_model(upload.model.as_deref());
    let mut any_gemini_attempted = false;
    let mut all_gemini_exhausted = false;
    let mut last_gemini_err: Option<String> = None;

    if !force_minimax && state.quota.has_keys() {
        let model = select_gemini_model(upload.model.as_deref(), &state.gemini_stt_model);
        let (utc_year, _) = utc_year_month(SystemTime::now());
        let est = gemini::estimate_stt_cost_usd(upload.data.len(), &model, utc_year);
        let candidates = state.quota.eligible_keys(est).await;
        if candidates.is_empty() {
            all_gemini_exhausted = true;
            tracing::warn!("all Gemini keys reached monthly credit cap; falling back to MiniMax");
        }

        for key_cfg in candidates {
            any_gemini_attempted = true;
            match gemini::transcribe(
                &state.http,
                &state.gemini_base,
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
                    state
                        .quota
                        .record_spend(
                            &key_cfg.name,
                            res.charge.cost_usd,
                            res.charge.input_tokens,
                            res.charge.output_tokens,
                        )
                        .await;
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
                    return with_provider_header(
                        (StatusCode::OK, Json(body)).into_response(),
                        &format!("gemini:{}", key_cfg.name),
                    );
                }
                Err(GeminiError::QuotaDepleted(msg)) => {
                    tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini key depleted, marking exhausted");
                    state.quota.mark_exhausted(&key_cfg.name).await;
                    last_gemini_err = Some(msg);
                }
                Err(GeminiError::TooLarge) => {
                    tracing::warn!(bytes = upload.data.len(), "audio too large for Gemini inline STT; falling back to MiniMax");
                    last_gemini_err = Some("audio too large for Gemini inline STT".to_string());
                    break;
                }
                Err(GeminiError::Upstream(msg)) => {
                    tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini STT failed");
                    last_gemini_err = Some(msg);
                }
            }
        }
        if any_gemini_attempted && state.quota.eligible_keys(est).await.is_empty() {
            all_gemini_exhausted = true;
        }
    }

    let Some(minimax_key) = state.minimax_key.as_deref() else {
        let status = if all_gemini_exhausted {
            StatusCode::TOO_MANY_REQUESTS
        } else {
            StatusCode::BAD_GATEWAY
        };
        let msg = last_gemini_err
            .unwrap_or_else(|| "Gemini monthly credit cap reached and no MiniMax fallback configured".to_string());
        return openai_error(status, msg);
    };

    transcribe_minimax(&state, minimax_key, upload, verbose).await
}

async fn transcribe_minimax(
    state: &AppState,
    minimax_key: &str,
    upload: AudioUpload,
    verbose: bool,
) -> Response {
    let part = reqwest::multipart::Part::bytes(upload.data.to_vec())
        .file_name(upload.filename)
        .mime_str(
            upload
                .content_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
        )
        .expect("static mime string");
    let form = reqwest::multipart::Form::new()
        .text("model", state.upstream_model.clone())
        .part("file", part);

    let url = format!("{}/v1/speech_to_text", state.upstream_base);
    let resp = match state
        .http
        .post(&url)
        .bearer_auth(minimax_key)
        .multipart(form)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "upstream request failed");
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("upstream request failed: {e}"),
            );
        }
    };

    let status = resp.status();
    let body = match resp.text().await {
        Ok(b) => b,
        Err(e) => {
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("upstream read failed: {e}"),
            );
        }
    };

    match map_upstream_body(status.as_u16(), &body, verbose) {
        Ok(value) => with_provider_header((StatusCode::OK, Json(value)).into_response(), "minimax"),
        Err(err) => {
            tracing::warn!(upstream_status = status.as_u16(), error = %err, "upstream error");
            openai_error(StatusCode::BAD_GATEWAY, err)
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn wants_verbose(headers: &HeaderMap, form_response_format: Option<&str>) -> bool {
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

#[derive(Debug, serde::Deserialize)]
struct TtsRequest {
    #[serde(default)]
    model: Option<String>,
    input: String,
    #[serde(default)]
    voice: Option<String>,
    #[serde(default)]
    speed: Option<f64>,
    #[serde(default)]
    response_format: Option<String>,
}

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

fn build_t2a_body(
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
    if req.input.trim().is_empty() {
        return openai_error(StatusCode::BAD_REQUEST, "'input' is required");
    }
    let format = match req.response_format.as_deref().map(str::to_lowercase) {
        None => "mp3".to_string(),
        Some(f) if TTS_FORMATS.contains(&f.as_str()) => f,
        Some(f) => {
            return openai_error(
                StatusCode::BAD_REQUEST,
                format!("unsupported response_format '{f}' (supported: mp3, wav, flac, pcm, opus)"),
            );
        }
    };
    tracing::info!(
        bytes = req.input.len(),
        model = req.model.as_deref().unwrap_or("default"),
        voice = req.voice.as_deref().unwrap_or("default"),
        format = %format,
        "speech request"
    );

    let force_minimax = is_forced_minimax_model(req.model.as_deref());
    let mut any_gemini_attempted = false;
    let mut all_gemini_exhausted = false;
    let mut last_gemini_err: Option<String> = None;

    if !force_minimax && state.quota.has_keys() {
        let model = select_gemini_model(req.model.as_deref(), &state.gemini_tts_model);
        let voice_name =
            gemini::resolve_gemini_voice(req.voice.as_deref(), &state.gemini_default_voice);
        let (utc_year, _) = utc_year_month(SystemTime::now());
        let est = gemini::estimate_tts_cost_usd(req.input.chars().count(), &model, utc_year);
        let candidates = state.quota.eligible_keys(est).await;
        if candidates.is_empty() {
            all_gemini_exhausted = true;
            tracing::warn!("all Gemini keys reached monthly credit cap; falling back to MiniMax");
        }

        for key_cfg in candidates {
            any_gemini_attempted = true;
            match gemini::synthesize(
                &state.http,
                &state.gemini_base,
                &key_cfg.api_key,
                &model,
                &req.input,
                &voice_name,
                utc_year,
            )
            .await
            {
                Ok(audio) => {
                    state
                        .quota
                        .record_spend(
                            &key_cfg.name,
                            audio.charge.cost_usd,
                            audio.charge.input_tokens,
                            audio.charge.output_tokens,
                        )
                        .await;
                    let (out_bytes, ct) =
                        match gemini::transcode_audio(&audio.bytes, &audio.mime_type, &format).await
                        {
                            Ok(v) => v,
                            Err(e) => {
                                tracing::error!(error = %e, "gemini audio transcode failed");
                                return openai_error(
                                    StatusCode::BAD_GATEWAY,
                                    format!("audio transcode failed: {e}"),
                                );
                            }
                        };
                    tracing::info!(
                        key = %key_cfg.name,
                        model = %model,
                        voice = %voice_name,
                        cost_usd = audio.charge.cost_usd,
                        bytes = out_bytes.len(),
                        "speech served by gemini"
                    );
                    let resp = (StatusCode::OK, [(header::CONTENT_TYPE, ct)], out_bytes)
                        .into_response();
                    return with_provider_header(resp, &format!("gemini:{}", key_cfg.name));
                }
                Err(GeminiError::QuotaDepleted(msg)) => {
                    tracing::warn!(key = %key_cfg.name, error = %msg, "Gemini key depleted, marking exhausted");
                    state.quota.mark_exhausted(&key_cfg.name).await;
                    last_gemini_err = Some(msg);
                }
                Err(e) => {
                    tracing::warn!(key = %key_cfg.name, error = %e, "Gemini TTS failed");
                    last_gemini_err = Some(e.to_string());
                }
            }
        }
        if any_gemini_attempted && state.quota.eligible_keys(est).await.is_empty() {
            all_gemini_exhausted = true;
        }
    }

    let Some(minimax_key) = state.minimax_key.as_deref() else {
        let status = if all_gemini_exhausted {
            StatusCode::TOO_MANY_REQUESTS
        } else {
            StatusCode::BAD_GATEWAY
        };
        let msg = last_gemini_err
            .unwrap_or_else(|| "Gemini monthly credit cap reached and no MiniMax fallback configured".to_string());
        return openai_error(status, msg);
    };

    speech_minimax(&state, minimax_key, &req, &format).await
}

async fn speech_minimax(
    state: &AppState,
    minimax_key: &str,
    req: &TtsRequest,
    format: &str,
) -> Response {
    let body = build_t2a_body(
        &state.tts_model,
        &req.input,
        req.voice.as_deref(),
        req.speed,
        &state.default_voice,
        upstream_t2a_format(format),
    );
    let url = format!("{}/v1/t2a_v2", state.upstream_base);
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
            tracing::error!(error = %e, "t2a_v2 request failed");
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("upstream request failed: {e}"),
            );
        }
    };
    let status = resp.status();
    let payload: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("upstream returned non-JSON body (HTTP {status}): {e}"),
            );
        }
    };

    if let Some(base) = payload.get("base_resp") {
        let code = base.get("status_code").and_then(Value::as_i64).unwrap_or(0);
        if code != 0 {
            let msg = base
                .get("status_msg")
                .and_then(Value::as_str)
                .unwrap_or("unknown upstream error");
            tracing::warn!(code, "minimax t2a_v2 error");
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("minimax error {code}: {msg}"),
            );
        }
    }

    let audio_url = match payload
        .get("data")
        .and_then(|d| d.get("audio"))
        .and_then(Value::as_str)
    {
        Some(u) => u.to_string(),
        None => {
            tracing::warn!("t2a_v2 parse failure: no 'data.audio' URL");
            return openai_error(
                StatusCode::BAD_GATEWAY,
                "upstream response has no 'data.audio' URL",
            );
        }
    };

    let audio = match state.http.get(&audio_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("audio download failed with HTTP {}", r.status()),
            );
        }
        Err(e) => {
            return openai_error(
                StatusCode::BAD_GATEWAY,
                format!("audio download failed: {e}"),
            );
        }
    };
    let content_type = audio
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| gemini::content_type_for(format).to_string());
    let bytes = match audio.bytes().await {
        Ok(b) => b,
        Err(e) => {
            return openai_error(StatusCode::BAD_GATEWAY, format!("audio read failed: {e}"));
        }
    };

    if format == "opus" {
        let (opus_bytes, ct) = match gemini::transcode_audio(&bytes, "audio/mpeg", "opus").await {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(error = %e, "opus transcode failed");
                return openai_error(
                    StatusCode::BAD_GATEWAY,
                    format!("opus transcode failed: {e}"),
                );
            }
        };
        tracing::info!(bytes = opus_bytes.len(), "speech served (transcoded opus)");
        let resp = (StatusCode::OK, [(header::CONTENT_TYPE, ct)], opus_bytes).into_response();
        return with_provider_header(resp, "minimax");
    }

    tracing::info!(bytes = bytes.len(), "speech served");
    let resp = (
        StatusCode::OK,
        [(header::CONTENT_TYPE, content_type)],
        bytes,
    )
        .into_response();
    with_provider_header(resp, "minimax")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::GeminiKeyConfig;
    use axum::body::Body;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tower::util::ServiceExt;

    fn test_state() -> AppState {
        AppState {
            http: reqwest::Client::new(),
            upstream_base: "http://127.0.0.1:1".into(),
            upstream_model: "asr-1.0".into(),
            tts_model: "speech-2.8-turbo".into(),
            default_voice: "female-shaonv".into(),
            minimax_key: Some("k".into()),
            gemini_base: "http://127.0.0.1:1".into(),
            gemini_tts_model: "gemini-3.8-flash-tts".into(),
            gemini_stt_model: "gemini-3.8-flash".into(),
            gemini_default_voice: "Aoede".into(),
            quota: QuotaTracker::load(Vec::new(), None),
            bridge_key: Some("bridge-key".into()),
        }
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

        let mut state = test_state();
        state.upstream_base = format!("http://{addr}");
        state.minimax_key = Some("minimax-secret".into());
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
        state.upstream_base = format!("http://{addr}");
        state.minimax_key = Some("minimax-secret".into());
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

        let mut state = test_state();
        state.gemini_base = format!("http://{addr}");
        state.upstream_base = format!("http://{addr}");
        state.minimax_key = Some("mm-secret".into());
        state.quota = QuotaTracker::load(
            vec![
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
            ],
            None,
        );
        let app = router(state);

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

        let mut state = test_state();
        state.gemini_base = format!("http://{addr}");
        state.upstream_base = format!("http://{addr}");
        state.minimax_key = Some("mm-secret".into());
        state.quota = QuotaTracker::load(
            vec![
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
            ],
            None,
        );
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
        state.quota.mark_exhausted("ultra").await;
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

        let mut state = test_state();
        state.upstream_base = format!("http://{addr}");
        state.quota = QuotaTracker::load(
            vec![GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "k-ultra".into(),
                monthly_limit_usd: 38.0,
            }],
            None,
        );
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

        let mut state = test_state();
        state.gemini_base = format!("http://{addr}");
        state.upstream_base = format!("http://{addr}");
        state.quota = QuotaTracker::load(
            vec![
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
            ],
            None,
        );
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
}
