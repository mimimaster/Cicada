use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::contracts::{
    now_unix_secs, AiEventRecord, AiPricingMetaRow, PricingUpdateMode, AI_HTTP_CONNECT_TIMEOUT_SECS,
    AI_HTTP_MAX_RETRIES, AI_HTTP_RETRY_BASE_MS, AI_HTTP_TOTAL_TIMEOUT_SECS, AI_TIER_CACHE,
    AI_TIER_CUSTOM, AI_TIER_LIVE, AI_TIER_NONE, AI_TIER_REPORTED, AI_TIER_SEED,
};
use crate::storage::settings::{ensure_private_dir, set_private_file};

const PRICING_SEED_JSON: &str = include_str!("pricing_seed.json");
const MODELS_DEV_URL: &str = "https://models.dev/api.json";
const LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/models";

const CUSTOM_PRICING_FILE: &str = "custom-pricing.json";
const CACHE_MODELS_DEV: &str = "pricing-models-dev.json";
const CACHE_LITELLM: &str = "pricing-litellm.json";
const CACHE_OPENROUTER: &str = "pricing-openrouter.json";
const CACHE_CUSTOM_URL: &str = "pricing-custom-url.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelPrice {
    /// Price per 1M input tokens (USD).
    #[serde(rename = "in")]
    pub input_per_m: f64,
    /// Price per 1M output tokens (USD).
    #[serde(rename = "out")]
    pub output_per_m: f64,
    /// Price per 1M cache-read tokens (USD).
    #[serde(rename = "cr", default, skip_serializing_if = "Option::is_none")]
    pub cache_read_per_m: Option<f64>,
    /// Price per 1M 5m cache-write tokens (USD).
    #[serde(rename = "cw", default, skip_serializing_if = "Option::is_none")]
    pub cache_write_per_m: Option<f64>,
    /// Price per 1M 1h cache-write tokens (USD).
    #[serde(rename = "cw1h", default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h_per_m: Option<f64>,
    /// Optional >200K context tier pricing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over200k: Option<Box<ModelPrice>>,
}

impl ModelPrice {
    fn is_valid(&self) -> bool {
        self.input_per_m.is_finite()
            && self.input_per_m >= 0.0
            && self.output_per_m.is_finite()
            && self.output_per_m >= 0.0
            && self
                .cache_read_per_m
                .is_none_or(|v| v.is_finite() && v >= 0.0)
            && self
                .cache_write_per_m
                .is_none_or(|v| v.is_finite() && v >= 0.0)
            && self
                .cache_write_1h_per_m
                .is_none_or(|v| v.is_finite() && v >= 0.0)
    }

