//! Xiaomi MiMo (`mimo-v2.5-tts` / `mimo-v2.6-pro`) upstream adapter over OpenAI Chat Completions format.

use std::time::Instant;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    TtsStreamEvent,
};
use crate::gemini::{content_type_for, infer_audio_mime, transcode_audio, UsageCharge};
use crate::openai_upstream::normalize_openai_base;
use crate::providers::{
    effective_base, effective_default_voice, provider_label, ProviderError, SseJsonReader,
};
use crate::store::{ChannelRecord, RuntimeConfig};

pub const MIMO_VOICES: &[&str] = &[
    "mimo_default",
    "冰糖",
    "茉莉",
    "苏打",
    "白桦",
    "Mia",
    "Chloe",
    "Milo",
    "Dean",
];

pub fn resolve_mimo_voice(requested: Option<&str>, default_voice: &str) -> String {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = MIMO_VOICES.iter().find(|v| v.eq_ignore_ascii_case(raw)) {
            return (*found).to_string();
        }
    }
    MIMO_VOICES
        .iter()
        .find(|v| v.eq_ignore_ascii_case(default_voice.trim()))
        .copied()
        .unwrap_or("冰糖")
        .to_string()
}

fn classify_http_error(status: StatusCode, body: &str) -> ProviderError {
    let lower = body.to_ascii_lowercase();
    let snippet: String = body.chars().take(240).collect();
    if status == StatusCode::PAYMENT_REQUIRED
        || lower.contains("insufficient_quota")
        || lower.contains("insufficient_balance")
        || lower.contains("billing")
    {
        ProviderError::QuotaDepleted(format!("xiaomi_mimo HTTP {}: {snippet}", status.as_u16()))
    } else {
        ProviderError::Upstream(crate::providers::UpstreamError::http(status, body))
    }
}

fn mimo_audio_format(target_format: &str) -> &'static str {
    match target_format {
        "mp3" => "mp3",
        "wav" => "wav",
        "pcm" => "pcm16",
        // Request WAV and transcode locally when client asks for opus / flac
        _ => "wav",
    }
}

fn build_tts_payload(
    model: &str,
    text: &str,
    instructions: Option<&str>,
    voice: &str,
    format: &str,
    stream: bool,
) -> Value {
    let mut messages = Vec::new();
    if let Some(inst) = instructions.map(str::trim).filter(|s| !s.is_empty()) {
        messages.push(json!({ "role": "user", "content": inst }));
    }
    messages.push(json!({ "role": "assistant", "content": text }));

    let mut payload = json!({
        "model": model,
        "messages": messages,
        "stream": stream,
    });
    if !model.to_ascii_lowercase().contains("voicedesign") {
        payload["audio"] = json!({
            "format": format,
            "voice": voice,
        });
    } else {
        payload["audio"] = json!({ "format": format });
    }
    payload
}

pub async fn probe(http: &reqwest::Client, base: &str, api_key: &str) -> Result<u64, String> {
    let start = Instant::now();
    let url = format!("{}/models", normalize_openai_base(base));
    let resp = http
        .get(&url)
        .bearer_auth(api_key)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            body.chars().take(180).collect::<String>()
        ));
    }
    Ok(start.elapsed().as_millis() as u64)
}

