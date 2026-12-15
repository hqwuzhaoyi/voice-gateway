//! Unified multi-protocol routing engine (`sync` + pre-first-chunk failover `SSE` streaming).

use std::time::{Instant, SystemTime};

use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::canonical::{
    CanonicalSttRequest, CanonicalSttResponse, CanonicalTtsRequest, CanonicalTtsResponse,
    ProtocolKind, TtsStreamEvent,
};
use crate::providers::{
    self, effective_tts_model, estimate_stt_cost_usd, estimate_tts_cost_usd, provider_label,
    ProviderError,
};
use crate::quota::utc_year_month;
use crate::store::{
    AdminRouteGroupView, ChannelRecord, NewRequestLog, RouteGroupMember, RuntimeConfig, Store,
};
use crate::AppState;

pub struct TtsStreamSession {
    pub provider: String,
    pub resolved_model: String,
    pub resolved_voice: String,
    pub fallback_used: bool,
    pub rx: mpsc::Receiver<TtsStreamEvent>,
}

struct RoutePlan {
    protocols: Vec<ProtocolKind>,
    alias_protocol: Option<ProtocolKind>,
    alias_model: Option<String>,
    alias_voice: Option<String>,
    group: Option<AdminRouteGroupView>,
    apply_group_model_default: bool,
}

pub(crate) fn is_explicit_mimo_model(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = m.to_ascii_lowercase();
    lower.starts_with("mimo-") || lower.starts_with("xiaomi/")
}

pub(crate) fn is_explicit_minimax_model(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = m.to_ascii_lowercase();
    lower.starts_with("speech-") || lower.starts_with("asr-") || lower.starts_with("minimax")
}

pub(crate) fn is_explicit_openai_model(model: Option<&str>) -> bool {
    let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let lower = m.to_ascii_lowercase();
    lower.starts_with("openai/")
        || lower.starts_with("gpt-transcribe")
        || (lower.starts_with("gpt-4o") && lower.contains("transcribe"))
}

pub(crate) fn is_explicit_gemini_model(model: Option<&str>) -> bool {
    model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|m| m.to_ascii_lowercase().starts_with("gemini-"))
}

fn strip_group_prefix_loose(raw: &str) -> &str {
    if raw.len() > 6 && raw[..6].eq_ignore_ascii_case("group/") {
        raw[6..].trim()
    } else {
        raw
    }
}

fn is_generic_or_group_model(requested_model: Option<&str>, group_slug: &str) -> bool {
    let Some(raw) = requested_model.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    if crate::canonical::is_deprecated_openai_tts_model(raw) || raw.eq_ignore_ascii_case("whisper-1") {
        return true;
    }
    let raw_stripped = strip_group_prefix_loose(raw);
    let slug_stripped = strip_group_prefix_loose(group_slug.trim());
    raw.eq_ignore_ascii_case(group_slug.trim()) || raw_stripped.eq_ignore_ascii_case(slug_stripped)
}

fn plan_from_route_group(
    store: &Store,
    group: AdminRouteGroupView,
    requested_model: Option<&str>,
    capability: &str,
    current_month: &str,
) -> RoutePlan {
    let mut enabled_members: Vec<(usize, ProtocolKind)> = group
        .members
        .iter()
        .enumerate()
        .filter(|(_, m)| m.enabled)
        .filter_map(|(idx, m)| ProtocolKind::from_str_loose(&m.protocol).map(|pk| (idx, pk)))
        .collect();

    if group.strategy == "quota_first" && enabled_members.len() > 1 {
        let ratios = store.protocol_best_remaining_ratios(capability, current_month);
        enabled_members.sort_by(|(idx_a, pa), (idx_b, pb)| {
            let ra = ratios.get(pa).copied().unwrap_or(-1.0);
            let rb = ratios.get(pb).copied().unwrap_or(-1.0);
            rb.partial_cmp(&ra)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| idx_a.cmp(idx_b))
        });
    }

    let mut protocols: Vec<ProtocolKind> = enabled_members.into_iter().map(|(_, p)| p).collect();
    if !group.fallback_enabled {
        protocols.truncate(1);
    }
    let apply_group_model_default = is_generic_or_group_model(requested_model, &group.slug);

    RoutePlan {
        protocols,
        alias_protocol: None,
        alias_model: None,
        alias_voice: None,
        group: Some(group),
        apply_group_model_default,
    }
}

