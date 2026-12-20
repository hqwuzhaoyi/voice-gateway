//! Four inbound HTTP + SSE protocols exposed on `:8091`:
//! 1. OpenAI Audio (`POST /v1/audio/speech`, `/v1/audio/transcriptions`, `/v1/audio/translations`, `GET /v1/models`, `GET /v1/audio/voices`, `GET /v1/audio/speech/voices`)
//! 2. Gemini Native (`POST /v1beta/models/{model_action}` — `:generateContent` & `:streamGenerateContent`)
//! 3. MiniMax Native (`POST /v1/t2a_v2`, `POST /v1/speech_to_text`)
//! 4. Xiaomi MiMo / Chat Audio (`POST /v1/chat/completions` — sync + SSE audio & multimodal `input_audio` STT)

use std::collections::HashMap;
use std::convert::Infallible;

use axum::body::Bytes;
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::ReceiverStream;

use crate::canonical::{
    normalize_audio_format, CanonicalSttRequest, CanonicalTtsRequest, ProtocolKind, TtsStreamEvent,
};
use crate::router_engine::{
    execute_canonical_stt, execute_canonical_tts, execute_canonical_tts_stream, TtsStreamSession,
};
use crate::{constant_time_eq, openai_error, read_upload, wants_verbose, AppState, PROVIDER_HEADER};

pub fn with_provider_header(mut resp: Response, provider: &str) -> Response {
    if let Ok(val) = HeaderValue::from_str(provider) {
        resp.headers_mut()
            .insert(HeaderName::from_static(PROVIDER_HEADER), val);
    }
    resp
}

#[allow(clippy::result_large_err)]
pub fn check_inbound_auth_multi(
    state: &AppState,
    headers: &HeaderMap,
    query: Option<&HashMap<String, String>>,
) -> Result<Option<i64>, Response> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")));
    let goog_key = headers
        .get("x-goog-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let api_key_hdr = headers
        .get("api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let query_key = query
        .and_then(|q| q.get("key").map(|s| s.trim()))
        .filter(|s| !s.is_empty());

    let presented = bearer.or(goog_key).or(api_key_hdr).or(query_key);
    if let Some(k) = presented {
        if let Some((token_id, _name)) = state.store.authenticate_gateway_token(k) {
            return Ok(Some(token_id));
        }
        if let Some(expected) = state.bridge_key.as_deref() {
            if constant_time_eq(k.as_bytes(), expected.as_bytes()) {
                return Ok(None);
            }
        }
        return Err(openai_error(
            StatusCode::UNAUTHORIZED,
            "invalid or missing API key",
        ));
    }

    if state.bridge_key.is_some() || state.store.has_any_gateway_tokens() {
        return Err(openai_error(
            StatusCode::UNAUTHORIZED,
            "invalid or missing API key",
        ));
    }
    Ok(None)
}

fn attach_stream_headers(mut resp: Response, session: &TtsStreamSession) -> Response {
    if let Ok(v) = HeaderValue::from_str(&session.provider) {
        resp.headers_mut()
            .insert(HeaderName::from_static(PROVIDER_HEADER), v);
    }
    if let Ok(v) = HeaderValue::from_str(&session.resolved_model) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-voice-model"), v);
    }
    if let Ok(v) = HeaderValue::from_str(if session.fallback_used { "true" } else { "false" }) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-voice-fallback"), v);
    }
    resp
}

fn build_sse_response<F>(session: TtsStreamSession, mut map_event: F) -> Response
where
    F: FnMut(TtsStreamEvent, &str, &str) -> Vec<Event> + Send + 'static,
{
    let model = session.resolved_model.clone();
    let voice = session.resolved_voice.clone();
    let (out_tx, out_rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);
    let mut rx = session.rx;
    let headers_snap_provider = session.provider.clone();
    let headers_snap_model = session.resolved_model.clone();
    let headers_snap_fb = session.fallback_used;

    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let mapped = map_event(ev, &model, &voice);
            for sse_ev in mapped {
                if out_tx.send(Ok(sse_ev)).await.is_err() {
                    return;
                }
            }
        }
    });

    let stream = ReceiverStream::new(out_rx);
    let sse = Sse::new(stream).keep_alive(KeepAlive::default());
    let mut resp = sse.into_response();
    if let Ok(v) = HeaderValue::from_str(&headers_snap_provider) {
        resp.headers_mut()
            .insert(HeaderName::from_static(PROVIDER_HEADER), v);
    }
    if let Ok(v) = HeaderValue::from_str(&headers_snap_model) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-voice-model"), v);
    }
    if let Ok(v) = HeaderValue::from_str(if headers_snap_fb { "true" } else { "false" }) {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-voice-fallback"), v);
    }
    let _ = attach_stream_headers;
    resp
}