pub async fn synthesize_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    model: &str,
    requested_voice: Option<&str>,
    req: &CanonicalTtsRequest,
) -> Result<(CanonicalTtsResponse, UsageCharge), ProviderError> {
    let base = effective_base(ch, cfg);
    let voice_name = resolve_mimo_voice(requested_voice, effective_default_voice(ch, cfg));
    let url = format!("{}/chat/completions", normalize_openai_base(base));
    let up_fmt = mimo_audio_format(&req.format);
    let body = build_tts_payload(
        model,
        &req.text,
        req.instructions.as_deref(),
        &voice_name,
        up_fmt,
        false,
    );

    let resp = http
        .post(&url)
        .bearer_auth(&ch.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo TTS request failed: {e}").into()))?;

    let status = resp.status();
    let resp_text = resp
        .text()
        .await
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo TTS read failed: {e}").into()))?;
    if !status.is_success() {
        return Err(classify_http_error(status, &resp_text));
    }

    let payload: Value = serde_json::from_str(&resp_text)
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo TTS invalid JSON: {e}").into()))?;
    let b64_audio = payload
        .pointer("/choices/0/message/audio/data")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ProviderError::Upstream("xiaomi_mimo response missing choices[0].message.audio.data".into())
        })?;

    let raw_bytes = BASE64
        .decode(b64_audio)
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo invalid base64 audio: {e}").into()))?;
    if raw_bytes.is_empty() {
        return Err(ProviderError::Upstream("xiaomi_mimo returned empty audio".into()));
    }

    let src_mime = match up_fmt {
        "mp3" => "audio/mpeg",
        "pcm16" => "audio/pcm;rate=24000",
        _ => "audio/wav",
    };
    let (out_bytes, ct) = if up_fmt == req.format || (up_fmt == "pcm16" && req.format == "pcm") {
        (raw_bytes, content_type_for(&req.format).to_string())
    } else {
        let (b, c) = transcode_audio(&raw_bytes, src_mime, &req.format)
            .await
            .map_err(|e| ProviderError::Upstream(format!("audio transcode failed: {e}").into()))?;
        (b, c.to_string())
    };

    let in_tok = payload
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(req.text.chars().count() as u64);
    let out_tok = payload
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cost_usd = (req.text.chars().count() as f64 / 1000.0) * 0.002;
    let charge = UsageCharge {
        cost_usd,
        input_tokens: in_tok,
        output_tokens: out_tok,
    };

    Ok((
        CanonicalTtsResponse {
            bytes: out_bytes,
            format: req.format.clone(),
            content_type: ct,
            provider: provider_label(ch),
            resolved_model: model.to_string(),
            resolved_voice: voice_name,
            latency_ms: 0,
            input_tokens: charge.input_tokens,
            output_tokens: charge.output_tokens,
            cost_usd: charge.cost_usd,
            fallback_used: false,
        },
        charge,
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn synthesize_stream(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    model: &str,
    requested_voice: Option<&str>,
    req: &CanonicalTtsRequest,
    tx: mpsc::Sender<TtsStreamEvent>,
) -> (String, String) {
    let base = effective_base(ch, cfg);
    let voice_name = resolve_mimo_voice(requested_voice, effective_default_voice(ch, cfg));
    let url = format!("{}/chat/completions", normalize_openai_base(base));
    let stream_fmt = match req.format.as_str() {
        "mp3" => "mp3",
        "wav" => "wav",
        _ => "pcm16",
    };
    let out_fmt = if stream_fmt == "pcm16" {
        "pcm"
    } else {
        stream_fmt
    };
    let out_ct = content_type_for(out_fmt).to_string();

    let body = build_tts_payload(
        model,
        &req.text,
        req.instructions.as_deref(),
        &voice_name,
        stream_fmt,
        true,
    );

    let resp = match http
        .post(&url)
        .bearer_auth(&ch.api_key)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = tx
                .send(TtsStreamEvent::Error {
                    is_quota: false,
                    message: format!("xiaomi_mimo stream request failed: {e}").into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        let mapped = classify_http_error(status, &err_body);
        let (is_quota, message) = match mapped {
            ProviderError::QuotaDepleted(m) => (true, m.into()),
            ProviderError::TooLarge(m) | ProviderError::Upstream(m) => (false, m),
        };
        let _ = tx.send(TtsStreamEvent::Error { is_quota, message }).await;
        return (model.to_string(), voice_name);
    }

    let mut sent_any = false;
    let mut in_tok = req.text.chars().count() as u64;
    let mut out_tok = 0u64;
    let mut reader = SseJsonReader::new(resp);

    while let Some(ev) = reader.next_json().await {
        let val = match ev {
            Ok(v) => v,
            Err(err) => {
                let _ = tx.send(TtsStreamEvent::Error { is_quota: false, message: err.into() }).await;
                return (model.to_string(), voice_name);
            }
        };
        if let Some(u) = val.get("usage") {
            if let Some(i) = u.get("prompt_tokens").and_then(Value::as_u64) {
                in_tok = i;
            }
            if let Some(o) = u.get("completion_tokens").and_then(Value::as_u64) {
                out_tok = o;
            }
        }
        if let Some(b64) = val
            .pointer("/choices/0/delta/audio/data")
            .and_then(Value::as_str)
        {
            if let Ok(decoded) = BASE64.decode(b64.trim()) {
                if !decoded.is_empty() {
                    sent_any = true;
                    if tx
                        .send(TtsStreamEvent::AudioDelta {
                            bytes: decoded,
                            format: out_fmt.to_string(),
                            content_type: out_ct.clone(),
                        })
                        .await
                        .is_err()
                    {
                        return (model.to_string(), voice_name);
                    }
                }
            }
        }
    }

    if !sent_any {
        let _ = tx
            .send(TtsStreamEvent::Error {
                is_quota: false,
                message: "xiaomi_mimo SSE stream produced no audio chunks".into(),
            })
            .await;
        return (model.to_string(), voice_name);
    }

    let cost_usd = (req.text.chars().count() as f64 / 1000.0) * 0.002;
    let _ = tx
        .send(TtsStreamEvent::Done {
            input_tokens: in_tok,
            output_tokens: out_tok,
            cost_usd,
        })
        .await;
    (model.to_string(), voice_name)
}

pub async fn transcribe_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    model: &str,
    req: &CanonicalSttRequest,
) -> Result<(CanonicalSttResponse, UsageCharge), ProviderError> {
    let base = effective_base(ch, cfg);
    let url = format!("{}/chat/completions", normalize_openai_base(base));
    let mime = infer_audio_mime(req.content_type.as_deref(), &req.filename);
    let data_uri = format!("data:{mime};base64,{}", BASE64.encode(&req.audio));

    let lower = model.to_ascii_lowercase();
    let native_asr = lower.starts_with("mimo-") && lower.contains("-asr");
    let mut content = vec![json!({"type":"input_audio", "input_audio":{"data":data_uri}})];
    if !native_asr {
        let mut prompt =
            "Transcribe the spoken words in this audio accurately and verbatim. Return ONLY the transcript text."
                .to_string();
        if let Some(lang) = req.language.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            prompt.push_str(&format!(" Primary language: {lang}."));
        }
        if let Some(hint) = req.prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            prompt.push_str(&format!(" Context: {hint}"));
        }
        content.push(json!({"type":"text", "text":prompt}));
    }
    let mut body = json!({
        "model": model,
        "messages": [{"role":"user", "content":content}]
    });
    if native_asr {
        if let Some(language) = &req.language {
            body["asr_options"] = json!({"language":language});
        }
    }

    let resp = http
        .post(&url)
        .bearer_auth(&ch.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo STT request failed: {e}").into()))?;

    let status = resp.status();
    let resp_text = resp
        .text()
        .await
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo STT read failed: {e}").into()))?;
    if !status.is_success() {
        return Err(classify_http_error(status, &resp_text));
    }

    let payload: Value = serde_json::from_str(&resp_text)
        .map_err(|e| ProviderError::Upstream(format!("xiaomi_mimo STT invalid JSON: {e}").into()))?;
    let text = payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| ProviderError::Upstream("MiMo STT response missing content".into()))?
        .to_string();

    let in_tok = payload
        .pointer("/usage/prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let out_tok = payload
        .pointer("/usage/completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cost_usd = ((req.audio.len() as f64 / 24_000.0).max(1.0) / 60.0) * 0.002;
    let charge = UsageCharge {
        cost_usd,
        input_tokens: in_tok,
        output_tokens: out_tok,
    };

    let body = if req.verbose {
        json!({
            "task": "transcribe",
            "language": req.language,
            "duration": 0.0,
            "text": text,
            "segments": [],
        })
    } else {
        json!({ "text": text })
    };

    Ok((
        CanonicalSttResponse {
            text,
            body,
            provider: provider_label(ch),
            resolved_model: model.to_string(),
            latency_ms: 0,
            input_tokens: charge.input_tokens,
            output_tokens: charge.output_tokens,
            cost_usd: charge.cost_usd,
            fallback_used: false,
        },
        charge,
    ))
}
