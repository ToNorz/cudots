//! The model catalog: built-in models and the live lists from each provider.

use crate::provider_setup::{build_provider, configured_key, find_provider};
use crate::ModelOption;
use cudots_core::{Config, CudotsError};
use providers::ModelInfo;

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
pub(crate) async fn load_configured_models(config: &Config) -> LoadedModels {
    if configured_models(config).is_empty() {
        return LoadedModels {
            models: Vec::new(),
            note: None,
        };
    }
    let (openai, gemini, openrouter, mistral) = tokio::join!(
        list_provider(config, "openai"),
        list_provider(config, "gemini"),
        list_provider(config, "openrouter"),
        list_provider(config, "mistral"),
    );
    assemble_loaded_models(config, [openai, gemini, openrouter, mistral])
}

async fn list_provider(config: &Config, id: &'static str) -> (&'static str, ProviderModels) {
    let provider =
        configured_key(config, id).and_then(|key| build_provider(id, key.trim().to_string()));
    let Some(provider) = provider else {
        return (id, ProviderModels::Unconfigured);
    };
    let result = match provider.list_models().await {
        Ok(models) => ProviderModels::Ready(models),
        Err(CudotsError::ProviderError(message)) => ProviderModels::Failed(message),
        Err(err) => ProviderModels::Failed(err.to_string()),
    };
    (id, result)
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
