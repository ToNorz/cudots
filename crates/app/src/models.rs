//! The model catalog: built-in models and the live lists from each provider.

use crate::provider_setup::{build_provider, configured_key, find_provider};
use crate::ModelOption;
use cudots_core::{Config, CudotsError};
use providers::{ModelAccess, ModelInfo, Provider};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// How long a model access check is trusted before it is tried again.
const ACCESS_TTL_SECS: u64 = 24 * 60 * 60;

/// Provider id, model id and label.
const BUILT_IN: &[(&str, &str, &str)] = &[
    (
        "gemini",
        "gemini-3.1-flash-lite",
        "Fast, high-quota coding model (Recommended)",
    ),
    (
        "gemini",
        "gemini-2.5-flash",
        "Ultra-fast multimodal reasoning",
    ),
    ("gemini", "gemini-2.5-pro", "Deep reasoning and code review"),
    (
        "openai",
        "gpt-4o",
        "Flagship omni reasoning model (ChatGPT)",
    ),
    (
        "openai",
        "gpt-4o-mini",
        "Fast, lightweight multimodal model",
    ),
    (
        "openai",
        "o3-mini",
        "High-intelligence STEM/coding reasoning",
    ),
    ("openai", "o1", "Deep reasoning flagship model"),
    ("openai", "o1-mini", "Fast STEM reasoning model"),
    (
        "openrouter",
        "anthropic/claude-sonnet-5.5",
        "Primary coding model (Top reasoning)",
    ),
    (
        "openrouter",
        "deepseek/deepseek-chat",
        "High performance coding & reasoning",
    ),
    (
        "openrouter",
        "qwen/qwen-2.5-coder-32b-instruct",
        "Cost-efficient code generation",
    ),
    (
        "openrouter",
        "google/gemini-2.5-flash",
        "Fast multimodal exploration via OpenRouter",
    ),
    (
        "openrouter",
        "openai/gpt-4o",
        "Omni reasoning flagship model",
    ),
    (
        "openrouter",
        "openai/gpt-4o-mini",
        "Fast low-cost reasoning model",
    ),
    (
        "mistral",
        "codestral-latest",
        "Purpose-built coding model, 256k context",
    ),
    (
        "mistral",
        "mistral-large-latest",
        "High-reasoning flagship model, 128k context",
    ),
    (
        "mistral",
        "mistral-small-latest",
        "Low-cost exploration, 32k context",
    ),
];

/// Built-in models of the providers that have a key.
pub(crate) fn configured_models(config: &Config) -> Vec<ModelOption> {
    BUILT_IN
        .iter()
        .filter(|(provider, _, _)| configured_key(config, provider).is_some())
        .map(|(provider, model_id, label)| ModelOption {
            provider: provider.to_string(),
            model_id: model_id.to_string(),
            label: label.to_string(),
        })
        .collect()
}

/// Models returned for the configured API keys.
#[derive(Debug, Clone)]
pub(crate) struct LoadedModels {
    pub(crate) models: Vec<ModelOption>,
    /// Set when a provider could not be refreshed.
    pub(crate) note: Option<String>,
}

enum ProviderModels {
    Unconfigured,
    Ready(Vec<ModelInfo>),
    Failed(String),
}

/// Ask every configured provider for the chat models its API key can call.
/// Access checks are cached in `access_cache` so they run at most once a day.
pub(crate) async fn load_configured_models(config: &Config, access_cache: &Path) -> LoadedModels {
    if configured_models(config).is_empty() {
        return LoadedModels {
            models: Vec::new(),
            note: None,
        };
    }
    let mut cache = AccessCache::load(access_cache);
    let now = unix_now();
    let (openai, gemini, openrouter, mistral) = tokio::join!(
        list_provider(config, "openai", &cache, now),
        list_provider(config, "gemini", &cache, now),
        list_provider(config, "openrouter", &cache, now),
        list_provider(config, "mistral", &cache, now),
    );
    let results = [openai, gemini, openrouter, mistral].map(|(id, models, checks)| {
        if let Some((key, checks)) = checks {
            cache.keys.entry(key).or_default().extend(checks);
        }
        (id, models)
    });
    cache.save(access_cache, now);
    assemble_loaded_models(config, results)
}

/// New check results for one key: its cache entry name and model results.
type NewChecks = Option<(String, HashMap<String, Checked>)>;

async fn list_provider(
    config: &Config,
    id: &'static str,
    cache: &AccessCache,
    now: u64,
) -> (&'static str, ProviderModels, NewChecks) {
    let Some(key) = configured_key(config, id).map(|key| key.trim().to_string()) else {
        return (id, ProviderModels::Unconfigured, None);
    };
    let Some(provider) = build_provider(id, key.clone()) else {
        return (id, ProviderModels::Unconfigured, None);
    };
    match provider.list_models().await {
        Ok(models) => {
            let cache_key = access_cache_key(id, &key);
            let known = cache.fresh(&cache_key, now);
            let (models, checks) = keep_accessible(provider.as_ref(), models, &known, now).await;
            (id, ProviderModels::Ready(models), Some((cache_key, checks)))
        }
        Err(CudotsError::ProviderError(message)) => (id, ProviderModels::Failed(message), None),
        Err(err) => (id, ProviderModels::Failed(err.to_string()), None),
    }
}