// ---------------------------------------------------------------------------
// 1. OpenAI Inbound Endpoints
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct OpenAiSpeechReq {
    #[serde(default)]
    pub model: Option<String>,
    pub input: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub response_format: Option<String>,
    #[serde(default)]
    pub speed: Option<f64>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub stream_format: Option<String>,
}

pub async fn openai_speech(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(req): Json<OpenAiSpeechReq>,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    if req.input.trim().is_empty() {
        return openai_error(StatusCode::BAD_REQUEST, "'input' is required");
    }
    let format = match normalize_audio_format(req.response_format.as_deref()) {
        Ok(f) => f,
        Err(msg) => return openai_error(StatusCode::BAD_REQUEST, msg),
    };
    let wants_sse = req
        .stream_format
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("sse"));

    let canonical = CanonicalTtsRequest {
        text: req.input,
        instructions: req.instructions,
        requested_model: req.model,
        voice: req.voice,
        speed: req.speed,
        format,
        inbound_protocol: ProtocolKind::OpenAi,
        client_token_id,
    };

    if wants_sse {
        match execute_canonical_tts_stream(&state, canonical, None, None).await {
            Ok(session) => build_sse_response(session, |ev, _model, _voice| match ev {
                TtsStreamEvent::AudioDelta { bytes, .. } => vec![Event::default()
                    .event("speech.audio.delta")
                    .data(
                        json!({
                            "type": "speech.audio.delta",
                            "audio": BASE64.encode(&bytes),
                        })
                        .to_string(),
                    )],
                TtsStreamEvent::Done {
                    input_tokens,
                    output_tokens,
                    ..
                } => vec![Event::default()
                    .event("speech.audio.done")
                    .data(
                        json!({
                            "type": "speech.audio.done",
                            "usage": {
                                "input_tokens": input_tokens,
                                "output_tokens": output_tokens,
                                "total_tokens": input_tokens + output_tokens,
                            }
                        })
                        .to_string(),
                    )],
                TtsStreamEvent::Error { message, .. } => vec![Event::default().event("error").data(
                    json!({ "error": { "message": message.message } }).to_string(),
                )],
            }),
            Err((status, msg)) => openai_error(status, msg),
        }
    } else {
        match execute_canonical_tts(&state, canonical, None, None).await {
            Ok(outcome) => {
                let resp = (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, outcome.content_type)],
                    Bytes::from(outcome.bytes),
                )
                    .into_response();
                with_provider_header(resp, &outcome.provider)
            }
            Err((status, msg)) => openai_error(status, msg),
        }
    }
}