fn group_member_for(
    plan: &RoutePlan,
    proto: ProtocolKind,
) -> Option<&RouteGroupMember> {
    plan.group.as_ref().and_then(|g| {
        g.members
            .iter()
            .find(|m| m.enabled && ProtocolKind::from_str_loose(&m.protocol) == Some(proto))
    })
}

fn tts_overrides_for_step<'a>(
    plan: &'a RoutePlan,
    proto: ProtocolKind,
    ch: &ChannelRecord,
    req: &CanonicalTtsRequest,
) -> (Option<&'a str>, Option<&'a str>, Option<String>) {
    if plan.alias_protocol == Some(proto) {
        return (
            plan.alias_model.as_deref(),
            plan.alias_voice.as_deref(),
            req.instructions.clone(),
        );
    }
    let Some(member) = group_member_for(plan, proto) else {
        return (None, None, req.instructions.clone());
    };
    let is_default_group = plan.group.as_ref().is_some_and(|g| g.is_default);
    let override_model = if plan.apply_group_model_default
        && !member.tts_model.trim().is_empty()
        && (!is_default_group || ch.tts_model.trim().is_empty())
    {
        Some(member.tts_model.trim())
    } else {
        None
    };
    let client_has_voice = req.voice.as_deref().is_some_and(|v| !v.trim().is_empty());
    let override_voice = if !client_has_voice
        && !member.voice.trim().is_empty()
        && (!is_default_group || ch.default_voice.trim().is_empty())
    {
        Some(member.voice.trim())
    } else {
        None
    };
    let client_has_instructions = req
        .instructions
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let effective_instructions = if !client_has_instructions && !member.instructions.trim().is_empty()
    {
        Some(member.instructions.trim().to_string())
    } else {
        req.instructions.clone()
    };
    (override_model, override_voice, effective_instructions)
}

fn stt_override_model_for_step<'a>(
    plan: &'a RoutePlan,
    proto: ProtocolKind,
    ch: &ChannelRecord,
) -> Option<&'a str> {
    if plan.alias_protocol == Some(proto) {
        return plan.alias_model.as_deref();
    }
    let member = group_member_for(plan, proto)?;
    let is_default_group = plan.group.as_ref().is_some_and(|g| g.is_default);
    if plan.apply_group_model_default
        && !member.stt_model.trim().is_empty()
        && (!is_default_group || ch.stt_model.trim().is_empty())
    {
        Some(member.stt_model.trim())
    } else {
        None
    }
}

fn resolve_route_plan(
    store: &Store,
    cfg: &RuntimeConfig,
    requested_model: Option<&str>,
    capability: &str,
    current_month: &str,
    force_protocol: Option<ProtocolKind>,
) -> RoutePlan {
    let order: Vec<ProtocolKind> = cfg
        .routing_order
        .iter()
        .filter_map(|s| ProtocolKind::from_str_loose(s))
        .collect();

    if let Some(fp) = force_protocol {
        return RoutePlan {
            protocols: vec![fp],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        };
    }

    if let Some(alias) = store.resolve_model_alias(requested_model) {
        if let Some(tp) = ProtocolKind::from_str_loose(&alias.target_protocol) {
            let mut protocols = vec![tp];
            if cfg.fallback_enabled {
                for p in &order {
                    if !protocols.contains(p) {
                        protocols.push(*p);
                    }
                }
            }
            return RoutePlan {
                protocols,
                alias_protocol: Some(tp),
                alias_model: Some(alias.target_model),
                alias_voice: if alias.target_voice.trim().is_empty() {
                    None
                } else {
                    Some(alias.target_voice)
                },
                group: None,
                apply_group_model_default: false,
            };
        }
    }

    if let Some(group) = store.resolve_route_group(requested_model) {
        return plan_from_route_group(store, group, requested_model, capability, current_month);
    }

    if is_explicit_mimo_model(requested_model) {
        return RoutePlan {
            protocols: vec![ProtocolKind::XiaomiMimo],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        };
    }
    if is_explicit_minimax_model(requested_model) {
        return RoutePlan {
            protocols: vec![ProtocolKind::MiniMax],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        };
    }
    if is_explicit_openai_model(requested_model) {
        return RoutePlan {
            protocols: vec![ProtocolKind::OpenAi],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        };
    }
    if is_explicit_gemini_model(requested_model) {
        let mut protocols = vec![ProtocolKind::Gemini];
        if cfg.fallback_enabled {
            for p in &order {
                if !protocols.contains(p) {
                    protocols.push(*p);
                }
            }
        }
        return RoutePlan {
            protocols,
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        };
    }

    if let Some(default_group) = store.resolve_route_group(Some("default")) {
        return plan_from_route_group(
            store,
            default_group,
            requested_model,
            capability,
            current_month,
        );
    }

    let protocols = if cfg.fallback_enabled {
        order
    } else {
        order.into_iter().take(1).collect()
    };

    RoutePlan {
        protocols,
        alias_protocol: None,
        alias_model: None,
        alias_voice: None,
        group: None,
        apply_group_model_default: false,
    }
}

