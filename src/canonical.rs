//! Canonical Intermediate Representation (IR) for multi-protocol TTS & STT routing.

use std::fmt;

use axum::body::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// HTTP routing order only. WebSocket-only channels use dedicated routes.
pub const HTTP_PROTOCOLS: [&str; 4] = ["gemini", "minimax", "openai", "xiaomi_mimo"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    Gemini,
    OpenAi,
    MiniMax,
    XiaomiMimo,
    #[serde(rename = "dashscope")]
    DashScope,
}

impl ProtocolKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DashScope => "dashscope",
            ProtocolKind::Gemini => "gemini",
            ProtocolKind::OpenAi => "openai",
            ProtocolKind::MiniMax => "minimax",
            ProtocolKind::XiaomiMimo => "xiaomi_mimo",
        }
    }

    pub fn from_http(raw: &str) -> Option<Self> {
        Self::from_str_loose(raw).filter(|p| HTTP_PROTOCOLS.contains(&p.as_str()))
    }

    pub fn from_str_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "dashscope" => Some(Self::DashScope),
            "gemini" | "google" => Some(ProtocolKind::Gemini),
            "openai" | "oai" => Some(ProtocolKind::OpenAi),
            "minimax" | "mm" => Some(ProtocolKind::MiniMax),
            "xiaomi_mimo" | "xiaomi-mimo" | "mimo" | "xiaomi" => Some(ProtocolKind::XiaomiMimo),
            _ => None,
        }
    }

    pub const fn default_base_url(self) -> &'static str {
        match self {
            Self::DashScope => "https://dashscope.aliyuncs.com",
            ProtocolKind::Gemini => "https://generativelanguage.googleapis.com",
            ProtocolKind::OpenAi => "https://api.openai.com/v1",
            ProtocolKind::MiniMax => "https://api.minimaxi.com",
            ProtocolKind::XiaomiMimo => "https://api.xiaomimimo.com/v1",
        }
    }

    pub const fn default_tts_model(self) -> &'static str {
        match self {
            Self::DashScope => "",
            ProtocolKind::Gemini => "gemini-3.8-flash-tts",
            ProtocolKind::OpenAi => "",
            ProtocolKind::MiniMax => "speech-2.8-turbo",
            ProtocolKind::XiaomiMimo => "mimo-v2.5-tts",
        }
    }

    pub const fn default_capabilities(self) -> &'static str {
        match self {
            Self::DashScope => "realtime",
            ProtocolKind::OpenAi => "stt",
            ProtocolKind::Gemini | ProtocolKind::MiniMax | ProtocolKind::XiaomiMimo => "tts,stt",
        }
    }

    pub const fn default_stt_model(self) -> &'static str {
        match self {
            Self::DashScope => "",
            ProtocolKind::Gemini => "gemini-3.8-flash",
            ProtocolKind::OpenAi => "gpt-transcribe",
            ProtocolKind::MiniMax => "asr-1.0",
            ProtocolKind::XiaomiMimo => "mimo-v2.6-pro",
        }
    }

    pub const fn default_voice(self) -> &'static str {
        match self {
            Self::DashScope => "",
            ProtocolKind::Gemini => "Aoede",
            ProtocolKind::OpenAi => "coral",
            ProtocolKind::MiniMax => "female-shaonv",
            ProtocolKind::XiaomiMimo => "冰糖",
        }
    }
}

impl fmt::Display for ProtocolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Legacy OpenAI `/v1/audio/speech` TTS models scheduled for retirement on 2027-01-06.
pub fn is_deprecated_openai_tts_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower == "tts-1"
        || lower == "tts-1-hd"
        || lower == "gpt-4o-mini-tts"
        || lower.starts_with("gpt-4o-mini-tts-")
}

/// Normalize client-supplied audio format names (`pcm16` -> `pcm`, etc.).
pub fn normalize_audio_format(raw: Option<&str>) -> Result<String, String> {
    let fmt = raw.unwrap_or("mp3").trim().to_ascii_lowercase();
    let mapped = match fmt.as_str() {
        "" => "mp3",
        "pcm16" | "linear16" => "pcm",
        "ogg" | "ogg_opus" | "ogg/opus" => "opus",
        other => other,
    };
    if matches!(mapped, "mp3" | "wav" | "flac" | "pcm" | "opus") {
        Ok(mapped.to_string())
    } else {
        Err(format!(
            "unsupported audio format '{fmt}' (supported: mp3, wav, flac, pcm, pcm16, opus)"
        ))
    }
}

#[derive(Debug, Clone)]
pub struct CanonicalTtsRequest {
    pub text: String,
    pub instructions: Option<String>,
    pub requested_model: Option<String>,
    pub voice: Option<String>,
    pub speed: Option<f64>,
    pub format: String,
    pub inbound_protocol: ProtocolKind,
    pub client_token_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CanonicalTtsResponse {
    pub bytes: Vec<u8>,
    pub format: String,
    pub content_type: String,
    pub provider: String,
    pub resolved_model: String,
    pub resolved_voice: String,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub fallback_used: bool,
}

#[derive(Debug, Clone)]
pub struct CanonicalSttRequest {
    pub audio: Bytes,
    pub filename: String,
    pub content_type: Option<String>,
    pub requested_model: Option<String>,
    pub language: Option<String>,
    pub prompt: Option<String>,
    pub verbose: bool,
    pub response_format: Option<String>,
    pub inbound_protocol: ProtocolKind,
    pub client_token_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct CanonicalSttResponse {
    pub text: String,
    pub body: Value,
    pub provider: String,
    pub resolved_model: String,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub fallback_used: bool,
}

#[derive(Debug, Clone)]
pub enum TtsStreamEvent {
    AudioDelta {
        bytes: Vec<u8>,
        format: String,
        content_type: String,
    },
    Done {
        input_tokens: u64,
        output_tokens: u64,
        cost_usd: f64,
    },
    Error {
        is_quota: bool,
        message: crate::providers::UpstreamError,
    },
}
