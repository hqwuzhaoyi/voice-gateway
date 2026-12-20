//! OpenAI and OpenAI-compatible upstream adapter for `/audio/speech` and
//! `/audio/transcriptions`, with budget estimation, error classification, and probes.

use reqwest::StatusCode;
use serde_json::{json, Value};

use crate::gemini::{content_type_for, UsageCharge};

pub const OPENAI_PREBUILT_VOICES: &[&str] = &[
    "alloy", "ash", "ballad", "cedar", "coral", "echo", "fable", "marin", "nova", "onyx", "sage",
    "shimmer", "verse",
];

#[derive(Debug)]
pub enum OpenAiError {
    /// Upstream indicated billing/credit exhaustion for this key.
    QuotaDepleted(String),
    /// Transient rate limit (RPM/TPM) or upstream/network error; safe to retry next key/provider.
    Upstream(crate::providers::UpstreamError),
}

impl std::fmt::Display for OpenAiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenAiError::QuotaDepleted(m) => write!(f, "quota depleted: {m}"),
            OpenAiError::Upstream(m) => write!(f, "{m}"),
        }
    }
}

pub struct OpenAiTtsAudio {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub charge: UsageCharge,
}

pub struct OpenAiSttTranscript {
    pub body: Value,
    pub text: String,
    pub charge: UsageCharge,
}

/// Normalize OpenAI-compatible base URL: trims trailing slashes and appends `/v1`
/// only when no path segment is present (e.g. `https://api.openai.com` -> `.../v1`,
/// while `http://host:3425/v1` or `http://host/custom/v1` is preserved).
pub fn normalize_openai_base(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return "https://api.openai.com/v1".to_string();
    }
    if let Some(scheme_idx) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_idx + 3..];
        if after_scheme.contains('/') {
            trimmed.to_string()
        } else {
            format!("{trimmed}/v1")
        }
    } else if trimmed.contains('/') {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

/// Resolve client `voice` into a valid OpenAI prebuilt voice; Gemini/MiniMax/unknown
/// names fall back to `default_voice` (defaulting to `"coral"`).
pub fn resolve_openai_voice(requested: Option<&str>, default_voice: &str) -> String {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(canonical) = OPENAI_PREBUILT_VOICES
            .iter()
            .find(|v| v.eq_ignore_ascii_case(raw))
        {
            return (*canonical).to_string();
        }
    }
    OPENAI_PREBUILT_VOICES
        .iter()
        .find(|v| v.eq_ignore_ascii_case(default_voice.trim()))
        .copied()
        .unwrap_or("coral")
        .to_string()
}

pub fn classify_http_error(status: StatusCode, body: &str) -> OpenAiError {
    let lower = body.to_lowercase();
    let is_depleted = status == StatusCode::PAYMENT_REQUIRED
        || lower.contains("insufficient_quota")
        || lower.contains("billing_hard_limit_reached")
        || lower.contains("account_deactivated")
        || lower.contains("hard_limit_reached");
    let snippet: String = body.chars().take(240).collect();
    if is_depleted {
        OpenAiError::QuotaDepleted(format!("HTTP {}: {snippet}", status.as_u16()))
    } else {
        OpenAiError::Upstream(crate::providers::UpstreamError::http(status, body))
    }
}

pub fn estimate_tts_cost_usd(input_chars: usize, model: &str) -> f64 {
    let m = model.trim().to_ascii_lowercase();
    let chars = (input_chars as f64).max(1.0);
    let est = if m == "tts-1" {
        chars * 15.0 / 1_000_000.0
    } else if m == "tts-1-hd" {
        chars * 30.0 / 1_000_000.0
    } else if m.contains("gpt-4o-mini-tts") {
        (chars * 0.60 + chars * 7.0 * 12.0) / 1_000_000.0
    } else {
        chars * 30.0 / 1_000_000.0
    };
    est.max(0.0001)
}

pub fn estimate_stt_cost_usd(audio_bytes: usize, model: &str) -> f64 {
    let m = model.trim().to_ascii_lowercase();
    let est_secs = ((audio_bytes as f64) / 4096.0).max(5.0);
    let per_min = if m.contains("gpt-4o-mini-transcribe") {
        0.003
    } else {
        0.006
    };
    ((est_secs / 60.0) * per_min).max(0.0001)
}