fn trace_step(
    step: &str,
    provider: &str,
    key: Option<&str>,
    status: &str,
    detail: &str,
    ms: u64,
) -> Value {
    json!({
        "step": step,
        "provider": provider,
        "key": key,
        "status": status,
        "detail": detail,
        "ms": ms,
    })
}

fn candidates_for_step(
    store: &Store,
    proto: ProtocolKind,
    capability: &str,
    est_usd: f64,
    month: &str,
    force_channel_id: Option<i64>,
) -> Option<Vec<ChannelRecord>> {
    if let Some(cid) = force_channel_id {
        if let Some(ch) = store.get_channel_by_id(cid) {
            if ch.enabled
                && !ch.api_key.trim().is_empty()
                && crate::store::capabilities_include(&ch.capabilities, capability)
            {
                return Some(vec![ch]);
            }
        }
        return None;
    }
    if !store.has_enabled_protocol_with_capability(proto, capability) {
        return None;
    }
    Some(store.eligible_channels(proto, capability, est_usd, month))
}

fn failure_status(all_exhausted: bool, any_key_attempted: bool, last_status: Option<StatusCode>) -> StatusCode {
    if all_exhausted && (!any_key_attempted || last_status != Some(StatusCode::BAD_GATEWAY)) {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        last_status.unwrap_or(StatusCode::BAD_GATEWAY)
    }
}