    pub fn compute_cost_usd(
        &self,
        input: i64,
        output: i64,
        cache_read: i64,
        cache_write: i64,
        cache_write_1h: i64,
        reasoning: i64,
    ) -> f64 {
        let total_ctx = input
            .max(0)
            .saturating_add(cache_read.max(0))
            .saturating_add(cache_write.max(0));
        let rate = if total_ctx > 200_000 {
            self.over200k.as_deref().unwrap_or(self)
        } else {
            self
        };

        let cw_1h = cache_write_1h.clamp(0, cache_write.max(0));
        let cw_5m = cache_write.max(0).saturating_sub(cw_1h);
        let cr_rate = rate.cache_read_per_m.unwrap_or(0.0);
        let cw_5m_rate = rate.cache_write_per_m.unwrap_or(0.0);
        let cw_1h_rate = rate
            .cache_write_1h_per_m
            .unwrap_or_else(|| if rate.cache_write_per_m.is_some() { rate.input_per_m * 2.0 } else { 0.0 });
        let out_tokens = output.max(0).saturating_add(reasoning.max(0));

        let per_m = |n: i64, p: f64| (n.max(0) as f64) * p / 1_000_000.0;
        per_m(input, rate.input_per_m)
            + per_m(out_tokens, rate.output_per_m)
            + per_m(cache_read, cr_rate)
            + per_m(cw_5m, cw_5m_rate)
            + per_m(cw_1h, cw_1h_rate)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFeed {
    updated_at: i64,
    models: HashMap<String, ModelPrice>,
}

#[derive(Debug, Deserialize)]
struct SeedFile {
    models: HashMap<String, ModelPrice>,
}

#[derive(Debug, Clone)]
pub struct PricingSnapshot {
    pub epoch: u64,
    pub version: String,
    pub custom: HashMap<String, ModelPrice>,
    pub live: HashMap<String, ModelPrice>,
    pub cache: HashMap<String, ModelPrice>,
    pub seed: HashMap<String, ModelPrice>,
    pub bare_custom: HashMap<String, ModelPrice>,
    pub bare_live: HashMap<String, ModelPrice>,
    pub bare_cache: HashMap<String, ModelPrice>,
    pub bare_seed: HashMap<String, ModelPrice>,
    pub meta: Vec<AiPricingMetaRow>,
}

impl PricingSnapshot {
    fn from_maps(
        epoch: u64,
        custom: HashMap<String, ModelPrice>,
        live: HashMap<String, ModelPrice>,
        cache: HashMap<String, ModelPrice>,
        seed: HashMap<String, ModelPrice>,
        meta: Vec<AiPricingMetaRow>,
    ) -> Self {
        let mut snap = Self {
            epoch,
            version: String::new(),
            custom,
            live,
            cache,
            seed,
            bare_custom: HashMap::new(),
            bare_live: HashMap::new(),
            bare_cache: HashMap::new(),
            bare_seed: HashMap::new(),
            meta,
        };
        snap.compute_version();
        snap
    }

    pub fn compute_version(&mut self) {
        self.bare_custom = build_bare_index(&self.custom);
        self.bare_live = build_bare_index(&self.live);
        self.bare_cache = build_bare_index(&self.cache);
        self.bare_seed = build_bare_index(&self.seed);

        let mut hasher = Sha256::new();
        hasher.update(b"cicada-pricing-v2");
        for (tag, map) in [
            ("L0", &self.custom),
            ("L1", &self.live),
            ("L2", &self.cache),
            ("L3", &self.seed),
        ] {
            hasher.update(tag.as_bytes());
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                hasher.update(k.as_bytes());
                if let Some(p) = map.get(k) {
                    hasher.update(p.input_per_m.to_bits().to_le_bytes());
                    hasher.update(p.output_per_m.to_bits().to_le_bytes());
                    hasher.update(p.cache_read_per_m.unwrap_or(-1.0).to_bits().to_le_bytes());
                    hasher.update(p.cache_write_per_m.unwrap_or(-1.0).to_bits().to_le_bytes());
                    hasher.update(p.cache_write_1h_per_m.unwrap_or(-1.0).to_bits().to_le_bytes());
                }
            }
        }
        let hex: String = hasher
            .finalize()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        self.version = hex;
    }

    /// Resolves `(price, tier_label)` strictly following L0 -> L1 -> L2 -> L3.
    /// Within each tier, tries exact provider-qualified keys first, then falls back to
    /// a PiWin-style bare `model_id` index (zero-cost subscription plans excluded,
    /// first-party providers ranked ahead of third-party resellers).
    /// Callers MUST check `L4_reported` first before invoking this function.
    pub fn lookup(&self, provider: &str, model_raw: &str, model_norm: &str) -> Option<(&ModelPrice, &'static str)> {
        let candidates = build_lookup_candidates(provider, model_raw, model_norm);
        for (map, bare_map, tier) in [
            (&self.custom, &self.bare_custom, AI_TIER_CUSTOM),
            (&self.live, &self.bare_live, AI_TIER_LIVE),
            (&self.cache, &self.bare_cache, AI_TIER_CACHE),
            (&self.seed, &self.bare_seed, AI_TIER_SEED),
        ] {
            if map.is_empty() {
                continue;
            }
            for cand in &candidates {
                if let Some(price) = map.get(cand.as_str()) {
                    return Some((price, tier));
                }
            }
            for cand in &candidates {
                let tail = cand.rsplit_once('/').map(|(_, t)| t).unwrap_or(cand.as_str());
                if let Some(price) = bare_map.get(tail) {
                    return Some((price, tier));
                }
            }
        }
        None
    }

    /// Prices one `AiEventRecord`. Preserves `L4_reported` verbatim (even `0.0`).
    /// Returns `(cost_usd, pricing_tier)`. Unknown pricing yields `(None, "none")`.
    pub fn price_event(&self, ev: &AiEventRecord, multiplier: f64) -> (Option<f64>, &'static str) {
        if ev.pricing_tier == AI_TIER_REPORTED && ev.cost_usd.is_some() {
            return (ev.cost_usd, AI_TIER_REPORTED);
        }
        let Some((price, tier)) = self.lookup(&ev.provider, &ev.model_raw, &ev.model_norm) else {
            return (None, AI_TIER_NONE);
        };
        let raw = price.compute_cost_usd(
            ev.input_tokens,
            ev.output_tokens,
            ev.cache_read_tokens,
            ev.cache_write_tokens,
            ev.cache_write_1h_tokens,
            ev.reasoning_tokens,
        );
        let factor = if multiplier.is_finite() && multiplier >= 0.0 {
            multiplier
        } else {
            1.0
        };
        let final_cost = raw * factor;
        if final_cost.is_finite() && final_cost >= 0.0 {
            (Some(final_cost), tier)
        } else {
            (None, AI_TIER_NONE)
        }
    }
}

pub struct PricingEngine {
    dir: PathBuf,
    epoch: AtomicU64,
    snapshot: RwLock<Arc<PricingSnapshot>>,
}

impl PricingEngine {
    pub fn new(data_dir: &Path) -> Self {
        let dir = data_dir.join("ai_engine");
        let _ = ensure_private_dir(&dir);

        let seed = load_seed_table();
        let custom = load_custom_pricing(&dir.join(CUSTOM_PRICING_FILE));
        let (cache, mut meta) = load_all_cached_feeds(&dir);
        meta.push(AiPricingMetaRow {
            source_name: "seed".to_string(),
            tier: AI_TIER_SEED.to_string(),
            model_count: seed.len() as i64,
            updated_at: 0,
            last_error: None,
        });
        if !custom.is_empty() {
            meta.push(AiPricingMetaRow {
                source_name: "custom".to_string(),
                tier: AI_TIER_CUSTOM.to_string(),
                model_count: custom.len() as i64,
                updated_at: now_unix_secs(),
                last_error: None,
            });
        }

        let snap = PricingSnapshot::from_maps(1, custom, HashMap::new(), cache, seed, meta);
        Self {
            dir,
            epoch: AtomicU64::new(1),
            snapshot: RwLock::new(Arc::new(snap)),
        }
    }

