//! Single-source-of-truth SQLite store for voice-gateway configuration, key pool,
//! monthly quota ledger, daily usage trends, request telemetry logs, and admin sessions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::canonical::{ProtocolKind, HTTP_PROTOCOLS};
use crate::quota::{recent_utc_days, utc_year_month, utc_ymd, GeminiKeyConfig, QuotaState};

pub const DEFAULT_MAX_REQUEST_LOGS: usize = 2000;

/// Parse comma-separated provider list into a normalized permutation of `HTTP_PROTOCOLS`.
pub fn parse_routing_order(raw: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(HTTP_PROTOCOLS.len());
    for seg in raw.split(',') {
        let p = seg.trim().to_ascii_lowercase();
        if HTTP_PROTOCOLS.contains(&p.as_str()) && !out.contains(&p) {
            out.push(p);
        }
    }
    for def in HTTP_PROTOCOLS {
        let s = def.to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

pub fn validate_routing_order(order: &[String]) -> Result<Vec<String>, StoreError> {
    let mut out = Vec::with_capacity(HTTP_PROTOCOLS.len());
    for item in order {
        let p = item.trim().to_ascii_lowercase();
        if !HTTP_PROTOCOLS.contains(&p.as_str()) {
            return Err(StoreError::Validation(format!(
                "invalid provider '{item}' in routing_order (expected gemini, minimax, openai, or xiaomi_mimo)"
            )));
        }
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.is_empty() {
        return Err(StoreError::Validation(
            "routing_order must contain at least one valid provider".into(),
        ));
    }
    for def in HTTP_PROTOCOLS {
        let s = def.to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

/// Environment values imported once on first boot if the database has not been bootstrapped yet.
#[derive(Clone, Debug)]
pub struct EnvSeed {
    pub gemini_keys: Vec<GeminiKeyConfig>,
    pub gemini_api_base: String,
    pub gemini_tts_model: String,
    pub gemini_stt_model: String,
    pub gemini_default_voice: String,
    pub openai_keys: Vec<GeminiKeyConfig>,
    pub openai_api_base: String,
    pub openai_tts_model: String,
    pub openai_stt_model: String,
    pub openai_default_voice: String,
    pub xiaomi_mimo_keys: Vec<GeminiKeyConfig>,
    pub xiaomi_mimo_api_base: String,
    pub xiaomi_mimo_tts_model: String,
    pub xiaomi_mimo_stt_model: String,
    pub xiaomi_mimo_default_voice: String,
    pub routing_order: String,
    pub minimax_api_key: Option<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
    pub gateway_public_url: String,
    pub quota_file: Option<PathBuf>,
}

/// Live hot-reloaded runtime configuration read on every request.
#[derive(Clone)]
pub struct RuntimeConfig {
    pub gemini_api_base: String,
    pub gemini_tts_model: String,
    pub gemini_stt_model: String,
    pub gemini_default_voice: String,
    pub openai_api_base: String,
    pub openai_tts_model: String,
    pub openai_stt_model: String,
    pub openai_default_voice: String,
    pub xiaomi_mimo_api_base: String,
    pub xiaomi_mimo_tts_model: String,
    pub xiaomi_mimo_stt_model: String,
    pub xiaomi_mimo_default_voice: String,
    pub routing_order: Vec<String>,
    pub minimax_api_key: Option<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
    pub gateway_public_url: String,
    pub fallback_enabled: bool,
    pub max_request_logs: usize,
}

/// Unified stored channel entry (any supported protocol, priority ordered).
#[derive(Clone)]
pub struct ChannelRecord {
    pub id: i64,
    pub name: String,
    pub protocol: ProtocolKind,
    pub api_key: String,
    pub api_base: String,
    pub tts_model: String,
    pub stt_model: String,
    pub default_voice: String,
    pub capabilities: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
    pub extra_json: String,
}

impl ChannelRecord {
    pub fn passthrough_models(&self) -> bool {
        self.protocol == ProtocolKind::OpenAi
            && serde_json::from_str::<serde_json::Value>(&self.extra_json)
                .is_ok_and(|extra| extra["passthrough_models"] == true)
    }
}

impl std::fmt::Debug for ChannelRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .field("api_key", &"[REDACTED]")
            .field("api_base", &self.api_base)
            .field("tts_model", &self.tts_model)
            .field("stt_model", &self.stt_model)
            .field("capabilities", &self.capabilities)
            .field("monthly_limit_usd", &self.monthly_limit_usd)
            .field("priority", &self.priority)
            .field("enabled", &self.enabled)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminChannelView {
    pub id: i64,
    pub name: String,
    pub protocol: String,
    pub masked_key: String,
    pub api_base: String,
    pub tts_model: String,
    pub stt_model: String,
    pub default_voice: String,
    pub capabilities: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
    pub spent_usd: f64,
    pub remaining_usd: f64,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub exhausted: bool,
    pub extra_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ChannelInput {
    pub name: String,
    pub protocol: String,
    pub api_key: String,
    pub api_base: String,
    pub tts_model: String,
    pub stt_model: String,
    pub default_voice: String,
    pub capabilities: String,
    pub monthly_limit_usd: f64,
    pub enabled: bool,
    pub extra_json: String,
}

#[derive(Debug, Clone, Default)]
pub struct ChannelPatch {
    pub name: Option<String>,
    pub protocol: Option<String>,
    pub api_key: Option<String>,
    pub api_base: Option<String>,
    pub tts_model: Option<String>,
    pub stt_model: Option<String>,
    pub default_voice: Option<String>,
    pub capabilities: Option<String>,
    pub monthly_limit_usd: Option<f64>,
    pub enabled: Option<bool>,
    pub extra_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelAliasRecord {
    pub alias: String,
    pub target_protocol: String,
    pub target_model: String,
    pub target_voice: String,
    pub enabled: bool,
    pub updated_at: i64,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RouteGroupMember {
    pub protocol: String,
    #[serde(default)]
    pub tts_model: String,
    #[serde(default)]
    pub stt_model: String,
    #[serde(default)]
    pub voice: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default = "default_true_bool")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdminRouteGroupView {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub strategy: String,
    pub fallback_enabled: bool,
    pub members: Vec<RouteGroupMember>,
    pub is_default: bool,
    pub enabled: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default)]
pub struct RouteGroupInput {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub strategy: String,
    pub fallback_enabled: bool,
    pub members: Vec<RouteGroupMember>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderModelSpec {
    pub id: String,
    pub kind: &'static str,
    pub capabilities: Vec<&'static str>,
    pub is_default: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderVoiceSpec {
    pub id: String,
    pub label: String,
    pub gender: &'static str,
    pub note: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderSummaryItem {
    pub protocol: String,
    pub label: &'static str,
    pub short: &'static str,
    pub api_base: String,
    pub tts_model: String,
    pub stt_model: String,
    pub default_voice: String,
    pub month: String,
    pub spent_usd: f64,
    pub limit_usd: f64,
    pub remaining_usd: f64,
    pub requests: u64,
    pub active_channels: usize,
    pub total_channels: usize,
    pub models: Vec<ProviderModelSpec>,
    pub voices: Vec<ProviderVoiceSpec>,
}

/// Stored Gemini key entry (priority ordered, retained for unit test compatibility).
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct GeminiKeyRecord {
    pub name: String,
}

/// Stored OpenAI-compatible key entry (retained for unit test compatibility).
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct OpenAiKeyRecord {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminOpenAiKeyView {
    pub id: i64,
    pub name: String,
    pub masked_key: String,
    pub api_base: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
    pub spent_usd: f64,
    pub remaining_usd: f64,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub exhausted: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminGatewayTokenView {
    pub id: i64,
    pub name: String,
    pub masked_token: String,
    pub note: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_used_at: i64,
    pub today_requests: u64,
    pub today_tokens: u64,
    pub today_spent_usd: f64,
    pub month_requests: u64,
    pub month_tokens: u64,
    pub month_spent_usd: f64,
    pub total_requests: u64,
    pub total_tokens: u64,
    pub total_spent_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminKeyView {
    pub id: i64,
    pub name: String,
    pub masked_key: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
    pub spent_usd: f64,
    pub remaining_usd: f64,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub exhausted: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestLogItem {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub status_code: i64,
    pub provider: String,
    pub key_name: Option<String>,
    pub requested_model: Option<String>,
    pub resolved_model: Option<String>,
    pub voice: Option<String>,
    pub format: Option<String>,
    pub latency_ms: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
    pub fallback_used: bool,
    pub rate_limited: bool,
    pub error_msg: Option<String>,
    pub trace: Value,
}

#[derive(Debug, Clone)]
pub struct NewRequestLog {
    pub kind: String,
    pub status_code: u16,
    pub provider: String,
    pub key_name: Option<String>,
    pub requested_model: Option<String>,
    pub resolved_model: Option<String>,
    pub voice: Option<String>,
    pub format: Option<String>,
    pub latency_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: f64,
    pub fallback_used: bool,
    pub rate_limited: bool,
    pub error_msg: Option<String>,
    pub trace_json: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SettingsPatch {
    pub gemini_api_base: Option<String>,
    pub gemini_tts_model: Option<String>,
    pub gemini_stt_model: Option<String>,
    pub gemini_default_voice: Option<String>,
    pub openai_api_base: Option<String>,
    pub openai_tts_model: Option<String>,
    pub openai_stt_model: Option<String>,
    pub openai_default_voice: Option<String>,
    pub xiaomi_mimo_api_base: Option<String>,
    pub xiaomi_mimo_tts_model: Option<String>,
    pub xiaomi_mimo_stt_model: Option<String>,
    pub xiaomi_mimo_default_voice: Option<String>,
    pub routing_order: Option<Vec<String>>,
    pub minimax_api_base: Option<String>,
    pub minimax_stt_model: Option<String>,
    pub minimax_tts_model: Option<String>,
    pub minimax_default_voice: Option<String>,
    /// `None` preserves existing key; `Some("")` clears it; `Some(k)` sets new key.
    pub minimax_api_key: Option<String>,
    pub gateway_public_url: Option<String>,
    pub fallback_enabled: Option<bool>,
    pub max_request_logs: Option<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    pub limit: usize,
    pub offset: usize,
    pub kind: Option<String>,
    pub provider: Option<String>,
    pub status: Option<String>,
    pub q: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminSettingsView {
    pub gemini_api_base: String,
    pub gemini_tts_model: String,
    pub gemini_stt_model: String,
    pub gemini_default_voice: String,
    pub openai_api_base: String,
    pub openai_tts_model: String,
    pub openai_stt_model: String,
    pub openai_default_voice: String,
    pub xiaomi_mimo_api_base: String,
    pub xiaomi_mimo_tts_model: String,
    pub xiaomi_mimo_stt_model: String,
    pub xiaomi_mimo_default_voice: String,
    pub routing_order: Vec<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
    pub minimax_configured: bool,
    pub minimax_masked_key: String,
    pub gateway_public_url: String,
    pub fallback_enabled: bool,
    pub max_request_logs: usize,
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug)]
pub enum StoreError {
    NotFound(String),
    Conflict(String),
    Validation(String),
    Internal(anyhow::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NotFound(m) => write!(f, "{m}"),
            StoreError::Conflict(m) => write!(f, "{m}"),
            StoreError::Validation(m) => write!(f, "{m}"),
            StoreError::Internal(e) => write!(f, "{e}"),
        }
    }
}

impl From<anyhow::Error> for StoreError {
    fn from(e: anyhow::Error) -> Self {
        StoreError::Internal(e)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Internal(e.into())
    }
}

pub fn mask_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() >= 6 {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    } else {
        "••••".to_string()
    }
}

pub fn mask_gateway_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("sk-vg-") && trimmed.len() > 12 {
        format!("sk-vg-••••{}", &trimmed[trimmed.len() - 6..])
    } else {
        mask_secret(trimmed)
    }
}

fn generate_gateway_token() -> Result<String, StoreError> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| {
        StoreError::Internal(anyhow::anyhow!("failed to generate gateway token: {e}"))
    })?;
    Ok(format!("sk-vg-{}", hex::encode(buf)))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn round_usd(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

impl Store {
    /// Open SQLite at `path`, apply WAL pragmas & migrations, and bootstrap once from `.env` + `quota.json`.
    pub fn open_and_bootstrap(path: &Path, seed: EnvSeed) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create directory for SQLite db {}", parent.display())
                })?;
            }
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open SQLite db {}", path.display()))?;
        Self::init_conn(conn, seed)
    }

    /// Open an isolated in-memory SQLite database (for tests).
    #[cfg(test)]
    pub fn open_in_memory(seed: EnvSeed) -> anyhow::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn, seed)
    }

    fn init_conn(mut conn: Connection, seed: EnvSeed) -> anyhow::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        bootstrap_once(&mut conn, &seed)?;
        ensure_openai_defaults_and_seed(&mut conn, &seed)?;
        migrate_legacy_pools_to_channels(&mut conn, &seed)?;
        ensure_default_route_group(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("sqlite store mutex poisoned")
    }

    /// Load fresh runtime settings for request routing.
    pub fn runtime_config(&self) -> RuntimeConfig {
        let conn = self.lock();
        let map = load_settings_map(&conn).unwrap_or_default();
        RuntimeConfig {
            gemini_api_base: get_setting(&map, "gemini_api_base", ProtocolKind::Gemini.default_base_url())
                .trim_end_matches('/')
                .to_string(),
            gemini_tts_model: get_setting(&map, "gemini_tts_model", ProtocolKind::Gemini.default_tts_model()),
            gemini_stt_model: get_setting(&map, "gemini_stt_model", ProtocolKind::Gemini.default_stt_model()),
            gemini_default_voice: get_setting(&map, "gemini_default_voice", ProtocolKind::Gemini.default_voice()),
            openai_api_base: get_setting(&map, "openai_api_base", ProtocolKind::OpenAi.default_base_url())
                .trim_end_matches('/')
                .to_string(),
            openai_tts_model: get_setting(&map, "openai_tts_model", ProtocolKind::OpenAi.default_tts_model()),
            openai_stt_model: get_setting(&map, "openai_stt_model", ProtocolKind::OpenAi.default_stt_model()),
            openai_default_voice: get_setting(&map, "openai_default_voice", ProtocolKind::OpenAi.default_voice()),
            xiaomi_mimo_api_base: get_setting(
                &map,
                "xiaomi_mimo_api_base",
                ProtocolKind::XiaomiMimo.default_base_url(),
            )
            .trim_end_matches('/')
            .to_string(),
            xiaomi_mimo_tts_model: get_setting(
                &map,
                "xiaomi_mimo_tts_model",
                ProtocolKind::XiaomiMimo.default_tts_model(),
            ),
            xiaomi_mimo_stt_model: get_setting(
                &map,
                "xiaomi_mimo_stt_model",
                ProtocolKind::XiaomiMimo.default_stt_model(),
            ),
            xiaomi_mimo_default_voice: get_setting(
                &map,
                "xiaomi_mimo_default_voice",
                ProtocolKind::XiaomiMimo.default_voice(),
            ),
            routing_order: parse_routing_order(&get_setting(
                &map,
                "routing_order",
                "gemini,minimax,openai,xiaomi_mimo",
            )),
            minimax_api_key: map
                .get("minimax_api_key")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            minimax_api_base: get_setting(&map, "minimax_api_base", ProtocolKind::MiniMax.default_base_url())
                .trim_end_matches('/')
                .to_string(),
            minimax_stt_model: get_setting(&map, "minimax_stt_model", ProtocolKind::MiniMax.default_stt_model()),
            minimax_tts_model: get_setting(&map, "minimax_tts_model", ProtocolKind::MiniMax.default_tts_model()),
            minimax_default_voice: get_setting(
                &map,
                "minimax_default_voice",
                ProtocolKind::MiniMax.default_voice(),
            ),
            gateway_public_url: get_setting(&map, "gateway_public_url", "")
                .trim_end_matches('/')
                .to_string(),
            fallback_enabled: map
                .get("fallback_enabled")
                .map(|v| v != "false" && v != "0")
                .unwrap_or(true),
            max_request_logs: map
                .get("max_request_logs")
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| *n >= 50)
                .unwrap_or(DEFAULT_MAX_REQUEST_LOGS),
        }
    }

    pub fn has_enabled_protocol(&self, protocol: ProtocolKind) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE protocol = ?1 AND enabled = 1 AND trim(api_key) != '')",
            [protocol.as_str()],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            != 0
    }

    pub fn has_enabled_protocol_with_capability(
        &self,
        protocol: ProtocolKind,
        capability: &str,
    ) -> bool {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT capabilities FROM channels WHERE protocol = ?1 AND enabled = 1 AND trim(api_key) != ''",
        ) {
            Ok(s) => s,
            Err(_) => return false,
        };
        let rows = match stmt.query_map([protocol.as_str()], |r| r.get::<_, String>(0)) {
            Ok(r) => r,
            Err(_) => return false,
        };
        for caps in rows.flatten() {
            if capabilities_include(&caps, capability) {
                return true;
            }
        }
        false
    }

    pub fn protocol_key_summaries(&self, protocol: ProtocolKind) -> Vec<(String, f64)> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT name, monthly_limit_usd FROM channels WHERE protocol = ?1 ORDER BY priority ASC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([protocol.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    pub fn get_channel_by_id(&self, id: i64) -> Option<ChannelRecord> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                    capabilities, monthly_limit_usd, priority, enabled, extra_json
             FROM channels WHERE id = ?1",
            [id],
            map_channel_record_row,
        )
        .optional()
        .unwrap_or(None)
    }

    pub fn eligible_channels(
        &self,
        protocol: ProtocolKind,
        capability: &str,
        estimated_usd: f64,
        current_month: &str,
    ) -> Vec<ChannelRecord> {
        self.query_channels_for_protocol(protocol, current_month, Some(capability), estimated_usd)
    }

    /// Return all enabled, non-exhausted channels for `protocol` ordered by `priority ASC, id ASC`,
    /// without filtering by `tts`/`stt` capability tags (used for multi-modal Realtime WS routing).
    pub fn active_channels_for_protocol(
        &self,
        protocol: ProtocolKind,
        current_month: &str,
    ) -> Vec<ChannelRecord> {
        self.query_channels_for_protocol(protocol, current_month, None, 0.0)
    }

    fn query_channels_for_protocol(
        &self,
        protocol: ProtocolKind,
        current_month: &str,
        capability: Option<&str>,
        estimated_usd: f64,
    ) -> Vec<ChannelRecord> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT c.id, c.name, c.protocol, c.api_key, c.api_base, c.tts_model, c.stt_model,
                    c.default_voice, c.capabilities, c.monthly_limit_usd, c.priority, c.enabled,
                    c.extra_json, COALESCE(u.spent_usd, 0.0), COALESCE(u.exhausted, 0)
             FROM channels c
             LEFT JOIN channel_monthly_usage u
               ON u.channel_id = c.id AND u.month = ?1
             WHERE c.protocol = ?2 AND c.enabled = 1 AND trim(c.api_key) != ''
             ORDER BY c.priority ASC, c.id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let cap_needle = capability.map(|c| c.trim().to_ascii_lowercase());
        let rows = match stmt.query_map(params![current_month, protocol.as_str()], |r| {
            let proto_str: String = r.get(2)?;
            let proto = ProtocolKind::from_str_loose(&proto_str).unwrap_or(protocol);
            let rec = ChannelRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                protocol: proto,
                api_key: r.get(3)?,
                api_base: r.get(4)?,
                tts_model: r.get(5)?,
                stt_model: r.get(6)?,
                default_voice: r.get(7)?,
                capabilities: r.get(8)?,
                monthly_limit_usd: r.get(9)?,
                priority: r.get(10)?,
                enabled: r.get::<_, i64>(11)? != 0,
                extra_json: r.get(12)?,
            };
            let spent: f64 = r.get(13)?;
            let exhausted: bool = r.get::<_, i64>(14)? != 0;
            Ok((rec, spent, exhausted))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten()
            .filter(|(c, spent, exhausted)| {
                let caps_ok = match cap_needle.as_deref() {
                    None => true,
                    Some(needle) => capabilities_include(&c.capabilities, needle),
                };
                if !caps_ok || *exhausted {
                    return false;
                }
                if c.monthly_limit_usd <= 0.0 {
                    true
                } else {
                    *spent < c.monthly_limit_usd && (*spent + estimated_usd) <= c.monthly_limit_usd
                }
            })
            .map(|(c, _, _)| c)
            .collect()
    }

    pub fn record_channel_spend(
        &self,
        month: &str,
        channel_id: i64,
        cost_usd: f64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        let conn = self.lock();
        let limit: f64 = conn
            .query_row(
                "SELECT monthly_limit_usd FROM channels WHERE id = ?1",
                [channel_id],
                |r| r.get(0),
            )
            .unwrap_or(0.0);

        let delta = cost_usd.max(0.0);
        let res = conn.execute(
            "INSERT INTO channel_monthly_usage (month, channel_id, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, CASE WHEN ?6 > 0.0 AND ?3 >= ?6 THEN 1 ELSE 0 END)
             ON CONFLICT(month, channel_id) DO UPDATE SET
               spent_usd = channel_monthly_usage.spent_usd + excluded.spent_usd,
               requests = channel_monthly_usage.requests + 1,
               input_tokens = channel_monthly_usage.input_tokens + excluded.input_tokens,
               output_tokens = channel_monthly_usage.output_tokens + excluded.output_tokens,
               exhausted = CASE
                 WHEN ?6 > 0.0 AND (channel_monthly_usage.spent_usd + excluded.spent_usd) >= ?6 THEN 1
                 ELSE channel_monthly_usage.exhausted
               END",
            params![
                month,
                channel_id,
                delta,
                input_tokens as i64,
                output_tokens as i64,
                limit
            ],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, channel_id, "failed to record channel spend");
        }
    }

    pub fn mark_channel_exhausted(&self, month: &str, channel_id: i64) {
        let conn = self.lock();
        let res = conn.execute(
            "INSERT INTO channel_monthly_usage (month, channel_id, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, 0.0, 0, 0, 0, 1)
             ON CONFLICT(month, channel_id) DO UPDATE SET exhausted = 1",
            params![month, channel_id],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, channel_id, "failed to mark channel exhausted");
        }
    }

    #[cfg(test)]
    pub fn mark_key_exhausted(&self, month: &str, key_name: &str) {
        if let Some(id) = self.find_channel_id(ProtocolKind::Gemini, key_name) {
            self.mark_channel_exhausted(month, id);
        }
    }

    #[cfg(test)]
    fn find_channel_id(&self, protocol: ProtocolKind, name: &str) -> Option<i64> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id FROM channels WHERE protocol = ?1 AND name = ?2",
            params![protocol.as_str(), name],
            |r| r.get(0),
        )
        .optional()
        .unwrap_or(None)
    }

    pub fn list_channels_with_usage(&self) -> Vec<AdminChannelView> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        list_channels_conn(&conn, None, &current_month).unwrap_or_default()
    }

    pub fn get_channel_secret(&self, id: i64) -> Result<ChannelRecord, StoreError> {
        self.get_channel_by_id(id)
            .ok_or_else(|| StoreError::NotFound(format!("channel id {id} not found")))
    }

    pub fn create_channel(&self, input: ChannelInput) -> Result<AdminChannelView, StoreError> {
        let clean_name = input.name.trim().to_string();
        let clean_key = input.api_key.trim().to_string();
        let proto = ProtocolKind::from_str_loose(&input.protocol).ok_or_else(|| {
            StoreError::Validation(format!(
                "unsupported protocol '{}' (expected gemini, openai, minimax, xiaomi_mimo, or dashscope)",
                input.protocol
            ))
        })?;
        if clean_name.is_empty() {
            return Err(StoreError::Validation("channel name is required".into()));
        }
        if clean_key.is_empty() {
            return Err(StoreError::Validation("api_key is required".into()));
        }
        if !input.monthly_limit_usd.is_finite() || input.monthly_limit_usd < 0.0 {
            return Err(StoreError::Validation(
                "monthly_limit_usd must be finite and >= 0".into(),
            ));
        }
        let clean_base = input.api_base.trim().trim_end_matches('/').to_string();
        let clean_caps = normalize_capabilities(&input.capabilities, proto);
        let extra = if input.extra_json.trim().is_empty() {
            "{}".to_string()
        } else {
            input.extra_json.trim().to_string()
        };

        let now = now_unix();
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();

        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
            [&clean_name],
            |r| r.get(0),
        )?;
        if exists != 0 {
            return Err(StoreError::Conflict(format!(
                "channel name '{clean_name}' already exists"
            )));
        }

        let next_prio: i64 = conn
            .query_row("SELECT COALESCE(MAX(priority) + 1, 0) FROM channels", [], |r| {
                r.get(0)
            })
            .unwrap_or(0);

        conn.execute(
            "INSERT INTO channels (
                name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                clean_name,
                proto.as_str(),
                clean_key,
                clean_base,
                input.tts_model.trim(),
                input.stt_model.trim(),
                input.default_voice.trim(),
                clean_caps,
                input.monthly_limit_usd,
                next_prio,
                i64::from(input.enabled),
                extra,
                now
            ],
        )?;
        let id = conn.last_insert_rowid();
        list_channels_conn(&conn, None, &current_month)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| StoreError::Internal(anyhow::anyhow!("inserted channel disappeared")))
    }

    pub fn update_channel(&self, id: i64, patch: ChannelPatch) -> Result<AdminChannelView, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let existing = tx
            .query_row(
                "SELECT id, name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                        capabilities, monthly_limit_usd, priority, enabled, extra_json
                 FROM channels WHERE id = ?1",
                [id],
                map_channel_record_row,
            )
            .optional()?;
        let Some(old) = existing else {
            return Err(StoreError::NotFound(format!("channel id {id} not found")));
        };

        let new_name = match patch.name {
            Some(n) => {
                let t = n.trim().to_string();
                if t.is_empty() {
                    return Err(StoreError::Validation("channel name cannot be empty".into()));
                }
                t
            }
            None => old.name.clone(),
        };
        if new_name != old.name {
            let clash: i64 = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1 AND id != ?2)",
                params![new_name, id],
                |r| r.get(0),
            )?;
            if clash != 0 {
                return Err(StoreError::Conflict(format!(
                    "channel name '{new_name}' already exists"
                )));
            }
        }

        let new_proto = match patch.protocol {
            Some(ref p) => ProtocolKind::from_str_loose(p).ok_or_else(|| {
                StoreError::Validation(format!("unsupported protocol '{p}'"))
            })?,
            None => old.protocol,
        };
        let new_key = match patch.api_key {
            Some(k) if !k.trim().is_empty() => k.trim().to_string(),
            _ => old.api_key,
        };
        let new_base = match patch.api_base {
            Some(b) => b.trim().trim_end_matches('/').to_string(),
            None => old.api_base,
        };
        let new_tts = patch
            .tts_model
            .map(|s| s.trim().to_string())
            .unwrap_or(old.tts_model);
        let new_stt = patch
            .stt_model
            .map(|s| s.trim().to_string())
            .unwrap_or(old.stt_model);
        let new_voice = patch
            .default_voice
            .map(|s| s.trim().to_string())
            .unwrap_or(old.default_voice);
        let new_caps = patch
            .capabilities
            .map(|s| normalize_capabilities(&s, new_proto))
            .unwrap_or_else(|| {
                if old.protocol != new_proto && [old.protocol, new_proto].contains(&ProtocolKind::DashScope) {
                    new_proto.default_capabilities().into()
                } else {
                    old.capabilities
                }
            });
        let new_limit = match patch.monthly_limit_usd {
            Some(v) => {
                if !v.is_finite() || v < 0.0 {
                    return Err(StoreError::Validation(
                        "monthly_limit_usd must be finite and >= 0".into(),
                    ));
                }
                v
            }
            None => old.monthly_limit_usd,
        };
        let new_enabled = patch.enabled.unwrap_or(old.enabled);
        let new_extra = patch
            .extra_json
            .map(|s| {
                if s.trim().is_empty() {
                    "{}".to_string()
                } else {
                    s.trim().to_string()
                }
            })
            .unwrap_or(old.extra_json);
        let now = now_unix();

        tx.execute(
            "UPDATE channels SET
                name = ?1, protocol = ?2, api_key = ?3, api_base = ?4,
                tts_model = ?5, stt_model = ?6, default_voice = ?7,
                capabilities = ?8, monthly_limit_usd = ?9, enabled = ?10,
                extra_json = ?11, updated_at = ?12
             WHERE id = ?13",
            params![
                new_name,
                new_proto.as_str(),
                new_key,
                new_base,
                new_tts,
                new_stt,
                new_voice,
                new_caps,
                new_limit,
                i64::from(new_enabled),
                new_extra,
                now,
                id
            ],
        )?;
        tx.commit()?;

        list_channels_conn(&conn, None, &current_month)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("channel id {id} not found")))
    }

    pub fn delete_channel(&self, id: i64) -> Result<(), StoreError> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM channels WHERE id = ?1", [id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("channel id {id} not found")));
        }
        Ok(())
    }

    pub fn reorder_channels(&self, ids: &[i64]) -> Result<Vec<AdminChannelView>, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let now = now_unix();
        for (idx, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE channels SET priority = ?1, updated_at = ?2 WHERE id = ?3",
                params![idx as i64, now, id],
            )?;
        }
        tx.commit()?;
        Ok(list_channels_conn(&conn, None, &current_month)?)
    }

    pub fn reset_channel_usage(
        &self,
        id: i64,
        clear_spend: bool,
    ) -> Result<AdminChannelView, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Err(StoreError::NotFound(format!("channel id {id} not found")));
        }
        if clear_spend {
            conn.execute(
                "DELETE FROM channel_monthly_usage WHERE month = ?1 AND channel_id = ?2",
                params![current_month, id],
            )?;
        } else {
            conn.execute(
                "UPDATE channel_monthly_usage SET exhausted = 0 WHERE month = ?1 AND channel_id = ?2",
                params![current_month, id],
            )?;
        }
        list_channels_conn(&conn, None, &current_month)?
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("channel id {id} not found")))
    }

    pub fn list_model_aliases(&self) -> Vec<ModelAliasRecord> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT alias, target_protocol, target_model, target_voice, enabled, updated_at
             FROM model_aliases ORDER BY alias ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |r| {
            Ok(ModelAliasRecord {
                alias: r.get(0)?,
                target_protocol: r.get(1)?,
                target_model: r.get(2)?,
                target_voice: r.get(3)?,
                enabled: r.get::<_, i64>(4)? != 0,
                updated_at: r.get(5)?,
            })
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    pub fn resolve_model_alias(&self, requested_model: Option<&str>) -> Option<ModelAliasRecord> {
        let raw = requested_model.map(str::trim).filter(|s| !s.is_empty())?;
        let conn = self.lock();
        conn.query_row(
            "SELECT alias, target_protocol, target_model, target_voice, enabled, updated_at
             FROM model_aliases WHERE alias = ?1 COLLATE NOCASE AND enabled = 1",
            [raw],
            |r| {
                Ok(ModelAliasRecord {
                    alias: r.get(0)?,
                    target_protocol: r.get(1)?,
                    target_model: r.get(2)?,
                    target_voice: r.get(3)?,
                    enabled: r.get::<_, i64>(4)? != 0,
                    updated_at: r.get(5)?,
                })
            },
        )
        .optional()
        .unwrap_or(None)
    }

    pub fn upsert_model_alias(
        &self,
        alias: &str,
        target_protocol: &str,
        target_model: &str,
        target_voice: Option<&str>,
        enabled: bool,
    ) -> Result<ModelAliasRecord, StoreError> {
        let clean_alias = alias.trim().to_string();
        if clean_alias.is_empty() {
            return Err(StoreError::Validation("alias is required".into()));
        }
        let proto = ProtocolKind::from_http(target_protocol).ok_or_else(|| {
            StoreError::Validation(format!("unsupported target_protocol '{target_protocol}'"))
        })?;
        let clean_model = target_model.trim().to_string();
        if clean_model.is_empty() {
            return Err(StoreError::Validation("target_model is required".into()));
        }
        let clean_voice = target_voice.unwrap_or("").trim().to_string();
        let now = now_unix();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO model_aliases (alias, target_protocol, target_model, target_voice, enabled, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(alias) DO UPDATE SET
               target_protocol = excluded.target_protocol,
               target_model = excluded.target_model,
               target_voice = excluded.target_voice,
               enabled = excluded.enabled,
               updated_at = excluded.updated_at",
            params![
                clean_alias,
                proto.as_str(),
                clean_model,
                clean_voice,
                i64::from(enabled),
                now
            ],
        )?;
        Ok(ModelAliasRecord {
            alias: clean_alias,
            target_protocol: proto.as_str().to_string(),
            target_model: clean_model,
            target_voice: clean_voice,
            enabled,
            updated_at: now,
        })
    }

    pub fn delete_model_alias(&self, alias: &str) -> Result<(), StoreError> {
        let clean = alias.trim();
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM model_aliases WHERE alias = ?1", [clean])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("alias '{clean}' not found")));
        }
        Ok(())
    }

    // ---- Route groups & quota-aware protocol ranking ----

    pub fn list_route_groups(&self) -> Vec<AdminRouteGroupView> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT slug, name, description, strategy, fallback_enabled, members_json, is_default, enabled, updated_at
             FROM route_groups
             ORDER BY is_default DESC, slug ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], map_route_group_row) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    pub fn resolve_route_group(&self, requested_model: Option<&str>) -> Option<AdminRouteGroupView> {
        let raw = requested_model.map(str::trim).filter(|s| !s.is_empty())?;
        let alt = match strip_group_prefix(raw) {
            Some(stripped) if !stripped.is_empty() => stripped.to_string(),
            _ => format!("group/{raw}"),
        };
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT slug, name, description, strategy, fallback_enabled, members_json, is_default, enabled, updated_at
                 FROM route_groups
                 WHERE enabled = 1",
            )
            .ok()?;
        let groups: Vec<AdminRouteGroupView> = stmt
            .query_map([], map_route_group_row)
            .ok()?
            .flatten()
            .collect();
        groups
            .iter()
            .find(|g| g.slug.eq_ignore_ascii_case(raw))
            .cloned()
            .or_else(|| groups.into_iter().find(|g| g.slug.eq_ignore_ascii_case(&alt)))
    }

    pub fn upsert_route_group(&self, input: RouteGroupInput) -> Result<AdminRouteGroupView, StoreError> {
        let raw_slug = input.slug.trim().to_string();
        if raw_slug.is_empty() {
            return Err(StoreError::Validation("slug is required".into()));
        }
        let clean_strategy = if input.strategy.trim().is_empty() {
            "priority".to_string()
        } else {
            input.strategy.trim().to_ascii_lowercase()
        };
        if !matches!(clean_strategy.as_str(), "priority" | "quota_first") {
            return Err(StoreError::Validation(format!(
                "invalid route group strategy '{clean_strategy}' (expected 'priority' or 'quota_first')"
            )));
        }

        let mut normalized_members: Vec<RouteGroupMember> = Vec::new();
        let mut seen_protos: Vec<ProtocolKind> = Vec::new();
        for m in input.members {
            let proto = ProtocolKind::from_http(&m.protocol).ok_or_else(|| {
                StoreError::Validation(format!(
                    "invalid member protocol '{}' (expected gemini, openai, minimax, or xiaomi_mimo)",
                    m.protocol
                ))
            })?;
            if seen_protos.contains(&proto) {
                continue;
            }
            seen_protos.push(proto);
            normalized_members.push(RouteGroupMember {
                protocol: proto.as_str().to_string(),
                tts_model: m.tts_model.trim().to_string(),
                stt_model: m.stt_model.trim().to_string(),
                voice: m.voice.trim().to_string(),
                instructions: m.instructions.trim().to_string(),
                enabled: m.enabled,
            });
        }

        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let existing_slug: Option<(String, bool)> = tx
            .query_row(
                "SELECT slug, is_default FROM route_groups WHERE slug = ?1 COLLATE NOCASE LIMIT 1",
                [&raw_slug],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;

        let is_default = raw_slug.eq_ignore_ascii_case("default")
            || existing_slug.as_ref().is_some_and(|(_, def)| *def);
        let final_slug = if is_default {
            "default".to_string()
        } else {
            existing_slug.map(|(s, _)| s).unwrap_or(raw_slug)
        };

        let clean_name = if input.name.trim().is_empty() {
            if is_default {
                "默认路由组".to_string()
            } else {
                return Err(StoreError::Validation("name is required".into()));
            }
        } else {
            input.name.trim().to_string()
        };

        if !is_default && normalized_members.is_empty() {
            return Err(StoreError::Validation(
                "route group must contain at least one member".into(),
            ));
        }

        let clean_desc = input.description.trim().to_string();
        let final_enabled = if is_default { true } else { input.enabled };
        let now = now_unix();

        if is_default {
            let map = load_settings_map(&tx)?;
            for def_proto in HTTP_PROTOCOLS {
                if let Some(pk) = ProtocolKind::from_str_loose(def_proto) {
                    if !seen_protos.contains(&pk) {
                        seen_protos.push(pk);
                        let (tts_m, stt_m, voice) = member_defaults_from_settings(&map, pk);
                        normalized_members.push(RouteGroupMember {
                            protocol: pk.as_str().to_string(),
                            tts_model: tts_m,
                            stt_model: stt_m,
                            voice,
                            instructions: String::new(),
                            enabled: true,
                        });
                    }
                }
            }

            let mut settings_updates: Vec<(&'static str, String)> = Vec::new();
            for m in &mut normalized_members {
                let pk = ProtocolKind::from_http(&m.protocol).expect("validated protocol");
                let (tts_k, stt_k, voice_k) = protocol_settings_keys(pk);
                let (cur_tts, cur_stt, cur_voice) = member_defaults_from_settings(&map, pk);
                if m.tts_model.is_empty() {
                    if pk == ProtocolKind::OpenAi {
                        settings_updates.push((tts_k, String::new()));
                    } else {
                        m.tts_model = cur_tts;
                    }
                } else {
                    settings_updates.push((tts_k, m.tts_model.clone()));
                }
                if m.stt_model.is_empty() {
                    m.stt_model = cur_stt;
                } else {
                    settings_updates.push((stt_k, m.stt_model.clone()));
                }
                if m.voice.is_empty() {
                    m.voice = cur_voice;
                } else {
                    settings_updates.push((voice_k, m.voice.clone()));
                }
            }

            let order: Vec<String> = normalized_members
                .iter()
                .map(|m| m.protocol.clone())
                .collect();
            let validated_order = validate_routing_order(&order)?;
            settings_updates.push(("routing_order", validated_order.join(",")));
            settings_updates.push((
                "fallback_enabled",
                if input.fallback_enabled {
                    "true"
                } else {
                    "false"
                }
                .to_string(),
            ));

            for (k, v) in settings_updates {
                tx.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![k, v],
                )?;
            }
        }

        let members_json = serde_json::to_string(&normalized_members)
            .map_err(|e| StoreError::Internal(e.into()))?;

        tx.execute(
            "INSERT INTO route_groups (slug, name, description, strategy, fallback_enabled, members_json, is_default, enabled, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(slug) DO UPDATE SET
               name = excluded.name,
               description = excluded.description,
               strategy = excluded.strategy,
               fallback_enabled = excluded.fallback_enabled,
               members_json = excluded.members_json,
               is_default = excluded.is_default,
               enabled = excluded.enabled,
               updated_at = excluded.updated_at",
            params![
                final_slug,
                clean_name,
                clean_desc,
                clean_strategy,
                i64::from(input.fallback_enabled),
                members_json,
                i64::from(is_default),
                i64::from(final_enabled),
                now
            ],
        )?;

        tx.commit()?;
        Ok(AdminRouteGroupView {
            slug: final_slug,
            name: clean_name,
            description: clean_desc,
            strategy: clean_strategy,
            fallback_enabled: input.fallback_enabled,
            members: normalized_members,
            is_default,
            enabled: final_enabled,
            updated_at: now,
        })
    }

    pub fn delete_route_group(&self, slug: &str) -> Result<(), StoreError> {
        let clean = slug.trim();
        if clean.is_empty() {
            return Err(StoreError::Validation("slug is required".into()));
        }
        let conn = self.lock();
        let found: Option<(String, bool)> = conn
            .query_row(
                "SELECT slug, is_default FROM route_groups WHERE slug = ?1 COLLATE NOCASE LIMIT 1",
                [clean],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        let Some((actual_slug, is_default)) = found else {
            return Err(StoreError::NotFound(format!("route group '{clean}' not found")));
        };
        if is_default {
            return Err(StoreError::Validation(
                "cannot delete built-in default route group".into(),
            ));
        }
        conn.execute("DELETE FROM route_groups WHERE slug = ?1", [actual_slug])?;
        Ok(())
    }

    /// Best remaining monthly quota ratio (`0.0..=1.0`) per protocol across healthy channels
    /// supporting `capability`. Uncapped active channels (`monthly_limit_usd <= 0`) receive `1.0`
    /// so they rank alongside healthy full-quota capped channels.
    pub fn protocol_best_remaining_ratios(
        &self,
        capability: &str,
        current_month: &str,
    ) -> HashMap<ProtocolKind, f64> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT c.protocol, c.capabilities, c.monthly_limit_usd,
                    COALESCE(u.spent_usd, 0.0), COALESCE(u.exhausted, 0)
             FROM channels c
             LEFT JOIN channel_monthly_usage u
               ON u.channel_id = c.id AND u.month = ?1
             WHERE c.enabled = 1 AND trim(c.api_key) != ''",
        ) {
            Ok(s) => s,
            Err(_) => return HashMap::new(),
        };
        let cap_needle = capability.trim().to_ascii_lowercase();
        let rows = match stmt.query_map([current_month], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, i64>(4)? != 0,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return HashMap::new(),
        };
        let mut best: HashMap<ProtocolKind, f64> = HashMap::new();
        for (proto_str, caps, limit, spent, exhausted) in rows.flatten() {
            let Some(proto) = ProtocolKind::from_str_loose(&proto_str) else {
                continue;
            };
            let caps_ok = caps.trim().is_empty()
                || caps
                    .split(',')
                    .any(|part| part.trim().eq_ignore_ascii_case(&cap_needle));
            if !caps_ok || exhausted {
                continue;
            }
            let ratio = if limit > 0.0 {
                if spent >= limit {
                    continue;
                }
                ((limit - spent) / limit).clamp(0.0, 1.0)
            } else {
                1.0
            };
            best.entry(proto)
                .and_modify(|prev| {
                    if ratio > *prev {
                        *prev = ratio;
                    }
                })
                .or_insert(ratio);
        }
        best
    }

    // ---- Gateway client tokens & per-token usage ledger ----

    pub fn list_gateway_tokens(&self) -> Result<Vec<AdminGatewayTokenView>, StoreError> {
        let now = SystemTime::now();
        let (_, _, today_day) = utc_ymd(now);
        let (_, current_month) = utc_year_month(now);
        let month_prefix = format!("{current_month}-%");
        let conn = self.lock();
        list_gateway_tokens_conn(&conn, &today_day, &month_prefix)
    }

    pub fn create_gateway_token(
        &self,
        name: &str,
        note: &str,
    ) -> Result<(AdminGatewayTokenView, String), StoreError> {
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err(StoreError::Validation("token name is required".into()));
        }
        let clean_note = note.trim();
        let secret = generate_gateway_token()?;
        let now = now_unix();
        let sys_now = SystemTime::now();
        let (_, _, today_day) = utc_ymd(sys_now);
        let (_, current_month) = utc_year_month(sys_now);
        let month_prefix = format!("{current_month}-%");

        let conn = self.lock();
        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gateway_tokens WHERE name = ?1 COLLATE NOCASE)",
            [clean_name],
            |r| r.get(0),
        )?;
        if exists != 0 {
            return Err(StoreError::Conflict(format!(
                "gateway token named '{clean_name}' already exists"
            )));
        }
        conn.execute(
            "INSERT INTO gateway_tokens (name, token, note, enabled, created_at, updated_at, last_used_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?4, 0)",
            params![clean_name, secret, clean_note, now],
        )?;
        let id = conn.last_insert_rowid();
        let view = list_gateway_tokens_conn(&conn, &today_day, &month_prefix)?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("gateway token id {id} not found")))?;
        Ok((view, secret))
    }

    pub fn update_gateway_token(
        &self,
        id: i64,
        name: Option<String>,
        note: Option<String>,
        enabled: Option<bool>,
    ) -> Result<AdminGatewayTokenView, StoreError> {
        let now = now_unix();
        let sys_now = SystemTime::now();
        let (_, _, today_day) = utc_ymd(sys_now);
        let (_, current_month) = utc_year_month(sys_now);
        let month_prefix = format!("{current_month}-%");

        let conn = self.lock();
        let (cur_name, cur_note, cur_enabled): (String, String, i64) = conn
            .query_row(
                "SELECT name, note, enabled FROM gateway_tokens WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("gateway token id {id} not found")))?;

        let next_name = match name {
            Some(v) => {
                let t = v.trim().to_string();
                if t.is_empty() {
                    return Err(StoreError::Validation("token name cannot be empty".into()));
                }
                let conflict: i64 = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM gateway_tokens WHERE name = ?1 COLLATE NOCASE AND id != ?2)",
                    params![t, id],
                    |r| r.get(0),
                )?;
                if conflict != 0 {
                    return Err(StoreError::Conflict(format!(
                        "gateway token named '{t}' already exists"
                    )));
                }
                t
            }
            None => cur_name,
        };
        let next_note = match note {
            Some(v) => v.trim().to_string(),
            None => cur_note,
        };
        let next_enabled = enabled.map(i64::from).unwrap_or(cur_enabled);

        conn.execute(
            "UPDATE gateway_tokens SET name = ?1, note = ?2, enabled = ?3, updated_at = ?4 WHERE id = ?5",
            params![next_name, next_note, next_enabled, now, id],
        )?;
        list_gateway_tokens_conn(&conn, &today_day, &month_prefix)?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("gateway token id {id} not found")))
    }

    pub fn rotate_gateway_token(
        &self,
        id: i64,
    ) -> Result<(AdminGatewayTokenView, String), StoreError> {
        let now = now_unix();
        let sys_now = SystemTime::now();
        let (_, _, today_day) = utc_ymd(sys_now);
        let (_, current_month) = utc_year_month(sys_now);
        let month_prefix = format!("{current_month}-%");
        let new_secret = generate_gateway_token()?;

        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE gateway_tokens SET token = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_secret, now, id],
        )?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("gateway token id {id} not found")));
        }
        let view = list_gateway_tokens_conn(&conn, &today_day, &month_prefix)?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("gateway token id {id} not found")))?;
        Ok((view, new_secret))
    }

    pub fn reveal_gateway_token(&self, id: i64) -> Result<String, StoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT token FROM gateway_tokens WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("gateway token id {id} not found")))
    }

    pub fn delete_gateway_token(&self, id: i64) -> Result<(), StoreError> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM gateway_tokens WHERE id = ?1", [id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("gateway token id {id} not found")));
        }
        Ok(())
    }

    pub fn authenticate_gateway_token(&self, presented: &str) -> Option<(i64, String)> {
        let clean = presented.trim();
        if clean.is_empty() {
            return None;
        }
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT id, name, token FROM gateway_tokens WHERE enabled = 1")
            .ok()?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .ok()?;
        for (id, name, secret) in rows.flatten() {
            if crate::constant_time_eq(clean.as_bytes(), secret.as_bytes()) {
                return Some((id, name));
            }
        }
        None
    }

    pub fn has_any_gateway_tokens(&self) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gateway_tokens WHERE enabled = 1)",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            != 0
    }

    pub fn record_token_usage(
        &self,
        token_id: i64,
        input_tokens: u64,
        output_tokens: u64,
        cost_usd: f64,
    ) {
        let now = SystemTime::now();
        let ts = now_unix();
        let (_, _, day) = utc_ymd(now);
        let conn = self.lock();
        let total_tok = (input_tokens + output_tokens) as i64;
        let _ = conn.execute(
            "INSERT INTO token_daily_usage (day, token_id, requests, input_tokens, output_tokens, spent_usd)
             VALUES (?1, ?2, 1, ?3, ?4, ?5)
             ON CONFLICT(day, token_id) DO UPDATE SET
               requests = token_daily_usage.requests + 1,
               input_tokens = token_daily_usage.input_tokens + excluded.input_tokens,
               output_tokens = token_daily_usage.output_tokens + excluded.output_tokens,
               spent_usd = token_daily_usage.spent_usd + excluded.spent_usd",
            params![day, token_id, input_tokens as i64, total_tok.saturating_sub(input_tokens as i64), cost_usd.max(0.0)],
        );
        let _ = conn.execute(
            "UPDATE gateway_tokens SET last_used_at = ?1 WHERE id = ?2",
            params![ts, token_id],
        );
    }

    // ---- Backward-compatible wrappers over unified `channels` table ----

    pub fn has_enabled_keys(&self) -> bool {
        self.has_enabled_protocol(ProtocolKind::Gemini)
    }

    pub fn has_enabled_openai_keys(&self) -> bool {
        self.has_enabled_protocol(ProtocolKind::OpenAi)
    }

    pub fn key_summaries(&self) -> Vec<(String, f64)> {
        self.protocol_key_summaries(ProtocolKind::Gemini)
    }

    #[cfg(test)]
    pub fn eligible_gemini_keys(
        &self,
        estimated_usd: f64,
        current_month: &str,
    ) -> Vec<GeminiKeyRecord> {
        self.eligible_channels(ProtocolKind::Gemini, "tts", estimated_usd, current_month)
            .into_iter()
            .map(|c| GeminiKeyRecord { name: c.name })
            .collect()
    }

    #[cfg(test)]
    pub fn eligible_openai_keys(
        &self,
        estimated_usd: f64,
        current_month: &str,
    ) -> Vec<OpenAiKeyRecord> {
        self.eligible_channels(ProtocolKind::OpenAi, "stt", estimated_usd, current_month)
            .into_iter()
            .map(|c| OpenAiKeyRecord { name: c.name })
            .collect()
    }

    pub fn record_request(&self, log: NewRequestLog) {
        let now = SystemTime::now();
        let ts = now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (_, _, day) = utc_ymd(now);
        let conn = self.lock();
        let max_logs = load_settings_map(&conn)
            .ok()
            .and_then(|m| m.get("max_request_logs").and_then(|v| v.parse::<usize>().ok()))
            .filter(|n| *n >= 50)
            .unwrap_or(DEFAULT_MAX_REQUEST_LOGS);

        let bucket_provider = if log.provider.starts_with("gemini") {
            "gemini"
        } else if log.provider.starts_with("openai") {
            "openai"
        } else if log.provider.starts_with("minimax") {
            "minimax"
        } else if log.provider.starts_with("xiaomi_mimo") {
            "xiaomi_mimo"
        } else {
            "none"
        };

        let is_err = i64::from(log.status_code >= 400);
        let is_rl = i64::from(log.rate_limited);
        let is_fb = i64::from(log.fallback_used);

        let _ = conn.execute(
            "INSERT INTO request_logs (
                ts, kind, status_code, provider, key_name, requested_model, resolved_model,
                voice, format, latency_ms, input_tokens, output_tokens, cost_usd,
                fallback_used, rate_limited, error_msg, trace_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                ts,
                log.kind,
                i64::from(log.status_code),
                log.provider,
                log.key_name,
                log.requested_model,
                log.resolved_model,
                log.voice,
                log.format,
                log.latency_ms as i64,
                log.input_tokens as i64,
                log.output_tokens as i64,
                log.cost_usd.max(0.0),
                is_fb,
                is_rl,
                log.error_msg,
                log.trace_json,
            ],
        );

        let _ = conn.execute(
            "INSERT INTO daily_usage (day, provider, spent_usd, requests, errors, rate_limits, fallbacks)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)
             ON CONFLICT(day, provider) DO UPDATE SET
               spent_usd = daily_usage.spent_usd + excluded.spent_usd,
               requests = daily_usage.requests + 1,
               errors = daily_usage.errors + excluded.errors,
               rate_limits = daily_usage.rate_limits + excluded.rate_limits,
               fallbacks = daily_usage.fallbacks + excluded.fallbacks",
            params![
                day,
                bucket_provider,
                log.cost_usd.max(0.0),
                is_err,
                is_rl,
                is_fb
            ],
        );

        let _ = conn.execute(
            "DELETE FROM request_logs WHERE id NOT IN (
                SELECT id FROM request_logs ORDER BY id DESC LIMIT ?1
            )",
            params![max_logs as i64],
        );
    }

    /// Sanitized monthly snapshot compatible with `GET /v1/quota`.
    pub fn quota_snapshot(&self) -> Value {
        let (pricing_year, current_month) = utc_year_month(SystemTime::now());
        let cfg = self.runtime_config();
        let conn = self.lock();
        let channels = list_channels_conn(&conn, None, &current_month).unwrap_or_default();
        let to_quota_rows = |proto: &str| -> Vec<Value> {
            channels
                .iter()
                .filter(|c| c.protocol == proto)
                .map(|k| {
                    json!({
                        "name": k.name,
                        "spent_usd": k.spent_usd,
                        "limit_usd": k.monthly_limit_usd,
                        "remaining_usd": k.remaining_usd,
                        "requests": k.requests,
                        "input_tokens": k.input_tokens,
                        "output_tokens": k.output_tokens,
                        "exhausted": k.exhausted,
                    })
                })
                .collect()
        };

        json!({
            "month": current_month,
            "pricing_year": pricing_year,
            "routing_order": cfg.routing_order,
            "keys": to_quota_rows("gemini"),
            "openai_keys": to_quota_rows("openai"),
            "xiaomi_mimo_keys": to_quota_rows("xiaomi_mimo"),
            "channels": channels,
        })
    }

    pub fn list_openai_keys_with_usage(&self) -> Vec<AdminOpenAiKeyView> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        list_openai_keys_with_usage_conn(&conn, &current_month).unwrap_or_default()
    }

    pub fn get_openai_key_secret(&self, id: i64) -> Result<(String, String, String), StoreError> {
        let c = self
            .get_channel_by_id(id)
            .filter(|c| c.protocol == ProtocolKind::OpenAi)
            .ok_or_else(|| StoreError::NotFound(format!("openai key id {id} not found")))?;
        Ok((c.name, c.api_key, c.api_base))
    }

    pub fn create_openai_key(
        &self,
        name: &str,
        api_key: &str,
        api_base: &str,
        monthly_limit_usd: f64,
        enabled: bool,
    ) -> Result<AdminOpenAiKeyView, StoreError> {
        let c = self.create_channel(ChannelInput {
            name: name.into(),
            protocol: "openai".into(),
            api_key: api_key.into(),
            api_base: api_base.into(),
            capabilities: ProtocolKind::OpenAi.default_capabilities().into(),
            monthly_limit_usd,
            enabled,
            ..Default::default()
        })?;
        Ok(channel_view_to_openai(c))
    }

    pub fn update_openai_key(
        &self,
        id: i64,
        name: Option<String>,
        api_key: Option<String>,
        api_base: Option<String>,
        monthly_limit_usd: Option<f64>,
        enabled: Option<bool>,
    ) -> Result<AdminOpenAiKeyView, StoreError> {
        let c = self.update_channel(
            id,
            ChannelPatch {
                name,
                api_key,
                api_base,
                monthly_limit_usd,
                enabled,
                ..Default::default()
            },
        )?;
        Ok(channel_view_to_openai(c))
    }

    pub fn delete_openai_key(&self, id: i64) -> Result<(), StoreError> {
        self.delete_channel(id)
    }

    pub fn reorder_openai_keys(&self, ids: &[i64]) -> Result<Vec<AdminOpenAiKeyView>, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        self.reorder_channels(ids)?;
        let conn = self.lock();
        Ok(list_openai_keys_with_usage_conn(&conn, &current_month)?)
    }

    pub fn reset_openai_key_usage(
        &self,
        id: i64,
        clear_spend: bool,
    ) -> Result<AdminOpenAiKeyView, StoreError> {
        Ok(channel_view_to_openai(self.reset_channel_usage(id, clear_spend)?))
    }

    pub fn list_keys_with_usage(&self) -> Vec<AdminKeyView> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        list_keys_with_usage_conn(&conn, &current_month).unwrap_or_default()
    }

    pub fn get_key_secret_and_name(&self, id: i64) -> Result<(String, String), StoreError> {
        let c = self
            .get_channel_by_id(id)
            .filter(|c| c.protocol == ProtocolKind::Gemini)
            .ok_or_else(|| StoreError::NotFound(format!("key id {id} not found")))?;
        Ok((c.name, c.api_key))
    }

    pub fn create_key(
        &self,
        name: &str,
        api_key: &str,
        monthly_limit_usd: f64,
        enabled: bool,
    ) -> Result<AdminKeyView, StoreError> {
        let c = self.create_channel(ChannelInput {
            name: name.into(),
            protocol: "gemini".into(),
            api_key: api_key.into(),
            capabilities: "tts,stt".into(),
            monthly_limit_usd,
            enabled,
            ..Default::default()
        })?;
        Ok(channel_view_to_gemini(c))
    }

    pub fn update_key(
        &self,
        id: i64,
        name: Option<String>,
        api_key: Option<String>,
        monthly_limit_usd: Option<f64>,
        enabled: Option<bool>,
    ) -> Result<AdminKeyView, StoreError> {
        let c = self.update_channel(
            id,
            ChannelPatch {
                name,
                api_key,
                monthly_limit_usd,
                enabled,
                ..Default::default()
            },
        )?;
        Ok(channel_view_to_gemini(c))
    }

    pub fn delete_key(&self, id: i64) -> Result<(), StoreError> {
        self.delete_channel(id)
    }

    pub fn reorder_keys(&self, ids: &[i64]) -> Result<Vec<AdminKeyView>, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        self.reorder_channels(ids)?;
        let conn = self.lock();
        Ok(list_keys_with_usage_conn(&conn, &current_month)?)
    }

    pub fn reset_key_usage(&self, id: i64, clear_spend: bool) -> Result<AdminKeyView, StoreError> {
        Ok(channel_view_to_gemini(self.reset_channel_usage(id, clear_spend)?))
    }

    pub fn reset_month_ledger(&self) -> Result<String, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        conn.execute(
            "DELETE FROM channel_monthly_usage WHERE month = ?1",
            [&current_month],
        )?;
        conn.execute("DELETE FROM monthly_usage WHERE month = ?1", [&current_month])?;
        conn.execute(
            "DELETE FROM openai_monthly_usage WHERE month = ?1",
            [&current_month],
        )?;
        Ok(current_month)
    }

    pub fn reset_provider_month_ledger(&self, protocol: &str) -> Result<(String, String), StoreError> {
        let proto = ProtocolKind::from_str_loose(protocol).ok_or_else(|| {
            StoreError::Validation(format!(
                "unsupported protocol '{protocol}'"
            ))
        })?;
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM channel_monthly_usage
             WHERE month = ?1 AND channel_id IN (SELECT id FROM channels WHERE protocol = ?2)",
            params![&current_month, proto.as_str()],
        )?;
        match proto {
            ProtocolKind::Gemini => {
                tx.execute("DELETE FROM monthly_usage WHERE month = ?1", [&current_month])?;
            }
            ProtocolKind::OpenAi => {
                tx.execute(
                    "DELETE FROM openai_monthly_usage WHERE month = ?1",
                    [&current_month],
                )?;
            }
            ProtocolKind::MiniMax | ProtocolKind::XiaomiMimo | ProtocolKind::DashScope => {}
        }
        tx.commit()?;
        Ok((proto.as_str().to_string(), current_month))
    }

    pub fn providers_summary(&self) -> (String, i32, Vec<ProviderSummaryItem>) {
        let now = SystemTime::now();
        let (pricing_year, current_month) = utc_year_month(now);
        let cfg = self.runtime_config();
        let all_channels = self.list_channels_with_usage();

        let providers = HTTP_PROTOCOLS
            .iter()
            .filter_map(|p| ProtocolKind::from_str_loose(p))
            .map(|proto| build_provider_summary_item(proto, &cfg, &all_channels, &current_month))
            .collect();
        (current_month, pricing_year, providers)
    }

    pub fn get_settings_masked(&self) -> AdminSettingsView {
        let cfg = self.runtime_config();
        let raw_mm = cfg.minimax_api_key.as_deref().unwrap_or("");
        AdminSettingsView {
            gemini_api_base: cfg.gemini_api_base,
            gemini_tts_model: cfg.gemini_tts_model,
            gemini_stt_model: cfg.gemini_stt_model,
            gemini_default_voice: cfg.gemini_default_voice,
            openai_api_base: cfg.openai_api_base,
            openai_tts_model: cfg.openai_tts_model,
            openai_stt_model: cfg.openai_stt_model,
            openai_default_voice: cfg.openai_default_voice,
            xiaomi_mimo_api_base: cfg.xiaomi_mimo_api_base,
            xiaomi_mimo_tts_model: cfg.xiaomi_mimo_tts_model,
            xiaomi_mimo_stt_model: cfg.xiaomi_mimo_stt_model,
            xiaomi_mimo_default_voice: cfg.xiaomi_mimo_default_voice,
            routing_order: cfg.routing_order,
            minimax_api_base: cfg.minimax_api_base,
            minimax_stt_model: cfg.minimax_stt_model,
            minimax_tts_model: cfg.minimax_tts_model,
            minimax_default_voice: cfg.minimax_default_voice,
            minimax_configured: !raw_mm.is_empty(),
            minimax_masked_key: mask_secret(raw_mm),
            gateway_public_url: cfg.gateway_public_url,
            fallback_enabled: cfg.fallback_enabled,
            max_request_logs: cfg.max_request_logs,
        }
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<AdminSettingsView, StoreError> {
        let routing_order_patched = patch.routing_order.is_some();
        let sync_default_group = routing_order_patched
            || patch.fallback_enabled.is_some()
            || patch.gemini_tts_model.is_some()
            || patch.gemini_stt_model.is_some()
            || patch.gemini_default_voice.is_some()
            || patch.openai_tts_model.is_some()
            || patch.openai_stt_model.is_some()
            || patch.openai_default_voice.is_some()
            || patch.minimax_tts_model.is_some()
            || patch.minimax_stt_model.is_some()
            || patch.minimax_default_voice.is_some()
            || patch.xiaomi_mimo_tts_model.is_some()
            || patch.xiaomi_mimo_stt_model.is_some()
            || patch.xiaomi_mimo_default_voice.is_some();

        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let mut pairs: Vec<(&'static str, String)> = Vec::new();
        if let Some(v) = patch.gemini_api_base {
            let clean = v.trim().trim_end_matches('/').to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("gemini_api_base cannot be empty".into()));
            }
            pairs.push(("gemini_api_base", clean));
        }
        if let Some(v) = patch.gemini_tts_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("gemini_tts_model cannot be empty".into()));
            }
            pairs.push(("gemini_tts_model", clean));
        }
        if let Some(v) = patch.gemini_stt_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("gemini_stt_model cannot be empty".into()));
            }
            pairs.push(("gemini_stt_model", clean));
        }
        if let Some(v) = patch.gemini_default_voice {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("gemini_default_voice cannot be empty".into()));
            }
            pairs.push(("gemini_default_voice", clean));
        }
        if let Some(v) = patch.openai_api_base {
            let clean = v.trim().trim_end_matches('/').to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("openai_api_base cannot be empty".into()));
            }
            pairs.push(("openai_api_base", clean));
        }
        if let Some(v) = patch.openai_tts_model {
            pairs.push(("openai_tts_model", v.trim().to_string()));
        }
        if let Some(v) = patch.openai_stt_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("openai_stt_model cannot be empty".into()));
            }
            pairs.push(("openai_stt_model", clean));
        }
        if let Some(v) = patch.openai_default_voice {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("openai_default_voice cannot be empty".into()));
            }
            pairs.push(("openai_default_voice", clean));
        }
        if let Some(v) = patch.xiaomi_mimo_api_base {
            let clean = v.trim().trim_end_matches('/').to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("xiaomi_mimo_api_base cannot be empty".into()));
            }
            pairs.push(("xiaomi_mimo_api_base", clean));
        }
        if let Some(v) = patch.xiaomi_mimo_tts_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("xiaomi_mimo_tts_model cannot be empty".into()));
            }
            pairs.push(("xiaomi_mimo_tts_model", clean));
        }
        if let Some(v) = patch.xiaomi_mimo_stt_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("xiaomi_mimo_stt_model cannot be empty".into()));
            }
            pairs.push(("xiaomi_mimo_stt_model", clean));
        }
        if let Some(v) = patch.xiaomi_mimo_default_voice {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("xiaomi_mimo_default_voice cannot be empty".into()));
            }
            pairs.push(("xiaomi_mimo_default_voice", clean));
        }
        if let Some(order) = patch.routing_order {
            let validated = validate_routing_order(&order)?;
            pairs.push(("routing_order", validated.join(",")));
        }
        if let Some(v) = patch.minimax_api_base {
            let clean = v.trim().trim_end_matches('/').to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("minimax_api_base cannot be empty".into()));
            }
            pairs.push(("minimax_api_base", clean));
        }
        if let Some(v) = patch.minimax_stt_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("minimax_stt_model cannot be empty".into()));
            }
            pairs.push(("minimax_stt_model", clean));
        }
        if let Some(v) = patch.minimax_tts_model {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("minimax_tts_model cannot be empty".into()));
            }
            pairs.push(("minimax_tts_model", clean));
        }
        if let Some(v) = patch.minimax_default_voice {
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("minimax_default_voice cannot be empty".into()));
            }
            pairs.push(("minimax_default_voice", clean));
        }
        let mm_key_patch = patch.minimax_api_key.map(|v| v.trim().to_string());
        if let Some(ref v) = mm_key_patch {
            pairs.push(("minimax_api_key", v.clone()));
        }
        if let Some(v) = patch.gateway_public_url {
            pairs.push((
                "gateway_public_url",
                v.trim().trim_end_matches('/').to_string(),
            ));
        }
        if let Some(v) = patch.fallback_enabled {
            pairs.push(("fallback_enabled", if v { "true" } else { "false" }.to_string()));
        }
        if let Some(v) = patch.max_request_logs {
            let clamped = v.clamp(100, 20_000);
            pairs.push(("max_request_logs", clamped.to_string()));
        }

        for (k, v) in pairs {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )?;
        }

        // Sync primary MiniMax channel row so legacy settings updates reflect in unified `channels`.
        if let Some(ref mm_key) = mm_key_patch {
            let now = now_unix();
            let existing_mm: Option<i64> = tx
                .query_row(
                    "SELECT id FROM channels WHERE protocol = 'minimax' ORDER BY priority ASC, id ASC LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if mm_key.is_empty() {
                if let Some(id) = existing_mm {
                    tx.execute(
                        "UPDATE channels SET api_key = '', enabled = 0, updated_at = ?1 WHERE id = ?2",
                        params![now, id],
                    )?;
                }
            } else if let Some(id) = existing_mm {
                tx.execute(
                    "UPDATE channels SET api_key = ?1, enabled = 1, updated_at = ?2 WHERE id = ?3",
                    params![mm_key, now, id],
                )?;
            } else {
                let next_prio: i64 = tx
                    .query_row("SELECT COALESCE(MAX(priority) + 1, 0) FROM channels", [], |r| r.get(0))
                    .unwrap_or(0);
                let mm_name = unique_channel_name(&tx, "minimax-default");
                tx.execute(
                    "INSERT INTO channels (
                        name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                        capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
                     ) VALUES (?1, 'minimax', ?2, '', '', '', '', 'tts,stt', 0.0, ?3, 1, '{}', ?4, ?4)",
                    params![mm_name, mm_key, next_prio, now],
                )?;
            }
        }
        if sync_default_group {
            sync_default_route_group_from_settings_conn(&tx, routing_order_patched)?;
        }
        tx.commit()?;
        drop(conn);
        Ok(self.get_settings_masked())
    }

    pub fn overview_stats(&self, uptime_secs: u64) -> Value {
        let now = SystemTime::now();
        let (pricing_year, current_month) = utc_year_month(now);
        let cutoff_24h = now_unix().saturating_sub(86_400);
        let cfg = self.runtime_config();
        let conn = self.lock();

        let keys = list_keys_with_usage_conn(&conn, &current_month).unwrap_or_default();
        let total_spent_usd: f64 = keys.iter().map(|k| k.spent_usd).sum();
        let total_limit_usd: f64 = keys.iter().filter(|k| k.enabled).map(|k| k.monthly_limit_usd).sum();
        let active_key_count = keys.iter().filter(|k| k.enabled && !k.exhausted).count();

        let openai_keys = list_openai_keys_with_usage_conn(&conn, &current_month).unwrap_or_default();
        let openai_spent_usd: f64 = openai_keys.iter().map(|k| k.spent_usd).sum();
        let openai_limit_usd: f64 = openai_keys
            .iter()
            .filter(|k| k.enabled)
            .map(|k| k.monthly_limit_usd)
            .sum();
        let openai_active_key_count = openai_keys
            .iter()
            .filter(|k| k.enabled && !k.exhausted)
            .count();

        let all_channels = list_channels_conn(&conn, None, &current_month).unwrap_or_default();
        let mimo_channels: Vec<&AdminChannelView> = all_channels
            .iter()
            .filter(|c| c.protocol == "xiaomi_mimo")
            .collect();
        let mimo_spent_usd: f64 = mimo_channels.iter().map(|c| c.spent_usd).sum();
        let mimo_limit_usd: f64 = mimo_channels
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.monthly_limit_usd)
            .sum();
        let mimo_active_count = mimo_channels
            .iter()
            .filter(|c| c.enabled && !c.exhausted)
            .count();
        let total_active_channels = all_channels
            .iter()
            .filter(|c| c.enabled && !c.exhausted)
            .count();

        let mut tts_24h: u64 = 0;
        let mut stt_24h: u64 = 0;
        let mut realtime_24h: u64 = 0;
        let mut fallback_24h: u64 = 0;
        let mut rate_limits_24h: u64 = 0;
        let mut errors_24h: u64 = 0;
        let mut latencies: Vec<i64> = Vec::new();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT kind, status_code, latency_ms, fallback_used, rate_limited
             FROM request_logs WHERE ts >= ?1",
        ) {
            if let Ok(rows) = stmt.query_map([cutoff_24h], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, i64>(4)? != 0,
                ))
            }) {
                for (kind, status_code, lat, fb, rl) in rows.flatten() {
                    if kind == "tts" {
                        tts_24h += 1;
                    } else if kind == "realtime" {
                        realtime_24h += 1;
                    } else {
                        stt_24h += 1;
                    }
                    if fb {
                        fallback_24h += 1;
                    }
                    if rl {
                        rate_limits_24h += 1;
                    }
                    if status_code >= 400 {
                        errors_24h += 1;
                    }
                    latencies.push(lat.max(0));
                }
            }
        }

        let calls_24h = tts_24h + stt_24h + realtime_24h;
        let p95_latency_ms = if latencies.is_empty() {
            0
        } else {
            latencies.sort_unstable();
            let idx = (((latencies.len() as f64) * 0.95).ceil() as usize)
                .saturating_sub(1)
                .min(latencies.len() - 1);
            latencies[idx]
        };
        let fallback_rate = if calls_24h > 0 {
            (fallback_24h as f64) / (calls_24h as f64)
        } else {
            0.0
        };

        let days = recent_utc_days(now, 14);
        let first_day = days.first().cloned().unwrap_or_default();
        #[derive(Default)]
        struct DayAgg {
            spent_usd: f64,
            gemini_spent_usd: f64,
            openai_spent_usd: f64,
            xiaomi_mimo_spent_usd: f64,
            requests: i64,
            gemini_requests: i64,
            openai_requests: i64,
            minimax_requests: i64,
            xiaomi_mimo_requests: i64,
            fallbacks: i64,
            rate_limits: i64,
            errors: i64,
        }
        let mut by_day: HashMap<String, DayAgg> = HashMap::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT day, provider, spent_usd, requests, errors, rate_limits, fallbacks
             FROM daily_usage WHERE day >= ?1",
        ) {
            if let Ok(rows) = stmt.query_map([&first_day], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            }) {
                for (day, prov, spent, reqs, errs, rls, fbs) in rows.flatten() {
                    let entry = by_day.entry(day).or_default();
                    entry.spent_usd += spent;
                    entry.requests += reqs;
                    entry.errors += errs;
                    entry.rate_limits += rls;
                    entry.fallbacks += fbs;
                    if prov == "gemini" {
                        entry.gemini_spent_usd += spent;
                        entry.gemini_requests += reqs;
                    } else if prov == "openai" {
                        entry.openai_spent_usd += spent;
                        entry.openai_requests += reqs;
                    } else if prov == "minimax" {
                        entry.minimax_requests += reqs;
                    } else if prov == "xiaomi_mimo" {
                        entry.xiaomi_mimo_spent_usd += spent;
                        entry.xiaomi_mimo_requests += reqs;
                    }
                }
            }
        }

        let daily_series: Vec<Value> = days
            .into_iter()
            .map(|day| {
                let agg = by_day.remove(&day).unwrap_or_default();
                json!({
                    "day": day,
                    "spent_usd": round_usd(agg.spent_usd),
                    "gemini_spent_usd": round_usd(agg.gemini_spent_usd),
                    "openai_spent_usd": round_usd(agg.openai_spent_usd),
                    "xiaomi_mimo_spent_usd": round_usd(agg.xiaomi_mimo_spent_usd),
                    "requests": agg.requests,
                    "gemini_requests": agg.gemini_requests,
                    "openai_requests": agg.openai_requests,
                    "minimax_requests": agg.minimax_requests,
                    "xiaomi_mimo_requests": agg.xiaomi_mimo_requests,
                    "fallbacks": agg.fallbacks,
                    "rate_limits": agg.rate_limits,
                    "errors": agg.errors,
                })
            })
            .collect();

        let recent_logs = query_logs_conn(
            &conn,
            &LogQuery {
                limit: 6,
                offset: 0,
                ..Default::default()
            },
        )
        .map(|(_, items)| items)
        .unwrap_or_default();

        let minimax_active = cfg.minimax_api_key.is_some()
            || all_channels
                .iter()
                .any(|c| c.protocol == "minimax" && c.enabled && !c.exhausted);

        let mut out = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_secs": uptime_secs,
            "month": current_month,
            "pricing_year": pricing_year,
            "month_spent_usd": round_usd(total_spent_usd),
            "month_limit_usd": round_usd(total_limit_usd),
            "active_keys": active_key_count,
            "total_keys": keys.len(),
            "openai_month_spent_usd": round_usd(openai_spent_usd),
            "openai_month_limit_usd": round_usd(openai_limit_usd),
            "openai_active_keys": openai_active_key_count,
            "openai_total_keys": openai_keys.len(),
            "xiaomi_mimo_month_spent_usd": round_usd(mimo_spent_usd),
            "xiaomi_mimo_month_limit_usd": round_usd(mimo_limit_usd),
            "xiaomi_mimo_active_keys": mimo_active_count,
            "xiaomi_mimo_total_keys": mimo_channels.len(),
            "total_active_channels": total_active_channels,
            "total_channels": all_channels.len(),
            "calls_24h": calls_24h,
            "tts_24h": tts_24h,
            "stt_24h": stt_24h,
            "realtime_24h": realtime_24h,
        });
        let extra = json!({
            "p95_latency_ms": p95_latency_ms,
            "fallback_24h": fallback_24h,
            "fallback_rate": fallback_rate,
            "rate_limits_24h": rate_limits_24h,
            "errors_24h": errors_24h,
            "fallback_enabled": cfg.fallback_enabled,
            "routing_order": cfg.routing_order,
            "minimax_configured": minimax_active,
            "gemini_tts_model": cfg.gemini_tts_model,
            "gemini_stt_model": cfg.gemini_stt_model,
            "gemini_default_voice": cfg.gemini_default_voice,
            "openai_tts_model": cfg.openai_tts_model,
            "openai_stt_model": cfg.openai_stt_model,
            "openai_default_voice": cfg.openai_default_voice,
            "xiaomi_mimo_tts_model": cfg.xiaomi_mimo_tts_model,
            "xiaomi_mimo_stt_model": cfg.xiaomi_mimo_stt_model,
            "xiaomi_mimo_default_voice": cfg.xiaomi_mimo_default_voice,
            "channels": all_channels,
            "keys": keys,
            "openai_keys": openai_keys,
            "daily_series": daily_series,
            "recent_logs": recent_logs,
        });
        if let (Some(dst), Some(src)) = (out.as_object_mut(), extra.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        out
    }

    pub fn query_logs(&self, q: &LogQuery) -> Result<(i64, Vec<RequestLogItem>), StoreError> {
        let conn = self.lock();
        Ok(query_logs_conn(&conn, q)?)
    }

    pub fn create_session(&self, token_hash: &str, ttl_secs: i64) -> anyhow::Result<()> {
        let now = now_unix();
        let expires_at = now.saturating_add(ttl_secs);
        let conn = self.lock();
        conn.execute("DELETE FROM admin_sessions WHERE expires_at <= ?1", [now])?;
        conn.execute(
            "INSERT INTO admin_sessions (token_hash, created_at, expires_at) VALUES (?1, ?2, ?3)",
            params![token_hash, now, expires_at],
        )?;
        Ok(())
    }

    pub fn verify_session(&self, token_hash: &str) -> bool {
        let now = now_unix();
        let conn = self.lock();
        let res: Option<i64> = conn
            .query_row(
                "SELECT expires_at FROM admin_sessions WHERE token_hash = ?1",
                [token_hash],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        matches!(res, Some(exp) if exp > now)
    }

    pub fn delete_session(&self, token_hash: &str) {
        let conn = self.lock();
        let _ = conn.execute(
            "DELETE FROM admin_sessions WHERE token_hash = ?1",
            [token_hash],
        );
    }
}

