//! Unified outbound provider adapters (`Gemini`, `OpenAI`, `MiniMax`, `Xiaomi MiMo`)
//! with shared SSE line framing, base/model resolution, sync + stream TTS/STT, and probes.

pub mod gemini;
pub mod minimax;
pub mod openai;
pub mod xiaomi_mimo;

use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    ProtocolKind, TtsStreamEvent,
};
use crate::gemini::UsageCharge;
use crate::store::{ChannelRecord, RuntimeConfig};

#[derive(Debug, Clone, Default)]
pub struct UpstreamError {
    pub message: String,
    pub status: Option<StatusCode>,
    pub error_type: Option<String>,
    pub code: Option<Value>,
}

impl UpstreamError {
    pub fn http(status: StatusCode, body: &str) -> Self {
        let Ok(payload) = serde_json::from_str::<Value>(body) else {
            return format!("upstream HTTP {status} returned invalid JSON").into();
        };
        let error = payload.get("error");
        let message: String = error
            .map(|e| e.get("message").unwrap_or(e))
            .and_then(Value::as_str)
            .unwrap_or(body)
            .chars()
            .take(240)
            .collect();
        Self {
            message,
            status: Some(status),
            error_type: error.and_then(|e| e["type"].as_str()).map(str::to_owned),
            code: error
                .and_then(|e| e.get("code"))
                .filter(|c| c.is_string() || c.is_number())
                .cloned(),
        }
    }
}

impl From<String> for UpstreamError {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl From<&str> for UpstreamError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl std::fmt::Display for UpstreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug)]
pub enum ProviderError {
    QuotaDepleted(String),
    TooLarge(UpstreamError),
    Upstream(UpstreamError),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderError::QuotaDepleted(m) => write!(f, "quota depleted: {m}"),
            ProviderError::TooLarge(m) => write!(f, "too large: {m}"),
            ProviderError::Upstream(m) => write!(f, "{m}"),
        }
    }
}

pub fn effective_base<'a>(ch: &'a ChannelRecord, cfg: &'a RuntimeConfig) -> &'a str {
    let local = ch.api_base.trim().trim_end_matches('/');
    if !local.is_empty() {
        return local;
    }
    match ch.protocol {
        ProtocolKind::Gemini => cfg.gemini_api_base.as_str(),
        ProtocolKind::OpenAi => cfg.openai_api_base.as_str(),
        ProtocolKind::MiniMax => cfg.minimax_api_base.as_str(),
        ProtocolKind::DashScope => ch.protocol.default_base_url(),
        ProtocolKind::XiaomiMimo => cfg.xiaomi_mimo_api_base.as_str(),
    }
}

pub fn effective_tts_model(
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    requested_model: Option<&str>,
) -> String {
    let channel_default = if ch.tts_model.trim().is_empty() {
        match ch.protocol {
            ProtocolKind::Gemini => cfg.gemini_tts_model.as_str(),
            ProtocolKind::OpenAi => cfg.openai_tts_model.as_str(),
            ProtocolKind::MiniMax => cfg.minimax_tts_model.as_str(),
            ProtocolKind::DashScope => "",
            ProtocolKind::XiaomiMimo => cfg.xiaomi_mimo_tts_model.as_str(),
        }
    } else {
        ch.tts_model.trim()
    };
    select_model_for_protocol(ch, requested_model, channel_default)
}

pub fn effective_stt_model(
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    requested_model: Option<&str>,
) -> String {
    let channel_default = if ch.stt_model.trim().is_empty() {
        match ch.protocol {
            ProtocolKind::Gemini => cfg.gemini_stt_model.as_str(),
            ProtocolKind::OpenAi => cfg.openai_stt_model.as_str(),
            ProtocolKind::MiniMax => cfg.minimax_stt_model.as_str(),
            ProtocolKind::DashScope => "",
            ProtocolKind::XiaomiMimo => cfg.xiaomi_mimo_stt_model.as_str(),
        }
    } else {
        ch.stt_model.trim()
    };
    select_model_for_protocol(ch, requested_model, channel_default)
}