    pub fn custom_pricing_path(&self) -> PathBuf {
        self.dir.join(CUSTOM_PRICING_FILE)
    }

    pub fn snapshot(&self) -> Arc<PricingSnapshot> {
        self.snapshot
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|e| Arc::clone(&e.into_inner()))
    }

    pub fn reload_custom(&self) -> Result<bool, String> {
        let prev = self.snapshot();
        let next_epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let custom = load_custom_pricing(&self.custom_pricing_path());
        let mut meta: Vec<AiPricingMetaRow> = prev
            .meta
            .iter()
            .filter(|m| m.source_name != "custom")
            .cloned()
            .collect();
        if !custom.is_empty() {
            meta.push(AiPricingMetaRow {
                source_name: "custom".to_string(),
                tier: AI_TIER_CUSTOM.to_string(),
                model_count: custom.len() as i64,
                updated_at: now_unix_secs(),
                last_error: None,
            });
        }
        let next = PricingSnapshot::from_maps(
            next_epoch,
            custom,
            prev.live.clone(),
            prev.cache.clone(),
            prev.seed.clone(),
            meta,
        );
        let changed = next.version != prev.version;
        if self.epoch.load(Ordering::Acquire) == next_epoch {
            if let Ok(mut w) = self.snapshot.write() {
                *w = Arc::new(next);
            }
        }
        Ok(changed)
    }

    /// Refreshes L1 live catalogs via `ureq` with monotonic epoch protection.
    /// Individual source failures never erase existing L2 caches.
    pub fn refresh(
        &self,
        mode: PricingUpdateMode,
        ttl_secs: u64,
        force: bool,
        custom_url: Option<&str>,
        proxy_url: Option<&str>,
    ) -> Result<(bool, Vec<AiPricingMetaRow>), String> {
        if mode == PricingUpdateMode::OfflineTableOnly {
            let _ = self.reload_custom();
            return Ok((false, self.snapshot().meta.clone()));
        }
        if mode == PricingUpdateMode::ManualOnly && !force {
            return Ok((false, self.snapshot().meta.clone()));
        }

        let now = now_unix_secs();
        let req_epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let prev = self.snapshot();

        let mut live_merged = HashMap::new();
        let mut cache_merged = HashMap::new();
        let mut meta = Vec::new();

        let sources: Vec<(&str, &str, &str)> = {
            let mut v = vec![
                ("models.dev", MODELS_DEV_URL, CACHE_MODELS_DEV),
                ("litellm", LITELLM_URL, CACHE_LITELLM),
                ("openrouter", OPENROUTER_URL, CACHE_OPENROUTER),
            ];
            if let Some(url) = custom_url.map(str::trim).filter(|u| !u.is_empty()) {
                v.push(("custom_url", url, CACHE_CUSTOM_URL));
            }
            v
        };

        for (name, url, cache_file) in sources {
            let cache_path = self.dir.join(cache_file);
            let existing = load_cached_feed(&cache_path);
            let is_fresh = existing
                .as_ref()
                .is_some_and(|c| !force && now.saturating_sub(c.updated_at) < ttl_secs as i64);

            if is_fresh {
                if let Some(c) = existing {
                    let count = c.models.len() as i64;
                    let ts = c.updated_at;
                    cache_merged.extend(c.models);
                    meta.push(AiPricingMetaRow {
                        source_name: name.to_string(),
                        tier: AI_TIER_CACHE.to_string(),
                        model_count: count,
                        updated_at: ts,
                        last_error: None,
                    });
                }
                continue;
            }

            let fetched = fetch_pricing_source(name, url, proxy_url);
            match fetched {
                Ok(models) if !models.is_empty() => {
                    // Guard disk publish with monotonic epoch.
                    if self.epoch.load(Ordering::Acquire) == req_epoch {
                        let feed = CachedFeed {
                            updated_at: now,
                            models: models.clone(),
                        };
                        let _ = save_cached_feed(&cache_path, &feed);
                    }
                    let count = models.len() as i64;
                    live_merged.extend(models);
                    meta.push(AiPricingMetaRow {
                        source_name: name.to_string(),
                        tier: AI_TIER_LIVE.to_string(),
                        model_count: count,
                        updated_at: now,
                        last_error: None,
                    });
                }
                Ok(_) => {
                    if let Some(c) = existing {
                        let count = c.models.len() as i64;
                        let ts = c.updated_at;
                        cache_merged.extend(c.models);
                        meta.push(AiPricingMetaRow {
                            source_name: name.to_string(),
                            tier: AI_TIER_CACHE.to_string(),
                            model_count: count,
                            updated_at: ts,
                            last_error: Some("远端返回空价格表，保留本地缓存".to_string()),
                        });
                    } else {
                        meta.push(AiPricingMetaRow {
                            source_name: name.to_string(),
                            tier: AI_TIER_NONE.to_string(),
                            model_count: 0,
                            updated_at: 0,
                            last_error: Some("远端返回空价格表".to_string()),
                        });
                    }
                }
                Err(err) => {
                    if let Some(c) = existing {
                        let count = c.models.len() as i64;
                        let ts = c.updated_at;
                        cache_merged.extend(c.models);
                        meta.push(AiPricingMetaRow {
                            source_name: name.to_string(),
                            tier: AI_TIER_CACHE.to_string(),
                            model_count: count,
                            updated_at: ts,
                            last_error: Some(err),
                        });
                    } else {
                        meta.push(AiPricingMetaRow {
                            source_name: name.to_string(),
                            tier: AI_TIER_NONE.to_string(),
                            model_count: 0,
                            updated_at: 0,
                            last_error: Some(err),
                        });
                    }
                }
            }
        }

        let custom = load_custom_pricing(&self.custom_pricing_path());
        if !custom.is_empty() {
            meta.push(AiPricingMetaRow {
                source_name: "custom".to_string(),
                tier: AI_TIER_CUSTOM.to_string(),
                model_count: custom.len() as i64,
                updated_at: now,
                last_error: None,
            });
        }
        meta.push(AiPricingMetaRow {
            source_name: "seed".to_string(),
            tier: AI_TIER_SEED.to_string(),
            model_count: prev.seed.len() as i64,
            updated_at: 0,
            last_error: None,
        });

        // Reject stale responses if a newer refresh/reload started.
        if self.epoch.load(Ordering::Acquire) != req_epoch {
            return Ok((false, self.snapshot().meta.clone()));
        }

        let next = PricingSnapshot::from_maps(
            req_epoch,
            custom,
            live_merged,
            cache_merged,
            prev.seed.clone(),
            meta.clone(),
        );
        let changed = next.version != prev.version;
        if let Ok(mut w) = self.snapshot.write() {
            *w = Arc::new(next);
        }
        Ok((changed, meta))
    }
}

