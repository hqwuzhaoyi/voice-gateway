use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    TtsStreamEvent,
};
use crate::gemini::{self, GeminiError, UsageCharge};
use crate::providers::{
    effective_base, effective_default_voice, emit_chunked_audio, provider_label, ProviderError,
    SseJsonReader,
};
use crate::store::{ChannelRecord, RuntimeConfig};

fn map_gemini_error(err: GeminiError) -> ProviderError {
    match err {
        GeminiError::QuotaDepleted(m) => ProviderError::QuotaDepleted(m),
        GeminiError::TooLarge => ProviderError::TooLarge("audio too large for Gemini inline STT".into()),
        GeminiError::Upstream(m) => ProviderError::Upstream(m),
    }
}

pub async fn synthesize_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    model: &str,
    requested_voice: Option<&str>,
    req: &CanonicalTtsRequest,
    utc_year: i32,
) -> Result<(CanonicalTtsResponse, UsageCharge), ProviderError> {
    let base = effective_base(ch, cfg);
    let voice_name = gemini::resolve_gemini_voice(requested_voice, effective_default_voice(ch, cfg));
    let prompt_text = match req.instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(inst) => format!("[Style instruction: {inst}]\n{}", req.text),
        None => req.text.clone(),
    };

    let audio = gemini::synthesize(
        http,
        base,
        &ch.api_key,
        model,
        &prompt_text,
        &voice_name,
        utc_year,
    )
    .await
    .map_err(map_gemini_error)?;

    let (out_bytes, ct) = gemini::transcode_audio(&audio.bytes, &audio.mime_type, &req.format)
        .await
        .map_err(|e| ProviderError::Upstream(format!("audio transcode failed: {e}")))?;

    let charge = audio.charge;
    Ok((
        CanonicalTtsResponse {
            bytes: out_bytes,
            format: req.format.clone(),
            content_type: ct.to_string(),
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
    utc_year: i32,
    tx: mpsc::Sender<TtsStreamEvent>,
) -> (String, String) {
    let base = effective_base(ch, cfg);
    let voice_name = gemini::resolve_gemini_voice(requested_voice, effective_default_voice(ch, cfg));
    let url = format!("{base}/v1beta/models/{model}:streamGenerateContent?alt=sse");
    let prompt_text = match req.instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(inst) => format!("[Style instruction: {inst}]\n{}", req.text),
        None => req.text.clone(),
    };

    let body = json!({
        "contents": [{"parts": [{"text": prompt_text}]}],
        "generationConfig": {
            "responseModalities": ["AUDIO"],
            "speechConfig": {
                "voiceConfig": {
                    "prebuiltVoiceConfig": {
                        "voiceName": voice_name
                    }
                }
            }
        }
    });

    let resp = match http
        .post(&url)
        .header("x-goog-api-key", &ch.api_key)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            let _ = tx
                .send(TtsStreamEvent::Error {
                    is_quota: false,
                    message: format!("gemini stream request failed: {e}"),
                })
                .await;
            return (model.to_string(), voice_name);
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        let is_quota = status == reqwest::StatusCode::PAYMENT_REQUIRED
            || (status == reqwest::StatusCode::FORBIDDEN
                && err_body.to_ascii_lowercase().contains("prepayment"));
        let _ = tx
            .send(TtsStreamEvent::Error {
                is_quota,
                message: format!(
                    "gemini HTTP {}: {}",
                    status.as_u16(),
                    err_body.chars().take(240).collect::<String>()
                ),
            })
            .await;
        return (model.to_string(), voice_name);
    }

    let raw_pcm_direct = req.format == "pcm";
    let mut collected_raw: Vec<u8> = Vec::new();
    let mut seen_mime = "audio/L16;rate=24000".to_string();
    let mut final_usage: Option<Value> = None;
    let mut sent_pcm = false;
    let mut reader = SseJsonReader::new(resp);

    while let Some(ev) = reader.next_json().await {
        let val = match ev {
            Ok(v) => v,
            Err(err) => {
                let _ = tx.send(TtsStreamEvent::Error { is_quota: false, message: err }).await;
                return (model.to_string(), voice_name);
            }
        };
        if let Some(um) = val.get("usageMetadata") {
            final_usage = Some(um.clone());
        }
        if let Some(parts) = val
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for p in parts {
                if let Some(inline) = p.get("inlineData") {
                    if let Some(b64) = inline.get("data").and_then(Value::as_str) {
                        if let Some(m) = inline.get("mimeType").and_then(Value::as_str) {
                            seen_mime = m.to_string();
                        }
                        if let Ok(decoded) = BASE64.decode(b64.trim()) {
                            if !decoded.is_empty() {
                                if raw_pcm_direct {
                                    sent_pcm = true;
                                    if tx
                                        .send(TtsStreamEvent::AudioDelta {
                                            bytes: decoded,
                                            format: "pcm".into(),
                                            content_type: "audio/pcm".into(),
                                        })
                                        .await
                                        .is_err()
                                    {
                                        return (model.to_string(), voice_name);
                                    }
                                } else {
                                    collected_raw.extend_from_slice(&decoded);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if raw_pcm_direct {
        if !sent_pcm {
            let _ = tx
                .send(TtsStreamEvent::Error {
                    is_quota: false,
                    message: "gemini SSE stream contained no audio chunks".into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
    } else {
        if collected_raw.is_empty() {
            let _ = tx
                .send(TtsStreamEvent::Error {
                    is_quota: false,
                    message: "gemini SSE stream contained no audio".into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
        match gemini::transcode_audio(&collected_raw, &seen_mime, &req.format).await {
            Ok((out_bytes, ct)) => {
                emit_chunked_audio(&tx, out_bytes, &req.format, ct).await;
            }
            Err(e) => {
                let _ = tx
                    .send(TtsStreamEvent::Error {
                        is_quota: false,
                        message: format!("audio transcode failed: {e}"),
                    })
                    .await;
                return (model.to_string(), voice_name);
            }
        }
    }

    let mut charge = final_usage
        .as_ref()
        .map(|u| gemini::calculate_cost_usd(u, model, utc_year, true))
        .unwrap_or(UsageCharge {
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
        });
    if charge.cost_usd == 0.0 {
        charge.cost_usd = gemini::estimate_tts_cost_usd(req.text.chars().count(), model, utc_year);
    }

    let _ = tx
        .send(TtsStreamEvent::Done {
            input_tokens: charge.input_tokens,
            output_tokens: charge.output_tokens,
            cost_usd: charge.cost_usd,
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
    utc_year: i32,
) -> Result<(CanonicalSttResponse, UsageCharge), ProviderError> {
    let base = effective_base(ch, cfg);
    let res = gemini::transcribe(
        http,
        base,
        &ch.api_key,
        model,
        &req.audio,
        &req.filename,
        req.content_type.as_deref(),
        req.language.as_deref(),
        req.prompt.as_deref(),
        utc_year,
    )
    .await
    .map_err(map_gemini_error)?;

    let body = if req.verbose {
        json!({
            "task": "transcribe",
            "language": req.language,
            "duration": 0.0,
            "text": res.text,
            "segments": [],
        })
    } else {
        json!({ "text": res.text })
    };

    let charge = res.charge;
    Ok((
        CanonicalSttResponse {
            text: res.text,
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
