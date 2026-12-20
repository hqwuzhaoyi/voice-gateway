use std::time::Instant;

use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    TtsStreamEvent,
};
use crate::gemini::{content_type_for, UsageCharge};
use crate::providers::{
    effective_base, effective_default_voice, provider_label, ProviderError, SseJsonReader,
};
use crate::store::{ChannelRecord, RuntimeConfig};
use crate::{build_t2a_body, map_upstream_body, normalize_voice, upstream_t2a_format};

pub const MINIMAX_PREBUILT_VOICES: &[&str] = &[
    "female-shaonv",
    "female-yujie",
    "female-chengshu",
    "female-tianmei",
    "male-qn-qingse",
    "male-qn-jingying",
    "audiobook_female_1",
    "audiobook_male_1",
];

pub(crate) fn resolve_downloaded_content_type(raw_header: Option<&str>, format: &str) -> String {
    raw_header
        .map(str::trim)
        .filter(|v| v.len() > 6 && v[..6].eq_ignore_ascii_case("audio/"))
        .map(str::to_string)
        .unwrap_or_else(|| content_type_for(format).to_string())
}

pub async fn probe(
    http: &reqwest::Client,
    base: &str,
    api_key: &str,
    model: &str,
    default_voice: &str,
) -> Result<u64, String> {
    let start = Instant::now();
    let url = format!("{}/v1/t2a_v2", base.trim_end_matches('/'));
    let body = build_t2a_body(model, "你好", Some(default_voice), Some(1.0), default_voice, "mp3");
    let resp = http
        .post(&url)
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("HTTP {}: {}", status.as_u16(), text.chars().take(200).collect::<String>()));
    }
    let val: Value = serde_json::from_str(&text).map_err(|e| format!("invalid json: {e}"))?;
    let code = val
        .pointer("/base_resp/status_code")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if code != 0 {
        let msg = val
            .pointer("/base_resp/status_msg")
            .and_then(Value::as_str)
            .unwrap_or("minimax error");
        return Err(format!("minimax code {code}: {msg}"));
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
    let base = effective_base(ch, cfg).trim_end_matches('/');
    let default_voice = effective_default_voice(ch, cfg);
    let voice_name = normalize_voice(requested_voice, default_voice);
    let body = build_t2a_body(
        model,
        &req.text,
        requested_voice,
        req.speed,
        default_voice,
        upstream_t2a_format(&req.format),
    );
    let url = format!("{base}/v1/t2a_v2");
    let resp = http
        .post(&url)
        .bearer_auth(&ch.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| ProviderError::Upstream(format!("minimax request failed: {e}").into()))?;

    let status = resp.status();
    let payload_str = resp
        .text()
        .await
        .map_err(|e| ProviderError::Upstream(format!("minimax read failed: {e}").into()))?;

    if !status.is_success() {
        let lower = payload_str.to_ascii_lowercase();
        let msg = format!(
            "minimax HTTP {}: {}",
            status.as_u16(),
            payload_str.chars().take(240).collect::<String>()
        );
        if status == StatusCode::PAYMENT_REQUIRED
            || lower.contains("insufficient")
            || lower.contains("quota")
        {
            return Err(ProviderError::QuotaDepleted(msg));
        }
        return Err(ProviderError::Upstream(super::UpstreamError::http(status, &payload_str)));
    }

    let payload: Value = serde_json::from_str(&payload_str)
        .map_err(|_| ProviderError::Upstream("upstream returned invalid JSON".into()))?;
    if let Some(code) = payload.pointer("/base_resp/status_code").and_then(Value::as_i64) {
        if code != 0 {
            let msg = payload
                .pointer("/base_resp/status_msg")
                .and_then(Value::as_str)
                .unwrap_or("unknown upstream error");
            let lower = msg.to_ascii_lowercase();
            let err_text = format!("minimax error ({code}): {msg}");
            if code == 1008 || lower.contains("insufficient") || lower.contains("balance") {
                return Err(ProviderError::QuotaDepleted(err_text));
            }
            return Err(ProviderError::Upstream(err_text.into()));
        }
    }

    let audio_field = payload
        .pointer("/data/audio")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ProviderError::Upstream("minimax t2a response contained no audio".into()))?;

    let (bytes, ct) = if audio_field.starts_with("http://") || audio_field.starts_with("https://") {
        let audio_resp = http
            .get(audio_field)
            .send()
            .await
            .map_err(|e| ProviderError::Upstream(format!("audio CDN fetch failed: {e}").into()))?;
        if !audio_resp.status().is_success() {
            return Err(ProviderError::Upstream(format!(
                "audio CDN returned HTTP {}",
                audio_resp.status().as_u16()
            ).into()));
        }
        let ct = resolve_downloaded_content_type(
            audio_resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            &req.format,
        );
        let b = audio_resp
            .bytes()
            .await
            .map_err(|e| ProviderError::Upstream(format!("audio CDN read failed: {e}").into()))?
            .to_vec();
        (b, ct)
    } else {
        let b = hex::decode(audio_field.trim())
            .map_err(|e| ProviderError::Upstream(format!("invalid minimax hex audio: {e}").into()))?;
        (b, content_type_for(&req.format).to_string())
    };

    let charge = UsageCharge {
        cost_usd: 0.0,
        input_tokens: req.text.chars().count() as u64,
        output_tokens: 0,
    };

    Ok((
        CanonicalTtsResponse {
            bytes,
            format: req.format.clone(),
            content_type: ct,
            provider: provider_label(ch),
            resolved_model: model.to_string(),
            resolved_voice: voice_name,
            latency_ms: 0,
            input_tokens: charge.input_tokens,
            output_tokens: 0,
            cost_usd: 0.0,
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
    let base = effective_base(ch, cfg).trim_end_matches('/');
    let default_voice = effective_default_voice(ch, cfg);
    let voice_name = normalize_voice(requested_voice, default_voice);
    let t2a_fmt = upstream_t2a_format(&req.format);
    let mut body = build_t2a_body(
        model,
        &req.text,
        requested_voice,
        req.speed,
        default_voice,
        t2a_fmt,
    );
    body["stream"] = json!(true);
    body["output_format"] = json!("hex");
    body["stream_options"] = json!({ "exclude_aggregated_audio": true });

    let url = format!("{base}/v1/t2a_v2");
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
                    message: format!("minimax stream request failed: {e}").into(),
                })
                .await;
            return (model.to_string(), voice_name);
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let err_body = resp.text().await.unwrap_or_default();
        let _ = tx
            .send(TtsStreamEvent::Error {
                is_quota: status == StatusCode::PAYMENT_REQUIRED,
                message: super::UpstreamError::http(status, &err_body),
            })
            .await;
        return (model.to_string(), voice_name);
    }

    let out_fmt = if req.format == "opus" {
        "mp3".to_string()
    } else {
        req.format.clone()
    };
    let out_ct = content_type_for(&out_fmt).to_string();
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
        if let Some(code) = val.pointer("/base_resp/status_code").and_then(Value::as_i64) {
            if code != 0 {
                let msg = val
                    .pointer("/base_resp/status_msg")
                    .and_then(Value::as_str)
                    .unwrap_or("minimax stream error");
                let err_str = format!("minimax stream error ({code}): {msg}");
                let is_quota = code == 1008 || err_str.to_ascii_lowercase().contains("insufficient");
                let _ = tx
                    .send(TtsStreamEvent::Error {
                        is_quota,
                        message: err_str.into(),
                    })
                    .await;
                return (model.to_string(), voice_name);
            }
        }
        let chunk_status = val.pointer("/data/status").and_then(Value::as_i64).unwrap_or(1);
        if let Some(hex_audio) = val.pointer("/data/audio").and_then(Value::as_str) {
            let trimmed = hex_audio.trim();
            if !trimmed.is_empty() && (chunk_status == 1 || !sent_any) {
                if let Ok(decoded) = hex::decode(trimmed) {
                    if !decoded.is_empty() {
                        sent_any = true;
                        if tx
                            .send(TtsStreamEvent::AudioDelta {
                                bytes: decoded,
                                format: out_fmt.clone(),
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
        if chunk_status == 2 {
            break;
        }
    }

    if !sent_any {
        let _ = tx
            .send(TtsStreamEvent::Error {
                is_quota: false,
                message: "minimax SSE stream produced no audio chunks".into(),
            })
            .await;
        return (model.to_string(), voice_name);
    }

    let _ = tx
        .send(TtsStreamEvent::Done {
            input_tokens: req.text.chars().count() as u64,
            output_tokens: 0,
            cost_usd: 0.0,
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
    let base = effective_base(ch, cfg).trim_end_matches('/');
    let part = reqwest::multipart::Part::bytes(req.audio.to_vec())
        .file_name(req.filename.clone())
        .mime_str(
            req.content_type
                .as_deref()
                .unwrap_or("application/octet-stream"),
        )
        .expect("static mime string");
    let form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .part("file", part);

    let url = format!("{base}/v1/speech_to_text");
    let resp = http
        .post(&url)
        .bearer_auth(&ch.api_key)
        .multipart(form)
        .send()
        .await
        .map_err(|e| ProviderError::Upstream(format!("minimax STT request failed: {e}").into()))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| ProviderError::Upstream(format!("minimax STT read failed: {e}").into()))?;

    let mapped = map_upstream_body(status.as_u16(), &body, req.verbose);
    if status == StatusCode::PAYMENT_REQUIRED
        || mapped.as_ref().is_err_and(|err| err.starts_with("minimax error 1008:"))
    {
        return Err(ProviderError::QuotaDepleted(
            mapped.err().unwrap_or_else(|| "minimax HTTP 402".into()),
        ));
    }
    if !status.is_success() {
        return Err(ProviderError::Upstream(super::UpstreamError::http(status, &body)));
    }
    let value = mapped.map_err(|err| ProviderError::Upstream(err.into()))?;

    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let charge = UsageCharge {
        cost_usd: 0.0,
        input_tokens: 0,
        output_tokens: 0,
    };

    Ok((
        CanonicalSttResponse {
            text,
            body: value,
            provider: provider_label(ch),
            resolved_model: model.to_string(),
            latency_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: 0.0,
            fallback_used: false,
        },
        charge,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloaded_content_type_ignores_non_audio_and_falls_back_to_format() {
        assert_eq!(
            resolve_downloaded_content_type(Some("application/octet-stream"), "wav"),
            "audio/wav"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("application/octet-stream"), "mp3"),
            "audio/mpeg"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("application/octet-stream"), "flac"),
            "audio/flac"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("application/octet-stream"), "opus"),
            "audio/ogg"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("application/octet-stream"), "pcm"),
            "audio/pcm"
        );
        assert_eq!(resolve_downloaded_content_type(None, "wav"), "audio/wav");
        assert_eq!(resolve_downloaded_content_type(Some(""), "wav"), "audio/wav");
        assert_eq!(
            resolve_downloaded_content_type(Some("text/plain"), "mp3"),
            "audio/mpeg"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("audio/"), "flac"),
            "audio/flac"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some("audio/mpeg"), "mp3"),
            "audio/mpeg"
        );
        assert_eq!(
            resolve_downloaded_content_type(Some(" Audio/wav; charset=binary "), "wav"),
            "Audio/wav; charset=binary"
        );
    }
}