pub fn build_http_agent(proxy_url: Option<&str>) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(AI_HTTP_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(AI_HTTP_TOTAL_TIMEOUT_SECS));
    if let Some(p) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(proxy) = ureq::Proxy::new(p) {
            builder = builder.proxy(proxy);
        }
    }
    builder.build()
}

fn fetch_pricing_source(
    source_name: &str,
    url: &str,
    proxy_url: Option<&str>,
) -> Result<HashMap<String, ModelPrice>, String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("价格表 URL 仅支持 HTTP(S)".to_string());
    }
    let agent = build_http_agent(proxy_url);
    let mut last_err = String::new();
    for attempt in 0..AI_HTTP_MAX_RETRIES {
        match agent.get(url).call() {
            Ok(resp) => {
                let text = resp
                    .into_string()
                    .map_err(|e| format!("{source_name} 读取响应失败: {e}"))?;
                return match source_name {
                    "models.dev" => parse_models_dev_json(&text),
                    "litellm" => parse_litellm_json(&text),
                    "openrouter" => parse_openrouter_json(&text),
                    _ => parse_generic_pricing_json(&text),
                };
            }
            Err(ureq::Error::Status(code, _)) => {
                if code == 401 || code == 403 {
                    return Err(format!("{source_name} 鉴权失败 (HTTP {code})"));
                }
                last_err = format!("{source_name} HTTP {code}");
                if code < 500 && code != 429 {
                    return Err(last_err);
                }
            }
            Err(ureq::Error::Transport(_)) => {
                last_err = format!("{source_name} 网络连接失败");
            }
        }
        if attempt + 1 < AI_HTTP_MAX_RETRIES {
            let delay = AI_HTTP_RETRY_BASE_MS.saturating_mul(1_u64 << attempt);
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
    Err(last_err)
}

pub fn load_seed_table() -> HashMap<String, ModelPrice> {
    serde_json::from_str::<SeedFile>(PRICING_SEED_JSON)
        .map(|s| s.models.into_iter().filter(|(_, p)| p.is_valid()).collect())
        .unwrap_or_default()
}

pub fn load_custom_pricing(path: &Path) -> HashMap<String, ModelPrice> {
    let Ok(raw) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    parse_generic_pricing_json(&raw).unwrap_or_default()
}

fn load_all_cached_feeds(dir: &Path) -> (HashMap<String, ModelPrice>, Vec<AiPricingMetaRow>) {
    let mut merged = HashMap::new();
    let mut meta = Vec::new();
    for (name, file) in [
        ("models.dev", CACHE_MODELS_DEV),
        ("litellm", CACHE_LITELLM),
        ("openrouter", CACHE_OPENROUTER),
        ("custom_url", CACHE_CUSTOM_URL),
    ] {
        let path = dir.join(file);
        if let Some(feed) = load_cached_feed(&path) {
            meta.push(AiPricingMetaRow {
                source_name: name.to_string(),
                tier: AI_TIER_CACHE.to_string(),
                model_count: feed.models.len() as i64,
                updated_at: feed.updated_at,
                last_error: None,
            });
            merged.extend(feed.models);
        }
    }
    (merged, meta)
}

fn load_cached_feed(path: &Path) -> Option<CachedFeed> {
    let raw = fs::read_to_string(path).ok()?;
    let feed = serde_json::from_str::<CachedFeed>(&raw).ok()?;
    if feed.models.is_empty() {
        return None;
    }
    Some(feed)
}

fn save_cached_feed(path: &Path, feed: &CachedFeed) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string(feed).map_err(|e| format!("序列化价格缓存失败: {e}"))?;
    fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入价格缓存失败: {e}"))?;
    set_private_file(&tmp);
    fs::rename(&tmp, path).map_err(|e| format!("替换价格缓存失败: {e}"))?;
    set_private_file(path);
    Ok(())
}

