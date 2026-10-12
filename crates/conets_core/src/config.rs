use crate::errors::ConetsError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    pub gemini_api_key: Option<String>,
    pub openrouter_api_key: Option<String>,
    pub mistral_api_key: Option<String>,
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    #[serde(default)]
    pub verification_enabled: Option<bool>,
    #[serde(default)]
    pub verification_max_repair_rounds: Option<usize>,
    #[serde(default)]
    pub verification_timeout_secs: Option<u64>,
    #[serde(default)]
    pub verification_total_timeout_secs: Option<u64>,
    #[serde(default)]
    pub verification_sandbox_mode: Option<String>,
    #[serde(default)]
    pub verification_network_enabled: Option<bool>,
}

impl Config {
    pub fn default_config_path() -> PathBuf {
        if let Ok(custom) = std::env::var("CONETS_CONFIG_PATH") {
            return PathBuf::from(custom);
        }

        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".config")
                .join("conets")
                .join("config.json")
        } else {
            PathBuf::from(".conets").join("config.json")
        }
    }

    pub fn load() -> Self {
        let mut cfg = Self::load_from_file(&Self::default_config_path()).unwrap_or_default();

        // Environment variables take precedence if present
        if let Ok(key) = std::env::var("GEMINI_API_KEY") {
            if !key.trim().is_empty() {
                cfg.gemini_api_key = Some(key);
            }
        }
        if let Ok(key) = std::env::var("OPENROUTER_API_KEY") {
            if !key.trim().is_empty() {
                cfg.openrouter_api_key = Some(key);
            }
        }
        if let Ok(key) = std::env::var("MISTRAL_API_KEY") {
            if !key.trim().is_empty() {
                cfg.mistral_api_key = Some(key);
            }
        }
        if let Ok(provider) = std::env::var("CONETS_DEFAULT_PROVIDER") {
            if !provider.trim().is_empty() {
                cfg.default_provider = Some(provider);
            }
        }
        if let Ok(model) = std::env::var("CONETS_DEFAULT_MODEL") {
            if !model.trim().is_empty() {
                cfg.default_model = Some(model);
            }
        }
        if let Ok(val) = std::env::var("CONETS_VERIFICATION_ENABLED") {
            if let Ok(b) = val.parse::<bool>() {
                cfg.verification_enabled = Some(b);
            }
        }
        if let Ok(val) = std::env::var("CONETS_VERIFICATION_MAX_REPAIR_ROUNDS") {
            if let Ok(n) = val.parse::<usize>() {
                cfg.verification_max_repair_rounds = Some(n);
            }
        }
        if let Ok(val) = std::env::var("CONETS_VERIFICATION_SANDBOX_MODE") {
            if !val.trim().is_empty() {
                cfg.verification_sandbox_mode = Some(val.trim().to_lowercase());
            }
        }
        if let Ok(val) = std::env::var("CONETS_VERIFICATION_NETWORK_ENABLED") {
            if let Ok(b) = val.parse::<bool>() {
                cfg.verification_network_enabled = Some(b);
            }
        }

        cfg
    }

    pub fn load_from_file(path: &Path) -> Result<Self, ConetsError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path).map_err(|e| {
            ConetsError::ConfigError(format!(
                "Failed to read config file {}: {}",
                path.display(),
                e
            ))
        })?;

        let cfg: Config = serde_json::from_str(&content).map_err(|e| {
            ConetsError::ConfigError(format!("Invalid config JSON in {}: {}", path.display(), e))
        })?;

        Ok(cfg)
    }

    pub fn save(&self) -> Result<(), ConetsError> {
        self.save_to(&Self::default_config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConetsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                ConetsError::ConfigError(format!(
                    "Failed to create config directory {}: {}",
                    parent.display(),
                    e
                ))
            })?;
        }

        let json = serde_json::to_string_pretty(self)
            .map_err(|e| ConetsError::ConfigError(format!("Serialization error: {}", e)))?;

        fs::write(path, json).map_err(|e| {
            ConetsError::ConfigError(format!(
                "Failed to write config file {}: {}",
                path.display(),
                e
            ))
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }

        Ok(())
    }

    pub fn set_key(&mut self, provider: &str, key: String) -> Result<(), ConetsError> {
        match provider.to_lowercase().as_str() {
            "gemini" => self.gemini_api_key = Some(key),
            "openrouter" => self.openrouter_api_key = Some(key),
            "mistral" => self.mistral_api_key = Some(key),
            other => {
                return Err(ConetsError::ConfigError(format!(
                    "Unsupported provider '{}'. Supported: gemini, openrouter, mistral",
                    other
                )));
            }
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_save_and_load() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_path = temp_dir.path().join("config.json");

        let config = Config {
            gemini_api_key: Some("test_gemini_key".to_string()),
            default_provider: Some("gemini".to_string()),
            verification_enabled: Some(true),
            verification_max_repair_rounds: Some(3),
            ..Default::default()
        };

        config.save_to(&config_path).unwrap();

        let loaded = Config::load_from_file(&config_path).unwrap();
        assert_eq!(loaded.gemini_api_key.as_deref(), Some("test_gemini_key"));
        assert_eq!(loaded.default_provider.as_deref(), Some("gemini"));
        assert_eq!(loaded.verification_enabled, Some(true));
        assert_eq!(loaded.verification_max_repair_rounds, Some(3));
    }

    #[test]
    fn test_config_set_key() {
        let temp_dir = tempfile::tempdir().unwrap();
        let config_path = temp_dir.path().join("config.json");
        std::env::set_var("CONETS_CONFIG_PATH", &config_path);

        let mut config = Config::default();
        config
            .set_key("openrouter", "sk-or-v1-123".to_string())
            .unwrap();

        let loaded = Config::load_from_file(&config_path).unwrap();
        assert_eq!(loaded.openrouter_api_key.as_deref(), Some("sk-or-v1-123"));

        std::env::remove_var("CONETS_CONFIG_PATH");
    }
}