fn get_setting(map: &BTreeMap<String, String>, key: &str, default: &str) -> String {
    map.get(key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| default.to_string())
}

fn load_settings_map(conn: &Connection) -> anyhow::Result<BTreeMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = BTreeMap::new();
    for (k, v) in rows.flatten() {
        map.insert(k, v);
    }
    Ok(map)
}

fn strip_group_prefix(raw: &str) -> Option<&str> {
    if raw.len() > 6 && raw.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("group/")) {
        Some(raw[6..].trim())
    } else {
        None
    }
}

fn map_route_group_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AdminRouteGroupView> {
    let members_raw: String = r.get(5)?;
    let members: Vec<RouteGroupMember> = serde_json::from_str(&members_raw).unwrap_or_default();
    Ok(AdminRouteGroupView {
        slug: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        strategy: r.get(3)?,
        fallback_enabled: r.get::<_, i64>(4)? != 0,
        members,
        is_default: r.get::<_, i64>(6)? != 0,
        enabled: r.get::<_, i64>(7)? != 0,
        updated_at: r.get(8)?,
    })
}

fn protocol_settings_keys(proto: ProtocolKind) -> (&'static str, &'static str, &'static str) {
    match proto {
        ProtocolKind::DashScope => unreachable!("HTTP settings exclude realtime-only channels"),
        ProtocolKind::Gemini => ("gemini_tts_model", "gemini_stt_model", "gemini_default_voice"),
        ProtocolKind::OpenAi => ("openai_tts_model", "openai_stt_model", "openai_default_voice"),
        ProtocolKind::MiniMax => ("minimax_tts_model", "minimax_stt_model", "minimax_default_voice"),
        ProtocolKind::XiaomiMimo => (
            "xiaomi_mimo_tts_model",
            "xiaomi_mimo_stt_model",
            "xiaomi_mimo_default_voice",
        ),
    }
}