pub fn effective_default_voice<'a>(ch: &'a ChannelRecord, cfg: &'a RuntimeConfig) -> &'a str {
    let local = ch.default_voice.trim();
    if !local.is_empty() {
        return local;
    }
    match ch.protocol {
        ProtocolKind::Gemini => cfg.gemini_default_voice.as_str(),
        ProtocolKind::OpenAi => cfg.openai_default_voice.as_str(),
        ProtocolKind::MiniMax => cfg.minimax_default_voice.as_str(),
        ProtocolKind::DashScope => "",
        ProtocolKind::XiaomiMimo => cfg.xiaomi_mimo_default_voice.as_str(),
    }
}

fn select_model_for_protocol(
    ch: &ChannelRecord,
    requested: Option<&str>,
    default_model: &str,
) -> String {
    let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_model.to_string();
    };
    let lower = raw.to_ascii_lowercase();
    match ch.protocol {
        ProtocolKind::Gemini => {
            if lower.starts_with("gemini-") {
                raw.to_string()
            } else {
                default_model.to_string()
            }
        }
        ProtocolKind::OpenAi => {
            if lower.starts_with("openai/") {
                raw[7..].trim().to_string()
            } else if ch.passthrough_models()
                || lower.starts_with("gpt-transcribe")
                || (lower.starts_with("gpt-4o") && lower.contains("transcribe"))
            {
                raw.to_string()
            } else {
                default_model.to_string()
            }
        }
        ProtocolKind::MiniMax => {
            if lower.starts_with("speech-") || lower.starts_with("asr-") {
                raw.to_string()
            } else {
                default_model.to_string()
            }
        }
        ProtocolKind::DashScope => String::new(),
        ProtocolKind::XiaomiMimo => {
            if lower.starts_with("xiaomi/") {
                raw[7..].trim().to_string()
            } else if lower.starts_with("mimo-") {
                raw.to_string()
            } else {
                default_model.to_string()
            }
        }
    }
}

pub fn provider_label(ch: &ChannelRecord) -> String {
    if ch.protocol == ProtocolKind::MiniMax && ch.name == "minimax-default" {
        "minimax".to_string()
    } else {
        format!("{}:{}", ch.protocol.as_str(), ch.name)
    }
}

pub fn estimate_tts_cost_usd(
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    req: &CanonicalTtsRequest,
    utc_year: i32,
) -> f64 {
    let model = effective_tts_model(ch, cfg, req.requested_model.as_deref());
    let chars = req.text.chars().count();
    match ch.protocol {
        ProtocolKind::Gemini => crate::gemini::estimate_tts_cost_usd(chars, &model, utc_year),
        ProtocolKind::OpenAi => crate::openai_upstream::estimate_tts_cost_usd(chars, &model),
        ProtocolKind::XiaomiMimo => (chars as f64 / 1000.0) * 0.002,
        ProtocolKind::MiniMax | ProtocolKind::DashScope => 0.0,
    }
}

pub fn estimate_stt_cost_usd(
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    req: &CanonicalSttRequest,
    utc_year: i32,
) -> f64 {
    let model = effective_stt_model(ch, cfg, req.requested_model.as_deref());
    let bytes = req.audio.len();
    match ch.protocol {
        ProtocolKind::Gemini => crate::gemini::estimate_stt_cost_usd(bytes, &model, utc_year),
        ProtocolKind::OpenAi => crate::openai_upstream::estimate_stt_cost_usd(bytes, &model),
        ProtocolKind::XiaomiMimo => ((bytes as f64 / 24_000.0).max(1.0) / 60.0) * 0.002,
        ProtocolKind::MiniMax | ProtocolKind::DashScope => 0.0,
    }
}

