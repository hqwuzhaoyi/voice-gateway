//! Gemini API adapter for TTS (`generateContent` with `AUDIO` modality)
//! and STT (`generateContent` with inline audio), including dynamic audio
//! transcoding and usage-metadata cost accounting.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use reqwest::StatusCode;
use serde_json::{json, Value};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub const GEMINI_PREBUILT_VOICES: &[&str] = &[
    // Female voices
    "Aoede",
    "Kore",
    "Leda",
    "Zephyr",
    "Callirrhoe",
    "Autonoe",
    "Despina",
    "Erinome",
    "Laomedeia",
    "Achernar",
    "Gacrux",
    "Pulcherrima",
    "Achird",
    "Zubenelgenubi",
    "Vindemiatrix",
    "Sadachbia",
    "Sadaltager",
    "Sulafat",
    // Other official prebuilt voices
    "Puck",
    "Charon",
    "Fenrir",
    "Orus",
    "Enceladus",
    "Iapetus",
    "Umbriel",
    "Algieba",
    "Algenib",
    "Rasalgethi",
    "Alnilam",
    "Schedar",
];

/// Billing breakdown for one completed Gemini call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UsageCharge {
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug)]
pub enum GeminiError {
    /// Upstream indicated billing/credit/prepayment exhaustion for this key.
    QuotaDepleted(String),
    /// Audio payload exceeds inline request limit; caller should fall back.
    TooLarge,
    /// Transient or non-billing upstream/decode failure; caller may try next key/MiniMax.
    Upstream(crate::providers::UpstreamError),
}

impl std::fmt::Display for GeminiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GeminiError::QuotaDepleted(msg) => write!(f, "quota depleted: {msg}"),
            GeminiError::TooLarge => write!(f, "audio exceeds Gemini inline upload limit"),
            GeminiError::Upstream(msg) => write!(f, "{msg}"),
        }
    }
}

pub struct TtsAudio {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub charge: UsageCharge,
}

pub struct SttTranscript {
    pub text: String,
    pub charge: UsageCharge,
}

#[derive(Debug, Clone, Copy)]
struct ModelRates {
    input_per_m: f64,
    audio_out_per_m: f64,
    text_out_per_m: f64,
}

fn rates_for(model: &str, utc_year: i32) -> ModelRates {
    let m = model.to_lowercase();
    let is_2027_plus = utc_year >= 2027;
    if m.contains("3.8-flash-lite-tts") {
        if is_2027_plus {
            ModelRates {
                input_per_m: 0.50,
                audio_out_per_m: 12.00,
                text_out_per_m: 4.00,
            }
        } else {
            ModelRates {
                input_per_m: 0.25,
                audio_out_per_m: 6.00,
                text_out_per_m: 2.00,
            }
        }
    } else if m.contains("3.8-flash-tts") {
        if is_2027_plus {
            ModelRates {
                input_per_m: 1.00,
                audio_out_per_m: 18.00,
                text_out_per_m: 7.50,
            }
        } else {
            ModelRates {
                input_per_m: 0.50,
                audio_out_per_m: 9.00,
                text_out_per_m: 3.75,
            }
        }
    } else if m.contains("3.1-flash-tts") || m.contains("2.5-flash-preview-tts") {
        ModelRates {
            input_per_m: 0.50,
            audio_out_per_m: 10.00,
            text_out_per_m: 3.75,
        }
    } else if m.contains("2.5-pro-preview-tts") {
        ModelRates {
            input_per_m: 1.00,
            audio_out_per_m: 20.00,
            text_out_per_m: 10.00,
        }
    } else if m.contains("3.8-flash") {
        if is_2027_plus {
            ModelRates {
                input_per_m: 1.50,
                audio_out_per_m: 18.00,
                text_out_per_m: 7.50,
            }
        } else {
            ModelRates {
                input_per_m: 0.75,
                audio_out_per_m: 9.00,
                text_out_per_m: 3.75,
            }
        }
    } else {
        // Conservative fallback for unknown models so spend is never underestimated.
        ModelRates {
            input_per_m: 2.00,
            audio_out_per_m: 18.00,
            text_out_per_m: 10.00,
        }
    }
}