fn member_defaults_from_settings(
    map: &BTreeMap<String, String>,
    proto: ProtocolKind,
) -> (String, String, String) {
    let (tts_k, stt_k, voice_k) = protocol_settings_keys(proto);
    (
        get_setting(map, tts_k, proto.default_tts_model()),
        get_setting(map, stt_k, proto.default_stt_model()),
        get_setting(map, voice_k, proto.default_voice()),
    )
}

fn sync_default_route_group_from_settings_conn(
    conn: &Connection,
    reorder_from_settings: bool,
) -> anyhow::Result<()> {
    let map = load_settings_map(conn)?;
    let routing_order = parse_routing_order(&get_setting(
        &map,
        "routing_order",
        "gemini,minimax,openai,xiaomi_mimo",
    ));
    let fallback_enabled = map
        .get("fallback_enabled")
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);

    let existing: Option<(String, String, String, Vec<RouteGroupMember>)> = conn
        .query_row(
            "SELECT name, description, strategy, members_json
             FROM route_groups WHERE slug = 'default' LIMIT 1",
            [],
            |r| {
                let raw_members: String = r.get(3)?;
                let parsed: Vec<RouteGroupMember> =
                    serde_json::from_str(&raw_members).unwrap_or_default();
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, parsed))
            },
        )
        .optional()?;

    let (name, description, strategy, existing_members) = match existing {
        Some((n, d, s, m)) => (
            if n.trim().is_empty() {
                "默认路由组".to_string()
            } else {
                n
            },
            d,
            if matches!(s.as_str(), "priority" | "quota_first") {
                s
            } else {
                "priority".to_string()
            },
            m,
        ),
        None => (
            "默认路由组".to_string(),
            "系统默认全局路由组，与全局协议默认参数实时双向同步".to_string(),
            "priority".to_string(),
            Vec::new(),
        ),
    };

    let mut ordered_protos: Vec<String> = Vec::new();
    if reorder_from_settings || existing_members.is_empty() {
        ordered_protos.extend(routing_order);
    } else {
        for m in &existing_members {
            if let Some(pk) = ProtocolKind::from_http(&m.protocol) {
                let s = pk.as_str().to_string();
                if !ordered_protos.contains(&s) {
                    ordered_protos.push(s);
                }
            }
        }
        for p in routing_order {
            if !ordered_protos.contains(&p) {
                ordered_protos.push(p);
            }
        }
    }

    let members: Vec<RouteGroupMember> = ordered_protos
        .into_iter()
        .filter_map(|p| {
            let pk = ProtocolKind::from_http(&p)?;
            let prev = existing_members
                .iter()
                .find(|m| ProtocolKind::from_http(&m.protocol) == Some(pk));
            let (tts_model, stt_model, voice) = member_defaults_from_settings(&map, pk);
            Some(RouteGroupMember {
                protocol: pk.as_str().to_string(),
                tts_model,
                stt_model,
                voice,
                instructions: prev.map(|m| m.instructions.clone()).unwrap_or_default(),
                enabled: prev.map(|m| m.enabled).unwrap_or(true),
            })
        })
        .collect();

    let members_json = serde_json::to_string(&members)?;
    let now = now_unix();
    conn.execute(
        "INSERT INTO route_groups (slug, name, description, strategy, fallback_enabled, members_json, is_default, enabled, updated_at)
         VALUES ('default', ?1, ?2, ?3, ?4, ?5, 1, 1, ?6)
         ON CONFLICT(slug) DO UPDATE SET
           name = excluded.name,
           description = excluded.description,
           strategy = excluded.strategy,
           fallback_enabled = excluded.fallback_enabled,
           members_json = excluded.members_json,
           is_default = 1,
           enabled = 1,
           updated_at = excluded.updated_at",
        params![
            name,
            description,
            strategy,
            i64::from(fallback_enabled),
            members_json,
            now
        ],
    )?;
    Ok(())
}