pub async fn synthesize_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    req: &CanonicalTtsRequest,
    utc_year: i32,
    override_model: Option<&str>,
    override_voice: Option<&str>,
) -> Result<(CanonicalTtsResponse, UsageCharge), ProviderError> {
    let model = override_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| effective_tts_model(ch, cfg, req.requested_model.as_deref()));
    let requested_voice = override_voice
        .filter(|s| !s.trim().is_empty())
        .or(req.voice.as_deref());

    match ch.protocol {
        ProtocolKind::Gemini => {
            gemini::synthesize_sync(http, ch, cfg, &model, requested_voice, req, utc_year).await
        }
        ProtocolKind::OpenAi => {
            openai::synthesize_sync(http, ch, cfg, &model, requested_voice, req).await
        }
        ProtocolKind::MiniMax => {
            minimax::synthesize_sync(http, ch, cfg, &model, requested_voice, req).await
        }
        ProtocolKind::DashScope => Err(ProviderError::Upstream("DashScope requires realtime WebSocket".into())),
        ProtocolKind::XiaomiMimo => {
            xiaomi_mimo::synthesize_sync(http, ch, cfg, &model, requested_voice, req).await
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn synthesize_stream(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    req: &CanonicalTtsRequest,
    utc_year: i32,
    override_model: Option<&str>,
    override_voice: Option<&str>,
    tx: mpsc::Sender<TtsStreamEvent>,
) -> (String, String) {
    let model = override_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| effective_tts_model(ch, cfg, req.requested_model.as_deref()));
    let requested_voice = override_voice
        .filter(|s| !s.trim().is_empty())
        .or(req.voice.as_deref());

    match ch.protocol {
        ProtocolKind::Gemini => {
            gemini::synthesize_stream(http, ch, cfg, &model, requested_voice, req, utc_year, tx)
                .await
        }
        ProtocolKind::OpenAi => {
            openai::synthesize_stream(http, ch, cfg, &model, requested_voice, req, tx).await
        }
        ProtocolKind::MiniMax => {
            minimax::synthesize_stream(http, ch, cfg, &model, requested_voice, req, tx).await
        }
        ProtocolKind::DashScope => {
            let _ = tx.send(TtsStreamEvent::Error {
                is_quota: false,
                message: "DashScope requires realtime WebSocket".into(),
            }).await;
            (String::new(), String::new())
        }
        ProtocolKind::XiaomiMimo => {
            xiaomi_mimo::synthesize_stream(http, ch, cfg, &model, requested_voice, req, tx).await
        }
    }
}

pub async fn transcribe_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    req: &CanonicalSttRequest,
    utc_year: i32,
    override_model: Option<&str>,
) -> Result<(CanonicalSttResponse, UsageCharge), ProviderError> {
    let model = override_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| effective_stt_model(ch, cfg, req.requested_model.as_deref()));

    match ch.protocol {
        ProtocolKind::Gemini => gemini::transcribe_sync(http, ch, cfg, &model, req, utc_year).await,
        ProtocolKind::OpenAi => openai::transcribe_sync(http, ch, cfg, &model, req).await,
        ProtocolKind::MiniMax => minimax::transcribe_sync(http, ch, cfg, &model, req).await,
        ProtocolKind::DashScope => Err(ProviderError::Upstream("DashScope requires realtime WebSocket".into())),
        ProtocolKind::XiaomiMimo => {
            xiaomi_mimo::transcribe_sync(http, ch, cfg, &model, req).await
        }
    }
}

pub async fn probe_channel(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
) -> Result<(String, u64), String> {
    let base = effective_base(ch, cfg);
    match ch.protocol {
        ProtocolKind::Gemini => {
            let model = effective_stt_model(ch, cfg, None);
            let ms = crate::gemini::probe_key(http, base, &ch.api_key, &model).await?;
            Ok((model, ms))
        }
        ProtocolKind::OpenAi => {
            let ms = crate::openai_upstream::probe_key(http, base, &ch.api_key).await?;
            Ok((base.to_string(), ms))
        }
        ProtocolKind::MiniMax => {
            let model = effective_tts_model(ch, cfg, None);
            let ms = minimax::probe(http, base, &ch.api_key, &model, effective_default_voice(ch, cfg)).await?;
            Ok((model, ms))
        }
        ProtocolKind::DashScope => Err("DashScope requires realtime WebSocket".into()),
        ProtocolKind::XiaomiMimo => {
            let ms = xiaomi_mimo::probe(http, base, &ch.api_key).await?;
            Ok((base.to_string(), ms))
        }
    }
}

