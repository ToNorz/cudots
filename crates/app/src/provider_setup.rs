//! Provider selection, API keys and their persistence.

use crate::{ProviderChoice, PROVIDERS};
use cudots_core::Config;
use providers::{GeminiProvider, MistralProvider, OpenAIProvider, OpenRouterProvider, Provider};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) const NOT_CONFIGURED: &str = "Not configured";
pub(crate) const NO_MODEL: &str = "None";

/// Where settings are read from and saved to.
#[derive(Debug, Clone)]
pub(crate) enum ConfigSource {
    /// The user's credentials file, with environment overrides and migration.
    User,
    /// Exactly this file. Used by tests.
    #[cfg_attr(not(test), allow(dead_code))]
    File(PathBuf),
}

impl ConfigSource {
    pub(crate) fn load(&self) -> Config {
        match self {
            ConfigSource::User => Config::load(),
            ConfigSource::File(path) => Config::load_from_file(path).unwrap_or_default(),
        }
    }

    pub(crate) fn path(&self) -> PathBuf {
        match self {
            ConfigSource::User => Config::default_config_path(),
            ConfigSource::File(path) => path.clone(),
        }
    }
}

/// The provider the next agent turn will use.
#[derive(Clone)]
pub(crate) struct ActiveProvider {
    pub(crate) provider: Arc<dyn Provider>,
    pub(crate) model: String,
}

/// Looks up a provider by id, ignoring case. `chatgpt` means `openai`.
pub(crate) fn find_provider(name: &str) -> Option<&'static ProviderChoice> {
    let name = name.trim().to_lowercase();
    let id = if name == "chatgpt" { "openai" } else { &name };
    PROVIDERS.iter().find(|choice| choice.id == id)
}

/// The saved key for a provider, if it is not blank.
pub(crate) fn configured_key<'a>(config: &'a Config, provider_id: &str) -> Option<&'a str> {
    let key = match provider_id {
        "openai" => &config.openai_api_key,
        "gemini" => &config.gemini_api_key,
        "openrouter" => &config.openrouter_api_key,
        "mistral" => &config.mistral_api_key,
        _ => return None,
    };
    key.as_deref().filter(|value| !value.trim().is_empty())
}

pub(crate) fn store_key(config: &mut Config, provider_id: &str, key: String) {
    match provider_id {
        "openai" => config.openai_api_key = Some(key),
        "gemini" => config.gemini_api_key = Some(key),
        "openrouter" => config.openrouter_api_key = Some(key),
        "mistral" => config.mistral_api_key = Some(key),
        _ => {}
    }
}

pub(crate) fn build_provider(provider_id: &str, key: String) -> Option<Arc<dyn Provider>> {
    let provider: Arc<dyn Provider> = match provider_id {
        "openai" => Arc::new(OpenAIProvider::new(key)),
        "gemini" => Arc::new(GeminiProvider::new(key)),
        "openrouter" => Arc::new(OpenRouterProvider::new(key)),
        "mistral" => Arc::new(MistralProvider::new(key)),
        _ => return None,
    };
    Some(provider)
}

/// The provider and model to start with. Same rules as the command line.
pub(crate) fn resolve_startup(config: &Config) -> Result<(&'static str, String), String> {
    let has_key = |name: &str| match find_provider(name) {
        // `my_key` is a placeholder value that must not select Gemini.
        Some(choice) => configured_key(config, choice.id)
            .is_some_and(|key| choice.id != "gemini" || key != "my_key"),
        None => false,
    };
    let first_with_key = || {
        ["openai", "gemini", "openrouter", "mistral"]
            .into_iter()
            .find(|id| has_key(id))
    };

    let requested = match config.default_provider.as_deref() {
        Some(preferred) if has_key(preferred) => preferred.to_string(),
        Some(preferred) => first_with_key()
            .map(str::to_string)
            .unwrap_or_else(|| preferred.to_string()),
        None => first_with_key().unwrap_or("gemini").to_string(),
    };

    let Some(choice) = find_provider(&requested) else {
        return Err(format!(
            "Unsupported provider: '{requested}'. Supported: openai, gemini, openrouter, mistral"
        ));
    };

    let model = match &config.default_model {
        Some(model) => {
            let mismatched = match choice.id {
                "gemini" => {
                    model.contains("claude")
                        || model.contains("mistral")
                        || model.contains("codestral")
                        || model.contains('/')
                }
                "mistral" => {
                    model.contains("gemini") || model.contains("claude") || model.contains('/')
                }
                "openrouter" => model.starts_with("gemini-") || model == "codestral-latest",
                _ => false,
            };
            if mismatched {
                choice.default_model.to_string()
            } else {
                model.clone()
            }
        }
        None => choice.default_model.to_string(),
    };

    Ok((choice.id, model))
}