fn ensure_default_route_group(conn: &mut Connection) -> anyhow::Result<()> {
    let tx = conn.transaction()?;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT is_default FROM route_groups WHERE slug = 'default' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match exists {
        None => {
            sync_default_route_group_from_settings_conn(&tx, true)?;
        }
        Some(0) => {
            tx.execute(
                "UPDATE route_groups SET is_default = 1, enabled = 1 WHERE slug = 'default'",
                [],
            )?;
        }
        Some(_) => {}
    }
    tx.commit()?;
    Ok(())
}

fn build_model_specs(
    presets: &[(&str, &'static str, &[&'static str], &str)],
    default_tts: &str,
    default_stt: &str,
) -> Vec<ProviderModelSpec> {
    let mut out: Vec<ProviderModelSpec> = presets
        .iter()
        .map(|(id, kind, caps, note)| {
            let is_default = if *kind == "tts" {
                id.eq_ignore_ascii_case(default_tts.trim())
            } else if *kind == "stt" {
                id.eq_ignore_ascii_case(default_stt.trim())
            } else {
                *id == crate::realtime::DEFAULT_REALTIME_MODEL
            };
            ProviderModelSpec {
                id: (*id).to_string(),
                kind,
                capabilities: caps.to_vec(),
                is_default,
                note: (*note).to_string(),
            }
        })
        .collect();

    if !default_tts.trim().is_empty() && !out.iter().any(|m| m.kind == "tts" && m.is_default) {
        out.push(ProviderModelSpec {
            id: default_tts.trim().to_string(),
            kind: "tts",
            capabilities: vec!["tts", "sse"],
            is_default: true,
            note: "当前默认 TTS 模型".to_string(),
        });
    }
    if !default_stt.trim().is_empty() && !out.iter().any(|m| m.kind == "stt" && m.is_default) {
        out.push(ProviderModelSpec {
            id: default_stt.trim().to_string(),
            kind: "stt",
            capabilities: vec!["stt"],
            is_default: true,
            note: "当前默认 STT 模型".to_string(),
        });
    }
    out
}

