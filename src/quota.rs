//! Persistent monthly credit ledger for Gemini API keys.
//!
//! Ensures API usage stops at configured monthly credit caps (with safety margin)
//! so calls fall back to MiniMax before touching paid/prepay balances.

use std::collections::BTreeMap;
use std::fmt;
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
#[cfg(test)]
use serde_json::{json, Value};
#[cfg(test)]
use tokio::sync::Mutex;

/// Configured Gemini API key with its monthly USD budget ceiling.
#[derive(Clone)]
pub struct GeminiKeyConfig {
    pub name: String,
    pub api_key: String,
    pub monthly_limit_usd: f64,
}

impl fmt::Debug for GeminiKeyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiKeyConfig")
            .field("name", &self.name)
            .field("api_key", &"[REDACTED]")
            .field("monthly_limit_usd", &self.monthly_limit_usd)
            .finish()
    }
}

/// Accumulated usage for a single key in the current UTC month.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct KeyUsage {
    pub spent_usd: f64,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub exhausted_for_month: bool,
}

/// Persisted JSON quota state keyed by UTC month (`YYYY-MM`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuotaState {
    pub month: String,
    pub keys: BTreeMap<String, KeyUsage>,
}

/// Legacy JSON-backed tracker kept for migration compatibility & standalone unit tests.
#[cfg(test)]
#[derive(Clone)]
pub struct QuotaTracker {
    state: Arc<Mutex<QuotaState>>,
    keys: Vec<GeminiKeyConfig>,
    persist_path: Option<PathBuf>,
}

/// Compute `(utc_year, "YYYY-MM", "YYYY-MM-DD")` from `SystemTime` using Howard Hinnant's
/// `civil_from_days` algorithm (zero external date-crate dependencies).
pub fn utc_ymd(now: SystemTime) -> (i32, String, String) {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (
        year,
        format!("{year:04}-{m:02}"),
        format!("{year:04}-{m:02}-{d:02}"),
    )
}

/// Compute `(utc_year, "YYYY-MM")` from `SystemTime`.
pub fn utc_year_month(now: SystemTime) -> (i32, String) {
    let (y, ym, _) = utc_ymd(now);
    (y, ym)
}

/// Generate the last `count` UTC dates (`"YYYY-MM-DD"`) in chronological order ending at `now`.
pub fn recent_utc_days(now: SystemTime, count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (0..count)
        .rev()
        .map(|offset| {
            let t = UNIX_EPOCH
                + std::time::Duration::from_secs(now_secs.saturating_sub((offset as u64) * 86_400));
            utc_ymd(t).2
        })
        .collect()
}

/// Parse `GEMINI_KEYS` formatted as comma-separated `name:limit_usd:api_key` entries.
pub fn parse_gemini_keys(raw: &str) -> anyhow::Result<Vec<GeminiKeyConfig>> {
    let mut out = Vec::new();
    for segment in raw.split(',') {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, ':');
        let name = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("GEMINI_KEYS entry missing key name"))?;
        let limit_str = parts
            .next()
            .map(str::trim)
            .ok_or_else(|| anyhow::anyhow!("GEMINI_KEYS entry '{name}' missing monthly limit"))?;
        let api_key = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("GEMINI_KEYS entry '{name}' missing api key"))?;
        let monthly_limit_usd: f64 = limit_str.parse().map_err(|e| {
            anyhow::anyhow!("GEMINI_KEYS entry '{name}' has invalid limit '{limit_str}': {e}")
        })?;
        if !monthly_limit_usd.is_finite() || monthly_limit_usd < 0.0 {
            anyhow::bail!(
                "GEMINI_KEYS entry '{name}' monthly limit must be finite and >= 0, got {monthly_limit_usd}"
            );
        }
        out.push(GeminiKeyConfig {
            name: name.to_string(),
            api_key: api_key.to_string(),
            monthly_limit_usd,
        });
    }
    Ok(out)
}

#[cfg(test)]
impl QuotaTracker {
    /// Load persisted state (if `persist_path` exists), apply month rollover, and return a tracker.
    pub fn load(keys: Vec<GeminiKeyConfig>, persist_path: Option<PathBuf>) -> Self {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut state = match persist_path.as_deref() {
            Some(path) if path.exists() => match std::fs::read_to_string(path) {
                Ok(raw) => match serde_json::from_str::<QuotaState>(&raw) {
                    Ok(parsed) => parsed,
                    Err(e) => {
                        tracing::warn!(
                            path = %path.display(),
                            error = %e,
                            "corrupt quota file, starting fresh ledger"
                        );
                        QuotaState::default()
                    }
                },
                Err(e) => {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "failed to read quota file, starting fresh ledger"
                    );
                    QuotaState::default()
                }
            },
            _ => QuotaState::default(),
        };

        if rollover_if_needed(&mut state, &current_month) {
            if let Some(path) = persist_path.as_deref() {
                if let Err(e) = persist_atomic(path, &state) {
                    tracing::warn!(path = %path.display(), error = %e, "failed to persist initial quota state");
                }
            }
        }