pub fn calculate_stt_cost_usd(payload: &Value, audio_bytes: usize, model: &str) -> UsageCharge {
    let m = model.trim().to_ascii_lowercase();
    if let Some(usage) = payload.get("usage") {
        let usage_type = usage.get("type").and_then(Value::as_str).unwrap_or("");
        if usage_type.eq_ignore_ascii_case("tokens") {
            let in_tok = usage.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let out_tok = usage.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
            let (in_rate, out_rate) = if m.contains("gpt-4o-mini-transcribe") {
                (3.0, 5.0)
            } else {
                (6.0, 10.0)
            };
            let cost_usd = (in_tok as f64 * in_rate + out_tok as f64 * out_rate) / 1_000_000.0;
            return UsageCharge {
                cost_usd: cost_usd.max(0.0001),
                input_tokens: in_tok,
                output_tokens: out_tok,
            };
        }
        if let Some(secs) = usage.get("seconds").and_then(Value::as_f64) {
            let per_min = if m.contains("gpt-4o-mini-transcribe") {
                0.003
            } else {
                0.006
            };
            return UsageCharge {
                cost_usd: ((secs.max(1.0) / 60.0) * per_min).max(0.0001),
                input_tokens: 0,
                output_tokens: 0,
            };
        }
    }

    if let Some(duration) = payload.get("duration").and_then(Value::as_f64) {
        let per_min = if m.contains("gpt-4o-mini-transcribe") {
            0.003
        } else {
            0.006
        };
        return UsageCharge {
            cost_usd: ((duration.max(1.0) / 60.0) * per_min).max(0.0001),
            input_tokens: 0,
            output_tokens: 0,
        };
    }

    UsageCharge {
        cost_usd: estimate_stt_cost_usd(audio_bytes, model),
        input_tokens: 0,
        output_tokens: 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn synthesize(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    model: &str,
    input: &str,
    voice: &str,
    speed: Option<f64>,
    format: &str,
) -> Result<OpenAiTtsAudio, OpenAiError> {
    let url = format!("{}/audio/speech", normalize_openai_base(base));
    let mut body = json!({
        "model": model,
        "input": input,
        "voice": voice,
        "response_format": format,
    });
    if let Some(sp) = speed {
        body["speed"] = json!(sp.clamp(0.25, 4.0));
    }

    let resp = http
        .post(&url)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| OpenAiError::Upstream(format!("openai TTS request failed: {e}").into()))?;

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        return Err(classify_http_error(status, &err_body));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| content_type_for(format).to_string());
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| OpenAiError::Upstream(format!("openai TTS read failed: {e}").into()))?
        .to_vec();

    if bytes.is_empty() {
        return Err(OpenAiError::Upstream(
            "openai TTS returned empty audio".into(),
        ));
    }

    let cost_usd = estimate_tts_cost_usd(input.chars().count(), model);
    Ok(OpenAiTtsAudio {
        bytes,
        content_type,
        charge: UsageCharge {
            cost_usd,
            input_tokens: input.chars().count() as u64,
            output_tokens: 0,
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn transcribe(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    model: &str,
    audio: &[u8],
    filename: &str,
    content_type: Option<&str>,
    language: Option<&str>,
    prompt: Option<&str>,
    verbose: bool,
) -> Result<OpenAiSttTranscript, OpenAiError> {
    let url = format!("{}/audio/transcriptions", normalize_openai_base(base));
    let part = reqwest::multipart::Part::bytes(audio.to_vec())
        .file_name(filename.to_string())
        .mime_str(content_type.unwrap_or("application/octet-stream"))
        .map_err(|e| OpenAiError::Upstream(format!("invalid upload mime: {e}").into()))?;

    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .part("file", part);
    if let Some(lang) = language.map(str::trim).filter(|s| !s.is_empty()) {
        form = form.text("language", lang.to_string());
    }
    if let Some(p) = prompt.map(str::trim).filter(|s| !s.is_empty()) {
        form = form.text("prompt", p.to_string());
    }
    if verbose {
        form = form.text("response_format", "verbose_json".to_string());
    }

    let resp = http
        .post(&url)
        .bearer_auth(api_key)
        .multipart(form)
        .send()
        .await
        .map_err(|e| OpenAiError::Upstream(format!("openai STT request failed: {e}").into()))?;

    let status = resp.status();
    let resp_text = resp
        .text()
        .await
        .map_err(|e| OpenAiError::Upstream(format!("openai STT read failed: {e}").into()))?;

    if !status.is_success() {
        return Err(classify_http_error(status, &resp_text));
    }

    let payload: Value = serde_json::from_str(&resp_text)
        .map_err(|e| OpenAiError::Upstream(format!("openai STT invalid JSON: {e}").into()))?;
    let text = payload
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| OpenAiError::Upstream("openai STT response missing 'text' field".into()))?
        .to_string();

    let charge = calculate_stt_cost_usd(&payload, audio.len(), model);
    let body = if verbose {
        payload
    } else {
        json!({ "text": text })
    };

    Ok(OpenAiSttTranscript { body, text, charge })
}

/// Lightweight zero-cost connectivity & Bearer token check (`GET /v1/models`).
pub async fn probe_key(http: &reqwest::Client, base: &str, api_key: &str) -> Result<u64, String> {
    let url = format!("{}/models", normalize_openai_base(base));
    let started = std::time::Instant::now();
    let resp = http
        .get(&url)
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = resp.status();
    if status.is_success() {
        Ok(latency_ms)
    } else {
        let body = resp.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(200).collect();
        Err(format!("HTTP {}: {snippet}", status.as_u16()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_base_handles_root_and_v1_paths() {
        assert_eq!(
            normalize_openai_base("https://api.openai.com"),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_openai_base("https://api.openai.com/"),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_openai_base("https://api.openai.com/v1/"),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            normalize_openai_base("http://192.168.2.27:3425/v1"),
            "http://192.168.2.27:3425/v1"
        );
    }

    #[test]
    fn voice_resolution_maps_openai_and_defaults_foreign() {
        assert_eq!(resolve_openai_voice(Some("Coral"), "nova"), "coral");
        assert_eq!(resolve_openai_voice(Some("nova"), "coral"), "nova");
        assert_eq!(resolve_openai_voice(Some("Aoede"), "coral"), "coral");
        assert_eq!(resolve_openai_voice(Some("shaonv"), "shimmer"), "shimmer");
        assert_eq!(resolve_openai_voice(None, "unknown"), "coral");
    }

    #[test]
    fn error_classification_separates_rate_limit_and_quota() {
        let rate_limit = classify_http_error(
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"code":"rate_limit_exceeded","message":"Rate limit reached"}}"#,
        );
        assert!(matches!(rate_limit, OpenAiError::Upstream(_)));

        let depleted = classify_http_error(
            StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#,
        );
        assert!(matches!(depleted, OpenAiError::QuotaDepleted(_)));

        let e402 = classify_http_error(StatusCode::PAYMENT_REQUIRED, r#"{"error":"payment"}"#);
        assert!(matches!(e402, OpenAiError::QuotaDepleted(_)));
    }

    #[test]
    fn cost_calculation_handles_tts_and_stt_usage_shapes() {
        // tts-1: 1000 chars @ $15 / 1M = $0.015
        assert!((estimate_tts_cost_usd(1000, "tts-1") - 0.015).abs() < 1e-9);
        // tts-1-hd: 1000 chars @ $30 / 1M = $0.030
        assert!((estimate_tts_cost_usd(1000, "tts-1-hd") - 0.03).abs() < 1e-9);

        let token_stt = json!({
            "text": "hello",
            "usage": { "type": "tokens", "input_tokens": 1000, "output_tokens": 200 }
        });
        let c = calculate_stt_cost_usd(&token_stt, 8000, "gpt-4o-mini-transcribe");
        // 1000 * 3.0 / 1M + 200 * 5.0 / 1M = 0.003 + 0.001 = 0.004
        assert!((c.cost_usd - 0.004).abs() < 1e-9);
        assert_eq!(c.input_tokens, 1000);
        assert_eq!(c.output_tokens, 200);
    }
}