fn build_voice_specs(
    presets: &[(&str, &str, &'static str, &str)],
    default_voice: &str,
) -> Vec<ProviderVoiceSpec> {
    let mut out: Vec<ProviderVoiceSpec> = presets
        .iter()
        .map(|(id, label, gender, note)| ProviderVoiceSpec {
            id: (*id).to_string(),
            label: (*label).to_string(),
            gender,
            note: (*note).to_string(),
            is_default: id.eq_ignore_ascii_case(default_voice.trim()),
        })
        .collect();

    if !default_voice.trim().is_empty() && !out.iter().any(|v| v.is_default) {
        out.push(ProviderVoiceSpec {
            id: default_voice.trim().to_string(),
            label: default_voice.trim().to_string(),
            gender: "neutral",
            note: "当前默认音色".to_string(),
            is_default: true,
        });
    }
    out
}

fn gemini_voice_meta(id: &str) -> (&'static str, &'static str) {
    match id {
        "Aoede" => ("female", "柔和自然女声（默认）"),
        "Kore" => ("female", "清晰明快女声"),
        "Leda" => ("female", "温和叙事女声"),
        "Zephyr" => ("female", "轻盈清亮女声"),
        "Callirrhoe" => ("female", "温柔舒缓女声"),
        "Autonoe" => ("female", "稳重知性女声"),
        "Despina" => ("female", "亲切自然女声"),
        "Erinome" => ("female", "清澈细腻女声"),
        "Laomedeia" => ("female", "活力明朗女声"),
        "Achernar" => ("female", "沉稳优雅女声"),
        "Gacrux" => ("female", "端庄大气女声"),
        "Pulcherrima" => ("female", "明亮表现力女声"),
        "Achird" => ("female", "柔和陪伴女声"),
        "Zubenelgenubi" => ("female", "平实自然女声"),
        "Vindemiatrix" => ("female", "轻柔优雅女声"),
        "Sadachbia" => ("female", "活泼灵动女声"),
        "Sadaltager" => ("female", "知性播报女声"),
        "Sulafat" => ("female", "温暖抒情女声"),
        "Puck" => ("male", "活力青年男声"),
        "Charon" => ("male", "低沉叙事男声"),
        "Fenrir" => ("male", "浑厚有力男声"),
        "Orus" => ("male", "沉稳磁性男声"),
        "Enceladus" => ("male", "轻快明朗男声"),
        "Iapetus" => ("male", "清晰标准男声"),
        "Umbriel" => ("male", "温和舒缓男声"),
        "Algieba" => ("male", "稳重播报男声"),
        "Algenib" => ("male", "深沉质感男声"),
        "Rasalgethi" => ("male", "自然对话男声"),
        "Alnilam" => ("male", "坚定清晰男声"),
        "Schedar" => ("male", "平衡自然男声"),
        _ => ("neutral", "Gemini 官方预置音色"),
    }
}

fn openai_voice_meta(id: &str) -> (&'static str, &'static str) {
    match id {
        "alloy" => ("neutral", "均衡中性音色"),
        "ash" => ("male", "清晰沉稳男声"),
        "ballad" => ("male", "叙事抒情男声"),
        "cedar" => ("male", "自然稳重男声"),
        "coral" => ("female", "温暖自然女声（默认）"),
        "echo" => ("male", "温和清晰男声"),
        "fable" => ("neutral", "故事讲述音色"),
        "marin" => ("female", "明亮现代女声"),
        "nova" => ("female", "明快亲切女声"),
        "onyx" => ("male", "低沉磁性男声"),
        "sage" => ("female", "知性从容女声"),
        "shimmer" => ("female", "轻盈柔和女声"),
        "verse" => ("male", "富有表现力男声"),
        _ => ("neutral", "OpenAI 官方预置音色"),
    }
}

fn mimo_voice_meta(id: &str) -> (&'static str, &'static str) {
    match id {
        "mimo_default" => ("neutral", "MiMo 默认音色"),
        "冰糖" => ("female", "甜美清亮中文女声（默认）"),
        "茉莉" => ("female", "温柔细腻中文女声"),
        "苏打" => ("neutral", "轻快活力音色"),
        "白桦" => ("male", "沉稳清晰中文男声"),
        "Mia" => ("female", "自然英文女声"),
        "Chloe" => ("female", "知性英文女声"),
        "Milo" => ("male", "明朗英文男声"),
        "Dean" => ("male", "稳重英文男声"),
        _ => ("neutral", "Xiaomi MiMo 官方预置音色"),
    }
}

fn build_provider_summary_item(
    proto: ProtocolKind,
    cfg: &RuntimeConfig,
    all_channels: &[AdminChannelView],
    current_month: &str,
) -> ProviderSummaryItem {
    let proto_str = proto.as_str();
    let (label, short, api_base, tts_model, stt_model, default_voice) = match proto {
        ProtocolKind::DashScope => unreachable!("HTTP summary excludes realtime-only channels"),
        ProtocolKind::Gemini => (
            "Google Gemini",
            "GEM",
            cfg.gemini_api_base.clone(),
            cfg.gemini_tts_model.clone(),
            cfg.gemini_stt_model.clone(),
            cfg.gemini_default_voice.clone(),
        ),
        ProtocolKind::OpenAi => (
            "OpenAI",
            "OAI",
            cfg.openai_api_base.clone(),
            if crate::canonical::is_deprecated_openai_tts_model(&cfg.openai_tts_model) {
                String::new()
            } else {
                cfg.openai_tts_model.clone()
            },
            cfg.openai_stt_model.clone(),
            cfg.openai_default_voice.clone(),
        ),
        ProtocolKind::MiniMax => (
            "MiniMax",
            "MM",
            cfg.minimax_api_base.clone(),
            cfg.minimax_tts_model.clone(),
            cfg.minimax_stt_model.clone(),
            cfg.minimax_default_voice.clone(),
        ),
        ProtocolKind::XiaomiMimo => (
            "Xiaomi MiMo",
            "MIMO",
            cfg.xiaomi_mimo_api_base.clone(),
            cfg.xiaomi_mimo_tts_model.clone(),
            cfg.xiaomi_mimo_stt_model.clone(),
            cfg.xiaomi_mimo_default_voice.clone(),
        ),
    };

    let chs: Vec<&AdminChannelView> = all_channels
        .iter()
        .filter(|c| c.protocol == proto_str)
        .collect();
    let spent_usd = round_usd(chs.iter().map(|c| c.spent_usd).sum());
    let limit_usd = round_usd(chs.iter().filter(|c| c.enabled).map(|c| c.monthly_limit_usd).sum());
    let remaining_usd = round_usd(
        chs.iter()
            .filter(|c| c.enabled && c.monthly_limit_usd > 0.0)
            .map(|c| c.remaining_usd)
            .sum(),
    );
    let requests: u64 = chs.iter().map(|c| c.requests).sum();
    let active_channels = chs.iter().filter(|c| c.enabled && !c.exhausted).count();
    let total_channels = chs.len();

    let (models, voices) = match proto {
        ProtocolKind::DashScope => unreachable!("HTTP summary excludes realtime-only channels"),
        ProtocolKind::Gemini => {
            let model_presets: &[(&str, &'static str, &[&'static str], &str)] = &[
                ("gemini-3.8-flash-tts", "tts", &["tts", "sse"], "Gemini 3.8 Flash TTS（低延迟高性价比）"),
                ("gemini-3.8-flash-lite-tts", "tts", &["tts", "sse"], "Gemini 3.8 Flash-Lite TTS（极速轻量）"),
                ("gemini-2.5-flash-preview-tts", "tts", &["tts", "sse"], "Gemini 2.5 Flash Preview TTS"),
                ("gemini-2.5-pro-preview-tts", "tts", &["tts", "sse"], "Gemini 2.5 Pro Preview TTS（高表现力）"),
                ("gemini-3.8-flash", "stt", &["stt"], "Gemini 3.8 Flash 语音理解转写"),
                ("gemini-2.5-flash", "stt", &["stt"], "Gemini 2.5 Flash 语音理解转写"),
            ];
            let voice_rows: Vec<(&str, &str, &'static str, &str)> = crate::gemini::GEMINI_PREBUILT_VOICES
                .iter()
                .map(|&id| {
                    let (gender, note) = gemini_voice_meta(id);
                    (id, id, gender, note)
                })
                .collect();
            (
                build_model_specs(model_presets, &tts_model, &stt_model),
                build_voice_specs(&voice_rows, &default_voice),
            )
        }
        ProtocolKind::OpenAi => {
            let model_presets: &[(&str, &'static str, &[&'static str], &str)] = &[
                ("gpt-transcribe", "stt", &["stt"], "OpenAI 通用高精度语音转写"),
                ("gpt-4o-mini-transcribe", "stt", &["stt"], "OpenAI 轻量快速语音转写"),
                ("gpt-4o-transcribe", "stt", &["stt"], "OpenAI GPT-4o 旗舰语音转写"),
                ("gpt-realtime-2.1-mini", "realtime", &["realtime", "ws", "tts", "stt"], "OpenAI Realtime WebSocket 默认实时语音与转写模型"),
                ("gpt-realtime", "realtime", &["realtime", "ws", "tts", "stt"], "OpenAI Realtime 全双工实时语音模型"),
            ];
            let has_openai_tts_channel = all_channels.iter().any(|c| {
                c.protocol == "openai"
                    && c.enabled
                    && !c.exhausted
                    && capabilities_include(&c.capabilities, "tts")
            });
            let active_tts = if has_openai_tts_channel
                && !crate::canonical::is_deprecated_openai_tts_model(&tts_model)
            {
                tts_model.as_str()
            } else {
                ""
            };
            let voice_rows: Vec<(&str, &str, &'static str, &str)> = crate::openai_upstream::OPENAI_PREBUILT_VOICES
                .iter()
                .map(|&id| {
                    let (gender, note) = openai_voice_meta(id);
                    (id, id, gender, note)
                })
                .collect();
            (
                build_model_specs(model_presets, active_tts, &stt_model),
                build_voice_specs(&voice_rows, &default_voice),
            )
        }
        ProtocolKind::MiniMax => {
            let model_presets: &[(&str, &'static str, &[&'static str], &str)] = &[
                ("speech-2.8-turbo", "tts", &["tts", "sse"], "MiniMax Speech 2.8 Turbo（低延迟流式）"),
                ("speech-2.8-hd", "tts", &["tts", "sse"], "MiniMax Speech 2.8 HD（高保真音质）"),
                ("asr-1.0", "stt", &["stt"], "MiniMax ASR 1.0 语音识别"),
            ];
            let voice_presets: &[(&str, &str, &'static str, &str)] = &[
                ("female-shaonv", "少女音色", "female", "清甜自然少女声（默认）"),
                ("female-yujie", "御姐音色", "female", "成熟知性御姐声"),
                ("female-chengshu", "成熟女声", "female", "稳重端庄女声"),
                ("female-tianmei", "甜美女声", "female", "温柔甜美亲切女声"),
                ("male-qn-qingse", "青涩男声", "male", "清朗青年男声"),
                ("male-qn-jingying", "精英男声", "male", "干练磁性商务男声"),
                ("audiobook_female_1", "有声书女声", "female", "长文本叙事有声书女声"),
                ("audiobook_male_1", "有声书男声", "male", "长文本叙事有声书男声"),
            ];
            (
                build_model_specs(model_presets, &tts_model, &stt_model),
                build_voice_specs(voice_presets, &default_voice),
            )
        }
        ProtocolKind::XiaomiMimo => {
            let model_presets: &[(&str, &'static str, &[&'static str], &str)] = &[
                ("mimo-v2.5-tts", "tts", &["tts", "sse"], "小米 MiMo v2.5 TTS（支持 SSE 与语气指令）"),
                ("mimo-v2.5-tts-voicedesign", "tts", &["tts", "sse"], "小米 MiMo 自由音色设计模型"),
                ("mimo-v2.6-pro", "stt", &["stt"], "小米 MiMo v2.6 Pro 多模态语音理解"),
            ];
            let voice_rows: Vec<(&str, &str, &'static str, &str)> = crate::providers::xiaomi_mimo::MIMO_VOICES
                .iter()
                .map(|&id| {
                    let (gender, note) = mimo_voice_meta(id);
                    (id, id, gender, note)
                })
                .collect();
            (
                build_model_specs(model_presets, &tts_model, &stt_model),
                build_voice_specs(&voice_rows, &default_voice),
            )
        }
    };

    ProviderSummaryItem {
        protocol: proto_str.to_string(),
        label,
        short,
        api_base,
        tts_model,
        stt_model,
        default_voice,
        month: current_month.to_string(),
        spent_usd,
        limit_usd,
        remaining_usd,
        requests,
        active_channels,
        total_channels,
        models,
        voices,
    }
}

pub fn capabilities_include(raw: &str, capability: &str) -> bool {
    let needle = capability.trim().to_ascii_lowercase();
    raw.trim().is_empty()
        || raw
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(&needle))
}

fn normalize_capabilities(raw: &str, proto: ProtocolKind) -> String {
    if proto == ProtocolKind::DashScope {
        return proto.default_capabilities().into();
    }
    let mut caps = Vec::new();
    for seg in raw.split(',') {
        let c = seg.trim().to_ascii_lowercase();
        if matches!(c.as_str(), "tts" | "stt") && !caps.contains(&c) {
            caps.push(c);
        }
    }
    if caps.is_empty() {
        proto.default_capabilities().to_string()
    } else {
        caps.join(",")
    }
}

fn unique_channel_name(conn: &Connection, base: &str) -> String {
    let clean = base.trim();
    let candidate = if clean.is_empty() { "channel" } else { clean };
    let exists: i64 = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
            [candidate],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if exists == 0 {
        return candidate.to_string();
    }
    for n in 2..=999 {
        let next = format!("{candidate}-{n}");
        let clash: i64 = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM channels WHERE name = ?1)",
                [&next],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if clash == 0 {
            return next;
        }
    }
    format!("{candidate}-{}", now_unix())
}