/// Drops the models this key cannot call. Models with no fresh cached result
/// are tried, all at once; a model whose check cannot decide is kept.
async fn keep_accessible(
    provider: &dyn Provider,
    models: Vec<ModelInfo>,
    known: &HashMap<String, bool>,
    now: u64,
) -> (Vec<ModelInfo>, HashMap<String, Checked>) {
    let unchecked: Vec<&str> = models
        .iter()
        .map(|model| model.id.as_str())
        .filter(|id| !known.contains_key(*id))
        .collect();
    let answers =
        futures::future::join_all(unchecked.iter().map(|id| provider.check_model_access(id))).await;
    let checks: HashMap<String, Checked> = unchecked
        .into_iter()
        .zip(answers)
        .filter_map(|(id, access)| {
            let available = match access {
                ModelAccess::Available => true,
                ModelAccess::Unavailable => false,
                ModelAccess::Unknown => return None,
            };
            Some((id.to_string(), Checked { available, at: now }))
        })
        .collect();
    let models = models
        .into_iter()
        .filter(|model| {
            known
                .get(&model.id)
                .copied()
                .or_else(|| checks.get(&model.id).map(|check| check.available))
                .unwrap_or(true)
        })
        .collect();
    (models, checks)
}

/// Saved model access results, so each model is tried at most once a day
/// per key. Holds no secrets: keys are identified by a hash.
#[derive(Default, Serialize, Deserialize)]
struct AccessCache {
    /// `provider:key hash` → model id → result.
    keys: HashMap<String, HashMap<String, Checked>>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Checked {
    available: bool,
    /// Unix seconds.
    at: u64,
}

impl AccessCache {
    /// A missing or unreadable file is an empty cache.
    fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the cache without expired results. A failed write only means
    /// the checks run again next time.
    fn save(mut self, path: &Path, now: u64) {
        for checks in self.keys.values_mut() {
            checks.retain(|_, check| is_fresh(check, now));
        }
        self.keys.retain(|_, checks| !checks.is_empty());
        if let Ok(text) = serde_json::to_string_pretty(&self) {
            let _ = std::fs::write(path, text);
        }
    }