fn parse_models_dev_json(raw: &str) -> Result<HashMap<String, ModelPrice>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析 models.dev JSON 失败: {e}"))?;
    let Some(obj) = val.as_object() else {
        return Err("models.dev 响应格式无效".to_string());
    };
    let mut out = HashMap::new();
    for (prov, pval) in obj {
        let Some(models) = pval.get("models").and_then(|v| v.as_object()) else {
            continue;
        };
        for (mid, mval) in models {
            let Some(cost) = mval.get("cost").and_then(|v| v.as_object()) else {
                continue;
            };
            let (Some(inp), Some(outp)) = (
                cost.get("input").and_then(|v| v.as_f64()),
                cost.get("output").and_then(|v| v.as_f64()),
            ) else {
                continue;
            };
            let over200k = cost.get("context_over_200k").and_then(|ov| {
                Some(Box::new(ModelPrice {
                    input_per_m: ov.get("input")?.as_f64()?,
                    output_per_m: ov.get("output")?.as_f64()?,
                    cache_read_per_m: ov.get("cache_read").and_then(|v| v.as_f64()),
                    cache_write_per_m: ov.get("cache_write").and_then(|v| v.as_f64()),
                    cache_write_1h_per_m: None,
                    over200k: None,
                }))
            });
            let price = ModelPrice {
                input_per_m: inp,
                output_per_m: outp,
                cache_read_per_m: cost.get("cache_read").and_then(|v| v.as_f64()),
                cache_write_per_m: cost.get("cache_write").and_then(|v| v.as_f64()),
                cache_write_1h_per_m: None,
                over200k,
            };
            if price.is_valid() {
                out.insert(format!("{}/{}", prov.to_ascii_lowercase(), mid.to_ascii_lowercase()), price);
            }
        }
    }
    Ok(out)
}

fn parse_litellm_json(raw: &str) -> Result<HashMap<String, ModelPrice>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析 LiteLLM JSON 失败: {e}"))?;
    let Some(obj) = val.as_object() else {
        return Err("LiteLLM 响应格式无效".to_string());
    };
    let mut out = HashMap::new();
    for (k, v) in obj {
        let lower = k.to_ascii_lowercase();
        if lower.starts_with("github_copilot/") || lower == "sample_spec" {
            continue;
        }
        let (Some(inp), Some(outp)) = (
            v.get("input_cost_per_token").and_then(|x| x.as_f64()),
            v.get("output_cost_per_token").and_then(|x| x.as_f64()),
        ) else {
            continue;
        };
        if inp == 0.0 && outp == 0.0 {
            continue;
        }
        let price = ModelPrice {
            input_per_m: inp * 1_000_000.0,
            output_per_m: outp * 1_000_000.0,
            cache_read_per_m: v
                .get("cache_read_input_token_cost")
                .and_then(|x| x.as_f64())
                .map(|x| x * 1_000_000.0),
            cache_write_per_m: v
                .get("cache_creation_input_token_cost")
                .and_then(|x| x.as_f64())
                .map(|x| x * 1_000_000.0),
            cache_write_1h_per_m: v
                .get("cache_creation_input_token_cost_above_1hr")
                .and_then(|x| x.as_f64())
                .map(|x| x * 1_000_000.0),
            over200k: None,
        };
        if price.is_valid() {
            out.insert(lower, price);
        }
    }
    Ok(out)
}

fn parse_openrouter_json(raw: &str) -> Result<HashMap<String, ModelPrice>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析 OpenRouter JSON 失败: {e}"))?;
    let Some(items) = val.get("data").and_then(|v| v.as_array()) else {
        return Err("OpenRouter 响应格式无效".to_string());
    };
    let mut out = HashMap::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(p) = item.get("pricing") else {
            continue;
        };
        let parse_f = |k: &str| {
            p.get(k)
                .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()))
        };
        let (Some(inp), Some(outp)) = (parse_f("prompt"), parse_f("completion")) else {
            continue;
        };
        if inp < 0.0 || outp < 0.0 {
            continue;
        }
        let price = ModelPrice {
            input_per_m: inp * 1_000_000.0,
            output_per_m: outp * 1_000_000.0,
            cache_read_per_m: parse_f("input_cache_read").map(|x| x * 1_000_000.0),
            cache_write_per_m: parse_f("input_cache_write").map(|x| x * 1_000_000.0),
            cache_write_1h_per_m: None,
            over200k: None,
        };
        if price.is_valid() {
            out.insert(id.to_ascii_lowercase(), price);
        }
    }
    Ok(out)
}