fn map_channel_record_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelRecord> {
    let proto_str: String = r.get(2)?;
    let protocol = ProtocolKind::from_str_loose(&proto_str).unwrap_or(ProtocolKind::OpenAi);
    Ok(ChannelRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        protocol,
        api_key: r.get(3)?,
        api_base: r.get(4)?,
        tts_model: r.get(5)?,
        stt_model: r.get(6)?,
        default_voice: r.get(7)?,
        capabilities: r.get(8)?,
        monthly_limit_usd: r.get(9)?,
        priority: r.get(10)?,
        enabled: r.get::<_, i64>(11)? != 0,
        extra_json: r.get(12)?,
    })
}

fn channel_view_to_gemini(c: AdminChannelView) -> AdminKeyView {
    AdminKeyView {
        id: c.id,
        name: c.name,
        masked_key: c.masked_key,
        monthly_limit_usd: c.monthly_limit_usd,
        priority: c.priority,
        enabled: c.enabled,
        spent_usd: c.spent_usd,
        remaining_usd: c.remaining_usd,
        requests: c.requests,
        input_tokens: c.input_tokens,
        output_tokens: c.output_tokens,
        exhausted: c.exhausted,
        created_at: c.created_at,
        updated_at: c.updated_at,
    }
}

fn channel_view_to_openai(c: AdminChannelView) -> AdminOpenAiKeyView {
    AdminOpenAiKeyView {
        id: c.id,
        name: c.name,
        masked_key: c.masked_key,
        api_base: c.api_base,
        monthly_limit_usd: c.monthly_limit_usd,
        priority: c.priority,
        enabled: c.enabled,
        spent_usd: c.spent_usd,
        remaining_usd: c.remaining_usd,
        requests: c.requests,
        input_tokens: c.input_tokens,
        output_tokens: c.output_tokens,
        exhausted: c.exhausted,
        created_at: c.created_at,
        updated_at: c.updated_at,
    }
}

fn list_gateway_tokens_conn(
    conn: &Connection,
    today_day: &str,
    month_prefix: &str,
) -> Result<Vec<AdminGatewayTokenView>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT
            t.id, t.name, t.token, t.note, t.enabled, t.created_at, t.updated_at, t.last_used_at,
            COALESCE(SUM(CASE WHEN u.day = ?1 THEN u.requests ELSE 0 END), 0) AS today_reqs,
            COALESCE(SUM(CASE WHEN u.day = ?1 THEN u.input_tokens + u.output_tokens ELSE 0 END), 0) AS today_toks,
            COALESCE(SUM(CASE WHEN u.day = ?1 THEN u.spent_usd ELSE 0.0 END), 0.0) AS today_usd,
            COALESCE(SUM(CASE WHEN u.day LIKE ?2 THEN u.requests ELSE 0 END), 0) AS month_reqs,
            COALESCE(SUM(CASE WHEN u.day LIKE ?2 THEN u.input_tokens + u.output_tokens ELSE 0 END), 0) AS month_toks,
            COALESCE(SUM(CASE WHEN u.day LIKE ?2 THEN u.spent_usd ELSE 0.0 END), 0.0) AS month_usd,
            COALESCE(SUM(u.requests), 0) AS total_reqs,
            COALESCE(SUM(u.input_tokens + u.output_tokens), 0) AS total_toks,
            COALESCE(SUM(u.spent_usd), 0.0) AS total_usd
         FROM gateway_tokens t
         LEFT JOIN token_daily_usage u ON u.token_id = t.id
         GROUP BY t.id
         ORDER BY t.id ASC",
    )?;
    let rows = stmt.query_map(params![today_day, month_prefix], |r| {
        let raw_token: String = r.get(2)?;
        Ok(AdminGatewayTokenView {
            id: r.get(0)?,
            name: r.get(1)?,
            masked_token: mask_gateway_token(&raw_token),
            note: r.get(3)?,
            enabled: r.get::<_, i64>(4)? != 0,
            created_at: r.get(5)?,
            updated_at: r.get(6)?,
            last_used_at: r.get(7)?,
            today_requests: r.get::<_, i64>(8)?.max(0) as u64,
            today_tokens: r.get::<_, i64>(9)?.max(0) as u64,
            today_spent_usd: round_usd(r.get(10)?),
            month_requests: r.get::<_, i64>(11)?.max(0) as u64,
            month_tokens: r.get::<_, i64>(12)?.max(0) as u64,
            month_spent_usd: round_usd(r.get(13)?),
            total_requests: r.get::<_, i64>(14)?.max(0) as u64,
            total_tokens: r.get::<_, i64>(15)?.max(0) as u64,
            total_spent_usd: round_usd(r.get(16)?),
        })
    })?;
    Ok(rows.flatten().collect())
}

fn list_channels_conn(
    conn: &Connection,
    protocol: Option<ProtocolKind>,
    current_month: &str,
) -> anyhow::Result<Vec<AdminChannelView>> {
    let sql = match protocol {
        Some(_) => {
            "SELECT c.id, c.name, c.protocol, c.api_key, c.api_base, c.tts_model, c.stt_model,
                    c.default_voice, c.capabilities, c.monthly_limit_usd, c.priority, c.enabled,
                    c.extra_json, c.created_at, c.updated_at,
                    COALESCE(u.spent_usd, 0.0), COALESCE(u.requests, 0),
                    COALESCE(u.input_tokens, 0), COALESCE(u.output_tokens, 0),
                    COALESCE(u.exhausted, 0)
             FROM channels c
             LEFT JOIN channel_monthly_usage u
               ON u.channel_id = c.id AND u.month = ?1
             WHERE c.protocol = ?2
             ORDER BY c.priority ASC, c.id ASC"
        }
        None => {
            "SELECT c.id, c.name, c.protocol, c.api_key, c.api_base, c.tts_model, c.stt_model,
                    c.default_voice, c.capabilities, c.monthly_limit_usd, c.priority, c.enabled,
                    c.extra_json, c.created_at, c.updated_at,
                    COALESCE(u.spent_usd, 0.0), COALESCE(u.requests, 0),
                    COALESCE(u.input_tokens, 0), COALESCE(u.output_tokens, 0),
                    COALESCE(u.exhausted, 0)
             FROM channels c
             LEFT JOIN channel_monthly_usage u
               ON u.channel_id = c.id AND u.month = ?1
             ORDER BY c.priority ASC, c.id ASC"
        }
    };
    let mut stmt = conn.prepare(sql)?;
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<AdminChannelView> {
        let api_key: String = r.get(3)?;
        let limit: f64 = r.get(9)?;
        let spent: f64 = r.get(15)?;
        let exhausted_flag: bool = r.get::<_, i64>(19)? != 0;
        let exhausted = exhausted_flag || (limit > 0.0 && spent >= limit);
        let remaining = if limit > 0.0 {
            (limit - spent).max(0.0)
        } else {
            0.0
        };
        Ok(AdminChannelView {
            id: r.get(0)?,
            name: r.get(1)?,
            protocol: r.get(2)?,
            masked_key: mask_secret(&api_key),
            api_base: r.get(4)?,
            tts_model: r.get(5)?,
            stt_model: r.get(6)?,
            default_voice: r.get(7)?,
            capabilities: r.get(8)?,
            monthly_limit_usd: round_usd(limit),
            priority: r.get(10)?,
            enabled: r.get::<_, i64>(11)? != 0,
            extra_json: r.get(12)?,
            created_at: r.get(13)?,
            updated_at: r.get(14)?,
            spent_usd: round_usd(spent),
            remaining_usd: round_usd(remaining),
            requests: r.get::<_, i64>(16)?.max(0) as u64,
            input_tokens: r.get::<_, i64>(17)?.max(0) as u64,
            output_tokens: r.get::<_, i64>(18)?.max(0) as u64,
            exhausted,
        })
    };
    let rows = match protocol {
        Some(p) => stmt.query_map(params![current_month, p.as_str()], map_row)?,
        None => stmt.query_map([current_month], map_row)?,
    };
    Ok(rows.flatten().collect())
}

fn list_keys_with_usage_conn(
    conn: &Connection,
    current_month: &str,
) -> anyhow::Result<Vec<AdminKeyView>> {
    Ok(list_channels_conn(conn, Some(ProtocolKind::Gemini), current_month)?
        .into_iter()
        .map(channel_view_to_gemini)
        .collect())
}

fn list_openai_keys_with_usage_conn(
    conn: &Connection,
    current_month: &str,
) -> anyhow::Result<Vec<AdminOpenAiKeyView>> {
    Ok(list_channels_conn(conn, Some(ProtocolKind::OpenAi), current_month)?
        .into_iter()
        .map(channel_view_to_openai)
        .collect())
}

fn query_logs_conn(
    conn: &Connection,
    q: &LogQuery,
) -> anyhow::Result<(i64, Vec<RequestLogItem>)> {
    let mut clauses: Vec<String> = Vec::new();
    let mut bind_vals: Vec<rusqlite::types::Value> = Vec::new();

    if let Some(kind) = q.kind.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
        clauses.push("kind = ?".to_string());
        bind_vals.push(kind.to_string().into());
    }
    if let Some(prov) = q
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
    {
        if prov == "gemini" {
            clauses.push("provider LIKE 'gemini%'".to_string());
        } else if prov == "openai" {
            clauses.push("provider LIKE 'openai%'".to_string());
        } else if prov == "minimax" {
            clauses.push("provider LIKE 'minimax%'".to_string());
        } else if prov == "xiaomi_mimo" || prov == "mimo" {
            clauses.push("provider LIKE 'xiaomi_mimo%'".to_string());
        } else {
            clauses.push("provider = ?".to_string());
            bind_vals.push(prov.to_string().into());
        }
    }
    if let Some(st) = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
    {
        match st {
            "ok" => clauses.push("status_code < 400".to_string()),
            "fallback" => clauses.push("fallback_used = 1".to_string()),
            "429" => clauses.push("rate_limited = 1".to_string()),
            "error" => clauses.push("status_code >= 400".to_string()),
            _ => {}
        }
    }
    if let Some(search) = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        clauses.push(
            "(COALESCE(key_name, '') LIKE ? ESCAPE '\\'
              OR COALESCE(requested_model, '') LIKE ? ESCAPE '\\'
              OR COALESCE(resolved_model, '') LIKE ? ESCAPE '\\'
              OR COALESCE(voice, '') LIKE ? ESCAPE '\\'
              OR COALESCE(provider, '') LIKE ? ESCAPE '\\'
              OR COALESCE(error_msg, '') LIKE ? ESCAPE '\\')"
                .to_string(),
        );
        for _ in 0..6 {
            bind_vals.push(pattern.clone().into());
        }
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };

    let count_sql = format!("SELECT COUNT(*) FROM request_logs{where_sql}");
    let total: i64 = conn.query_row(
        &count_sql,
        rusqlite::params_from_iter(bind_vals.iter()),
        |r| r.get(0),
    )?;

    let limit = q.limit.clamp(1, 200) as i64;
    let offset = q.offset as i64;
    let mut query_binds = bind_vals;
    query_binds.push(limit.into());
    query_binds.push(offset.into());

    let select_sql = format!(
        "SELECT id, ts, kind, status_code, provider, key_name, requested_model, resolved_model,
                voice, format, latency_ms, input_tokens, output_tokens, cost_usd,
                fallback_used, rate_limited, error_msg, trace_json
         FROM request_logs{where_sql}
         ORDER BY ts DESC, id DESC
         LIMIT ? OFFSET ?"
    );

    let mut stmt = conn.prepare(&select_sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(query_binds.iter()), |r| {
        let trace_raw: Option<String> = r.get(17)?;
        let trace = trace_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_else(|| json!([]));
        Ok(RequestLogItem {
            id: r.get(0)?,
            ts: r.get(1)?,
            kind: r.get(2)?,
            status_code: r.get(3)?,
            provider: r.get(4)?,
            key_name: r.get(5)?,
            requested_model: r.get(6)?,
            resolved_model: r.get(7)?,
            voice: r.get(8)?,
            format: r.get(9)?,
            latency_ms: r.get(10)?,
            input_tokens: r.get(11)?,
            output_tokens: r.get(12)?,
            cost_usd: round_usd(r.get(13)?),
            fallback_used: r.get::<_, i64>(14)? != 0,
            rate_limited: r.get::<_, i64>(15)? != 0,
            error_msg: r.get(16)?,
            trace,
        })
    })?;

    Ok((total, rows.flatten().collect()))
}

fn bootstrap_once(conn: &mut Connection, seed: &EnvSeed) -> anyhow::Result<()> {
    let already_bootstrapped: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'bootstrapped_at'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if already_bootstrapped.is_some() {
        return Ok(());
    }

    let tx = conn.transaction()?;
    let now = now_unix();

    let defaults = [
        ("gemini_api_base", seed.gemini_api_base.as_str()),
        ("gemini_tts_model", seed.gemini_tts_model.as_str()),
        ("gemini_stt_model", seed.gemini_stt_model.as_str()),
        ("gemini_default_voice", seed.gemini_default_voice.as_str()),
        ("minimax_api_base", seed.minimax_api_base.as_str()),
        ("minimax_stt_model", seed.minimax_stt_model.as_str()),
        ("minimax_tts_model", seed.minimax_tts_model.as_str()),
        ("minimax_default_voice", seed.minimax_default_voice.as_str()),
        (
            "minimax_api_key",
            seed.minimax_api_key.as_deref().unwrap_or(""),
        ),
        ("fallback_enabled", "true"),
        ("max_request_logs", "2000"),
    ];
    for (k, v) in defaults {
        tx.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
            params![k, v],
        )?;
    }

    for (idx, key_cfg) in seed.gemini_keys.iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO gemini_keys (name, api_key, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)",
            params![
                key_cfg.name,
                key_cfg.api_key,
                key_cfg.monthly_limit_usd,
                idx as i64,
                now
            ],
        )?;
    }

    if let Some(quota_path) = seed.quota_file.as_deref() {
        if quota_path.exists() {
            match std::fs::read_to_string(quota_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<QuotaState>(&raw).ok())
            {
                Some(parsed) if !parsed.month.trim().is_empty() => {
                    let mut imported = 0usize;
                    for (key_name, usage) in &parsed.keys {
                        tx.execute(
                            "INSERT OR IGNORE INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![
                                parsed.month,
                                key_name,
                                usage.spent_usd,
                                usage.requests as i64,
                                usage.input_tokens as i64,
                                usage.output_tokens as i64,
                                i64::from(usage.exhausted_for_month),
                            ],
                        )?;
                        imported += 1;
                    }
                    tracing::info!(
                        path = %quota_path.display(),
                        month = %parsed.month,
                        entries = imported,
                        "migrated existing quota.json ledger into SQLite"
                    );
                }
                _ => {
                    tracing::warn!(
                        path = %quota_path.display(),
                        "quota.json exists but could not be parsed cleanly during bootstrap"
                    );
                }
            }
        }
    }

    tx.execute(
        "INSERT INTO meta (key, value) VALUES ('bootstrapped_at', ?1)",
        params![now.to_string()],
    )?;
    tx.commit()?;
    Ok(())
}