/// Return true if `voice` matches any official Gemini prebuilt voice name (case-insensitive).
pub fn is_gemini_prebuilt_voice(voice: &str) -> bool {
    let trimmed = voice.trim();
    !trimmed.is_empty()
        && GEMINI_PREBUILT_VOICES
            .iter()
            .any(|v| v.eq_ignore_ascii_case(trimmed))
}

/// Resolve an OpenAI-style `voice` into a valid Gemini prebuilt voice name.
/// Non-Gemini names (e.g. `shaonv`, `alloy`, `nova`) fall back to `default_voice`.
pub fn resolve_gemini_voice(requested: Option<&str>, default_voice: &str) -> String {
    if let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(canonical) = GEMINI_PREBUILT_VOICES
            .iter()
            .find(|v| v.eq_ignore_ascii_case(raw))
        {
            return (*canonical).to_string();
        }
    }
    GEMINI_PREBUILT_VOICES
        .iter()
        .find(|v| v.eq_ignore_ascii_case(default_voice.trim()))
        .copied()
        .unwrap_or("Aoede")
        .to_string()
}

/// Conservative pre-flight USD estimate for TTS so a key nearing its cap is skipped.
pub fn estimate_tts_cost_usd(input_chars: usize, model: &str, utc_year: i32) -> f64 {
    let rates = rates_for(model, utc_year);
    let est_input_tokens = (input_chars as f64).max(1.0);
    // Conservative ~0.25s audio/char * 25 tokens/s = ~7 audio tokens/char.
    let est_audio_tokens = (input_chars as f64) * 7.0;
    let est = (est_input_tokens * rates.input_per_m + est_audio_tokens * rates.audio_out_per_m)
        / 1_000_000.0;
    est.max(0.0001)
}

/// Conservative pre-flight USD estimate for STT.
pub fn estimate_stt_cost_usd(audio_bytes: usize, model: &str, utc_year: i32) -> f64 {
    let rates = rates_for(model, utc_year);
    // ~24 kbps compressed audio => 1 KB ~= 0.34s ~= 11 audio tokens (min 32).
    let est_input_tokens = ((audio_bytes as f64 / 1024.0) * 11.0).max(32.0) + 40.0;
    let est_output_tokens = 200.0;
    let est = (est_input_tokens * rates.input_per_m + est_output_tokens * rates.text_out_per_m)
        / 1_000_000.0;
    est.max(0.0001)
}