fn parse_generic_pricing_json(raw: &str) -> Result<HashMap<String, ModelPrice>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("解析自定义价格 JSON 失败: {e}"))?;
    let models_obj = val
        .get("models")
        .and_then(|v| v.as_object())
        .or_else(|| val.as_object())
        .ok_or_else(|| "自定义价格 JSON 缺少 models 对象".to_string())?;
    let mut out = HashMap::new();
    for (k, v) in models_obj {
        let Some(obj) = v.as_object() else {
            continue;
        };
        let inp = obj
            .get("in")
            .or_else(|| obj.get("input_cost_per_million_tokens"))
            .and_then(|x| x.as_f64())
            .or_else(|| obj.get("input_cost_per_token").and_then(|x| x.as_f64()).map(|x| x * 1_000_000.0));
        let outp = obj
            .get("out")
            .or_else(|| obj.get("output_cost_per_million_tokens"))
            .and_then(|x| x.as_f64())
            .or_else(|| obj.get("output_cost_per_token").and_then(|x| x.as_f64()).map(|x| x * 1_000_000.0));
        let (Some(input_per_m), Some(output_per_m)) = (inp, outp) else {
            continue;
        };
        let cache_read_per_m = obj
            .get("cr")
            .or_else(|| obj.get("cache_read_input_token_cost_per_million_tokens"))
            .and_then(|x| x.as_f64())
            .or_else(|| obj.get("cache_read_input_token_cost").and_then(|x| x.as_f64()).map(|x| x * 1_000_000.0));
        let cache_write_per_m = obj
            .get("cw")
            .or_else(|| obj.get("cache_creation_input_token_cost_per_million_tokens"))
            .and_then(|x| x.as_f64())
            .or_else(|| obj.get("cache_creation_input_token_cost").and_then(|x| x.as_f64()).map(|x| x * 1_000_000.0));
        let cache_write_1h_per_m = obj
            .get("cw1h")
            .or_else(|| obj.get("cache_creation_1h_cost_per_million_tokens"))
            .and_then(|x| x.as_f64());
        let price = ModelPrice {
            input_per_m,
            output_per_m,
            cache_read_per_m,
            cache_write_per_m,
            cache_write_1h_per_m,
            over200k: None,
        };
        if price.is_valid() {
            out.insert(k.to_ascii_lowercase(), price);
        }
    }
    Ok(out)
}

fn provider_priority_rank(provider: &str) -> u8 {
    match provider {
        "anthropic" | "openai" | "google" | "deepseek" | "xai" | "moonshotai" | "moonshotai-cn"
        | "zai" | "alibaba" | "minimax" | "mistral" | "cohere" | "zhipu" => 0,
        "google-vertex" | "amazon-bedrock" | "azure" | "openrouter" | "fireworks" | "together"
        | "groq" | "ollama-cloud" => 1,
        _ => 2,
    }
}

/// Builds a deterministic bare `model_id` fallback map across all providers.
/// Skips zero-cost coding-plan entries so free bundle rows never hijack paid rates,
/// and prefers first-party providers over third-party resellers.
fn build_bare_index(map: &HashMap<String, ModelPrice>) -> HashMap<String, ModelPrice> {
    if map.is_empty() {
        return HashMap::new();
    }
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    let mut best: HashMap<String, (u8, ModelPrice)> = HashMap::new();
    for key in keys {
        let Some(price) = map.get(key) else {
            continue;
        };
        if price.input_per_m <= 0.0 && price.output_per_m <= 0.0 {
            continue;
        }
        let (prov, bare) = key.rsplit_once('/').unwrap_or(("", key.as_str()));
        if bare.is_empty() {
            continue;
        }
        let rank = if prov.is_empty() {
            0
        } else {
            provider_priority_rank(prov)
        };
        for target in [bare.to_string(), normalize_model_name(bare)] {
            if target.is_empty() {
                continue;
            }
            let replace = match best.get(&target) {
                None => true,
                Some((prev_rank, _)) => rank < *prev_rank,
            };
            if replace {
                best.insert(target, (rank, price.clone()));
            }
        }
    }
    best.into_iter().map(|(k, (_, p))| (k, p)).collect()
}