/// Additive upgrade & one-time OpenAI pool bootstrap safe for existing v0.5.0 databases.
fn ensure_openai_defaults_and_seed(conn: &mut Connection, seed: &EnvSeed) -> anyhow::Result<()> {
    let tx = conn.transaction()?;
    let now = now_unix();
    let normalized_order = parse_routing_order(&seed.routing_order).join(",");
    let defaults = [
        ("openai_api_base", seed.openai_api_base.as_str()),
        ("openai_tts_model", seed.openai_tts_model.as_str()),
        ("openai_stt_model", seed.openai_stt_model.as_str()),
        ("openai_default_voice", seed.openai_default_voice.as_str()),
        ("routing_order", normalized_order.as_str()),
    ];
    for (k, v) in defaults {
        tx.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
            params![k, v],
        )?;
    }

    let openai_bootstrapped: Option<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key = 'openai_bootstrapped_at'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if openai_bootstrapped.is_none() {
        for (idx, key_cfg) in seed.openai_keys.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO openai_keys (name, api_key, api_base, monthly_limit_usd, priority, enabled, created_at, updated_at)
                 VALUES (?1, ?2, '', ?3, ?4, 1, ?5, ?5)",
                params![
                    key_cfg.name,
                    key_cfg.api_key,
                    key_cfg.monthly_limit_usd,
                    idx as i64,
                    now
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('openai_bootstrapped_at', ?1)",
            params![now.to_string()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Lossless v0.6.0 -> v1.0.0 migration: copy existing Gemini/OpenAI/MiniMax config & monthly ledgers
/// into unified `channels` + `channel_monthly_usage` once, plus seed Xiaomi MiMo env defaults/keys.
fn migrate_legacy_pools_to_channels(conn: &mut Connection, seed: &EnvSeed) -> anyhow::Result<()> {
    let tx = conn.transaction()?;
    let now = now_unix();

    let mimo_defaults = [
        ("xiaomi_mimo_api_base", seed.xiaomi_mimo_api_base.as_str()),
        ("xiaomi_mimo_tts_model", seed.xiaomi_mimo_tts_model.as_str()),
        ("xiaomi_mimo_stt_model", seed.xiaomi_mimo_stt_model.as_str()),
        (
            "xiaomi_mimo_default_voice",
            seed.xiaomi_mimo_default_voice.as_str(),
        ),
        (
            "gateway_public_url",
            seed.gateway_public_url.trim_end_matches('/'),
        ),
    ];
    for (k, v) in mimo_defaults {
        tx.execute(
            "INSERT OR IGNORE INTO settings (key, value) VALUES (?1, ?2)",
            params![k, v],
        )?;
    }

    let migrated: Option<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key = 'channels_migrated_v1'",
            [],
            |r| r.get(0),
        )
        .optional()?;

    if migrated.is_none() {
        // Also ensure existing 3-provider routing_order appends xiaomi_mimo automatically.
        let existing_order: Option<String> = tx
            .query_row(
                "SELECT value FROM settings WHERE key = 'routing_order'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw_order) = existing_order {
            let upgraded = parse_routing_order(&raw_order).join(",");
            tx.execute(
                "UPDATE settings SET value = ?1 WHERE key = 'routing_order'",
                params![upgraded],
            )?;
        }

        let mut next_prio: i64 = tx
            .query_row("SELECT COALESCE(MAX(priority) + 1, 0) FROM channels", [], |r| r.get(0))
            .unwrap_or(0);

        // 1. Copy Gemini keys & monthly usage rows losslessly
        let gem_rows: Vec<(String, String, f64, i64, i64, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT name, api_key, monthly_limit_usd, enabled, created_at, updated_at
                 FROM gemini_keys ORDER BY priority ASC, id ASC",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            mapped.flatten().collect()
        };
        for (name, api_key, limit, enabled, created_at, updated_at) in gem_rows {
            let cname = unique_channel_name(&tx, &name);
            tx.execute(
                "INSERT INTO channels (
                    name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                    capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
                 ) VALUES (?1, 'gemini', ?2, '', '', '', '', 'tts,stt', ?3, ?4, ?5, '{}', ?6, ?7)",
                params![cname, api_key, limit, next_prio, enabled, created_at, updated_at],
            )?;
            let ch_id = tx.last_insert_rowid();
            next_prio += 1;

            let usage_rows: Vec<(String, f64, i64, i64, i64, i64)> = {
                let mut ustmt = tx.prepare(
                    "SELECT month, spent_usd, requests, input_tokens, output_tokens, exhausted
                     FROM monthly_usage WHERE key_name = ?1",
                )?;
                let mapped = ustmt.query_map([&name], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })?;
                mapped.flatten().collect()
            };
            for (month, spent, reqs, in_tok, out_tok, exhausted) in usage_rows {
                tx.execute(
                    "INSERT OR IGNORE INTO channel_monthly_usage (
                        month, channel_id, spent_usd, requests, input_tokens, output_tokens, exhausted
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![month, ch_id, spent, reqs, in_tok, out_tok, exhausted],
                )?;
            }
        }

        // 2. Copy OpenAI keys & monthly usage rows losslessly
        let oai_rows: Vec<(String, String, String, f64, i64, i64, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT name, api_key, api_base, monthly_limit_usd, enabled, created_at, updated_at
                 FROM openai_keys ORDER BY priority ASC, id ASC",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
            mapped.flatten().collect()
        };
        for (name, api_key, api_base, limit, enabled, created_at, updated_at) in oai_rows {
            let cname = unique_channel_name(&tx, &name);
            tx.execute(
                "INSERT INTO channels (
                    name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                    capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
                 ) VALUES (?1, 'openai', ?2, ?3, '', '', '', 'stt', ?4, ?5, ?6, '{}', ?7, ?8)",
                params![cname, api_key, api_base, limit, next_prio, enabled, created_at, updated_at],
            )?;
            let ch_id = tx.last_insert_rowid();
            next_prio += 1;

            let usage_rows: Vec<(String, f64, i64, i64, i64, i64)> = {
                let mut ustmt = tx.prepare(
                    "SELECT month, spent_usd, requests, input_tokens, output_tokens, exhausted
                     FROM openai_monthly_usage WHERE key_name = ?1",
                )?;
                let mapped = ustmt.query_map([&name], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })?;
                mapped.flatten().collect()
            };
            for (month, spent, reqs, in_tok, out_tok, exhausted) in usage_rows {
                tx.execute(
                    "INSERT OR IGNORE INTO channel_monthly_usage (
                        month, channel_id, spent_usd, requests, input_tokens, output_tokens, exhausted
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![month, ch_id, spent, reqs, in_tok, out_tok, exhausted],
                )?;
            }
        }

        // 3. Copy MiniMax settings key into unified channels if configured
        let mm_key: String = tx
            .query_row(
                "SELECT value FROM settings WHERE key = 'minimax_api_key'",
                [],
                |r| r.get(0),
            )
            .unwrap_or_default();
        if !mm_key.trim().is_empty() {
            let mm_name = unique_channel_name(&tx, "minimax-default");
            tx.execute(
                "INSERT INTO channels (
                    name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                    capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
                 ) VALUES (?1, 'minimax', ?2, '', '', '', '', 'tts,stt', 0.0, ?3, 1, '{}', ?4, ?4)",
                params![mm_name, mm_key.trim(), next_prio, now],
            )?;
        }

        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('channels_migrated_v1', ?1)",
            params![now.to_string()],
        )?;
    }

    // 4. One-time seed for Xiaomi MiMo env keys
    let mimo_bootstrapped: Option<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key = 'xiaomi_mimo_bootstrapped_at'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if mimo_bootstrapped.is_none() {
        let base_prio: i64 = tx
            .query_row("SELECT COALESCE(MAX(priority) + 1, 0) FROM channels", [], |r| r.get(0))
            .unwrap_or(0);
        for (offset, key_cfg) in seed.xiaomi_mimo_keys.iter().enumerate() {
            let cname = unique_channel_name(&tx, &key_cfg.name);
            let prio = base_prio + offset as i64;
            tx.execute(
                "INSERT INTO channels (
                    name, protocol, api_key, api_base, tts_model, stt_model, default_voice,
                    capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at
                 ) VALUES (?1, 'xiaomi_mimo', ?2, '', '', '', '', 'tts,stt', ?3, ?4, 1, '{}', ?5, ?5)",
                params![cname, key_cfg.api_key, key_cfg.monthly_limit_usd, prio, now],
            )?;
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('xiaomi_mimo_bootstrapped_at', ?1)",
            params![now.to_string()],
        )?;
    }

    tx.commit()?;
    Ok(())
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS gemini_keys (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE NOT NULL,
    api_key TEXT NOT NULL,
    monthly_limit_usd REAL NOT NULL,
    priority INTEGER NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS monthly_usage (
    month TEXT NOT NULL,
    key_name TEXT NOT NULL,
    spent_usd REAL NOT NULL DEFAULT 0.0,
    requests INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    exhausted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (month, key_name)
);

CREATE TABLE IF NOT EXISTS daily_usage (
    day TEXT NOT NULL,
    provider TEXT NOT NULL,
    spent_usd REAL NOT NULL DEFAULT 0.0,
    requests INTEGER NOT NULL DEFAULT 0,
    errors INTEGER NOT NULL DEFAULT 0,
    rate_limits INTEGER NOT NULL DEFAULT 0,
    fallbacks INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, provider)
);

CREATE TABLE IF NOT EXISTS request_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    kind TEXT NOT NULL,
    status_code INTEGER NOT NULL,
    provider TEXT NOT NULL,
    key_name TEXT,
    requested_model TEXT,
    resolved_model TEXT,
    voice TEXT,
    format TEXT,
    latency_ms INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL NOT NULL DEFAULT 0.0,
    fallback_used INTEGER NOT NULL DEFAULT 0,
    rate_limited INTEGER NOT NULL DEFAULT 0,
    error_msg TEXT,
    trace_json TEXT
);

CREATE INDEX IF NOT EXISTS idx_request_logs_ts ON request_logs(ts DESC);

