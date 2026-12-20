use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    TtsStreamEvent,
};
use crate::gemini::{content_type_for, UsageCharge};
use crate::openai_upstream::{self, OpenAiError};
use crate::providers::{
    effective_base, effective_default_voice, provider_label, ProviderError, SseJsonReader,
};
use crate::store::{ChannelRecord, RuntimeConfig};

fn map_openai_error(err: OpenAiError) -> ProviderError {
    match err {
        OpenAiError::QuotaDepleted(m) => ProviderError::QuotaDepleted(m),
        OpenAiError::Upstream(m) => ProviderError::Upstream(m),
    }
}

pub async fn synthesize_sync(
    http: &reqwest::Client,
    ch: &ChannelRecord,
    cfg: &RuntimeConfig,
    model: &str,
    requested_voice: Option<&str>,
    req: &CanonicalTtsRequest,
) -> Result<(CanonicalTtsResponse, UsageCharge), ProviderError> {
    if model.trim().is_empty() {
        return Err(ProviderError::Upstream(
            "openai TTS model is not configured (legacy OpenAI TTS models are deprecated; configure a custom openai_tts_model or pass openai/<model> for compatible relays)".into(),
        ));
    }
    let base = effective_base(ch, cfg);
    let voice_name =
        openai_upstream::resolve_openai_voice(requested_voice, effective_default_voice(ch, cfg));

    let audio = synthesize_with_instructions(
        http,
        base,
        &ch.api_key,
        model,
        &req.text,
        req.instructions.as_deref(),
        &voice_name,
        req.speed,
        &req.format,
    )
    .await
    .map_err(map_openai_error)?;

    let charge = audio.charge;
    Ok((
        CanonicalTtsResponse {
            bytes: audio.bytes,
            format: req.format.clone(),
            content_type: audio.content_type,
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
async fn synthesize_with_instructions(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    model: &str,
    input: &str,
    instructions: Option<&str>,
    voice: &str,
    speed: Option<f64>,
    format: &str,
) -> Result<openai_upstream::OpenAiTtsAudio, OpenAiError> {
    if instructions
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        return openai_upstream::synthesize(http, base, api_key, model, input, voice, speed, format)
            .await;
    }

    let url = format!("{}/audio/speech", openai_upstream::normalize_openai_base(base));
    let mut body = json!({
        "model": model,
        "input": input,
        "voice": voice,
        "response_format": format,
    });
    if let Some(inst) = instructions.map(str::trim).filter(|s| !s.is_empty()) {
        body["instructions"] = json!(inst);
    }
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
        return Err(openai_upstream::classify_http_error(status, &err_body));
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
        return Err(OpenAiError::Upstream("openai TTS returned empty audio".into()));
    }

    let cost_usd = openai_upstream::estimate_tts_cost_usd(input.chars().count(), model);
    Ok(openai_upstream::OpenAiTtsAudio {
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
    let voice_name =
        openai_upstream::resolve_openai_voice(requested_voice, effective_default_voice(ch, cfg));
    if model.trim().is_empty() {
        let _ = tx
            .send(TtsStreamEvent::Error {
                is_quota: false,
                message: "openai TTS model is not configured (legacy OpenAI TTS models are deprecated; configure a custom openai_tts_model or pass openai/<model> for compatible relays)".into(),
            })
            .await;
        return (String::new(), voice_name);
    }
    let url = format!("{}/audio/speech", openai_upstream::normalize_openai_base(base));

    let mut body = json!({
        "model": model,
        "input": req.text,
        "voice": voice_name,
        "response_format": req.format,
        "stream_format": "sse",
    });
    if let Some(inst) = req.instructions.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        body["instructions"] = json!(inst);
    }
    if let Some(sp) = req.speed {
        body["speed"] = json!(sp.clamp(0.25, 4.0));
    }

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
                    message: format!("openai TTS stream request failed: {e}").into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        let mapped = map_openai_error(openai_upstream::classify_http_error(status, &err_body));
        let (is_quota, message) = match mapped {
            ProviderError::QuotaDepleted(m) => (true, m.into()),
            ProviderError::TooLarge(m) | ProviderError::Upstream(m) => (false, m),
        };
        let _ = tx.send(TtsStreamEvent::Error { is_quota, message }).await;
        return (model.to_string(), voice_name);
    }

    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let format = req.format.clone();
    let audio_ct = content_type_for(&format).to_string();

    if ct.contains("text/event-stream") {
        let mut usage_in = req.text.chars().count() as u64;
        let mut usage_out = 0u64;
        let mut sent_any = false;
        let mut reader = SseJsonReader::new(resp);

        while let Some(ev) = reader.next_json().await {
            let val = match ev {
                Ok(v) => v,
                Err(err) => {
                    let _ = tx.send(TtsStreamEvent::Error { is_quota: false, message: err.into() }).await;
                    return (model.to_string(), voice_name);
                }
            };
            let typ = val.get("type").and_then(Value::as_str).unwrap_or("");
            if typ == "speech.audio.done" {
                if let Some(u) = val.get("usage") {
                    if let Some(i) = u.get("input_tokens").and_then(Value::as_u64) {
                        usage_in = i;
                    }
                    if let Some(o) = u.get("output_tokens").and_then(Value::as_u64) {
                        usage_out = o;
                    }
                }
                break;
            }
            if let Some(b64) = val.get("audio").and_then(Value::as_str) {
                if let Ok(decoded) = BASE64.decode(b64.trim()) {
                    if !decoded.is_empty() {
                        sent_any = true;
                        if tx
                            .send(TtsStreamEvent::AudioDelta {
                                bytes: decoded,
                                format: format.clone(),
                                content_type: audio_ct.clone(),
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
                    message: "openai SSE stream produced no audio deltas".into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
        let cost = openai_upstream::estimate_tts_cost_usd(req.text.chars().count(), model);
        let _ = tx
            .send(TtsStreamEvent::Done {
                input_tokens: usage_in,
                output_tokens: usage_out,
                cost_usd: cost,
            })
            .await;
    } else {
        // Relay returned raw audio stream instead of SSE
        let mut byte_stream = resp.bytes_stream();
        let mut any = false;
        while let Some(item) = byte_stream.next().await {
            match item {
                Ok(chunk) if !chunk.is_empty() => {
                    any = true;
                    if tx
                        .send(TtsStreamEvent::AudioDelta {
                            bytes: chunk.to_vec(),
                            format: format.clone(),
                            content_type: audio_ct.clone(),
                        })
                        .await
                        .is_err()
                    {
                        return (model.to_string(), voice_name);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = tx
                        .send(TtsStreamEvent::Error {
                            is_quota: false,
                            message: format!("openai audio stream failed: {e}").into(),
                        })
                        .await;
                    return (model.to_string(), voice_name);
                }
            }
        }
        if !any {
            let _ = tx
                .send(TtsStreamEvent::Error {
                    is_quota: false,
                    message: "openai stream returned empty audio".into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
        let cost = openai_upstream::estimate_tts_cost_usd(req.text.chars().count(), model);
        let _ = tx
            .send(TtsStreamEvent::Done {
                input_tokens: req.text.chars().count() as u64,
                output_tokens: 0,
                cost_usd: cost,
            })
            .await;
    }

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
    let res = openai_upstream::transcribe(
        http,
        base,
        &ch.api_key,
        model,
        &req.audio,
        &req.filename,
        req.content_type.as_deref(),
        req.language.as_deref(),
        req.prompt.as_deref(),
        req.verbose,
    )
    .await
    .map_err(map_openai_error)?;

    let charge = res.charge;
    Ok((
        CanonicalSttResponse {
            text: res.text,
            body: res.body,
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