/// True async streaming SSE `data:` JSON reader that yields each event immediately as bytes arrive.
pub struct SseJsonReader {
    stream: std::pin::Pin<Box<dyn futures_core::Stream<Item = reqwest::Result<axum::body::Bytes>> + Send>>,
    buf: Vec<u8>,
    event_data_lines: Vec<String>,
    done: bool,
}

impl SseJsonReader {
    pub fn new(resp: reqwest::Response) -> Self {
        Self {
            stream: Box::pin(resp.bytes_stream()),
            buf: Vec::with_capacity(8192),
            event_data_lines: Vec::new(),
            done: false,
        }
    }

    pub async fn next_json(&mut self) -> Option<Result<Value, String>> {
        if self.done {
            return None;
        }
        loop {
            while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = self.buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw_line)
                    .trim_end_matches(&['\r', '\n'][..])
                    .to_string();

                if line.is_empty() {
                    if !self.event_data_lines.is_empty() {
                        let joined = self.event_data_lines.join("\n");
                        self.event_data_lines.clear();
                        if joined.trim() == "[DONE]" {
                            self.done = true;
                            return None;
                        }
                        if let Ok(val) = serde_json::from_str::<Value>(&joined) {
                            return Some(Ok(val));
                        }
                    }
                    continue;
                }

                if line.starts_with(':') || line.starts_with("event:") || line.starts_with("id:") {
                    continue;
                }
                if let Some(rest) = line.strip_prefix("data:") {
                    let trimmed = rest.strip_prefix(' ').unwrap_or(rest);
                    if trimmed.trim() == "[DONE]" {
                        self.done = true;
                        return None;
                    }
                    self.event_data_lines.push(trimmed.to_string());
                    if self.event_data_lines.len() == 1 {
                        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                            self.event_data_lines.clear();
                            return Some(Ok(val));
                        }
                    }
                }
            }

            match self.stream.next().await {
                Some(Ok(chunk)) => {
                    self.buf.extend_from_slice(&chunk);
                }
                Some(Err(e)) => {
                    self.done = true;
                    return Some(Err(format!("stream read failed: {e}")));
                }
                None => {
                    self.done = true;
                    if !self.buf.is_empty() {
                        let tail = String::from_utf8_lossy(&self.buf).trim().to_string();
                        self.buf.clear();
                        if let Some(rest) = tail.strip_prefix("data:") {
                            let trimmed = rest.trim();
                            if trimmed != "[DONE]" {
                                if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                                    return Some(Ok(val));
                                }
                            }
                        }
                    }
                    if !self.event_data_lines.is_empty() {
                        let joined = std::mem::take(&mut self.event_data_lines).join("\n");
                        if joined.trim() != "[DONE]" {
                            if let Ok(val) = serde_json::from_str::<Value>(&joined) {
                                return Some(Ok(val));
                            }
                        }
                    }
                    return None;
                }
            }
        }
    }
}

/// Emit a whole audio buffer in clean 16 KiB deltas (used after ffmpeg transcode fallback).
pub async fn emit_chunked_audio(
    tx: &mpsc::Sender<TtsStreamEvent>,
    bytes: Vec<u8>,
    format: &str,
    content_type: &str,
) {
    for slice in bytes.chunks(16 * 1024) {
        if tx
            .send(TtsStreamEvent::AudioDelta {
                bytes: slice.to_vec(),
                format: format.to_string(),
                content_type: content_type.to_string(),
            })
            .await
            .is_err()
        {
            break;
        }
    }
}