pub async fn openai_transcribe(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    multipart: Multipart,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let upload = match read_upload(multipart).await {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let verbose = wants_verbose(&headers, upload.response_format.as_deref());
    let req = CanonicalSttRequest {
        audio: upload.data,
        filename: upload.filename,
        content_type: upload.content_type,
        requested_model: upload.model,
        language: upload.language,
        prompt: upload.prompt,
        verbose,
        response_format: upload.response_format,
        inbound_protocol: ProtocolKind::OpenAi,
        client_token_id,
    };
    match execute_canonical_stt(&state, req, None, None).await {
        Ok(outcome) => with_provider_header(
            (StatusCode::OK, Json(outcome.body)).into_response(),
            &outcome.provider,
        ),
        Err((status, msg)) => openai_error(status, msg),
    }
}

pub async fn openai_list_models(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(resp) = check_inbound_auth_multi(&state, &headers, Some(&query)) {
        return resp;
    }
    let catalog = crate::build_gateway_models_catalog(&state.store);
    let data: Vec<Value> = catalog
        .into_iter()
        .map(|item| {
            json!({
                "id": item.get("id").cloned().unwrap_or(Value::Null),
                "object": "model",
                "created": 0,
                "owned_by": item.get("owned_by").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    (StatusCode::OK, Json(json!({ "object": "list", "data": data }))).into_response()
}

pub async fn openai_list_voices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(resp) = check_inbound_auth_multi(&state, &headers, Some(&query)) {
        return resp;
    }
    let provider = query.get("provider").map(String::as_str);
    let model = query.get("model").map(String::as_str);
    let voices = crate::build_gateway_voices_catalog(&state.store, provider, model);
    (StatusCode::OK, Json(json!({ "voices": voices }))).into_response()
}

// ---------------------------------------------------------------------------
// 2. Gemini Native Inbound Endpoint (`/v1beta/models/{model_action}`)
// ---------------------------------------------------------------------------

pub async fn gemini_models_action(
    State(state): State<AppState>,
    Path(model_action): Path<String>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };

    let Some((raw_model, action)) = model_action.rsplit_once(':') else {
        return openai_error(
            StatusCode::BAD_REQUEST,
            "expected path '/v1beta/models/<model>:generateContent' or ':streamGenerateContent'",
        );
    };
    let is_stream = match action {
        "generateContent" => false,
        "streamGenerateContent" => true,
        _ => {
            return openai_error(
                StatusCode::NOT_FOUND,
                format!("unsupported Gemini model action ':{action}'"),
            );
        }
    };
    let model = if raw_model.trim().is_empty() {
        None
    } else {
        Some(raw_model.trim().to_string())
    };

    // Inspect contents to distinguish Audio Output TTS vs Audio Input STT
    let wants_audio = body
        .pointer("/generationConfig/responseModalities")
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|m| m.eq_ignore_ascii_case("AUDIO"))
        });

    let mut inline_audio: Option<(String, Vec<u8>)> = None;
    let mut text_parts: Vec<String> = Vec::new();
    if let Some(contents) = body.get("contents").and_then(Value::as_array) {
        for c in contents {
            if let Some(parts) = c.get("parts").and_then(Value::as_array) {
                for p in parts {
                    if let Some(t) = p.get("text").and_then(Value::as_str) {
                        if !t.trim().is_empty() {
                            text_parts.push(t.trim().to_string());
                        }
                    }
                    if let Some(inline) = p.get("inlineData") {
                        if let Some(b64) = inline.get("data").and_then(Value::as_str) {
                            let mime = inline
                                .get("mimeType")
                                .and_then(Value::as_str)
                                .unwrap_or("audio/wav")
                                .to_string();
                            if let Ok(decoded) = BASE64.decode(b64.trim()) {
                                if !decoded.is_empty() {
                                    inline_audio = Some((mime, decoded));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if !wants_audio {
        if let Some((mime, audio_bytes)) = inline_audio {
            let prompt = if text_parts.is_empty() {
                None
            } else {
                Some(text_parts.join("\n"))
            };
            let ext = if mime.contains("mp3") || mime.contains("mpeg") {
                "mp3"
            } else if mime.contains("ogg") || mime.contains("opus") {
                "ogg"
            } else {
                "wav"
            };
            let stt_req = CanonicalSttRequest {
                audio: Bytes::from(audio_bytes),
                filename: format!("gemini_input.{ext}"),
                content_type: Some(mime),
                requested_model: model,
                language: None,
                prompt,
                verbose: false,
                response_format: Some("json".into()),
                inbound_protocol: ProtocolKind::Gemini,
                client_token_id,
            };
            return match execute_canonical_stt(&state, stt_req, None, None).await {
                Ok(out) => {
                    let payload = json!({
                        "candidates": [{
                            "content": {
                                "role": "model",
                                "parts": [{ "text": out.text }]
                            },
                            "finishReason": "STOP"
                        }],
                        "usageMetadata": {
                            "promptTokenCount": out.input_tokens,
                            "candidatesTokenCount": out.output_tokens
                        }
                    });
                    with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
                }
                Err((status, msg)) => openai_error(status, msg),
            };
        }
    }

    // TTS Path
    let text = text_parts.join("\n");
    if text.trim().is_empty() {
        return openai_error(
            StatusCode::BAD_REQUEST,
            "Gemini generateContent audio request requires non-empty text part",
        );
    }
    let voice = body
        .pointer("/generationConfig/speechConfig/voiceConfig/prebuiltVoiceConfig/voiceName")
        .and_then(Value::as_str)
        .map(str::to_string);

    let canonical = CanonicalTtsRequest {
        text,
        instructions: None,
        requested_model: model,
        voice,
        speed: None,
        format: "pcm".into(),
        inbound_protocol: ProtocolKind::Gemini,
        client_token_id,
    };

    if is_stream {
        match execute_canonical_tts_stream(&state, canonical, None, None).await {
            Ok(session) => build_sse_response(session, |ev, _model, _voice| match ev {
                TtsStreamEvent::AudioDelta {
                    bytes,
                    content_type,
                    ..
                } => {
                    let mime = if content_type == "audio/pcm" {
                        "audio/L16;rate=24000".to_string()
                    } else {
                        content_type
                    };
                    vec![Event::default().data(
                        json!({
                            "candidates": [{
                                "content": {
                                    "role": "model",
                                    "parts": [{
                                        "inlineData": {
                                            "mimeType": mime,
                                            "data": BASE64.encode(&bytes)
                                        }
                                    }]
                                }
                            }]
                        })
                        .to_string(),
                    )]
                }
                TtsStreamEvent::Done {
                    input_tokens,
                    output_tokens,
                    ..
                } => vec![Event::default().data(
                    json!({
                        "candidates": [{
                            "content": { "role": "model", "parts": [] },
                            "finishReason": "STOP"
                        }],
                        "usageMetadata": {
                            "promptTokenCount": input_tokens,
                            "candidatesTokenCount": output_tokens
                        }
                    })
                    .to_string(),
                )],
                TtsStreamEvent::Error { message, .. } => vec![Event::default().data(
                    json!({ "error": { "message": message.message } }).to_string(),
                )],
            }),
            Err((status, msg)) => openai_error(status, msg),
        }
    } else {
        match execute_canonical_tts(&state, canonical, None, None).await {
            Ok(out) => {
                let mime = if out.format == "pcm" {
                    "audio/L16;rate=24000".to_string()
                } else {
                    out.content_type.clone()
                };
                let payload = json!({
                    "candidates": [{
                        "content": {
                            "role": "model",
                            "parts": [{
                                "inlineData": {
                                    "mimeType": mime,
                                    "data": BASE64.encode(&out.bytes)
                                }
                            }]
                        },
                        "finishReason": "STOP"
                    }],
                    "usageMetadata": {
                        "promptTokenCount": out.input_tokens,
                        "candidatesTokenCount": out.output_tokens
                    }
                });
                with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
            }
            Err((status, msg)) => openai_error(status, msg),
        }
    }
}

// ---------------------------------------------------------------------------
// 3. MiniMax Native Inbound Endpoints (`/v1/t2a_v2`, `/v1/speech_to_text`)
// ---------------------------------------------------------------------------

pub async fn minimax_t2a_v2(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };

    let text = body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if text.trim().is_empty() {
        return openai_error(StatusCode::BAD_REQUEST, "'text' is required");
    }

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let voice = body
        .pointer("/voice_setting/voice_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let speed = body.pointer("/voice_setting/speed").and_then(Value::as_f64);
    let req_fmt = body.pointer("/audio_setting/format").and_then(Value::as_str);
    let format = match normalize_audio_format(req_fmt) {
        Ok(f) => f,
        Err(msg) => return openai_error(StatusCode::BAD_REQUEST, msg),
    };
    let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);

    let canonical = CanonicalTtsRequest {
        text,
        instructions: None,
        requested_model: model,
        voice,
        speed,
        format,
        inbound_protocol: ProtocolKind::MiniMax,
        client_token_id,
    };

    if is_stream {
        match execute_canonical_tts_stream(&state, canonical, None, None).await {
            Ok(session) => build_sse_response(session, |ev, _model, _voice| match ev {
                TtsStreamEvent::AudioDelta { bytes, .. } => vec![Event::default().data(
                    json!({
                        "data": {
                            "audio": hex::encode(&bytes),
                            "status": 1
                        },
                        "base_resp": { "status_code": 0, "status_msg": "success" }
                    })
                    .to_string(),
                )],
                TtsStreamEvent::Done { input_tokens, .. } => vec![Event::default().data(
                    json!({
                        "data": { "audio": "", "status": 2 },
                        "extra_info": { "usage_characters": input_tokens },
                        "base_resp": { "status_code": 0, "status_msg": "success" }
                    })
                    .to_string(),
                )],
                TtsStreamEvent::Error { message, .. } => vec![Event::default().data(
                    json!({
                        "base_resp": { "status_code": 502, "status_msg": message.message }
                    })
                    .to_string(),
                )],
            }),
            Err((status, msg)) => openai_error(status, msg),
        }
    } else {
        match execute_canonical_tts(&state, canonical, None, None).await {
            Ok(out) => {
                let payload = json!({
                    "data": {
                        "audio": hex::encode(&out.bytes),
                        "status": 2
                    },
                    "extra_info": {
                        "audio_format": out.format,
                        "audio_size": out.bytes.len(),
                        "usage_characters": out.input_tokens
                    },
                    "base_resp": { "status_code": 0, "status_msg": "success" }
                });
                with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
            }
            Err((status, msg)) => openai_error(status, msg),
        }
    }
}

pub async fn minimax_stt(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    multipart: Multipart,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let upload = match read_upload(multipart).await {
        Ok(u) => u,
        Err(resp) => return resp,
    };
    let req = CanonicalSttRequest {
        audio: upload.data,
        filename: upload.filename,
        content_type: upload.content_type,
        requested_model: upload.model,
        language: upload.language,
        prompt: upload.prompt,
        verbose: false,
        response_format: upload.response_format,
        inbound_protocol: ProtocolKind::MiniMax,
        client_token_id,
    };
    match execute_canonical_stt(&state, req, None, None).await {
        Ok(out) => {
            let payload = json!({
                "text": out.text,
                "base_resp": { "status_code": 0, "status_msg": "success" }
            });
            with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
        }
        Err((status, msg)) => openai_error(status, msg),
    }
}

// ---------------------------------------------------------------------------
// 4. Xiaomi MiMo / OpenAI Chat Completions Audio Endpoint (`/v1/chat/completions`)
// ---------------------------------------------------------------------------

enum ChatIntent {
    Stt,
    Tts,
    UnsupportedTextLlm,
}

fn classify_chat_completions_intent(body: &Value, messages: &[Value], known_tts: bool) -> ChatIntent {
    if messages.iter().any(|msg| {
        msg["content"].as_array().is_some_and(|parts| {
            parts.iter().any(|part| part["type"] == "input_audio")
        })
    }) {
        ChatIntent::Stt
    } else if known_tts || body["audio"].is_object()
        || body["modalities"].as_array().is_some_and(|items| items.iter().any(|m| m == "audio"))
    {
        ChatIntent::Tts
    } else {
        ChatIntent::UnsupportedTextLlm
    }
}

fn known_chat_tts_model(store: &crate::Store, model: &str) -> bool {
    let model = model.trim();
    if model.is_empty() {
        return false;
    }
    let lower = model.to_ascii_lowercase();
    let cfg = store.runtime_config();
    crate::canonical::is_deprecated_openai_tts_model(model)
        || lower.starts_with("speech-")
        || lower.ends_with("-tts")
        || lower.starts_with("mimo-") && lower.contains("-tts-")
        || [&cfg.gemini_tts_model, &cfg.minimax_tts_model, &cfg.xiaomi_mimo_tts_model, &cfg.openai_tts_model]
            .iter().any(|m| m.eq_ignore_ascii_case(model))
        || store.resolve_model_alias(Some(model)).is_some()
        || store.resolve_route_group(Some(model)).is_some()
}

pub async fn chat_completions_audio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> Response {
    let client_token_id = match check_inbound_auth_multi(&state, &headers, Some(&query)) {
        Ok(id) => id,
        Err(resp) => return resp,
    };

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let is_stream = body.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let known_tts = model.as_deref().is_some_and(|m| known_chat_tts_model(&state.store, m));
    let intent = classify_chat_completions_intent(&body, &messages, known_tts);
    if matches!(intent, ChatIntent::UnsupportedTextLlm) {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": {
            "message": "Only audio transcription and speech synthesis are supported on this endpoint",
            "type": "invalid_request_error",
            "code": "unsupported_text_chat"
        }}))).into_response();
    }
    if matches!(intent, ChatIntent::Stt) {
        let mut found_audio: Option<(String, Vec<u8>)> = None;
        let mut text_prompts: Vec<String> = Vec::new();
        for msg in &messages {
            if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                for part in arr {
                    let typ = part.get("type").and_then(Value::as_str).unwrap_or("");
                    if typ == "input_audio" {
                        if let Some(data_str) = part.pointer("/input_audio/data").and_then(Value::as_str) {
                            let fmt_hint = part.pointer("/input_audio/format").and_then(Value::as_str);
                            if let Some((mime, decoded)) = decode_data_or_b64(data_str, fmt_hint) {
                                found_audio = Some((mime, decoded));
                            }
                        }
                    } else if typ == "text" {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                text_prompts.push(t.trim().to_string());
                            }
                        }
                    }
                }
            }
        }

        let Some((mime, audio_bytes)) = found_audio else {
            return openai_error(StatusCode::BAD_REQUEST, "invalid input_audio data");
        };
        let ext = if mime.contains("mp3") || mime.contains("mpeg") {
            "mp3"
        } else {
            "wav"
        };
        let req = CanonicalSttRequest {
            audio: Bytes::from(audio_bytes),
            filename: format!("chat_input.{ext}"),
            content_type: Some(mime),
            requested_model: model,
            language: body.pointer("/asr_options/language")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
                .map(str::to_owned),
            prompt: if text_prompts.is_empty() {
                None
            } else {
                Some(text_prompts.join("\n"))
            },
            verbose: false,
            response_format: Some("json".into()),
            inbound_protocol: ProtocolKind::XiaomiMimo,
            client_token_id,
        };
        return match execute_canonical_stt(&state, req, None, None).await {
            Ok(out) => {
                let payload = json!({
                    "id": "chatcmpl-voice-gateway",
                    "object": "chat.completion",
                    "created": 0,
                    "model": out.resolved_model,
                    "choices": [{
                        "index": 0,
                        "message": { "role": "assistant", "content": out.text },
                        "finish_reason": "stop"
                    }],
                    "usage": {
                        "prompt_tokens": out.input_tokens,
                        "completion_tokens": out.output_tokens,
                        "total_tokens": out.input_tokens + out.output_tokens
                    }
                });
                with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
            }
            Err((status, msg)) => openai_error(status, msg),
        };
    }

    // TTS via Chat Completions (`role: "user"` instructions + `role: "assistant"` text)
    let mut instructions_parts: Vec<String> = Vec::new();
    let mut assistant_text: Option<String> = None;
    let mut fallback_text: Option<String> = None;

    for msg in &messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        let content = msg
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(text) = content else { continue };
        match role {
            "user" | "system" => {
                instructions_parts.push(text.to_string());
                fallback_text = Some(text.to_string());
            }
            "assistant" => {
                assistant_text = Some(text.to_string());
            }
            _ => {}
        }
    }

    let (target_text, instructions) = match assistant_text {
        Some(t) => (
            t,
            if instructions_parts.is_empty() {
                None
            } else {
                Some(instructions_parts.join("\n"))
            },
        ),
        None => match fallback_text {
            Some(t) => (t, None),
            None => {
                return openai_error(
                    StatusCode::BAD_REQUEST,
                    "messages must contain assistant text (or user text) for chat audio synthesis",
                );
            }
        },
    };

    let raw_fmt = body.pointer("/audio/format").and_then(Value::as_str);
    let default_fmt = if is_stream { "pcm16" } else { "wav" };
    let format = match normalize_audio_format(Some(raw_fmt.unwrap_or(default_fmt))) {
        Ok(f) => f,
        Err(msg) => return openai_error(StatusCode::BAD_REQUEST, msg),
    };
    let voice = body
        .pointer("/audio/voice")
        .and_then(Value::as_str)
        .map(str::to_string);

    let canonical = CanonicalTtsRequest {
        text: target_text,
        instructions,
        requested_model: model,
        voice,
        speed: None,
        format,
        inbound_protocol: ProtocolKind::XiaomiMimo,
        client_token_id,
    };

    if is_stream {
        match execute_canonical_tts_stream(&state, canonical, None, None).await {
            Ok(session) => {
                build_sse_response(session, move |ev, model, _voice| match ev {
                    TtsStreamEvent::AudioDelta { bytes, .. } => vec![Event::default().data(
                        json!({
                            "id": "chatcmpl-voice-gateway",
                            "object": "chat.completion.chunk",
                            "created": 0,
                            "model": model,
                            "choices": [{
                                "index": 0,
                                "delta": {
                                    "role": "assistant",
                                    "audio": { "data": BASE64.encode(&bytes) }
                                },
                                "finish_reason": null
                            }]
                        })
                        .to_string(),
                    )],
                    TtsStreamEvent::Done {
                        input_tokens,
                        output_tokens,
                        ..
                    } => vec![
                        Event::default().data(
                            json!({
                                "id": "chatcmpl-voice-gateway",
                                "object": "chat.completion.chunk",
                                "created": 0,
                                "model": model,
                                "choices": [{
                                    "index": 0,
                                    "delta": {},
                                    "finish_reason": "stop"
                                }],
                                "usage": {
                                    "prompt_tokens": input_tokens,
                                    "completion_tokens": output_tokens,
                                    "total_tokens": input_tokens + output_tokens
                                }
                            })
                            .to_string(),
                        ),
                        Event::default().data("[DONE]"),
                    ],
                    TtsStreamEvent::Error { message, .. } => vec![Event::default().data(
                        json!({ "error": { "message": message.message } }).to_string(),
                    )],
                })
            }
            Err((status, msg)) => openai_error(status, msg),
        }
    } else {
        match execute_canonical_tts(&state, canonical.clone(), None, None).await {
            Ok(out) => {
                let payload = json!({
                    "id": "chatcmpl-voice-gateway",
                    "object": "chat.completion",
                    "created": 0,
                    "model": out.resolved_model,
                    "choices": [{
                        "index": 0,
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "audio": {
                                "id": "audio-voice-gateway",
                                "data": BASE64.encode(&out.bytes),
                                "transcript": canonical.text
                            }
                        },
                        "finish_reason": "stop"
                    }],
                    "usage": {
                        "prompt_tokens": out.input_tokens,
                        "completion_tokens": out.output_tokens,
                        "total_tokens": out.input_tokens + out.output_tokens
                    }
                });
                with_provider_header((StatusCode::OK, Json(payload)).into_response(), &out.provider)
            }
            Err((status, msg)) => openai_error(status, msg),
        }
    }
}

fn decode_data_or_b64(raw: &str, fmt_hint: Option<&str>) -> Option<(String, Vec<u8>)> {
    let trimmed = raw.trim();
    if let Some(after_data) = trimmed.strip_prefix("data:") {
        let (meta, b64_part) = after_data.split_once(',')?;
        let mime = meta.split(';').next().unwrap_or("audio/wav").to_string();
        let bytes = BASE64.decode(b64_part.trim()).ok()?;
        return (!bytes.is_empty()).then_some((mime, bytes));
    }
    let bytes = BASE64.decode(trimmed).ok()?;
    let mime = match fmt_hint.unwrap_or("wav").to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        _ => "audio/wav",
    }
    .to_string();
    (!bytes.is_empty()).then_some((mime, bytes))
}