        Self {
            state: Arc::new(Mutex::new(state)),
            keys,
            persist_path,
        }
    }

    /// Return keys in configured priority order that still have budget for `estimated_usd`.
    pub async fn eligible_keys(&self, estimated_usd: f64) -> Vec<GeminiKeyConfig> {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut guard = self.state.lock().await;
        if rollover_if_needed(&mut guard, &current_month) {
            self.persist_locked(&guard);
        }

        self.keys
            .iter()
            .filter(|k| {
                let usage = guard.keys.get(&k.name).cloned().unwrap_or_default();
                !usage.exhausted_for_month
                    && usage.spent_usd < k.monthly_limit_usd
                    && (usage.spent_usd + estimated_usd) <= k.monthly_limit_usd
            })
            .cloned()
            .collect()
    }

    /// Record actual spend from a completed Gemini request and persist atomically.
    pub async fn record_spend(
        &self,
        key_name: &str,
        cost_usd: f64,
        input_tokens: u64,
        output_tokens: u64,
    ) {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut guard = self.state.lock().await;
        rollover_if_needed(&mut guard, &current_month);

        let limit = self
            .keys
            .iter()
            .find(|k| k.name == key_name)
            .map(|k| k.monthly_limit_usd)
            .unwrap_or(0.0);

        let entry = guard.keys.entry(key_name.to_string()).or_default();
        entry.spent_usd += cost_usd.max(0.0);
        entry.requests = entry.requests.saturating_add(1);
        entry.input_tokens = entry.input_tokens.saturating_add(input_tokens);
        entry.output_tokens = entry.output_tokens.saturating_add(output_tokens);
        if entry.spent_usd >= limit {
            entry.exhausted_for_month = true;
        }
        self.persist_locked(&guard);
    }

    /// Mark a key as exhausted for the remainder of the current UTC month (e.g. on HTTP 402).
    pub async fn mark_exhausted(&self, key_name: &str) {
        let (_, current_month) = utc_year_month(SystemTime::now());
        let mut guard = self.state.lock().await;
        rollover_if_needed(&mut guard, &current_month);
        let entry = guard.keys.entry(key_name.to_string()).or_default();
        entry.exhausted_for_month = true;
        self.persist_locked(&guard);
    }

    /// Produce a sanitized JSON snapshot for `GET /v1/quota` (no secrets included).
    pub async fn snapshot(&self) -> Value {
        let (pricing_year, current_month) = utc_year_month(SystemTime::now());
        let mut guard = self.state.lock().await;
        if rollover_if_needed(&mut guard, &current_month) {
            self.persist_locked(&guard);
        }

        let keys_json: Vec<Value> = self
            .keys
            .iter()
            .map(|k| {
                let usage = guard.keys.get(&k.name).cloned().unwrap_or_default();
                let remaining = (k.monthly_limit_usd - usage.spent_usd).max(0.0);
                let exhausted = usage.exhausted_for_month || usage.spent_usd >= k.monthly_limit_usd;
                json!({
                    "name": k.name,
                    "spent_usd": round_usd(usage.spent_usd),
                    "limit_usd": round_usd(k.monthly_limit_usd),
                    "remaining_usd": round_usd(remaining),
                    "requests": usage.requests,
                    "input_tokens": usage.input_tokens,
                    "output_tokens": usage.output_tokens,
                    "exhausted": exhausted,
                })
            })
            .collect();

        json!({
            "month": guard.month,
            "pricing_year": pricing_year,
            "keys": keys_json,
        })
    }

    fn persist_locked(&self, state: &QuotaState) {
        if let Some(path) = self.persist_path.as_deref() {
            if let Err(e) = persist_atomic(path, state) {
                tracing::error!(path = %path.display(), error = %e, "failed to persist quota state");
            }
        }
    }
}