/// Compute USD cost from Gemini's `usageMetadata`.
pub fn calculate_cost_usd(usage: &Value, model: &str, utc_year: i32, is_tts: bool) -> UsageCharge {
    let rates = rates_for(model, utc_year);

    let prompt_total = usage
        .get("promptTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    let mut prompt_tokens_from_details = 0u64;
    if let Some(details) = usage.get("promptTokensDetails").and_then(Value::as_array) {
        for item in details {
            prompt_tokens_from_details = prompt_tokens_from_details
                .saturating_add(item.get("tokenCount").and_then(Value::as_u64).unwrap_or(0));
        }
    }
    let input_tokens = prompt_total.max(prompt_tokens_from_details);

    let candidates_total = usage
        .get("candidatesTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thoughts_tokens = usage
        .get("thoughtsTokenCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);

    let mut audio_out_tokens = 0u64;
    let mut text_out_tokens = 0u64;
    let mut has_candidate_details = false;
    if let Some(details) = usage
        .get("candidatesTokensDetails")
        .and_then(Value::as_array)
    {
        for item in details {
            let count = item.get("tokenCount").and_then(Value::as_u64).unwrap_or(0);
            let modality = item
                .get("modality")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_uppercase();
            if modality == "AUDIO" {
                audio_out_tokens = audio_out_tokens.saturating_add(count);
            } else {
                text_out_tokens = text_out_tokens.saturating_add(count);
            }
            has_candidate_details = true;
        }
    }

    if !has_candidate_details {
        if is_tts {
            audio_out_tokens = candidates_total;
        } else {
            text_out_tokens = candidates_total;
        }
    }

    // Thinking tokens are billed at the model's text output rate.
    let billed_text_out_tokens = text_out_tokens.saturating_add(thoughts_tokens);
    let output_tokens = audio_out_tokens.saturating_add(billed_text_out_tokens);

    let cost_usd = (input_tokens as f64 * rates.input_per_m
        + audio_out_tokens as f64 * rates.audio_out_per_m
        + billed_text_out_tokens as f64 * rates.text_out_per_m)
        / 1_000_000.0;

    UsageCharge {
        cost_usd,
        input_tokens,
        output_tokens,
    }
}

fn classify_http_error(status: StatusCode, body: &str) -> GeminiError {
    let lower = body.to_lowercase();
    let is_billing_exhausted = status == StatusCode::PAYMENT_REQUIRED
        || (status != StatusCode::TOO_MANY_REQUESTS
            && (lower.contains("prepayment")
                || lower.contains("billing account")
                || lower.contains("credits are depleted")));
    let snippet: String = body.chars().take(240).collect();
    if is_billing_exhausted {
        GeminiError::QuotaDepleted(format!("HTTP {}: {snippet}", status.as_u16()))
    } else {
        GeminiError::Upstream(crate::providers::UpstreamError::http(status, body))
    }
}

/// Lightweight connectivity & key validity probe (`GET /v1beta/models/{model}`) that consumes zero tokens.
pub async fn probe_key(
    http: &reqwest::Client,
    gemini_base: &str,
    api_key: &str,
    model: &str,
) -> Result<u64, String> {
    let url = format!(
        "{}/v1beta/models/{}",
        gemini_base.trim_end_matches('/'),
        model.trim()
    );
    let started = std::time::Instant::now();
    let resp = http
        .get(&url)
        .header("x-goog-api-key", api_key)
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

/// Synthesize speech via Gemini `generateContent` (`responseModalities: ["AUDIO"]`).
pub async fn synthesize(
    http: &reqwest::Client,
    gemini_base: &str,
    api_key: &str,
    model: &str,
    input: &str,
    voice_name: &str,
    utc_year: i32,
) -> Result<TtsAudio, GeminiError> {
    let url = format!(
        "{}/v1beta/models/{model}:generateContent",
        gemini_base.trim_end_matches('/')
    );
    let body = json!({
        "contents": [{"parts": [{"text": input}]}],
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

    let resp = http
        .post(&url)
        .header("x-goog-api-key", api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| GeminiError::Upstream(format!("gemini TTS request failed: {e}").into()))?;

    let status = resp.status();
    let resp_text = resp
        .text()
        .await
        .map_err(|e| GeminiError::Upstream(format!("gemini TTS read failed: {e}").into()))?;

    if !status.is_success() {
        return Err(classify_http_error(status, &resp_text));
    }

    let payload: Value = serde_json::from_str(&resp_text)
        .map_err(|e| GeminiError::Upstream(format!("gemini TTS invalid JSON: {e}").into()))?;

    let (mime_type, b64_data) = extract_inline_audio(&payload)?;
    let bytes = BASE64
        .decode(b64_data.trim())
        .map_err(|e| GeminiError::Upstream(format!("gemini TTS invalid base64 audio: {e}").into()))?;

    if bytes.is_empty() {
        return Err(GeminiError::Upstream(
            "gemini TTS returned empty audio".into(),
        ));
    }

    let mut charge = payload
        .get("usageMetadata")
        .map(|u| calculate_cost_usd(u, model, utc_year, true))
        .unwrap_or(UsageCharge {
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
        });

    if charge.cost_usd == 0.0 {
        charge.cost_usd = estimate_tts_cost_usd(input.chars().count(), model, utc_year);
    }

    Ok(TtsAudio {
        bytes,
        mime_type,
        charge,
    })
}

fn extract_inline_audio(payload: &Value) -> Result<(String, &str), GeminiError> {
    let parts = payload
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .ok_or_else(|| GeminiError::Upstream("gemini TTS response missing parts".into()))?;

    for part in parts {
        if let Some(inline) = part.get("inlineData") {
            if let Some(data) = inline.get("data").and_then(Value::as_str) {
                let mime = inline
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("audio/wav")
                    .to_string();
                return Ok((mime, data));
            }
        }
    }

    Err(GeminiError::Upstream(
        "gemini TTS response missing inlineData audio".into(),
    ))
}

/// Transcribe audio via Gemini `generateContent` with inline audio bytes.
#[allow(clippy::too_many_arguments)]
pub async fn transcribe(
    http: &reqwest::Client,
    gemini_base: &str,
    api_key: &str,
    model: &str,
    audio: &[u8],
    filename: &str,
    content_type: Option<&str>,
    language: Option<&str>,
    prompt: Option<&str>,
    utc_year: i32,
) -> Result<SttTranscript, GeminiError> {
    if audio.len() > 14 * 1024 * 1024 {
        return Err(GeminiError::TooLarge);
    }

    let mime_type = infer_audio_mime(content_type, filename);
    let b64_audio = BASE64.encode(audio);

    let mut instruction = String::from(
        "Transcribe the audio verbatim. Return only the spoken transcript text with proper punctuation, no explanations, labels, or markdown.",
    );
    if let Some(lang) = language.map(str::trim).filter(|s| !s.is_empty()) {
        instruction.push_str(&format!(" Language hint: {lang}."));
    }
    if let Some(p) = prompt.map(str::trim).filter(|s| !s.is_empty()) {
        instruction.push_str(&format!(" Context/prompt hint: {p}"));
    }

    let generation_config = if is_gemini_3_family(model) {
        json!({
            "temperature": 0,
            "thinkingConfig": { "thinkingLevel": "low" }
        })
    } else {
        json!({ "temperature": 0 })
    };

    let url = format!(
        "{}/v1beta/models/{model}:generateContent",
        gemini_base.trim_end_matches('/')
    );
    let body = json!({
        "contents": [{
            "parts": [
                {
                    "inlineData": {
                        "mimeType": mime_type,
                        "data": b64_audio
                    }
                },
                { "text": instruction }
            ]
        }],
        "generationConfig": generation_config
    });

    let resp = http
        .post(&url)
        .header("x-goog-api-key", api_key)
        .json(&body)
        .send()
        .await
        .map_err(|e| GeminiError::Upstream(format!("gemini STT request failed: {e}").into()))?;

    let status = resp.status();
    let resp_text = resp
        .text()
        .await
        .map_err(|e| GeminiError::Upstream(format!("gemini STT read failed: {e}").into()))?;

    if !status.is_success() {
        return Err(classify_http_error(status, &resp_text));
    }

    let payload: Value = serde_json::from_str(&resp_text)
        .map_err(|e| GeminiError::Upstream(format!("gemini STT invalid JSON: {e}").into()))?;

    let candidate = payload
        .pointer("/candidates/0")
        .filter(|c| c.is_object())
        .ok_or_else(|| GeminiError::Upstream("gemini STT response missing candidate".into()))?;
    let parts = match candidate.pointer("/content/parts") {
        Some(Value::Array(parts)) => parts.as_slice(),
        None => &[],
        _ => return Err(GeminiError::Upstream("invalid gemini STT parts".into())),
    };
    if parts.is_empty()
        && (candidate.get("finishReason").is_some_and(|r| r != "STOP")
            || payload.get("error").is_some()
            || payload.pointer("/promptFeedback/blockReason").is_some())
    {
        return Err(GeminiError::Upstream(
            "gemini STT response blocked or incomplete".into(),
        ));
    }

    let mut transcript = String::new();
    for part in parts {
        if part.get("thought") == Some(&Value::Bool(true)) {
            continue;
        }
        if let Some(t) = part.get("text").and_then(Value::as_str) {
            transcript.push_str(t);
        }
    }
    let transcript = transcript.trim().to_string();

    let mut charge = payload
        .get("usageMetadata")
        .map(|u| calculate_cost_usd(u, model, utc_year, false))
        .unwrap_or(UsageCharge {
            cost_usd: 0.0,
            input_tokens: 0,
            output_tokens: 0,
        });

    if charge.cost_usd == 0.0 {
        charge.cost_usd = estimate_stt_cost_usd(audio.len(), model, utc_year);
    }

    Ok(SttTranscript {
        text: transcript,
        charge,
    })
}

fn is_gemini_3_family(model: &str) -> bool {
    let lower = model.to_lowercase();
    lower.contains("gemini-3")
}

/// Infer audio MIME type from client `Content-Type` header or filename extension.
pub fn infer_audio_mime(content_type: Option<&str>, filename: &str) -> String {
    if let Some(ct) = content_type
        .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "application/octet-stream")
    {
        if ct == "audio/opus" {
            return "audio/ogg".to_string();
        }
        return ct;
    }

    let ext = filename
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "ogg" | "opus" | "oga" => "audio/ogg",
        "mp3" => "audio/mp3",
        "wav" => "audio/wav",
        "m4a" | "mp4" => "audio/mp4",
        "flac" => "audio/flac",
        "webm" => "audio/webm",
        "aac" => "audio/aac",
        _ => "audio/wav",
    }
    .to_string()
}

/// Parse sample rate from `audio/L16;codec=pcm;rate=24000` (defaulting to 24000 Hz).
pub fn parse_pcm_sample_rate(mime_type: &str) -> u32 {
    for part in mime_type.split(';').skip(1) {
        let mut kv = part.trim().splitn(2, '=');
        if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
            if k.eq_ignore_ascii_case("rate") {
                if let Ok(rate) = v.trim().parse::<u32>() {
                    if (8_000..=192_000).contains(&rate) {
                        return rate;
                    }
                }
            }
        }
    }
    24_000
}

pub fn content_type_for(format: &str) -> &'static str {
    match format {
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pcm" => "audio/pcm",
        "opus" => "audio/ogg",
        _ => "audio/mpeg",
    }
}

/// Transcode audio from any supported upstream `src_mime` (`audio/wav`, `audio/L16`,
/// `audio/pcm`, `audio/mpeg`, `audio/mp3`, …) into the client-requested `target_format`
/// (`mp3`, `wav`, `flac`, `pcm`, `opus`).
pub async fn transcode_audio(
    input: &[u8],
    src_mime: &str,
    target_format: &str,
) -> anyhow::Result<(Vec<u8>, &'static str)> {
    let base_mime = src_mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if (base_mime == "audio/wav" || base_mime == "audio/x-wav") && target_format == "wav" {
        return Ok((input.to_vec(), "audio/wav"));
    }
    if (base_mime == "audio/l16" || base_mime == "audio/pcm") && target_format == "pcm" {
        return Ok((input.to_vec(), "audio/pcm"));
    }
    if (base_mime == "audio/mpeg" || base_mime == "audio/mp3") && target_format == "mp3" {
        return Ok((input.to_vec(), "audio/mpeg"));
    }

    let (input_args, src_ext): (Vec<String>, &str) =
        if base_mime == "audio/l16" || base_mime == "audio/pcm" {
            let rate = parse_pcm_sample_rate(src_mime);
            (
                vec![
                    "-f".into(),
                    "s16le".into(),
                    "-ar".into(),
                    rate.to_string(),
                    "-ac".into(),
                    "1".into(),
                ],
                "pcm",
            )
        } else if base_mime == "audio/mpeg" || base_mime == "audio/mp3" {
            (Vec::new(), "mp3")
        } else {
            (Vec::new(), "wav")
        };

    let (output_args, dst_ext, out_ct): (&[&str], &str, &'static str) = match target_format {
        "opus" => (
            &[
                "-ac", "1", "-ar", "24000", "-c:a", "libopus", "-b:a", "64k", "-f", "ogg",
            ],
            "ogg",
            "audio/ogg",
        ),
        "mp3" => (
            &["-c:a", "libmp3lame", "-b:a", "128k", "-f", "mp3"],
            "mp3",
            "audio/mpeg",
        ),
        "wav" => (&["-f", "wav"], "wav", "audio/wav"),
        "flac" => (&["-c:a", "flac", "-f", "flac"], "flac", "audio/flac"),
        "pcm" => (
            &["-f", "s16le", "-ar", "24000", "-ac", "1"],
            "pcm",
            "audio/pcm",
        ),
        other => anyhow::bail!("unsupported transcode target format '{other}'"),
    };

    run_ffmpeg(input, src_ext, &input_args, dst_ext, output_args, out_ct).await
}

async fn run_ffmpeg(
    input: &[u8],
    src_ext: &str,
    input_args: &[String],
    dst_ext: &str,
    output_args: &[&str],
    out_ct: &'static str,
) -> anyhow::Result<(Vec<u8>, &'static str)> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let src = std::env::temp_dir().join(format!("vg-tts-{stamp}-{seq}.{src_ext}"));
    let dst = std::env::temp_dir().join(format!("vg-tts-{stamp}-{seq}.{dst_ext}"));

    tokio::fs::write(&src, input).await?;
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error"]);
    cmd.args(input_args);
    cmd.arg("-i").arg(&src);
    cmd.args(output_args);
    cmd.arg(&dst);
    let out = cmd.output().await;

    let _ = tokio::fs::remove_file(&src).await;
    let result = match out {
        Ok(o) if o.status.success() => match tokio::fs::read(&dst).await {
            Ok(data) if !data.is_empty() => Ok((data, out_ct)),
            Ok(_) => Err(anyhow::anyhow!("ffmpeg produced empty output")),
            Err(e) => Err(anyhow::anyhow!("ffmpeg output unreadable: {e}")),
        },
        Ok(o) => Err(anyhow::anyhow!(
            "ffmpeg exit {}: {}",
            o.status,
            String::from_utf8_lossy(&o.stderr).trim()
        )),
        Err(e) => Err(anyhow::anyhow!("ffmpeg spawn failed: {e}")),
    };
    let _ = tokio::fs::remove_file(&dst).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_resolution_maps_known_and_defaults_unknown() {
        assert_eq!(resolve_gemini_voice(Some("Aoede"), "Aoede"), "Aoede");
        assert_eq!(resolve_gemini_voice(Some("aoede"), "Kore"), "Aoede");
        assert_eq!(resolve_gemini_voice(Some("kore"), "Aoede"), "Kore");
        assert_eq!(resolve_gemini_voice(Some("shaonv"), "Aoede"), "Aoede");
        assert_eq!(
            resolve_gemini_voice(Some("female-shaonv"), "Zephyr"),
            "Zephyr"
        );
        assert_eq!(resolve_gemini_voice(None, "leda"), "Leda");
    }

    #[test]
    fn cost_calculation_2026_vs_2027_tts_and_stt() {
        let tts_usage = json!({
            "promptTokenCount": 1000,
            "candidatesTokenCount": 2000,
            "promptTokensDetails": [{"modality": "TEXT", "tokenCount": 1000}],
            "candidatesTokensDetails": [{"modality": "AUDIO", "tokenCount": 2000}]
        });
        let c26 = calculate_cost_usd(&tts_usage, "gemini-3.8-flash-tts", 2026, true);
        // 1000 * 0.50 / 1M + 2000 * 9.00 / 1M = 0.0005 + 0.018 = 0.0185
        assert!((c26.cost_usd - 0.0185).abs() < 1e-9);
        assert_eq!(c26.input_tokens, 1000);
        assert_eq!(c26.output_tokens, 2000);

        let c27 = calculate_cost_usd(&tts_usage, "gemini-3.8-flash-tts", 2027, true);
        // 1000 * 1.00 / 1M + 2000 * 18.00 / 1M = 0.001 + 0.036 = 0.037
        assert!((c27.cost_usd - 0.037).abs() < 1e-9);

        let stt_usage = json!({
            "promptTokenCount": 4000,
            "candidatesTokenCount": 100,
            "thoughtsTokenCount": 300,
            "promptTokensDetails": [{"modality": "AUDIO", "tokenCount": 3950}, {"modality": "TEXT", "tokenCount": 50}],
            "candidatesTokensDetails": [{"modality": "TEXT", "tokenCount": 100}]
        });
        let s26 = calculate_cost_usd(&stt_usage, "gemini-3.8-flash", 2026, false);
        // 4000 * 0.75 / 1M + (100 + 300) * 3.75 / 1M = 0.003 + 0.0015 = 0.0045
        assert!((s26.cost_usd - 0.0045).abs() < 1e-9);
        assert_eq!(s26.input_tokens, 4000);
        assert_eq!(s26.output_tokens, 400);

        let s27 = calculate_cost_usd(&stt_usage, "gemini-3.8-flash", 2027, false);
        assert!((s27.cost_usd - 0.009).abs() < 1e-9);
    }

    #[test]
    fn mime_inference_handles_content_type_and_extensions() {
        assert_eq!(infer_audio_mime(Some("audio/ogg; codecs=opus"), "a.bin"), "audio/ogg");
        assert_eq!(
            infer_audio_mime(Some("application/octet-stream"), "voice.opus"),
            "audio/ogg"
        );
        assert_eq!(infer_audio_mime(None, "clip.mp3"), "audio/mp3");
        assert_eq!(infer_audio_mime(None, "clip.m4a"), "audio/mp4");
        assert_eq!(infer_audio_mime(None, "clip.unknown"), "audio/wav");
    }

    #[test]
    fn pcm_sample_rate_parsing() {
        assert_eq!(
            parse_pcm_sample_rate("audio/L16;codec=pcm;rate=24000"),
            24_000
        );
        assert_eq!(parse_pcm_sample_rate("audio/pcm; rate=16000"), 16_000);
        assert_eq!(parse_pcm_sample_rate("audio/pcm"), 24_000);
    }

    #[test]
    fn classify_429_rate_limit_is_transient_not_depleted() {
        let google_429 = r#"{
            "error": {
                "code": 429,
                "message": "You exceeded your current quota, please check your plan and billing details. For more information on this error, head to: https://aistudio.google.com/docs/rate-limits.",
                "status": "RESOURCE_EXHAUSTED"
            }
        }"#;
        let err = classify_http_error(StatusCode::TOO_MANY_REQUESTS, google_429);
        assert!(matches!(err, GeminiError::Upstream(_)), "got: {err}");
    }

    #[test]
    fn classify_402_and_403_prepayment_are_depleted() {
        let e402 = classify_http_error(
            StatusCode::PAYMENT_REQUIRED,
            r#"{"error":{"message":"Your prepayment credits are depleted."}}"#,
        );
        assert!(matches!(e402, GeminiError::QuotaDepleted(_)));

        let e403 = classify_http_error(
            StatusCode::FORBIDDEN,
            r#"{"error":{"message":"The billing account for this project is disabled."}}"#,
        );
        assert!(matches!(e403, GeminiError::QuotaDepleted(_)));
    }

    #[test]
    fn is_gemini_prebuilt_voice_checks() {
        assert!(is_gemini_prebuilt_voice("Aoede"));
        assert!(is_gemini_prebuilt_voice("aoede"));
        assert!(is_gemini_prebuilt_voice(" Kore "));
        assert!(!is_gemini_prebuilt_voice("shaonv"));
        assert!(!is_gemini_prebuilt_voice("female-shaonv"));
        assert!(!is_gemini_prebuilt_voice(""));
    }
}