pub(crate) async fn execute_canonical_tts(
    state: &AppState,
    req: CanonicalTtsRequest,
    force_protocol: Option<ProtocolKind>,
    force_channel_id: Option<i64>,
) -> Result<CanonicalTtsResponse, (StatusCode, String)> {
    let started = Instant::now();
    let cfg = state.store.runtime_config();
    let (utc_year, current_month) = utc_year_month(SystemTime::now());

    let plan = if let Some(cid) = force_channel_id {
        let Some(ch) = state.store.get_channel_by_id(cid) else {
            return Err((StatusCode::NOT_FOUND, format!("channel id {cid} not found")));
        };
        RoutePlan {
            protocols: vec![ch.protocol],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        }
    } else {
        resolve_route_plan(
            &state.store,
            &cfg,
            req.requested_model.as_deref(),
            "tts",
            &current_month,
            force_protocol,
        )
    };

    tracing::info!(
        inbound = %req.inbound_protocol,
        bytes = req.text.len(),
        model = req.requested_model.as_deref().unwrap_or("default"),
        voice = req.voice.as_deref().unwrap_or("default"),
        format = %req.format,
        chain = %plan.protocols.iter().map(|p| p.as_str()).collect::<Vec<_>>().join("->"),
        "canonical TTS request"
    );

    let mut trace: Vec<Value> = vec![trace_step(
        "ingress",
        req.inbound_protocol.as_str(),
        None,
        "ok",
        &format!("format={}", req.format),
        0,
    )];
    let mut rate_limited = false;
    let mut all_exhausted = false;
    let mut any_attempted = false;
    let mut last_err: Option<String> = None;
    let mut last_status: Option<StatusCode> = None;
    let explicit_force = force_protocol.is_some() || force_channel_id.is_some();

    for (proto_idx, proto) in plan.protocols.iter().enumerate() {
        let dummy_ch = ChannelRecord {
            id: 0,
            name: String::new(),
            protocol: *proto,
            api_key: String::new(),
            api_base: String::new(),
            tts_model: if plan.apply_group_model_default {
                group_member_for(&plan, *proto)
                    .map(|m| m.tts_model.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            },
            stt_model: String::new(),
            default_voice: String::new(),
            capabilities: "tts".into(),
            monthly_limit_usd: 0.0,
            priority: 0,
            enabled: true,
            extra_json: "{}".into(),
        };
        let est = estimate_tts_cost_usd(&dummy_ch, &cfg, &req, utc_year);
        let Some(candidates) = candidates_for_step(
            &state.store,
            *proto,
            "tts",
            est,
            &current_month,
            force_channel_id,
        ) else {
            continue;
        };

        if candidates.is_empty() {
            all_exhausted = true;
            trace.push(trace_step(
                "preflight",
                proto.as_str(),
                None,
                "skipped",
                "all active keys exhausted or disabled",
                started.elapsed().as_millis() as u64,
            ));
            continue;
        }

        let mut attempt_in_proto = false;
        for ch in candidates {
            let (override_model, override_voice, step_instructions) =
                tts_overrides_for_step(&plan, *proto, &ch, &req);
            let mut step_req = req.clone();
            step_req.instructions = step_instructions;
            attempt_in_proto = true;
            any_attempted = true;
            let step_start = Instant::now();
            match providers::synthesize_sync(
                &state.http,
                &ch,
                &cfg,
                &step_req,
                utc_year,
                override_model,
                override_voice,
            )
            .await
            {
                Ok((mut outcome, charge)) => {
                    state.store.record_channel_spend(
                        &current_month,
                        ch.id,
                        charge.cost_usd,
                        charge.input_tokens,
                        charge.output_tokens,
                    );
                    if let Some(tid) = req.client_token_id {
                        state.store.record_token_usage(
                            tid,
                            charge.input_tokens,
                            charge.output_tokens,
                            charge.cost_usd,
                        );
                    }
                    let total_ms = started.elapsed().as_millis() as u64;
                    let fallback_used =
                        (proto_idx > 0 && !explicit_force) || (attempt_in_proto && rate_limited);
                    outcome.latency_ms = total_ms;
                    outcome.fallback_used = fallback_used;
                    trace.push(trace_step(
                        "tts",
                        proto.as_str(),
                        Some(&ch.name),
                        "ok",
                        &format!(
                            "model={} voice={} format={}",
                            outcome.resolved_model, outcome.resolved_voice, outcome.format
                        ),
                        step_start.elapsed().as_millis() as u64,
                    ));
                    state.store.record_request(NewRequestLog {
                        kind: "tts".into(),
                        status_code: 200,
                        provider: outcome.provider.clone(),
                        key_name: Some(ch.name.clone()),
                        requested_model: req.requested_model.clone(),
                        resolved_model: Some(outcome.resolved_model.clone()),
                        voice: Some(outcome.resolved_voice.clone()),
                        format: Some(outcome.format.clone()),
                        latency_ms: total_ms,
                        input_tokens: charge.input_tokens,
                        output_tokens: charge.output_tokens,
                        cost_usd: charge.cost_usd,
                        fallback_used,
                        rate_limited,
                        error_msg: None,
                        trace_json: Some(json!(trace).to_string()),
                    });
                    return Ok(outcome);
                }
                Err(ProviderError::QuotaDepleted(msg)) => {
                    tracing::warn!(channel = %ch.name, protocol = %proto, error = %msg, "channel depleted, marking exhausted");
                    state.store.mark_channel_exhausted(&current_month, ch.id);
                    trace.push(trace_step(
                        "tts",
                        proto.as_str(),
                        Some(&ch.name),
                        "quota_depleted",
                        &msg,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(msg);
                }
                Err(ProviderError::TooLarge(msg)) | Err(ProviderError::Upstream(msg)) => {
                    if msg.contains("HTTP 429") {
                        rate_limited = true;
                    }
                    tracing::warn!(channel = %ch.name, protocol = %proto, error = %msg, "TTS upstream failed");
                    trace.push(trace_step(
                        "tts",
                        proto.as_str(),
                        Some(&ch.name),
                        if msg.contains("HTTP 429") {
                            "rate_limited"
                        } else {
                            "error"
                        },
                        &msg,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(msg);
                    last_status = Some(StatusCode::BAD_GATEWAY);
                }
            }
        }
        if attempt_in_proto
            && state
                .store
                .eligible_channels(*proto, "tts", est, &current_month)
                .is_empty()
        {
            all_exhausted = true;
        }
    }

    let status = failure_status(all_exhausted, any_attempted, last_status);
    let msg = last_err.unwrap_or_else(|| "no configured TTS provider succeeded".to_string());
    state.store.record_request(NewRequestLog {
        kind: "tts".into(),
        status_code: status.as_u16(),
        provider: "none".into(),
        key_name: None,
        requested_model: req.requested_model,
        resolved_model: None,
        voice: req.voice,
        format: Some(req.format),
        latency_ms: started.elapsed().as_millis() as u64,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        fallback_used: false,
        rate_limited,
        error_msg: Some(msg.clone()),
        trace_json: Some(json!(trace).to_string()),
    });
    Err((status, msg))
}

/// Execute streaming TTS with **pre-first-chunk failover**: we wait for the first `AudioDelta`
/// before returning `Ok(TtsStreamSession)`, so 429/402 failures transparently retry next key/provider.
pub(crate) async fn execute_canonical_tts_stream(
    state: &AppState,
    req: CanonicalTtsRequest,
    force_protocol: Option<ProtocolKind>,
    force_channel_id: Option<i64>,
) -> Result<TtsStreamSession, (StatusCode, String)> {
    let started = Instant::now();
    let cfg = state.store.runtime_config();
    let (utc_year, current_month) = utc_year_month(SystemTime::now());

    let plan = if let Some(cid) = force_channel_id {
        let Some(ch) = state.store.get_channel_by_id(cid) else {
            return Err((StatusCode::NOT_FOUND, format!("channel id {cid} not found")));
        };
        RoutePlan {
            protocols: vec![ch.protocol],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        }
    } else {
        resolve_route_plan(
            &state.store,
            &cfg,
            req.requested_model.as_deref(),
            "tts",
            &current_month,
            force_protocol,
        )
    };

    let mut trace: Vec<Value> = vec![trace_step(
        "ingress",
        req.inbound_protocol.as_str(),
        None,
        "ok",
        &format!("stream format={}", req.format),
        0,
    )];
    let mut rate_limited = false;
    let mut all_exhausted = false;
    let mut any_attempted = false;
    let mut last_err: Option<String> = None;
    let mut last_status: Option<StatusCode> = None;
    let explicit_force = force_protocol.is_some() || force_channel_id.is_some();

    for (proto_idx, proto) in plan.protocols.iter().enumerate() {
        let dummy_ch = ChannelRecord {
            id: 0,
            name: String::new(),
            protocol: *proto,
            api_key: String::new(),
            api_base: String::new(),
            tts_model: if plan.apply_group_model_default {
                group_member_for(&plan, *proto)
                    .map(|m| m.tts_model.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            },
            stt_model: String::new(),
            default_voice: String::new(),
            capabilities: "tts".into(),
            monthly_limit_usd: 0.0,
            priority: 0,
            enabled: true,
            extra_json: "{}".into(),
        };
        let est = estimate_tts_cost_usd(&dummy_ch, &cfg, &req, utc_year);
        let Some(candidates) = candidates_for_step(
            &state.store,
            *proto,
            "tts",
            est,
            &current_month,
            force_channel_id,
        ) else {
            continue;
        };

        if candidates.is_empty() {
            all_exhausted = true;
            trace.push(trace_step(
                "preflight",
                proto.as_str(),
                None,
                "skipped",
                "all active keys exhausted or disabled",
                started.elapsed().as_millis() as u64,
            ));
            continue;
        }

        let mut attempt_in_proto = false;
        for ch in candidates {
            let (ov_m_ref, ov_v_ref, step_instructions) =
                tts_overrides_for_step(&plan, *proto, &ch, &req);
            let override_model = ov_m_ref.map(ToString::to_string);
            let override_voice = ov_v_ref.map(ToString::to_string);
            attempt_in_proto = true;
            any_attempted = true;
            let step_start = Instant::now();
            let (tx_inner, mut rx_inner) = mpsc::channel::<TtsStreamEvent>(64);
            let http = state.http.clone();
            let ch_clone = ch.clone();
            let cfg_clone = cfg.clone();
            let mut req_clone = req.clone();
            req_clone.instructions = step_instructions;
            let ov_m = override_model.clone();
            let ov_v = override_voice.clone();
            let resolved_model_hint = ov_m
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| effective_tts_model(&ch, &cfg, req.requested_model.as_deref()));

            tokio::spawn(async move {
                let _ = providers::synthesize_stream(
                    &http,
                    &ch_clone,
                    &cfg_clone,
                    &req_clone,
                    utc_year,
                    ov_m.as_deref(),
                    ov_v.as_deref(),
                    tx_inner,
                )
                .await;
            });

            match rx_inner.recv().await {
                Some(TtsStreamEvent::AudioDelta {
                    bytes,
                    format,
                    content_type,
                }) => {
                    let out_fmt = format.clone();
                    let first = TtsStreamEvent::AudioDelta {
                        bytes,
                        format,
                        content_type,
                    };
                    let (tx_pub, rx_pub) = mpsc::channel::<TtsStreamEvent>(64);
                    let fallback_used =
                        (proto_idx > 0 && !explicit_force) || (attempt_in_proto && rate_limited);
                    let prov_label = provider_label(&ch);
                    trace.push(trace_step(
                        "tts_stream",
                        proto.as_str(),
                        Some(&ch.name),
                        "ok",
                        &format!("model={resolved_model_hint} format={out_fmt}"),
                        step_start.elapsed().as_millis() as u64,
                    ));

                    let state_bg = state.clone();
                    let month_bg = current_month.clone();
                    let ch_bg = ch.clone();
                    let prov_bg = prov_label.clone();
                    let req_model_bg = req.requested_model.clone();
                    let res_model_bg = resolved_model_hint.clone();
                    let voice_bg = req.voice.clone();
                    let fmt_bg = out_fmt.clone();
                    let trace_bg = trace.clone();
                    let token_id_bg = req.client_token_id;

                    tokio::spawn(async move {
                        let _ = tx_pub.send(first).await;
                        let mut final_in = 0u64;
                        let mut final_out = 0u64;
                        let mut final_cost = 0.0f64;
                        let mut err_msg: Option<String> = None;

                        while let Some(ev) = rx_inner.recv().await {
                            match &ev {
                                TtsStreamEvent::Done {
                                    input_tokens,
                                    output_tokens,
                                    cost_usd,
                                } => {
                                    final_in = *input_tokens;
                                    final_out = *output_tokens;
                                    final_cost = *cost_usd;
                                    let _ = tx_pub.send(ev).await;
                                    break;
                                }
                                TtsStreamEvent::Error { message, .. } => {
                                    err_msg = Some(message.clone());
                                    let _ = tx_pub.send(ev).await;
                                    break;
                                }
                                TtsStreamEvent::AudioDelta { .. } => {
                                    if tx_pub.send(ev).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }

                        if err_msg.is_none() {
                            state_bg.store.record_channel_spend(
                                &month_bg,
                                ch_bg.id,
                                final_cost,
                                final_in,
                                final_out,
                            );
                            if let Some(tid) = token_id_bg {
                                state_bg.store.record_token_usage(
                                    tid,
                                    final_in,
                                    final_out,
                                    final_cost,
                                );
                            }
                        }
                        state_bg.store.record_request(NewRequestLog {
                            kind: "tts".into(),
                            status_code: if err_msg.is_some() { 502 } else { 200 },
                            provider: prov_bg,
                            key_name: Some(ch_bg.name),
                            requested_model: req_model_bg,
                            resolved_model: Some(res_model_bg),
                            voice: voice_bg,
                            format: Some(fmt_bg),
                            latency_ms: started.elapsed().as_millis() as u64,
                            input_tokens: final_in,
                            output_tokens: final_out,
                            cost_usd: final_cost,
                            fallback_used,
                            rate_limited,
                            error_msg: err_msg,
                            trace_json: Some(json!(trace_bg).to_string()),
                        });
                    });

                    return Ok(TtsStreamSession {
                        provider: prov_label,
                        resolved_model: resolved_model_hint,
                        resolved_voice: req
                            .voice
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .or(override_voice)
                            .unwrap_or_else(|| ch.default_voice.clone()),
                        fallback_used,
                        rx: rx_pub,
                    });
                }
                Some(TtsStreamEvent::Error { is_quota, message }) => {
                    if is_quota {
                        state.store.mark_channel_exhausted(&current_month, ch.id);
                    }
                    if message.contains("HTTP 429") {
                        rate_limited = true;
                    }
                    trace.push(trace_step(
                        "tts_stream",
                        proto.as_str(),
                        Some(&ch.name),
                        if is_quota { "quota_depleted" } else { "error" },
                        &message,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(message);
                    if !is_quota {
                        last_status = Some(StatusCode::BAD_GATEWAY);
                    }
                }
                _ => {
                    last_err = Some("stream closed unexpectedly before first chunk".into());
                    last_status = Some(StatusCode::BAD_GATEWAY);
                }
            }
        }

        if attempt_in_proto
            && state
                .store
                .eligible_channels(*proto, "tts", est, &current_month)
                .is_empty()
        {
            all_exhausted = true;
        }
    }

    let status = failure_status(all_exhausted, any_attempted, last_status);
    let msg = last_err.unwrap_or_else(|| "no configured streaming TTS provider succeeded".into());
    state.store.record_request(NewRequestLog {
        kind: "tts".into(),
        status_code: status.as_u16(),
        provider: "none".into(),
        key_name: None,
        requested_model: req.requested_model,
        resolved_model: None,
        voice: req.voice,
        format: Some(req.format),
        latency_ms: started.elapsed().as_millis() as u64,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        fallback_used: false,
        rate_limited,
        error_msg: Some(msg.clone()),
        trace_json: Some(json!(trace).to_string()),
    });
    Err((status, msg))
}

pub(crate) async fn execute_canonical_stt(
    state: &AppState,
    req: CanonicalSttRequest,
    force_protocol: Option<ProtocolKind>,
    force_channel_id: Option<i64>,
) -> Result<CanonicalSttResponse, (StatusCode, String)> {
    let started = Instant::now();
    let cfg = state.store.runtime_config();
    let (utc_year, current_month) = utc_year_month(SystemTime::now());

    let plan = if let Some(cid) = force_channel_id {
        let Some(ch) = state.store.get_channel_by_id(cid) else {
            return Err((StatusCode::NOT_FOUND, format!("channel id {cid} not found")));
        };
        RoutePlan {
            protocols: vec![ch.protocol],
            alias_protocol: None,
            alias_model: None,
            alias_voice: None,
            group: None,
            apply_group_model_default: false,
        }
    } else {
        resolve_route_plan(
            &state.store,
            &cfg,
            req.requested_model.as_deref(),
            "stt",
            &current_month,
            force_protocol,
        )
    };

    tracing::info!(
        inbound = %req.inbound_protocol,
        filename = %req.filename,
        bytes = req.audio.len(),
        model = req.requested_model.as_deref().unwrap_or("default"),
        chain = %plan.protocols.iter().map(|p| p.as_str()).collect::<Vec<_>>().join("->"),
        "canonical STT request"
    );

    let mut trace: Vec<Value> = vec![trace_step(
        "ingress",
        req.inbound_protocol.as_str(),
        None,
        "ok",
        &format!("bytes={}", req.audio.len()),
        0,
    )];
    let mut rate_limited = false;
    let mut all_exhausted = false;
    let mut any_attempted = false;
    let mut last_err: Option<String> = None;
    let mut last_status: Option<StatusCode> = None;
    let explicit_force = force_protocol.is_some() || force_channel_id.is_some();

    for (proto_idx, proto) in plan.protocols.iter().enumerate() {
        let dummy_ch = ChannelRecord {
            id: 0,
            name: String::new(),
            protocol: *proto,
            api_key: String::new(),
            api_base: String::new(),
            tts_model: String::new(),
            stt_model: if plan.apply_group_model_default {
                group_member_for(&plan, *proto)
                    .map(|m| m.stt_model.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            },
            default_voice: String::new(),
            capabilities: "stt".into(),
            monthly_limit_usd: 0.0,
            priority: 0,
            enabled: true,
            extra_json: "{}".into(),
        };
        let est = estimate_stt_cost_usd(&dummy_ch, &cfg, &req, utc_year);
        let Some(candidates) = candidates_for_step(
            &state.store,
            *proto,
            "stt",
            est,
            &current_month,
            force_channel_id,
        ) else {
            continue;
        };

        if candidates.is_empty() {
            all_exhausted = true;
            trace.push(trace_step(
                "preflight",
                proto.as_str(),
                None,
                "skipped",
                "all active keys exhausted or disabled",
                started.elapsed().as_millis() as u64,
            ));
            continue;
        }

        let mut attempt_in_proto = false;
        for ch in candidates {
            let override_model = stt_override_model_for_step(&plan, *proto, &ch);
            attempt_in_proto = true;
            any_attempted = true;
            let step_start = Instant::now();
            match providers::transcribe_sync(
                &state.http,
                &ch,
                &cfg,
                &req,
                utc_year,
                override_model,
            )
            .await
            {
                Ok((mut outcome, charge)) => {
                    state.store.record_channel_spend(
                        &current_month,
                        ch.id,
                        charge.cost_usd,
                        charge.input_tokens,
                        charge.output_tokens,
                    );
                    if let Some(tid) = req.client_token_id {
                        state.store.record_token_usage(
                            tid,
                            charge.input_tokens,
                            charge.output_tokens,
                            charge.cost_usd,
                        );
                    }
                    let total_ms = started.elapsed().as_millis() as u64;
                    let fallback_used =
                        (proto_idx > 0 && !explicit_force) || (attempt_in_proto && rate_limited);
                    outcome.latency_ms = total_ms;
                    outcome.fallback_used = fallback_used;
                    trace.push(trace_step(
                        "stt",
                        proto.as_str(),
                        Some(&ch.name),
                        "ok",
                        &format!("model={}", outcome.resolved_model),
                        step_start.elapsed().as_millis() as u64,
                    ));
                    state.store.record_request(NewRequestLog {
                        kind: "stt".into(),
                        status_code: 200,
                        provider: outcome.provider.clone(),
                        key_name: Some(ch.name.clone()),
                        requested_model: req.requested_model.clone(),
                        resolved_model: Some(outcome.resolved_model.clone()),
                        voice: None,
                        format: req.response_format.clone(),
                        latency_ms: total_ms,
                        input_tokens: charge.input_tokens,
                        output_tokens: charge.output_tokens,
                        cost_usd: charge.cost_usd,
                        fallback_used,
                        rate_limited,
                        error_msg: None,
                        trace_json: Some(json!(trace).to_string()),
                    });
                    return Ok(outcome);
                }
                Err(ProviderError::QuotaDepleted(msg)) => {
                    state.store.mark_channel_exhausted(&current_month, ch.id);
                    trace.push(trace_step(
                        "stt",
                        proto.as_str(),
                        Some(&ch.name),
                        "quota_depleted",
                        &msg,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(msg);
                }
                Err(ProviderError::TooLarge(msg)) => {
                    trace.push(trace_step(
                        "stt",
                        proto.as_str(),
                        Some(&ch.name),
                        "too_large",
                        &msg,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(msg);
                    last_status = Some(StatusCode::BAD_GATEWAY);
                    break;
                }
                Err(ProviderError::Upstream(msg)) => {
                    if msg.contains("HTTP 429") {
                        rate_limited = true;
                    }
                    trace.push(trace_step(
                        "stt",
                        proto.as_str(),
                        Some(&ch.name),
                        if msg.contains("HTTP 429") {
                            "rate_limited"
                        } else {
                            "error"
                        },
                        &msg,
                        step_start.elapsed().as_millis() as u64,
                    ));
                    last_err = Some(msg);
                    last_status = Some(StatusCode::BAD_GATEWAY);
                }
            }
        }
        if attempt_in_proto
            && state
                .store
                .eligible_channels(*proto, "stt", est, &current_month)
                .is_empty()
        {
            all_exhausted = true;
        }
    }

    let status = failure_status(all_exhausted, any_attempted, last_status);
    let msg = last_err.unwrap_or_else(|| "no configured STT provider succeeded".to_string());
    state.store.record_request(NewRequestLog {
        kind: "stt".into(),
        status_code: status.as_u16(),
        provider: "none".into(),
        key_name: None,
        requested_model: req.requested_model,
        resolved_model: None,
        voice: None,
        format: req.response_format,
        latency_ms: started.elapsed().as_millis() as u64,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        fallback_used: false,
        rate_limited,
        error_msg: Some(msg.clone()),
        trace_json: Some(json!(trace).to_string()),
    });
    Err((status, msg))
}