CREATE TABLE IF NOT EXISTS admin_sessions (
    token_hash TEXT PRIMARY KEY,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS openai_keys (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE NOT NULL,
    api_key TEXT NOT NULL,
    api_base TEXT NOT NULL DEFAULT '',
    monthly_limit_usd REAL NOT NULL,
    priority INTEGER NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS openai_monthly_usage (
    month TEXT NOT NULL,
    key_name TEXT NOT NULL,
    spent_usd REAL NOT NULL DEFAULT 0.0,
    requests INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    exhausted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (month, key_name)
);

CREATE TABLE IF NOT EXISTS channels (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE NOT NULL,
    protocol TEXT NOT NULL,
    api_key TEXT NOT NULL,
    api_base TEXT NOT NULL DEFAULT '',
    tts_model TEXT NOT NULL DEFAULT '',
    stt_model TEXT NOT NULL DEFAULT '',
    default_voice TEXT NOT NULL DEFAULT '',
    capabilities TEXT NOT NULL DEFAULT 'tts,stt',
    monthly_limit_usd REAL NOT NULL DEFAULT 0.0,
    priority INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    extra_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_channels_proto_prio ON channels(protocol, priority ASC, id ASC);

CREATE TABLE IF NOT EXISTS channel_monthly_usage (
    month TEXT NOT NULL,
    channel_id INTEGER NOT NULL,
    spent_usd REAL NOT NULL DEFAULT 0.0,
    requests INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    exhausted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (month, channel_id),
    FOREIGN KEY (channel_id) REFERENCES channels(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS model_aliases (
    alias TEXT PRIMARY KEY,
    target_protocol TEXT NOT NULL,
    target_model TEXT NOT NULL,
    target_voice TEXT NOT NULL DEFAULT '',
    enabled INTEGER NOT NULL DEFAULT 1,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS gateway_tokens (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    token TEXT NOT NULL UNIQUE,
    note TEXT NOT NULL DEFAULT '',
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS token_daily_usage (
    day TEXT NOT NULL,
    token_id INTEGER NOT NULL,
    requests INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    spent_usd REAL NOT NULL DEFAULT 0.0,
    PRIMARY KEY (day, token_id),
    FOREIGN KEY (token_id) REFERENCES gateway_tokens(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS route_groups (
    slug TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    strategy TEXT NOT NULL DEFAULT 'priority',
    fallback_enabled INTEGER NOT NULL DEFAULT 1,
    members_json TEXT NOT NULL DEFAULT '[]',
    is_default INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    updated_at INTEGER NOT NULL
);
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::KeyUsage;

    fn sample_seed(quota_file: Option<PathBuf>) -> EnvSeed {
        EnvSeed {
            gemini_keys: vec![
                GeminiKeyConfig {
                    name: "ultra".into(),
                    api_key: "AIzaSyUltraSecretKey1234".into(),
                    monthly_limit_usd: 38.0,
                },
                GeminiKeyConfig {
                    name: "pro".into(),
                    api_key: "AIzaSyProSecretKey5678".into(),
                    monthly_limit_usd: 9.5,
                },
            ],
            gemini_api_base: "https://generativelanguage.googleapis.com".into(),
            gemini_tts_model: "gemini-3.8-flash-tts".into(),
            gemini_stt_model: "gemini-3.8-flash".into(),
            gemini_default_voice: "Aoede".into(),
            openai_keys: Vec::new(),
            openai_api_base: "https://api.openai.com/v1".into(),
            openai_tts_model: String::new(),
            openai_stt_model: "gpt-4o-mini-transcribe".into(),
            openai_default_voice: "coral".into(),
            xiaomi_mimo_keys: Vec::new(),
            xiaomi_mimo_api_base: "https://api.xiaomimimo.com/v1".into(),
            xiaomi_mimo_tts_model: "mimo-v2.5-tts".into(),
            xiaomi_mimo_stt_model: "mimo-v2.6-pro".into(),
            xiaomi_mimo_default_voice: "冰糖".into(),
            routing_order: "gemini,minimax,openai,xiaomi_mimo".into(),
            minimax_api_key: Some("mm-secret-9999".into()),
            minimax_api_base: "https://api.minimaxi.com".into(),
            minimax_stt_model: "asr-1.0".into(),
            minimax_tts_model: "speech-2.8-turbo".into(),
            minimax_default_voice: "female-shaonv".into(),
            gateway_public_url: String::new(),
            quota_file,
        }
    }

    #[test]
    fn bootstrap_imports_quota_json_once_and_preserves_file() {
        let dir = std::env::temp_dir().join(format!("vg-store-boot-{}", now_unix()));
        std::fs::create_dir_all(&dir).unwrap();
        let quota_path = dir.join("quota.json");
        let db_path = dir.join("gateway.db");

        let (_, current_month) = utc_year_month(SystemTime::now());
        let state = QuotaState {
            month: current_month.clone(),
            keys: BTreeMap::from([(
                "ultra".to_string(),
                KeyUsage {
                    spent_usd: 4.25,
                    requests: 12,
                    input_tokens: 1000,
                    output_tokens: 5000,
                    exhausted_for_month: false,
                },
            )]),
        };
        std::fs::write(&quota_path, serde_json::to_string_pretty(&state).unwrap()).unwrap();

        let store =
            Store::open_and_bootstrap(&db_path, sample_seed(Some(quota_path.clone()))).unwrap();
        let snap = store.quota_snapshot();
        assert_eq!(snap["month"], current_month);
        assert_eq!(snap["keys"][0]["name"], "ultra");
        assert_eq!(snap["keys"][0]["spent_usd"], 4.25);
        assert_eq!(snap["keys"][0]["requests"], 12);
        assert!(quota_path.exists());

        // Re-opening with modified env must NOT overwrite SQLite values (idempotent bootstrap).
        let mut changed_seed = sample_seed(Some(quota_path.clone()));
        changed_seed.gemini_keys = vec![];
        changed_seed.gemini_tts_model = "should-not-overwrite".into();
        let store2 = Store::open_and_bootstrap(&db_path, changed_seed).unwrap();
        assert_eq!(store2.runtime_config().gemini_tts_model, "gemini-3.8-flash-tts");
        assert_eq!(store2.list_keys_with_usage().len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crud_reorder_and_masking_never_leak_secrets() {
        let store = Store::open_in_memory(sample_seed(None)).unwrap();
        let list = store.list_keys_with_usage();
        assert_eq!(list[0].masked_key, "••••1234");
        assert_eq!(list[1].masked_key, "••••5678");

        let added = store
            .create_key("backup", "AIzaSyBackup9876", 15.0, true)
            .unwrap();
        assert_eq!(added.masked_key, "••••9876");

        let reordered = store
            .reorder_keys(&[added.id, list[1].id, list[0].id])
            .unwrap();
        assert_eq!(reordered[0].name, "backup");
        assert_eq!(reordered[1].name, "pro");
        assert_eq!(reordered[2].name, "ultra");

        // Disable backup -> skipped in eligible_gemini_keys
        store
            .update_key(added.id, None, None, None, Some(false))
            .unwrap();
        let (_, ym) = utc_year_month(SystemTime::now());
        let eligible = store.eligible_gemini_keys(0.01, &ym);
        assert_eq!(
            eligible.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(),
            vec!["pro", "ultra"]
        );

        let serialized = serde_json::to_string(&store.list_keys_with_usage()).unwrap()
            + &serde_json::to_string(&store.get_settings_masked()).unwrap();
        assert!(!serialized.contains("AIzaSyUltraSecretKey1234"));
        assert!(!serialized.contains("AIzaSyProSecretKey5678"));
        assert!(!serialized.contains("AIzaSyBackup9876"));
        assert!(!serialized.contains("mm-secret-9999"));
    }

    #[test]
    fn request_log_pruning_keeps_cap() {
        let store = Store::open_in_memory(sample_seed(None)).unwrap();
        store
            .update_settings(SettingsPatch {
                max_request_logs: Some(100),
                ..Default::default()
            })
            .unwrap();

        for i in 0..115 {
            store.record_request(NewRequestLog {
                kind: "tts".into(),
                status_code: 200,
                provider: "gemini:ultra".into(),
                key_name: Some("ultra".into()),
                requested_model: Some("tts-1".into()),
                resolved_model: Some("gemini-3.8-flash-tts".into()),
                voice: Some("Aoede".into()),
                format: Some("mp3".into()),
                latency_ms: 100 + i,
                input_tokens: 10,
                output_tokens: 20,
                cost_usd: 0.001,
                fallback_used: false,
                rate_limited: false,
                error_msg: None,
                trace_json: Some("[]".into()),
            });
        }

        let (total, items) = store
            .query_logs(&LogQuery {
                limit: 50,
                offset: 0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(total, 100);
        assert_eq!(items.len(), 50);
    }

    #[test]
    fn openai_pool_migration_and_routing_order_upgrade() {
        let dir = std::env::temp_dir().join(format!("vg-openai-upg-{}", now_unix()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("gateway.db");

        // Simulate existing v0.5.0 DB that has bootstrapped_at and Gemini spend
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        let (_, ym) = utc_year_month(SystemTime::now());
        conn.execute(
            "INSERT INTO gemini_keys (name, api_key, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES ('ultra', 'AIzaUltraSecret', 38.0, 0, 1, 100, 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, 'ultra', 5.5, 42, 1000, 2000, 0)",
            [&ym],
        )
        .unwrap();
        conn.execute("INSERT INTO meta (key, value) VALUES ('bootstrapped_at', '100')", [])
            .unwrap();
        drop(conn);

        let mut seed = sample_seed(None);
        seed.openai_keys = vec![GeminiKeyConfig {
            name: "primary".into(),
            api_key: "sk-proj-OpenAiSecret9999".into(),
            monthly_limit_usd: 25.0,
        }];
        let store = Store::open_and_bootstrap(&db_path, seed).unwrap();

        // Preserved Gemini spend untouched
        let snap = store.quota_snapshot();
        assert_eq!(snap["keys"][0]["spent_usd"], 5.5);
        assert_eq!(snap["openai_keys"][0]["name"], "primary");
        assert_eq!(snap["openai_keys"][0]["limit_usd"], 25.0);

        // OpenAI CRUD + reorder + secret masking
        let k2 = store
            .create_openai_key("relay", "sk-relay-Secret1111", "http://192.168.2.27:3425/v1", 10.0, true)
            .unwrap();
        assert_eq!(k2.masked_key, "••••1111");
        let list = store.list_openai_keys_with_usage();
        assert_eq!(list.len(), 2);
        store.reorder_openai_keys(&[k2.id, list[0].id]).unwrap();
        let eligible = store.eligible_openai_keys(0.01, &ym);
        assert_eq!(eligible[0].name, "relay");
        assert_eq!(eligible[1].name, "primary");

        // Routing order update & validation
        let updated = store
            .update_settings(SettingsPatch {
                routing_order: Some(vec!["openai".into(), "gemini".into(), "minimax".into()]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            updated.routing_order,
            vec!["openai", "gemini", "minimax", "xiaomi_mimo"]
        );
        assert!(store
            .update_settings(SettingsPatch {
                routing_order: Some(vec!["invalid".into()]),
                ..Default::default()
            })
            .is_err());

        let dumped = serde_json::to_string(&store.list_openai_keys_with_usage()).unwrap();
        assert!(!dumped.contains("sk-proj-OpenAiSecret9999"));
        assert!(!dumped.contains("sk-relay-Secret1111"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v060_to_v100_lossless_channel_migration_and_aliases() {
        let dir = std::env::temp_dir().join(format!("vg-v100-mig-{}", now_unix()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("gateway.db");

        // Construct an existing v0.6.0 database with Gemini + OpenAI + MiniMax + 3-provider order
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        let (_, ym) = utc_year_month(SystemTime::now());
        conn.execute(
            "INSERT INTO settings (key, value) VALUES
             ('routing_order', 'gemini,minimax,openai'),
             ('minimax_api_key', 'mm-prod-secret')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gemini_keys (name, api_key, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES ('ultra', 'AIzaUltra', 38.0, 0, 1, 100, 100),
                    ('pro', 'AIzaPro', 9.5, 1, 1, 100, 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, 'ultra', 0.301829, 158, 12532, 33162, 0),
                    (?1, 'pro', 0.042564, 21, 1028, 4665, 0)",
            [&ym],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO openai_keys (name, api_key, api_base, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES ('newapi', 'sk-oai-1', 'https://relay.example.com/v1', 15.0, 0, 1, 100, 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO openai_monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, 'newapi', 1.25, 9, 500, 100, 0)",
            [&ym],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('bootstrapped_at', '100'), ('openai_bootstrapped_at', '100')",
            [],
        )
        .unwrap();
        drop(conn);

        let mut seed = sample_seed(None);
        seed.xiaomi_mimo_keys = vec![GeminiKeyConfig {
            name: "mimo-1".into(),
            api_key: "mimo-secret-7777".into(),
            monthly_limit_usd: 12.0,
        }];

        let store = Store::open_and_bootstrap(&db_path, seed).unwrap();
        let cfg = store.runtime_config();
        assert_eq!(
            cfg.routing_order,
            vec!["gemini", "minimax", "openai", "xiaomi_mimo"]
        );

        let channels = store.list_channels_with_usage();
        assert_eq!(channels.len(), 5);
        let ultra = channels.iter().find(|c| c.name == "ultra").unwrap();
        assert_eq!(ultra.protocol, "gemini");
        assert!((ultra.spent_usd - 0.301829).abs() < 1e-6);
        assert_eq!(ultra.requests, 158);
        let newapi = channels.iter().find(|c| c.name == "newapi").unwrap();
        assert_eq!(newapi.protocol, "openai");
        assert_eq!(newapi.api_base, "https://relay.example.com/v1");
        assert!((newapi.spent_usd - 1.25).abs() < 1e-6);
        assert!(channels.iter().any(|c| c.protocol == "minimax"));
        let mimo = channels.iter().find(|c| c.name == "mimo-1").unwrap();
        assert_eq!(mimo.protocol, "xiaomi_mimo");
        assert_eq!(mimo.masked_key, "••••7777");

        // Model alias upsert + resolve + delete
        store
            .upsert_model_alias("custom-voice", "xiaomi_mimo", "mimo-v2.5-tts", Some("茉莉"), true)
            .unwrap();
        let resolved = store.resolve_model_alias(Some("CUSTOM-VOICE")).unwrap();
        assert_eq!(resolved.target_protocol, "xiaomi_mimo");
        assert_eq!(resolved.target_model, "mimo-v2.5-tts");
        assert_eq!(resolved.target_voice, "茉莉");
        store.delete_model_alias("custom-voice").unwrap();
        assert!(store.resolve_model_alias(Some("custom-voice")).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gateway_tokens_crud_auth_and_daily_usage_ledger() {
        let store = Store::open_in_memory(sample_seed(None)).unwrap();
        assert!(!store.has_any_gateway_tokens());

        let (tok_view, secret1) = store.create_gateway_token("OpenClaw", "voice bridge").unwrap();
        assert!(secret1.starts_with("sk-vg-"));
        assert!(tok_view.masked_token.starts_with("sk-vg-••••"));
        assert!(!tok_view.masked_token.contains(&secret1[..14]));
        assert!(store.has_any_gateway_tokens());

        // Duplicate name rejected
        let dup = store.create_gateway_token("openclaw", "dup");
        assert!(matches!(dup, Err(StoreError::Conflict(_))));

        // Authenticate + reveal + record usage
        assert_eq!(
            store.authenticate_gateway_token(&secret1),
            Some((tok_view.id, "OpenClaw".to_string()))
        );
        assert_eq!(store.reveal_gateway_token(tok_view.id).unwrap(), secret1);
        store.record_token_usage(tok_view.id, 120, 45, 0.0025);

        let listed = store.list_gateway_tokens().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].today_requests, 1);
        assert_eq!(listed[0].today_tokens, 165);
        assert!((listed[0].today_spent_usd - 0.0025).abs() < 1e-6);
        assert_eq!(listed[0].month_requests, 1);
        assert_eq!(listed[0].total_requests, 1);

        // Rotate changes secret while keeping ledger
        let (rot_view, secret2) = store.rotate_gateway_token(tok_view.id).unwrap();
        assert_ne!(secret1, secret2);
        assert!(store.authenticate_gateway_token(&secret1).is_none());
        assert_eq!(
            store.authenticate_gateway_token(&secret2),
            Some((rot_view.id, "OpenClaw".to_string()))
        );
        assert_eq!(rot_view.total_requests, 1);

        // Disable revokes auth cleanly
        store
            .update_gateway_token(tok_view.id, None, Some("paused".into()), Some(false))
            .unwrap();
        assert!(!store.has_any_gateway_tokens());
        assert!(store.authenticate_gateway_token(&secret2).is_none());

        store.delete_gateway_token(tok_view.id).unwrap();
        assert!(store.list_gateway_tokens().unwrap().is_empty());
    }

    #[test]
    fn route_groups_bidirectional_sync_resolution_and_quota_ranking() {
        let store = Store::open_in_memory(sample_seed(None)).unwrap();

        // 1. Built-in default route group is auto-created from settings
        let groups = store.list_route_groups();
        assert_eq!(groups.len(), 1);
        let def = &groups[0];
        assert_eq!(def.slug, "default");
        assert_eq!(def.name, "默认路由组");
        assert!(def.is_default);
        assert!(def.enabled);
        assert_eq!(def.strategy, "priority");
        assert!(def.fallback_enabled);
        assert_eq!(
            def.members.iter().map(|m| m.protocol.as_str()).collect::<Vec<_>>(),
            vec!["gemini", "minimax", "openai", "xiaomi_mimo"]
        );

        // 2. Updating default route group syncs order, fallback_enabled, and protocol defaults -> settings
        let updated_def = store
            .upsert_route_group(RouteGroupInput {
                slug: "default".into(),
                name: "默认路由组".into(),
                description: "synced".into(),
                strategy: "quota_first".into(),
                fallback_enabled: false,
                members: vec![
                    RouteGroupMember {
                        protocol: "openai".into(),
                        tts_model: "relay-tts-hd".into(),
                        stt_model: "gpt-4o-transcribe".into(),
                        voice: "nova".into(),
                        instructions: "warm".into(),
                        enabled: true,
                    },
                    RouteGroupMember {
                        protocol: "gemini".into(),
                        tts_model: "gemini-2.5-pro-preview-tts".into(),
                        stt_model: "".into(),
                        voice: "Kore".into(),
                        instructions: "".into(),
                        enabled: true,
                    },
                ],
                enabled: false, // forced true for default
            })
            .unwrap();
        assert!(updated_def.is_default);
        assert!(updated_def.enabled);
        assert!(!updated_def.fallback_enabled);
        assert_eq!(updated_def.members.len(), 4);

        let cfg = store.runtime_config();
        assert_eq!(
            cfg.routing_order,
            vec!["openai", "gemini", "minimax", "xiaomi_mimo"]
        );
        assert!(!cfg.fallback_enabled);
        assert_eq!(cfg.openai_tts_model, "relay-tts-hd");
        assert_eq!(cfg.openai_stt_model, "gpt-4o-transcribe");
        assert_eq!(cfg.openai_default_voice, "nova");
        assert_eq!(cfg.gemini_tts_model, "gemini-2.5-pro-preview-tts");
        assert_eq!(cfg.gemini_default_voice, "Kore");

        // 3. Updating settings syncs back -> default route group while preserving strategy & instructions
        store
            .update_settings(SettingsPatch {
                routing_order: Some(vec![
                    "minimax".into(),
                    "openai".into(),
                    "gemini".into(),
                    "xiaomi_mimo".into(),
                ]),
                fallback_enabled: Some(true),
                minimax_tts_model: Some("speech-2.8-hd".into()),
                minimax_default_voice: Some("female-yujie".into()),
                ..Default::default()
            })
            .unwrap();
        let def_after = store.resolve_route_group(Some("default")).unwrap();
        assert_eq!(def_after.strategy, "quota_first");
        assert!(def_after.fallback_enabled);
        assert_eq!(
            def_after
                .members
                .iter()
                .map(|m| m.protocol.as_str())
                .collect::<Vec<_>>(),
            vec!["minimax", "openai", "gemini", "xiaomi_mimo"]
        );
        assert_eq!(def_after.members[0].tts_model, "speech-2.8-hd");
        assert_eq!(def_after.members[0].voice, "female-yujie");
        assert_eq!(def_after.members[1].instructions, "warm");

        // 4. Cannot delete built-in default route group
        let del_def = store.delete_route_group("default");
        assert!(matches!(del_def, Err(StoreError::Validation(_))));

        // 5. Custom route group resolution (case-insensitive & optional group/ prefix)
        store
            .upsert_route_group(RouteGroupInput {
                slug: "podcast-hd".into(),
                name: "播客高保真".into(),
                description: "".into(),
                strategy: "priority".into(),
                fallback_enabled: true,
                members: vec![RouteGroupMember {
                    protocol: "openai".into(),
                    tts_model: "relay-tts-v1".into(),
                    stt_model: "gpt-4o-transcribe".into(),
                    voice: "sage".into(),
                    instructions: "calm host".into(),
                    enabled: true,
                }],
                enabled: true,
            })
            .unwrap();
        assert_eq!(
            store.resolve_route_group(Some("PODCAST-HD")).unwrap().slug,
            "podcast-hd"
        );
        assert_eq!(
            store
                .resolve_route_group(Some("group/podcast-hd"))
                .unwrap()
                .slug,
            "podcast-hd"
        );
        assert!(store.resolve_route_group(Some("tts-1")).is_none());
        assert!(store.resolve_route_group(None).is_none());

        // Group created with group/ prefix also resolves without prefix
        store
            .upsert_route_group(RouteGroupInput {
                slug: "group/prefixed-slug".into(),
                name: "带前缀组".into(),
                description: "".into(),
                strategy: "priority".into(),
                fallback_enabled: true,
                members: vec![RouteGroupMember {
                    protocol: "gemini".into(),
                    tts_model: "".into(),
                    stt_model: "".into(),
                    voice: "".into(),
                    instructions: "".into(),
                    enabled: true,
                }],
                enabled: true,
            })
            .unwrap();
        assert_eq!(
            store
                .resolve_route_group(Some("prefixed-slug"))
                .unwrap()
                .slug,
            "group/prefixed-slug"
        );
        assert_eq!(
            store
                .resolve_route_group(Some("group/prefixed-slug"))
                .unwrap()
                .slug,
            "group/prefixed-slug"
        );

        // Disabled custom group does not resolve
        store
            .upsert_route_group(RouteGroupInput {
                slug: "podcast-hd".into(),
                name: "播客高保真".into(),
                description: "".into(),
                strategy: "priority".into(),
                fallback_enabled: true,
                members: vec![RouteGroupMember {
                    protocol: "openai".into(),
                    tts_model: "".into(),
                    stt_model: "".into(),
                    voice: "".into(),
                    instructions: "".into(),
                    enabled: true,
                }],
                enabled: false,
            })
            .unwrap();
        assert!(store.resolve_route_group(Some("podcast-hd")).is_none());
        store.delete_route_group("podcast-hd").unwrap();
    }

    #[test]
    fn provider_summary_models_voices_and_isolated_ledger_reset() {
        let store = Store::open_in_memory(sample_seed(None)).unwrap();
        let (_, current_month) = utc_year_month(SystemTime::now());

        let oai_ch = store
            .create_channel(ChannelInput {
                name: "oai-main".into(),
                protocol: "openai".into(),
                api_key: "sk-oai-123".into(),
                monthly_limit_usd: 20.0,
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let gem_channels = store
            .list_channels_with_usage()
            .into_iter()
            .filter(|c| c.protocol == "gemini")
            .collect::<Vec<_>>();
        let gem_id = gem_channels[0].id;

        store.record_channel_spend(&current_month, gem_id, 4.5, 100, 200);
        store.record_channel_spend(&current_month, oai_ch.id, 3.0, 50, 80);

        // Also seed legacy tables to confirm per-provider reset clears only matching legacy table
        {
            let conn = store.lock();
            conn.execute(
                "INSERT OR REPLACE INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
                 VALUES (?1, 'ultra', 4.5, 1, 100, 200, 0)",
                [&current_month],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO openai_monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
                 VALUES (?1, 'oai-main', 3.0, 1, 50, 80, 0)",
                [&current_month],
            )
            .unwrap();
        }

        let (month, _year, providers) = store.providers_summary();
        assert_eq!(month, current_month);
        assert_eq!(providers.len(), 4);

        let gem = providers.iter().find(|p| p.protocol == "gemini").unwrap();
        assert_eq!(gem.voices.len(), crate::gemini::GEMINI_PREBUILT_VOICES.len());
        assert!(gem.voices.iter().any(|v| v.id == "Aoede" && v.is_default));
        assert!(gem.models.iter().any(|m| m.id == "gemini-3.8-flash-tts" && m.is_default));
        assert!((gem.spent_usd - 4.5).abs() < 1e-6);

        let oai = providers.iter().find(|p| p.protocol == "openai").unwrap();
        assert_eq!(
            oai.voices.len(),
            crate::openai_upstream::OPENAI_PREBUILT_VOICES.len()
        );
        assert!(oai.voices.iter().any(|v| v.id == "coral" && v.is_default));
        assert!(!oai
            .models
            .iter()
            .any(|m| m.id == "gpt-4o-mini-tts" || m.id == "tts-1-hd"));
        assert!(oai
            .models
            .iter()
            .any(|m| m.id == "gpt-transcribe" && m.kind == "stt"));
        assert!(oai
            .models
            .iter()
            .any(|m| m.id == "gpt-realtime-2.1-mini" && m.kind == "realtime" && m.is_default));
        assert!((oai.spent_usd - 3.0).abs() < 1e-6);

        // Verify overview_stats separates `realtime_24h` from `tts_24h` / `stt_24h`
        store.record_request(NewRequestLog {
            kind: "realtime".into(),
            status_code: 101,
            provider: "openai:oai-main".into(),
            key_name: Some("oai-main".into()),
            requested_model: Some("gpt-realtime-2.1-mini".into()),
            resolved_model: Some("gpt-realtime-2.1-mini".into()),
            voice: None,
            format: Some("websocket".into()),
            latency_ms: 420,
            input_tokens: 12,
            output_tokens: 8,
            cost_usd: 0.0,
            fallback_used: false,
            rate_limited: false,
            error_msg: None,
            trace_json: Some("[]".into()),
        });
        let ov = store.overview_stats(10);
        assert_eq!(ov["realtime_24h"], 1);
        assert_eq!(ov["stt_24h"], 0);
        assert_eq!(ov["tts_24h"], 0);
        assert_eq!(ov["calls_24h"], 1);

        let mm = providers.iter().find(|p| p.protocol == "minimax").unwrap();
        assert_eq!(mm.voices.len(), 8);
        assert!(mm.voices.iter().any(|v| v.id == "female-shaonv" && v.is_default));
        assert!(mm.models.iter().any(|m| m.id == "speech-2.8-turbo" && m.is_default));
        assert!(mm.models.iter().any(|m| m.id == "speech-2.8-hd"));
        assert!(mm.models.iter().any(|m| m.id == "asr-1.0" && m.is_default));

        let mimo = providers.iter().find(|p| p.protocol == "xiaomi_mimo").unwrap();
        assert_eq!(mimo.voices.len(), crate::providers::xiaomi_mimo::MIMO_VOICES.len());
        assert!(mimo.voices.iter().any(|v| v.id == "冰糖" && v.is_default));

        // Reset ONLY openai ledger -> gemini stays intact in both channel_monthly_usage & monthly_usage!
        let (reset_proto, reset_month) = store.reset_provider_month_ledger("openai").unwrap();
        assert_eq!(reset_proto, "openai");
        assert_eq!(reset_month, current_month);

        let (_, _, after) = store.providers_summary();
        let gem_after = after.iter().find(|p| p.protocol == "gemini").unwrap();
        let oai_after = after.iter().find(|p| p.protocol == "openai").unwrap();
        assert!((gem_after.spent_usd - 4.5).abs() < 1e-6);
        assert_eq!(gem_after.requests, 1);
        assert!((oai_after.spent_usd - 0.0).abs() < 1e-6);
        assert_eq!(oai_after.requests, 0);

        {
            let conn = store.lock();
            let gem_legacy: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM monthly_usage WHERE month = ?1",
                    [&current_month],
                    |r| r.get(0),
                )
                .unwrap();
            let oai_legacy: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM openai_monthly_usage WHERE month = ?1",
                    [&current_month],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(gem_legacy, 1);
            assert_eq!(oai_legacy, 0);
        }
    }

    #[test]
    fn legacy_sqlite_db_with_deprecated_openai_tts_loads_losslessly() {
        let dir = std::env::temp_dir().join(format!("vg-legacy-oai-tts-{}", now_unix()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("gateway.db");

        let (_, ym) = utc_year_month(SystemTime::now());
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES
             ('routing_order', 'gemini,minimax,openai,xiaomi_mimo'),
             ('openai_tts_model', 'gpt-4o-mini-tts'),
             ('openai_stt_model', 'gpt-transcribe'),
             ('openai_default_voice', 'coral')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meta (key, value) VALUES
             ('bootstrapped_at', '100'),
             ('openai_bootstrapped_at', '100'),
             ('channels_migrated_v1', '100'),
             ('xiaomi_mimo_bootstrapped_at', '100')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO channels (name, protocol, api_key, api_base, tts_model, stt_model, default_voice, capabilities, monthly_limit_usd, priority, enabled, extra_json, created_at, updated_at)
             VALUES ('oai-legacy', 'openai', 'sk-oai-legacy', '', '', '', '', 'tts,stt', 25.0, 0, 1, '{}', 100, 100),
                    ('gem-legacy', 'gemini', 'AIzaLegacy', '', '', '', '', 'tts,stt', 30.0, 1, 1, '{}', 100, 100)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO channel_monthly_usage (month, channel_id, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, 1, 2.5, 4, 100, 50, 0), (?1, 2, 1.25, 2, 80, 40, 0)",
            [&ym],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO gateway_tokens (name, token, note, enabled, created_at, updated_at, last_used_at)
             VALUES ('Memos', 'sk-vg-legacytoken0001', 'notes', 1, 100, 100, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO route_groups (slug, name, description, strategy, fallback_enabled, members_json, is_default, enabled, updated_at)
             VALUES ('default', '默认路由组', '', 'priority', 1,
                     '[{\"protocol\":\"openai\",\"tts_model\":\"gpt-4o-mini-tts\",\"stt_model\":\"gpt-transcribe\",\"voice\":\"coral\",\"enabled\":true}]',
                     1, 1, 100),
                    ('hermes-cn', 'Hermes', '', 'priority', 1,
                     '[{\"protocol\":\"gemini\",\"enabled\":true}]',
                     0, 1, 100)",
            [],
        )
        .unwrap();
        drop(conn);

        let store = Store::open_and_bootstrap(&db_path, sample_seed(None)).unwrap();
        let cfg = store.runtime_config();
        assert_eq!(cfg.openai_stt_model, "gpt-transcribe");

        let channels = store.list_channels_with_usage();
        assert_eq!(channels.len(), 2);
        assert!((channels[0].spent_usd - 2.5).abs() < 1e-6);
        assert!((channels[1].spent_usd - 1.25).abs() < 1e-6);
        assert!(store.authenticate_gateway_token("sk-vg-legacytoken0001").is_some());
        assert!(store.resolve_route_group(Some("hermes-cn")).is_some());

        let (_, _, providers) = store.providers_summary();
        let oai = providers.iter().find(|p| p.protocol == "openai").unwrap();
        assert_eq!(oai.tts_model, "");
        assert!(!oai.models.iter().any(|m| m.id == "gpt-4o-mini-tts" || m.id == "tts-1-hd"));

        let updated_settings = store
            .update_settings(SettingsPatch {
                openai_tts_model: Some(String::new()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated_settings.openai_tts_model, "");

        let updated_def = store
            .upsert_route_group(RouteGroupInput {
                slug: "default".into(),
                name: "默认路由组".into(),
                description: String::new(),
                strategy: "priority".into(),
                fallback_enabled: true,
                members: vec![RouteGroupMember {
                    protocol: "openai".into(),
                    tts_model: String::new(),
                    stt_model: "gpt-transcribe".into(),
                    voice: "coral".into(),
                    instructions: String::new(),
                    enabled: true,
                }],
                enabled: true,
            })
            .unwrap();
        let oai_member = updated_def
            .members
            .iter()
            .find(|m| m.protocol == "openai")
            .unwrap();
        assert_eq!(oai_member.tts_model, "");
        assert_eq!(store.runtime_config().openai_tts_model, "");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