    fn fresh(&self, key: &str, now: u64) -> HashMap<String, bool> {
        self.keys
            .get(key)
            .into_iter()
            .flatten()
            .filter(|(_, check)| is_fresh(check, now))
            .map(|(model, check)| (model.clone(), check.available))
            .collect()
    }
}

fn is_fresh(check: &Checked, now: u64) -> bool {
    now.saturating_sub(check.at) < ACCESS_TTL_SECS
}

/// Names a key's cache entry without storing the key.
fn access_cache_key(provider: &str, key: &str) -> String {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{provider}:{:016x}", hasher.finish())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn assemble_loaded_models(
    config: &Config,
    results: [(&'static str, ProviderModels); 4],
) -> LoadedModels {
    let fallback = configured_models(config);
    let mut models = Vec::new();
    let mut notes = Vec::new();
    for (provider, result) in results {
        match result {
            ProviderModels::Unconfigured => {}
            ProviderModels::Ready(listed) => {
                if listed.is_empty() {
                    notes.push(format!(
                        "{} returned no chat models for this API key.",
                        provider_label(provider)
                    ));
                }
                models.extend(
                    listed
                        .into_iter()
                        .map(|info| option_from_info(provider, info)),
                );
            }
            ProviderModels::Failed(message) => {
                let message = truncate_line(&message, 120);
                notes.push(format!(
                    "{} could not be refreshed ({message}). Showing its built-in models.",
                    provider_label(provider),
                ));
                models.extend(
                    fallback
                        .iter()
                        .filter(|model| model.provider == provider)
                        .cloned(),
                );
            }
        }
    }
    LoadedModels {
        models,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    }
}

fn option_from_info(provider: &str, info: ModelInfo) -> ModelOption {
    ModelOption {
        label: option_label(&info),
        provider: provider.to_string(),
        model_id: info.id,
    }
}

fn option_label(info: &ModelInfo) -> String {
    if let Some(name) = info
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != info.id)
    {
        return truncate_line(name, 56);
    }
    if let Some(context) = info.context_length {
        return format!("{} context", format_tokens(context));
    }
    if let Some(description) = info
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return truncate_line(description, 56);
    }
    String::new()
}

fn format_tokens(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

fn truncate_line(text: &str, max_chars: usize) -> String {
    let line = text.lines().next().unwrap_or(text).trim();
    let mut short: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        short.push('…');
    }
    short
}

pub(crate) fn provider_label(provider: &str) -> &'static str {
    find_provider(provider).map_or("Provider", |choice| choice.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_model_options_filter_configured() {
        let mut config = Config {
            gemini_api_key: Some("test_key".to_string()),
            ..Default::default()
        };

        let configured = configured_models(&config);
        assert!(!configured.is_empty());
        assert!(configured.iter().all(|m| m.provider == "gemini"));

        config.openai_api_key = Some("openai_key".to_string());
        config.mistral_api_key = Some("   ".to_string());
        let configured = configured_models(&config);
        assert!(configured.iter().any(|m| m.provider == "gemini"));
        assert!(configured.iter().any(|m| m.provider == "openai"));
        assert!(!configured.iter().any(|m| m.provider == "openrouter"));
        assert!(!configured.iter().any(|m| m.provider == "mistral"));
    }

    /// Answers access checks from a table and records which models it was asked about.
    struct AccessTable {
        answers: HashMap<&'static str, ModelAccess>,
        asked: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl Provider for AccessTable {
        fn capabilities(&self) -> providers::ProviderCapabilities {
            providers::ProviderCapabilities {
                supports_tool_calling: true,
                supports_streaming: false,
                native_context_caching: false,
            }
        }

        async fn complete(
            &self,
            _: providers::CompletionRequest,
        ) -> Result<providers::CompletionResponse, CudotsError> {
            unreachable!("access checks never complete a chat")
        }

        async fn check_model_access(&self, model: &str) -> ModelAccess {
            self.asked.lock().unwrap().push(model.to_string());
            self.answers[model]
        }
    }

    fn info(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.to_string(),
            name: None,
            description: None,
            context_length: None,
        }
    }

    #[tokio::test]
    async fn only_models_the_key_can_call_are_kept_and_cached_ones_are_not_retried() {
        let provider = AccessTable {
            answers: HashMap::from([
                ("works", ModelAccess::Available),
                ("no-quota", ModelAccess::Unavailable),
                ("timed-out", ModelAccess::Unknown),
            ]),
            asked: Default::default(),
        };
        let known = HashMap::from([
            ("cached-yes".to_string(), true),
            ("cached-no".to_string(), false),
        ]);
        let models = ["works", "no-quota", "timed-out", "cached-yes", "cached-no"]
            .map(info)
            .to_vec();

        let (kept, checks) = keep_accessible(&provider, models, &known, 1_000).await;

        let kept: Vec<_> = kept.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(kept, ["works", "timed-out", "cached-yes"]);
        let mut asked = provider.asked.lock().unwrap().clone();
        asked.sort();
        assert_eq!(asked, ["no-quota", "timed-out", "works"]);
        // Only definite answers are remembered.
        assert!(checks["works"].available);
        assert!(!checks["no-quota"].available);
        assert!(!checks.contains_key("timed-out"));
    }

    #[test]
    fn access_cache_forgets_old_results_and_hides_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model_access.json");
        let key = access_cache_key("gemini", "secret-key-123");
        let mut cache = AccessCache::default();
        cache.keys.insert(
            key.clone(),
            HashMap::from([
                (
                    "old".to_string(),
                    Checked {
                        available: false,
                        at: 0,
                    },
                ),
                (
                    "new".to_string(),
                    Checked {
                        available: true,
                        at: ACCESS_TTL_SECS,
                    },
                ),
            ]),
        );
        cache.save(&path, ACCESS_TTL_SECS + 10);

        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("secret-key-123"));
        let fresh = AccessCache::load(&path).fresh(&key, ACCESS_TTL_SECS + 10);
        assert_eq!(fresh, HashMap::from([("new".to_string(), true)]));
    }

    #[test]
    fn live_catalog_replaces_the_builtin_list_and_keeps_failed_providers() {
        let config = Config {
            openai_api_key: Some("openai_key".to_string()),
            gemini_api_key: Some("gemini_key".to_string()),
            ..Default::default()
        };
        let openai_models = vec![
            ModelInfo {
                id: "gpt-5.1".to_string(),
                name: Some("GPT-5.1".to_string()),
                description: None,
                context_length: Some(256_000),
            },
            ModelInfo {
                id: "gpt-4.1-mini".to_string(),
                name: None,
                description: Some("small".to_string()),
                context_length: None,
            },
        ];
        let loaded = assemble_loaded_models(
            &config,
            [
                ("openai", ProviderModels::Ready(openai_models)),
                ("gemini", ProviderModels::Failed("HTTP 503".to_string())),
                ("openrouter", ProviderModels::Unconfigured),
                ("mistral", ProviderModels::Unconfigured),
            ],
        );

        assert_eq!(
            loaded
                .models
                .iter()
                .filter(|model| model.provider == "openai")
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-5.1", "gpt-4.1-mini"]
        );
        assert!(loaded
            .models
            .iter()
            .any(|model| model.provider == "gemini" && model.model_id == "gemini-2.5-pro"));
        assert!(!loaded
            .models
            .iter()
            .any(|model| model.provider == "openrouter"));
        assert!(loaded.note.unwrap().contains("Gemini"));
    }
}
