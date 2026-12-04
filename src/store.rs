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

use crate::quota::{recent_utc_days, utc_year_month, utc_ymd, GeminiKeyConfig, QuotaState};

pub const DEFAULT_MAX_REQUEST_LOGS: usize = 2000;
pub const DEFAULT_ROUTING_ORDER: [&str; 3] = ["gemini", "minimax", "openai"];

/// Parse comma-separated provider list into a normalized permutation of `["gemini", "minimax", "openai"]`.
pub fn parse_routing_order(raw: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(3);
    for seg in raw.split(',') {
        let p = seg.trim().to_ascii_lowercase();
        if DEFAULT_ROUTING_ORDER.contains(&p.as_str()) && !out.contains(&p) {
            out.push(p);
        }
    }
    for def in DEFAULT_ROUTING_ORDER {
        let s = def.to_string();
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

pub fn validate_routing_order(order: &[String]) -> Result<Vec<String>, StoreError> {
    let mut out = Vec::with_capacity(3);
    for item in order {
        let p = item.trim().to_ascii_lowercase();
        if !DEFAULT_ROUTING_ORDER.contains(&p.as_str()) {
            return Err(StoreError::Validation(format!(
                "invalid provider '{item}' in routing_order (expected gemini, minimax, or openai)"
            )));
        }
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.len() != DEFAULT_ROUTING_ORDER.len() {
        return Err(StoreError::Validation(
            "routing_order must contain all three providers: gemini, minimax, openai".into(),
        ));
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
    pub routing_order: String,
    pub minimax_api_key: Option<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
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
    pub routing_order: Vec<String>,
    pub minimax_api_key: Option<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
    pub fallback_enabled: bool,
    pub max_request_logs: usize,
}

/// Stored Gemini key entry (priority ordered).
#[derive(Clone)]
pub struct GeminiKeyRecord {
    pub id: i64,
    pub name: String,
    pub api_key: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
}

/// Stored OpenAI-compatible key entry (priority ordered, with optional per-key base URL).
#[derive(Clone)]
pub struct OpenAiKeyRecord {
    pub id: i64,
    pub name: String,
    pub api_key: String,
    pub api_base: String,
    pub monthly_limit_usd: f64,
    pub priority: i64,
    pub enabled: bool,
}

impl std::fmt::Debug for OpenAiKeyRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiKeyRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("api_key", &"[REDACTED]")
            .field("api_base", &self.api_base)
            .field("monthly_limit_usd", &self.monthly_limit_usd)
            .field("priority", &self.priority)
            .field("enabled", &self.enabled)
            .finish()
    }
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

impl std::fmt::Debug for GeminiKeyRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiKeyRecord")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("api_key", &"[REDACTED]")
            .field("monthly_limit_usd", &self.monthly_limit_usd)
            .field("priority", &self.priority)
            .field("enabled", &self.enabled)
            .finish()
    }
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
    pub routing_order: Option<Vec<String>>,
    pub minimax_api_base: Option<String>,
    pub minimax_stt_model: Option<String>,
    pub minimax_tts_model: Option<String>,
    pub minimax_default_voice: Option<String>,
    /// `None` preserves existing key; `Some("")` clears it; `Some(k)` sets new key.
    pub minimax_api_key: Option<String>,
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
    pub routing_order: Vec<String>,
    pub minimax_api_base: String,
    pub minimax_stt_model: String,
    pub minimax_tts_model: String,
    pub minimax_default_voice: String,
    pub minimax_configured: bool,
    pub minimax_masked_key: String,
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
            gemini_api_base: get_setting(&map, "gemini_api_base", "https://generativelanguage.googleapis.com")
                .trim_end_matches('/')
                .to_string(),
            gemini_tts_model: get_setting(&map, "gemini_tts_model", "gemini-3.8-flash-tts"),
            gemini_stt_model: get_setting(&map, "gemini_stt_model", "gemini-3.8-flash"),
            gemini_default_voice: get_setting(&map, "gemini_default_voice", "Aoede"),
            openai_api_base: get_setting(&map, "openai_api_base", "https://api.openai.com/v1")
                .trim_end_matches('/')
                .to_string(),
            openai_tts_model: get_setting(&map, "openai_tts_model", "gpt-4o-mini-tts"),
            openai_stt_model: get_setting(&map, "openai_stt_model", "gpt-4o-mini-transcribe"),
            openai_default_voice: get_setting(&map, "openai_default_voice", "coral"),
            routing_order: parse_routing_order(&get_setting(
                &map,
                "routing_order",
                "gemini,minimax,openai",
            )),
            minimax_api_key: map
                .get("minimax_api_key")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            minimax_api_base: get_setting(&map, "minimax_api_base", "https://api.minimaxi.com")
                .trim_end_matches('/')
                .to_string(),
            minimax_stt_model: get_setting(&map, "minimax_stt_model", "asr-1.0"),
            minimax_tts_model: get_setting(&map, "minimax_tts_model", "speech-2.8-turbo"),
            minimax_default_voice: get_setting(&map, "minimax_default_voice", "female-shaonv"),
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

    pub fn has_enabled_keys(&self) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gemini_keys WHERE enabled = 1)",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            != 0
    }

    pub fn has_enabled_openai_keys(&self) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM openai_keys WHERE enabled = 1)",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
            != 0
    }

    pub fn openai_key_summaries(&self) -> Vec<(String, f64)> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT name, monthly_limit_usd FROM openai_keys ORDER BY priority ASC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    pub fn key_summaries(&self) -> Vec<(String, f64)> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT name, monthly_limit_usd FROM gemini_keys ORDER BY priority ASC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten().collect()
    }

    /// Return enabled Gemini keys in priority order that still have budget for `estimated_usd` in `current_month`.
    pub fn eligible_gemini_keys(
        &self,
        estimated_usd: f64,
        current_month: &str,
    ) -> Vec<GeminiKeyRecord> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT k.id, k.name, k.api_key, k.monthly_limit_usd, k.priority, k.enabled,
                    COALESCE(u.spent_usd, 0.0), COALESCE(u.exhausted, 0)
             FROM gemini_keys k
             LEFT JOIN monthly_usage u
               ON u.key_name = k.name AND u.month = ?1
             WHERE k.enabled = 1
             ORDER BY k.priority ASC, k.id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([current_month], |r| {
            let rec = GeminiKeyRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                api_key: r.get(2)?,
                monthly_limit_usd: r.get(3)?,
                priority: r.get(4)?,
                enabled: r.get::<_, i64>(5)? != 0,
            };
            let spent: f64 = r.get(6)?;
            let exhausted: bool = r.get::<_, i64>(7)? != 0;
            Ok((rec, spent, exhausted))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten()
            .filter(|(k, spent, exhausted)| {
                !*exhausted
                    && *spent < k.monthly_limit_usd
                    && (*spent + estimated_usd) <= k.monthly_limit_usd
            })
            .map(|(k, _, _)| k)
            .collect()
    }

    pub fn record_gemini_spend(
        &self,
        month: &str,
        key_name: &str,
        cost_usd: f64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        let conn = self.lock();
        let limit: f64 = conn
            .query_row(
                "SELECT monthly_limit_usd FROM gemini_keys WHERE name = ?1",
                [key_name],
                |r| r.get(0),
            )
            .unwrap_or(0.0);

        let delta = cost_usd.max(0.0);
        let res = conn.execute(
            "INSERT INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, CASE WHEN ?3 >= ?6 THEN 1 ELSE 0 END)
             ON CONFLICT(month, key_name) DO UPDATE SET
               spent_usd = monthly_usage.spent_usd + excluded.spent_usd,
               requests = monthly_usage.requests + 1,
               input_tokens = monthly_usage.input_tokens + excluded.input_tokens,
               output_tokens = monthly_usage.output_tokens + excluded.output_tokens,
               exhausted = CASE
                 WHEN (monthly_usage.spent_usd + excluded.spent_usd) >= ?6 THEN 1
                 ELSE monthly_usage.exhausted
               END",
            params![
                month,
                key_name,
                delta,
                input_tokens as i64,
                output_tokens as i64,
                limit
            ],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, key = %key_name, "failed to record gemini spend");
        }
    }

    pub fn mark_key_exhausted(&self, month: &str, key_name: &str) {
        let conn = self.lock();
        let res = conn.execute(
            "INSERT INTO monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, 0.0, 0, 0, 0, 1)
             ON CONFLICT(month, key_name) DO UPDATE SET exhausted = 1",
            params![month, key_name],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, key = %key_name, "failed to mark key exhausted");
        }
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
        } else if log.provider == "minimax" {
            "minimax"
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
        let conn = self.lock();
        let keys = list_keys_with_usage_conn(&conn, &current_month).unwrap_or_default();
        let keys_json: Vec<Value> = keys
            .into_iter()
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
            .collect();

        let openai_keys = list_openai_keys_with_usage_conn(&conn, &current_month).unwrap_or_default();
        let openai_keys_json: Vec<Value> = openai_keys
            .into_iter()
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
            .collect();

        json!({
            "month": current_month,
            "pricing_year": pricing_year,
            "keys": keys_json,
            "openai_keys": openai_keys_json,
        })
    }

    pub fn eligible_openai_keys(
        &self,
        estimated_usd: f64,
        current_month: &str,
    ) -> Vec<OpenAiKeyRecord> {
        let conn = self.lock();
        let mut stmt = match conn.prepare(
            "SELECT k.id, k.name, k.api_key, k.api_base, k.monthly_limit_usd, k.priority, k.enabled,
                    COALESCE(u.spent_usd, 0.0), COALESCE(u.exhausted, 0)
             FROM openai_keys k
             LEFT JOIN openai_monthly_usage u
               ON u.key_name = k.name AND u.month = ?1
             WHERE k.enabled = 1
             ORDER BY k.priority ASC, k.id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = match stmt.query_map([current_month], |r| {
            let rec = OpenAiKeyRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                api_key: r.get(2)?,
                api_base: r.get(3)?,
                monthly_limit_usd: r.get(4)?,
                priority: r.get(5)?,
                enabled: r.get::<_, i64>(6)? != 0,
            };
            let spent: f64 = r.get(7)?;
            let exhausted: bool = r.get::<_, i64>(8)? != 0;
            Ok((rec, spent, exhausted))
        }) {
            Ok(r) => r,
            Err(_) => return Vec::new(),
        };
        rows.flatten()
            .filter(|(k, spent, exhausted)| {
                !*exhausted
                    && *spent < k.monthly_limit_usd
                    && (*spent + estimated_usd) <= k.monthly_limit_usd
            })
            .map(|(k, _, _)| k)
            .collect()
    }

    pub fn record_openai_spend(
        &self,
        month: &str,
        key_name: &str,
        cost_usd: f64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        let conn = self.lock();
        let limit: f64 = conn
            .query_row(
                "SELECT monthly_limit_usd FROM openai_keys WHERE name = ?1",
                [key_name],
                |r| r.get(0),
            )
            .unwrap_or(0.0);

        let delta = cost_usd.max(0.0);
        let res = conn.execute(
            "INSERT INTO openai_monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, CASE WHEN ?3 >= ?6 THEN 1 ELSE 0 END)
             ON CONFLICT(month, key_name) DO UPDATE SET
               spent_usd = openai_monthly_usage.spent_usd + excluded.spent_usd,
               requests = openai_monthly_usage.requests + 1,
               input_tokens = openai_monthly_usage.input_tokens + excluded.input_tokens,
               output_tokens = openai_monthly_usage.output_tokens + excluded.output_tokens,
               exhausted = CASE
                 WHEN (openai_monthly_usage.spent_usd + excluded.spent_usd) >= ?6 THEN 1
                 ELSE openai_monthly_usage.exhausted
               END",
            params![
                month,
                key_name,
                delta,
                input_tokens as i64,
                output_tokens as i64,
                limit
            ],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, key = %key_name, "failed to record openai spend");
        }
    }

    pub fn mark_openai_key_exhausted(&self, month: &str, key_name: &str) {
        let conn = self.lock();
        let res = conn.execute(
            "INSERT INTO openai_monthly_usage (month, key_name, spent_usd, requests, input_tokens, output_tokens, exhausted)
             VALUES (?1, ?2, 0.0, 0, 0, 0, 1)
             ON CONFLICT(month, key_name) DO UPDATE SET exhausted = 1",
            params![month, key_name],
        );
        if let Err(e) = res {
            tracing::error!(error = %e, key = %key_name, "failed to mark openai key exhausted");
        }
    }

    pub fn list_openai_keys_with_usage(&self) -> Vec<AdminOpenAiKeyView> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        list_openai_keys_with_usage_conn(&conn, &current_month).unwrap_or_default()
    }

    pub fn get_openai_key_secret(&self, id: i64) -> Result<(String, String, String), StoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT name, api_key, api_base FROM openai_keys WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("openai key id {id} not found")))
    }

    pub fn create_openai_key(
        &self,
        name: &str,
        api_key: &str,
        api_base: &str,
        monthly_limit_usd: f64,
        enabled: bool,
    ) -> Result<AdminOpenAiKeyView, StoreError> {
        let clean_name = name.trim();
        let clean_key = api_key.trim();
        let clean_base = api_base.trim().trim_end_matches('/').to_string();
        if clean_name.is_empty() {
            return Err(StoreError::Validation("key name is required".into()));
        }
        if clean_key.is_empty() {
            return Err(StoreError::Validation("api_key is required".into()));
        }
        if !monthly_limit_usd.is_finite() || monthly_limit_usd < 0.0 {
            return Err(StoreError::Validation(
                "monthly_limit_usd must be finite and >= 0".into(),
            ));
        }
        let now = now_unix();
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();

        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM openai_keys WHERE name = ?1)",
            [clean_name],
            |r| r.get(0),
        )?;
        if exists != 0 {
            return Err(StoreError::Conflict(format!(
                "openai key name '{clean_name}' already exists"
            )));
        }

        let next_prio: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(priority) + 1, 0) FROM openai_keys",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        conn.execute(
            "INSERT INTO openai_keys (name, api_key, api_base, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                clean_name,
                clean_key,
                clean_base,
                monthly_limit_usd,
                next_prio,
                i64::from(enabled),
                now
            ],
        )?;
        let id = conn.last_insert_rowid();
        list_openai_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::Internal(anyhow::anyhow!("inserted openai key disappeared")))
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
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let existing: Option<(String, String, String, f64, bool)> = tx
            .query_row(
                "SELECT name, api_key, api_base, monthly_limit_usd, enabled FROM openai_keys WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, i64>(4)? != 0,
                    ))
                },
            )
            .optional()?;
        let Some((old_name, old_key, old_base, old_limit, old_enabled)) = existing else {
            return Err(StoreError::NotFound(format!("openai key id {id} not found")));
        };

        let new_name = match name {
            Some(n) => {
                let t = n.trim().to_string();
                if t.is_empty() {
                    return Err(StoreError::Validation("key name cannot be empty".into()));
                }
                t
            }
            None => old_name.clone(),
        };

        if new_name != old_name {
            let clash: i64 = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM openai_keys WHERE name = ?1 AND id != ?2)",
                params![new_name, id],
                |r| r.get(0),
            )?;
            if clash != 0 {
                return Err(StoreError::Conflict(format!(
                    "openai key name '{new_name}' already exists"
                )));
            }
        }

        let new_key = match api_key {
            Some(k) if !k.trim().is_empty() => k.trim().to_string(),
            _ => old_key,
        };
        let new_base = match api_base {
            Some(b) => b.trim().trim_end_matches('/').to_string(),
            None => old_base,
        };
        let new_limit = match monthly_limit_usd {
            Some(v) => {
                if !v.is_finite() || v < 0.0 {
                    return Err(StoreError::Validation(
                        "monthly_limit_usd must be finite and >= 0".into(),
                    ));
                }
                v
            }
            None => old_limit,
        };
        let new_enabled = enabled.unwrap_or(old_enabled);
        let now = now_unix();

        tx.execute(
            "UPDATE openai_keys SET name = ?1, api_key = ?2, api_base = ?3, monthly_limit_usd = ?4, enabled = ?5, updated_at = ?6 WHERE id = ?7",
            params![new_name, new_key, new_base, new_limit, i64::from(new_enabled), now, id],
        )?;
        if new_name != old_name {
            tx.execute(
                "UPDATE openai_monthly_usage SET key_name = ?1 WHERE key_name = ?2",
                params![new_name, old_name],
            )?;
        }
        tx.commit()?;

        list_openai_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("openai key id {id} not found")))
    }

    pub fn delete_openai_key(&self, id: i64) -> Result<(), StoreError> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM openai_keys WHERE id = ?1", [id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("openai key id {id} not found")));
        }
        Ok(())
    }

    pub fn reorder_openai_keys(&self, ids: &[i64]) -> Result<Vec<AdminOpenAiKeyView>, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let now = now_unix();
        for (idx, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE openai_keys SET priority = ?1, updated_at = ?2 WHERE id = ?3",
                params![idx as i64, now, id],
            )?;
        }
        tx.commit()?;
        Ok(list_openai_keys_with_usage_conn(&conn, &current_month)?)
    }

    pub fn reset_openai_key_usage(
        &self,
        id: i64,
        clear_spend: bool,
    ) -> Result<AdminOpenAiKeyView, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        let name: String = conn
            .query_row("SELECT name FROM openai_keys WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("openai key id {id} not found")))?;

        if clear_spend {
            conn.execute(
                "DELETE FROM openai_monthly_usage WHERE month = ?1 AND key_name = ?2",
                params![current_month, name],
            )?;
        } else {
            conn.execute(
                "UPDATE openai_monthly_usage SET exhausted = 0 WHERE month = ?1 AND key_name = ?2",
                params![current_month, name],
            )?;
        }

        list_openai_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("openai key id {id} not found")))
    }

    pub fn list_keys_with_usage(&self) -> Vec<AdminKeyView> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        list_keys_with_usage_conn(&conn, &current_month).unwrap_or_default()
    }

    pub fn get_key_secret_and_name(&self, id: i64) -> Result<(String, String), StoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT name, api_key FROM gemini_keys WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("key id {id} not found")))
    }

    pub fn create_key(
        &self,
        name: &str,
        api_key: &str,
        monthly_limit_usd: f64,
        enabled: bool,
    ) -> Result<AdminKeyView, StoreError> {
        let clean_name = name.trim();
        let clean_key = api_key.trim();
        if clean_name.is_empty() {
            return Err(StoreError::Validation("key name is required".into()));
        }
        if clean_key.is_empty() {
            return Err(StoreError::Validation("api_key is required".into()));
        }
        if !monthly_limit_usd.is_finite() || monthly_limit_usd < 0.0 {
            return Err(StoreError::Validation(
                "monthly_limit_usd must be finite and >= 0".into(),
            ));
        }
        let now = now_unix();
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();

        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gemini_keys WHERE name = ?1)",
            [clean_name],
            |r| r.get(0),
        )?;
        if exists != 0 {
            return Err(StoreError::Conflict(format!(
                "key name '{clean_name}' already exists"
            )));
        }

        let next_prio: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(priority) + 1, 0) FROM gemini_keys",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        conn.execute(
            "INSERT INTO gemini_keys (name, api_key, monthly_limit_usd, priority, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                clean_name,
                clean_key,
                monthly_limit_usd,
                next_prio,
                i64::from(enabled),
                now
            ],
        )?;
        let id = conn.last_insert_rowid();
        list_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::Internal(anyhow::anyhow!("inserted key disappeared")))
    }

    pub fn update_key(
        &self,
        id: i64,
        name: Option<String>,
        api_key: Option<String>,
        monthly_limit_usd: Option<f64>,
        enabled: Option<bool>,
    ) -> Result<AdminKeyView, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let existing: Option<(String, String, f64, bool)> = tx
            .query_row(
                "SELECT name, api_key, monthly_limit_usd, enabled FROM gemini_keys WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, i64>(3)? != 0,
                    ))
                },
            )
            .optional()?;
        let Some((old_name, old_key, old_limit, old_enabled)) = existing else {
            return Err(StoreError::NotFound(format!("key id {id} not found")));
        };

        let new_name = match name {
            Some(n) => {
                let t = n.trim().to_string();
                if t.is_empty() {
                    return Err(StoreError::Validation("key name cannot be empty".into()));
                }
                t
            }
            None => old_name.clone(),
        };

        if new_name != old_name {
            let clash: i64 = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM gemini_keys WHERE name = ?1 AND id != ?2)",
                params![new_name, id],
                |r| r.get(0),
            )?;
            if clash != 0 {
                return Err(StoreError::Conflict(format!(
                    "key name '{new_name}' already exists"
                )));
            }
        }

        let new_key = match api_key {
            Some(k) if !k.trim().is_empty() => k.trim().to_string(),
            _ => old_key,
        };
        let new_limit = match monthly_limit_usd {
            Some(v) => {
                if !v.is_finite() || v < 0.0 {
                    return Err(StoreError::Validation(
                        "monthly_limit_usd must be finite and >= 0".into(),
                    ));
                }
                v
            }
            None => old_limit,
        };
        let new_enabled = enabled.unwrap_or(old_enabled);
        let now = now_unix();

        tx.execute(
            "UPDATE gemini_keys SET name = ?1, api_key = ?2, monthly_limit_usd = ?3, enabled = ?4, updated_at = ?5 WHERE id = ?6",
            params![new_name, new_key, new_limit, i64::from(new_enabled), now, id],
        )?;
        if new_name != old_name {
            tx.execute(
                "UPDATE monthly_usage SET key_name = ?1 WHERE key_name = ?2",
                params![new_name, old_name],
            )?;
        }
        tx.commit()?;

        list_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("key id {id} not found")))
    }

    pub fn delete_key(&self, id: i64) -> Result<(), StoreError> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM gemini_keys WHERE id = ?1", [id])?;
        if affected == 0 {
            return Err(StoreError::NotFound(format!("key id {id} not found")));
        }
        Ok(())
    }

    pub fn reorder_keys(&self, ids: &[i64]) -> Result<Vec<AdminKeyView>, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let now = now_unix();
        for (idx, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE gemini_keys SET priority = ?1, updated_at = ?2 WHERE id = ?3",
                params![idx as i64, now, id],
            )?;
        }
        tx.commit()?;
        Ok(list_keys_with_usage_conn(&conn, &current_month)?)
    }

    pub fn reset_key_usage(&self, id: i64, clear_spend: bool) -> Result<AdminKeyView, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        let name: String = conn
            .query_row("SELECT name FROM gemini_keys WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("key id {id} not found")))?;

        if clear_spend {
            conn.execute(
                "DELETE FROM monthly_usage WHERE month = ?1 AND key_name = ?2",
                params![current_month, name],
            )?;
        } else {
            conn.execute(
                "UPDATE monthly_usage SET exhausted = 0 WHERE month = ?1 AND key_name = ?2",
                params![current_month, name],
            )?;
        }

        list_keys_with_usage_conn(&conn, &current_month)?
            .into_iter()
            .find(|k| k.id == id)
            .ok_or_else(|| StoreError::NotFound(format!("key id {id} not found")))
    }

    pub fn reset_month_ledger(&self) -> Result<String, StoreError> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let conn = self.lock();
        conn.execute("DELETE FROM monthly_usage WHERE month = ?1", [&current_month])?;
        conn.execute(
            "DELETE FROM openai_monthly_usage WHERE month = ?1",
            [&current_month],
        )?;
        Ok(current_month)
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
            routing_order: cfg.routing_order,
            minimax_api_base: cfg.minimax_api_base,
            minimax_stt_model: cfg.minimax_stt_model,
            minimax_tts_model: cfg.minimax_tts_model,
            minimax_default_voice: cfg.minimax_default_voice,
            minimax_configured: !raw_mm.is_empty(),
            minimax_masked_key: mask_secret(raw_mm),
            fallback_enabled: cfg.fallback_enabled,
            max_request_logs: cfg.max_request_logs,
        }
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> Result<AdminSettingsView, StoreError> {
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
            let clean = v.trim().to_string();
            if clean.is_empty() {
                return Err(StoreError::Validation("openai_tts_model cannot be empty".into()));
            }
            pairs.push(("openai_tts_model", clean));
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
        if let Some(v) = patch.minimax_api_key {
            pairs.push(("minimax_api_key", v.trim().to_string()));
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

        let mut tts_24h: u64 = 0;
        let mut stt_24h: u64 = 0;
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

        let calls_24h = tts_24h + stt_24h;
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
            requests: i64,
            gemini_requests: i64,
            openai_requests: i64,
            minimax_requests: i64,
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
                    "requests": agg.requests,
                    "gemini_requests": agg.gemini_requests,
                    "openai_requests": agg.openai_requests,
                    "minimax_requests": agg.minimax_requests,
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

        json!({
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
            "calls_24h": calls_24h,
            "tts_24h": tts_24h,
            "stt_24h": stt_24h,
            "p95_latency_ms": p95_latency_ms,
            "fallback_24h": fallback_24h,
            "fallback_rate": fallback_rate,
            "rate_limits_24h": rate_limits_24h,
            "errors_24h": errors_24h,
            "fallback_enabled": cfg.fallback_enabled,
            "routing_order": cfg.routing_order,
            "minimax_configured": cfg.minimax_api_key.is_some(),
            "gemini_tts_model": cfg.gemini_tts_model,
            "gemini_stt_model": cfg.gemini_stt_model,
            "gemini_default_voice": cfg.gemini_default_voice,
            "openai_tts_model": cfg.openai_tts_model,
            "openai_stt_model": cfg.openai_stt_model,
            "openai_default_voice": cfg.openai_default_voice,
            "keys": keys,
            "openai_keys": openai_keys,
            "daily_series": daily_series,
            "recent_logs": recent_logs,
        })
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

fn list_keys_with_usage_conn(
    conn: &Connection,
    current_month: &str,
) -> anyhow::Result<Vec<AdminKeyView>> {
    let mut stmt = conn.prepare(
        "SELECT k.id, k.name, k.api_key, k.monthly_limit_usd, k.priority, k.enabled,
                k.created_at, k.updated_at,
                COALESCE(u.spent_usd, 0.0), COALESCE(u.requests, 0),
                COALESCE(u.input_tokens, 0), COALESCE(u.output_tokens, 0),
                COALESCE(u.exhausted, 0)
         FROM gemini_keys k
         LEFT JOIN monthly_usage u
           ON u.key_name = k.name AND u.month = ?1
         ORDER BY k.priority ASC, k.id ASC",
    )?;
    let rows = stmt.query_map([current_month], |r| {
        let api_key: String = r.get(2)?;
        let limit: f64 = r.get(3)?;
        let spent: f64 = r.get(8)?;
        let exhausted_flag: bool = r.get::<_, i64>(12)? != 0;
        let exhausted = exhausted_flag || spent >= limit;
        let remaining = (limit - spent).max(0.0);
        Ok(AdminKeyView {
            id: r.get(0)?,
            name: r.get(1)?,
            masked_key: mask_secret(&api_key),
            monthly_limit_usd: round_usd(limit),
            priority: r.get(4)?,
            enabled: r.get::<_, i64>(5)? != 0,
            spent_usd: round_usd(spent),
            remaining_usd: round_usd(remaining),
            requests: r.get::<_, i64>(9)?.max(0) as u64,
            input_tokens: r.get::<_, i64>(10)?.max(0) as u64,
            output_tokens: r.get::<_, i64>(11)?.max(0) as u64,
            exhausted,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
        })
    })?;
    Ok(rows.flatten().collect())
}

fn list_openai_keys_with_usage_conn(
    conn: &Connection,
    current_month: &str,
) -> anyhow::Result<Vec<AdminOpenAiKeyView>> {
    let mut stmt = conn.prepare(
        "SELECT k.id, k.name, k.api_key, k.api_base, k.monthly_limit_usd, k.priority, k.enabled,
                k.created_at, k.updated_at,
                COALESCE(u.spent_usd, 0.0), COALESCE(u.requests, 0),
                COALESCE(u.input_tokens, 0), COALESCE(u.output_tokens, 0),
                COALESCE(u.exhausted, 0)
         FROM openai_keys k
         LEFT JOIN openai_monthly_usage u
           ON u.key_name = k.name AND u.month = ?1
         ORDER BY k.priority ASC, k.id ASC",
    )?;
    let rows = stmt.query_map([current_month], |r| {
        let api_key: String = r.get(2)?;
        let limit: f64 = r.get(4)?;
        let spent: f64 = r.get(9)?;
        let exhausted_flag: bool = r.get::<_, i64>(13)? != 0;
        let exhausted = exhausted_flag || spent >= limit;
        let remaining = (limit - spent).max(0.0);
        Ok(AdminOpenAiKeyView {
            id: r.get(0)?,
            name: r.get(1)?,
            masked_key: mask_secret(&api_key),
            api_base: r.get(3)?,
            monthly_limit_usd: round_usd(limit),
            priority: r.get(5)?,
            enabled: r.get::<_, i64>(6)? != 0,
            spent_usd: round_usd(spent),
            remaining_usd: round_usd(remaining),
            requests: r.get::<_, i64>(10)?.max(0) as u64,
            input_tokens: r.get::<_, i64>(11)?.max(0) as u64,
            output_tokens: r.get::<_, i64>(12)?.max(0) as u64,
            exhausted,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
        })
    })?;
    Ok(rows.flatten().collect())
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
            clauses.push("provider = 'minimax'".to_string());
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
            openai_tts_model: "gpt-4o-mini-tts".into(),
            openai_stt_model: "gpt-4o-mini-transcribe".into(),
            openai_default_voice: "coral".into(),
            routing_order: "gemini,minimax,openai".into(),
            minimax_api_key: Some("mm-secret-9999".into()),
            minimax_api_base: "https://api.minimaxi.com".into(),
            minimax_stt_model: "asr-1.0".into(),
            minimax_tts_model: "speech-2.8-turbo".into(),
            minimax_default_voice: "female-shaonv".into(),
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
        assert_eq!(updated.routing_order, vec!["openai", "gemini", "minimax"]);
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
}