#[cfg(test)]
fn round_usd(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
fn rollover_if_needed(state: &mut QuotaState, current_month: &str) -> bool {
    if state.month != current_month {
        if !state.month.is_empty() {
            tracing::info!(
                previous_month = %state.month,
                new_month = %current_month,
                "rolling over Gemini monthly quota ledger"
            );
        }
        state.month = current_month.to_string();
        state.keys.clear();
        true
    } else {
        false
    }
}

#[cfg(test)]
fn persist_atomic(path: &Path, state: &QuotaState) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("tmp");
    let body = serde_json::to_string_pretty(state)?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn utc_year_month_known_dates() {
        // 2026-12-01T00:00:00Z = 1796083200
        let dec_2026 = UNIX_EPOCH + Duration::from_secs(1_796_083_200);
        assert_eq!(utc_year_month(dec_2026), (2026, "2026-12".to_string()));

        // 2027-01-01T00:00:00Z = 1798761600
        let jan_2027 = UNIX_EPOCH + Duration::from_secs(1_798_761_600);
        assert_eq!(utc_year_month(jan_2027), (2027, "2027-01".to_string()));
    }

    #[test]
    fn parse_gemini_keys_valid_and_redacted_debug() {
        let keys =
            parse_gemini_keys("ultra:38.0:AIzaSyUltraSecret, pro : 9.5 : AIzaSyProSecret, ")
                .unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].name, "ultra");
        assert_eq!(keys[0].monthly_limit_usd, 38.0);
        assert_eq!(keys[0].api_key, "AIzaSyUltraSecret");
        assert_eq!(keys[1].name, "pro");
        assert_eq!(keys[1].monthly_limit_usd, 9.5);
        assert_eq!(keys[1].api_key, "AIzaSyProSecret");

        let dbg = format!("{keys:?}");
        assert!(!dbg.contains("AIzaSyUltraSecret"));
        assert!(!dbg.contains("AIzaSyProSecret"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn parse_gemini_keys_rejects_invalid() {
        assert!(parse_gemini_keys("ultra:notanumber:key").is_err());
        assert!(parse_gemini_keys("ultra:-1.0:key").is_err());
        assert!(parse_gemini_keys("ultra:10.0:").is_err());
        assert!(parse_gemini_keys(":10.0:key").is_err());
    }

    #[tokio::test]
    async fn rollover_resets_spend_on_new_month() {
        let dir = std::env::temp_dir().join(format!(
            "vg-quota-rollover-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quota.json");

        let old_state = QuotaState {
            month: "2020-01".to_string(),
            keys: BTreeMap::from([(
                "ultra".to_string(),
                KeyUsage {
                    spent_usd: 38.0,
                    requests: 99,
                    input_tokens: 1000,
                    output_tokens: 2000,
                    exhausted_for_month: true,
                },
            )]),
        };
        std::fs::write(&path, serde_json::to_string(&old_state).unwrap()).unwrap();

        let tracker = QuotaTracker::load(
            vec![GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "secret".into(),
                monthly_limit_usd: 38.0,
            }],
            Some(path.clone()),
        );
        let eligible = tracker.eligible_keys(0.01).await;
        assert_eq!(eligible.len(), 1);
        assert_eq!(eligible[0].name, "ultra");
        let snap = tracker.snapshot().await;
        assert_eq!(snap["keys"][0]["spent_usd"], 0.0);
        assert_eq!(snap["keys"][0]["exhausted"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn key_priority_rollover_and_preflight() {
        let tracker = QuotaTracker::load(
            vec![
                GeminiKeyConfig {
                    name: "ultra".into(),
                    api_key: "k-ultra".into(),
                    monthly_limit_usd: 38.0,
                },
                GeminiKeyConfig {
                    name: "pro".into(),
                    api_key: "k-pro".into(),
                    monthly_limit_usd: 9.5,
                },
            ],
            None,
        );

        let k = tracker.eligible_keys(0.1).await;
        assert_eq!(k.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["ultra", "pro"]);

        // Spend 37.95 on ultra -> pre-flight for 0.10 should skip ultra and leave only pro.
        tracker.record_spend("ultra", 37.95, 100, 200).await;
        let k = tracker.eligible_keys(0.10).await;
        assert_eq!(k.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["pro"]);

        // Spend remaining 0.05 on ultra -> ultra exhausted.
        tracker.record_spend("ultra", 0.05, 10, 20).await;
        let k = tracker.eligible_keys(0.01).await;
        assert_eq!(k.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["pro"]);

        // Spend full 9.50 on pro -> none eligible.
        tracker.record_spend("pro", 9.50, 50, 100).await;
        let k = tracker.eligible_keys(0.001).await;
        assert!(k.is_empty());
    }

    #[tokio::test]
    async fn mark_exhausted_skips_key_and_persists_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "vg-quota-persist-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quota.json");

        let keys = vec![
            GeminiKeyConfig {
                name: "ultra".into(),
                api_key: "secret-ultra".into(),
                monthly_limit_usd: 38.0,
            },
            GeminiKeyConfig {
                name: "pro".into(),
                api_key: "secret-pro".into(),
                monthly_limit_usd: 9.5,
            },
        ];

        let tracker = QuotaTracker::load(keys.clone(), Some(path.clone()));
        tracker.record_spend("ultra", 1.25, 1000, 5000).await;
        tracker.mark_exhausted("ultra").await;

        let reloaded = QuotaTracker::load(keys, Some(path.clone()));
        let eligible = reloaded.eligible_keys(0.01).await;
        assert_eq!(eligible.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["pro"]);

        let snap = reloaded.snapshot().await;
        let snap_text = snap.to_string();
        assert!(!snap_text.contains("secret-ultra"));
        assert!(!snap_text.contains("secret-pro"));
        assert_eq!(snap["keys"][0]["spent_usd"], 1.25);
        assert_eq!(snap["keys"][0]["exhausted"], true);
        assert_eq!(snap["keys"][1]["exhausted"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