fn canonicalize_variant(model: &str) -> Vec<String> {
    let mut out = Vec::new();
    let s = model.to_string();
    if !s.is_empty() {
        out.push(s.clone());
    }
    // Normalize reseller encodings such as `4p1` or `v4-1` -> `4.1` / `v4.1`.
    let dotted = s
        .replace("4p1", "4.1")
        .replace("v4-1", "v4.1")
        .replace("v3-2", "v3.2");
    if !dotted.is_empty() && !out.contains(&dotted) {
        out.push(dotted);
    }

    let cur_variants = out.clone();
    for base in &cur_variants {
        let mut trimmed = base.clone();
        loop {
            let mut changed = false;
            for suffix in [
                "-tiered-xhigh",
                "-tiered-high",
                "-tiered-medium",
                "-tiered-low",
                "-tiered",
                "-ultrafast",
                "-fast",
                "-xhigh",
                "-high",
                "-medium",
                "-low",
                "-max",
                "-thinking",
                "-free",
                "-n",
            ] {
                if let Some(b) = trimmed.strip_suffix(suffix) {
                    if b.len() >= 3 {
                        trimmed = b.to_string();
                        if !out.contains(&trimmed) {
                            out.push(trimmed.clone());
                        }
                        changed = true;
                        break;
                    }
                }
            }
            // Strip trailing 4-digit MMDD snapshot tags like `-1017`, `-1214`.
            if let Some((b, tail)) = trimmed.rsplit_once('-') {
                if b.len() >= 4
                    && tail.len() == 4
                    && tail.chars().all(|c| c.is_ascii_digit())
                    && b.chars().any(|c| c.is_ascii_alphabetic())
                {
                    trimmed = b.to_string();
                    if !out.contains(&trimmed) {
                        out.push(trimmed.clone());
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
    out
}

fn build_lookup_candidates(provider: &str, model_raw: &str, model_norm: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(24);
    let mut push_unique = |s: String| {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    };
    let prov = provider.trim().to_ascii_lowercase();
    let raw = model_raw.trim().to_ascii_lowercase();
    let norm = model_norm.trim().to_ascii_lowercase();

    if !prov.is_empty() {
        push_unique(format!("{prov}/{raw}"));
        push_unique(format!("{prov}/{norm}"));
    }
    push_unique(raw.clone());
    push_unique(norm.clone());

    let stripped_raw = strip_effort_and_date(&raw);
    let stripped_norm = strip_effort_and_date(&norm);
    if !prov.is_empty() {
        push_unique(format!("{prov}/{stripped_norm}"));
        push_unique(format!("{prov}/{stripped_raw}"));
    }
    push_unique(stripped_norm.clone());
    push_unique(stripped_raw.clone());

    let mut tails = Vec::new();
    for src in [&stripped_norm, &stripped_raw] {
        if let Some((_, tail)) = src.rsplit_once('/') {
            tails.push(tail.to_string());
        } else {
            tails.push(src.clone());
        }
    }
    let mut expanded_tails = Vec::new();
    for t in tails {
        for v in canonicalize_variant(&t) {
            if !expanded_tails.contains(&v) {
                expanded_tails.push(v);
            }
        }
    }

    for t in &expanded_tails {
        if !prov.is_empty() {
            push_unique(format!("{prov}/{t}"));
        }
        push_unique(t.clone());
    }
    // Common first-party vendor inferences for bare or reseller-prefixed model names.
    for t in &expanded_tails {
        let inferred = if t.starts_with("claude") {
            Some("anthropic")
        } else if t.starts_with("gpt")
            || t.starts_with("o1")
            || t.starts_with("o3")
            || t.starts_with("o4")
        {
            Some("openai")
        } else if t.starts_with("gemini") {
            Some("google")
        } else if t.starts_with("deepseek") {
            Some("deepseek")
        } else if t.starts_with("grok") {
            Some("xai")
        } else if t.starts_with("kimi") {
            Some("moonshotai")
        } else if t.starts_with("glm") {
            Some("zai")
        } else if t.starts_with("qwen") {
            Some("alibaba")
        } else if t.starts_with("minimax") {
            Some("minimax")
        } else if t.starts_with("mistral") {
            Some("mistral")
        } else {
            None
        };
        if let Some(vendor) = inferred {
            push_unique(format!("{vendor}/{t}"));
        }
    }
    out
}

pub fn normalize_model_name(model_raw: &str) -> String {
    let mut name = model_raw.trim().to_ascii_lowercase();
    if let Some((base, effort)) = name.strip_suffix(')').and_then(|s| s.rsplit_once('(')) {
        if matches!(
            effort,
            "minimal" | "low" | "medium" | "high" | "xhigh" | "auto" | "none"
        ) && !base.trim().is_empty()
        {
            name = base.trim().to_string();
        }
    }
    if let Some((base, suffix)) = name.rsplit_once('-') {
        if !base.is_empty() && suffix.len() == 8 && suffix.chars().all(|c| c.is_ascii_digit()) {
            name = base.to_string();
        }
    }
    if name.contains("claude") {
        let chars: Vec<char> = name.chars().collect();
        let mut s = String::with_capacity(name.len());
        for i in 0..chars.len() {
            if chars[i] == '.'
                && i > 0
                && i + 1 < chars.len()
                && chars[i - 1].is_ascii_digit()
                && chars[i + 1].is_ascii_digit()
            {
                s.push('-');
            } else {
                s.push(chars[i]);
            }
        }
        name = s;
    }
    name
}

fn strip_effort_and_date(model: &str) -> String {
    let mut s = normalize_model_name(model);
    for suffix in ["-xhigh", "-high", "-medium", "-low", "-max", "-thinking", "-free"] {
        if let Some(base) = s.strip_suffix(suffix) {
            if !base.is_empty() {
                s = base.to_string();
                break;
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_table_loads_and_matches_normalized_names() {
        let seed = load_seed_table();
        assert!(!seed.is_empty(), "embedded seed must contain models");
        let snap = PricingSnapshot::from_maps(
            1,
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            seed,
            Vec::new(),
        );
        let ev = AiEventRecord {
            provider: "anthropic".to_string(),
            model_raw: "claude-sonnet-4.6(high)".to_string(),
            model_norm: normalize_model_name("claude-sonnet-4.6(high)"),
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            cache_write_tokens: 100_000,
            cache_write_1h_tokens: 50_000,
            pricing_tier: AI_TIER_NONE.to_string(),
            ..Default::default()
        };
        let (cost, tier) = snap.price_event(&ev, 1.0);
        assert_eq!(tier, AI_TIER_SEED);
        assert!(cost.unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn custom_overrides_and_reported_cost_is_never_overwritten() {
        let mut custom = HashMap::new();
        custom.insert(
            "my-model".to_string(),
            ModelPrice {
                input_per_m: 10.0,
                output_per_m: 20.0,
                ..Default::default()
            },
        );
        let snap = PricingSnapshot::from_maps(
            1,
            custom,
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            Vec::new(),
        );

        let reported = AiEventRecord {
            model_raw: "my-model".to_string(),
            model_norm: "my-model".to_string(),
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cost_usd: Some(0.0),
            pricing_tier: AI_TIER_REPORTED.to_string(),
            ..Default::default()
        };
        assert_eq!(snap.price_event(&reported, 1.0), (Some(0.0), AI_TIER_REPORTED));

        let unpriced = AiEventRecord {
            model_raw: "my-model".to_string(),
            model_norm: "my-model".to_string(),
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            pricing_tier: AI_TIER_NONE.to_string(),
            ..Default::default()
        };
        assert_eq!(snap.price_event(&unpriced, 1.0), (Some(30.0), AI_TIER_CUSTOM));
    }

    #[test]
    fn bare_fallback_skips_zero_plans_prefers_first_party_and_normalizes_variants() {
        let mut live = HashMap::new();
        live.insert(
            "alibaba-token-plan-cn/deepseek-v4.1-flash".to_string(),
            ModelPrice {
                input_per_m: 0.0,
                output_per_m: 0.0,
                ..Default::default()
            },
        );
        live.insert(
            "random-reseller/deepseek-v4.1-flash".to_string(),
            ModelPrice {
                input_per_m: 9.0,
                output_per_m: 18.0,
                ..Default::default()
            },
        );
        live.insert(
            "deepseek/deepseek-v4.1-flash".to_string(),
            ModelPrice {
                input_per_m: 0.15,
                output_per_m: 0.6,
                ..Default::default()
            },
        );
        live.insert(
            "google/gemini-4-hydrogen".to_string(),
            ModelPrice {
                input_per_m: 1.0,
                output_per_m: 4.0,
                ..Default::default()
            },
        );
        live.insert(
            "ollama-cloud/kimi-k3".to_string(),
            ModelPrice {
                input_per_m: 3.0,
                output_per_m: 15.0,
                ..Default::default()
            },
        );
        let snap = PricingSnapshot::from_maps(
            1,
            HashMap::new(),
            live,
            HashMap::new(),
            HashMap::new(),
            Vec::new(),
        );

        let (p1, t1) = snap.lookup("magpie", "devin/deepseek-v4-1-flash-1017", "devin/deepseek-v4-1-flash-1017").unwrap();
        assert_eq!(t1, AI_TIER_LIVE);
        assert!((p1.input_per_m - 0.15).abs() < 1e-9);

        let (p2, _) = snap.lookup("deepseek", "nexus-plan/accounts/fireworks/routers/deepseek-v4p1-flash-1214-ultrafast", "nexus-plan/accounts/fireworks/routers/deepseek-v4p1-flash-1214-ultrafast").unwrap();
        assert!((p2.input_per_m - 0.15).abs() < 1e-9);

        let (p3, _) = snap.lookup("google", "gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen-tiered-high").unwrap();
        assert!((p3.input_per_m - 1.0).abs() < 1e-9);

        let (p4, _) = snap.lookup("magpie", "remote-magpie/kiro/kimi-k3", "remote-magpie/kiro/kimi-k3").unwrap();
        assert!((p4.input_per_m - 3.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_model_returns_none_not_zero() {
        let snap = PricingSnapshot::from_maps(
            1,
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            HashMap::new(),
            Vec::new(),
        );
        let ev = AiEventRecord {
            model_raw: "nonexistent-xyz".to_string(),
            model_norm: "nonexistent-xyz".to_string(),
            input_tokens: 1000,
            output_tokens: 500,
            pricing_tier: AI_TIER_NONE.to_string(),
            ..Default::default()
        };
        assert_eq!(snap.price_event(&ev, 1.0), (None, AI_TIER_NONE));
    }

    #[test]
    fn offline_mode_keeps_existing_cache() {
        let dir = std::env::temp_dir().join(format!("cicada-pricing-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let _engine = PricingEngine::new(&dir);
        let mut models = HashMap::new();
        models.insert(
            "cached-model".to_string(),
            ModelPrice {
                input_per_m: 2.0,
                output_per_m: 4.0,
                ..Default::default()
            },
        );
        save_cached_feed(
            &dir.join("ai_engine").join(CACHE_MODELS_DEV),
            &CachedFeed {
                updated_at: 1,
                models,
            },
        )
        .expect("save cache");
        let engine2 = PricingEngine::new(&dir);
        let (changed, meta) = engine2
            .refresh(PricingUpdateMode::OfflineTableOnly, 3600, false, None, None)
            .expect("offline refresh");
        assert!(!changed);
        assert!(meta.iter().any(|m| m.source_name == "models.dev"));
        assert!(engine2.snapshot().lookup("", "cached-model", "cached-model").is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_epoch_is_ignored_when_publishing() {
        let dir = std::env::temp_dir().join(format!("cicada-pricing-epoch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let engine = PricingEngine::new(&dir);
        let _ = engine.epoch.fetch_add(5, Ordering::AcqRel);
        let prev_ver = engine.snapshot().version.clone();
        // Calling reload_custom increments epoch cleanly and keeps consistency.
        let _ = engine.reload_custom().expect("reload");
        assert_eq!(engine.snapshot().version, prev_ver);
        let _ = fs::remove_dir_all(&dir);
    }
}
