use crate::errors::ConetsError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    pub gemini_api_key: Option<String>,
    pub openai_api_key: Option<String>,
    #[serde(default)]
    pub openai_auth_type: Option<String>,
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
        #[cfg(test)]
        {
            if let Ok(custom) = std::env::var("CONETS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }
            if let Ok(custom) = std::env::var("CUNETS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }
            return std::env::temp_dir().join("conets_test_default_config.json");
        }

        #[cfg(not(test))]
        {
            if let Ok(custom) = std::env::var("CONETS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }
            if let Ok(custom) = std::env::var("CUNETS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }

            if let Ok(home) = std::env::var("HOME") {
                let cunets_path = PathBuf::from(&home)
                    .join(".config")
                    .join("cunets")
                    .join("config.json");
                if cunets_path.exists() {
                    return cunets_path;
                }
                let conets_path = PathBuf::from(&home)
                    .join(".config")
                    .join("conets")
                    .join("config.json");
                if conets_path.exists() {
                    return conets_path;
                }
                // If neither file exists yet, check directory preference
                let conets_dir = PathBuf::from(&home).join(".config").join("conets");
                if conets_dir.exists() {
                    conets_path
                } else {
                    cunets_path
                }
            } else if Path::new(".cunets/config.json").exists() {
                PathBuf::from(".cunets").join("config.json")
            } else {
                PathBuf::from(".conets").join("config.json")
            }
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
        if let Ok(key) = std::env::var("OPENAI_API_KEY")
            .or_else(|_| std::env::var("CHATGPT_API_KEY"))
            .or_else(|_| std::env::var("OPENAI_ACCESS_TOKEN"))
            .or_else(|_| std::env::var("CHATGPT_ACCESS_TOKEN"))
        {
            if !key.trim().is_empty() {
                cfg.openai_api_key = Some(key);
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

        // If a file already exists on disk, merge existing non-empty values
        // so that saving a partially initialized config never wipes existing keys!
        let to_save = if path.exists() {
            if let Ok(existing) = Self::load_from_file(path) {
                let mut merged = existing;
                if self.gemini_api_key.is_some() {
                    merged.gemini_api_key = self.gemini_api_key.clone();
                }
                if self.openai_api_key.is_some() {
                    merged.openai_api_key = self.openai_api_key.clone();
                }
                if self.openai_auth_type.is_some() {
                    merged.openai_auth_type = self.openai_auth_type.clone();
                }
                if self.openrouter_api_key.is_some() {
                    merged.openrouter_api_key = self.openrouter_api_key.clone();
                }
                if self.mistral_api_key.is_some() {
                    merged.mistral_api_key = self.mistral_api_key.clone();
                }
                if self.default_provider.is_some() {
                    merged.default_provider = self.default_provider.clone();
                }
                if self.default_model.is_some() {
                    merged.default_model = self.default_model.clone();
                }
                if self.verification_enabled.is_some() {
                    merged.verification_enabled = self.verification_enabled;
                }
                if self.verification_max_repair_rounds.is_some() {
                    merged.verification_max_repair_rounds = self.verification_max_repair_rounds;
                }
                if self.verification_timeout_secs.is_some() {
                    merged.verification_timeout_secs = self.verification_timeout_secs;
                }
                if self.verification_total_timeout_secs.is_some() {
                    merged.verification_total_timeout_secs = self.verification_total_timeout_secs;
                }
                if self.verification_sandbox_mode.is_some() {
                    merged.verification_sandbox_mode = self.verification_sandbox_mode.clone();
                }
                if self.verification_network_enabled.is_some() {
                    merged.verification_network_enabled = self.verification_network_enabled;
                }
                merged
            } else {
                self.clone()
            }
        } else {
            self.clone()
        };

        let json = serde_json::to_string_pretty(&to_save)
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

    pub fn set_key_to(
        &mut self,
        path: &Path,
        provider: &str,
        key: String,
    ) -> Result<(), ConetsError> {
        match provider.to_lowercase().as_str() {
            "gemini" => self.gemini_api_key = Some(key),
            "openai" | "chatgpt" => self.openai_api_key = Some(key),
            "openrouter" => self.openrouter_api_key = Some(key),
            "mistral" => self.mistral_api_key = Some(key),
            _ => {
                return Err(ConetsError::ConfigError(format!(
                    "Unsupported provider: {}. Supported providers are gemini, openai, openrouter, mistral",
                    provider
                )))
            }
        }
        self.save_to(path)
    }

    pub fn set_key(&mut self, provider: &str, key: String) -> Result<(), ConetsError> {
        self.set_key_to(&Self::default_config_path(), provider, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn test_config_save_and_load() {
        let file = NamedTempFile::new().unwrap();
        let path = file.path();

        let mut config = Config::default();
        config.gemini_api_key = Some("test_gemini_key".to_string());
        config.openai_api_key = Some("test_openai_key".to_string());
        config.default_provider = Some("gemini".to_string());
        config.default_model = Some("gemini-2.5-flash".to_string());

        config.save_to(path).unwrap();

        let loaded = Config::load_from_file(path).unwrap();
        assert_eq!(loaded.gemini_api_key, Some("test_gemini_key".to_string()));
        assert_eq!(loaded.openai_api_key, Some("test_openai_key".to_string()));
        assert_eq!(loaded.default_provider, Some("gemini".to_string()));
        assert_eq!(loaded.default_model, Some("gemini-2.5-flash".to_string()));
    }

    #[test]
    fn test_config_set_key() {
        let file = NamedTempFile::new().unwrap();
        let path = file.path();

        let mut config = Config::default();
        config
            .set_key_to(path, "gemini", "my_key".to_string())
            .unwrap();

        assert_eq!(config.gemini_api_key, Some("my_key".to_string()));

        config
            .set_key_to(path, "openai", "my_openai_key".to_string())
            .unwrap();
        assert_eq!(config.openai_api_key, Some("my_openai_key".to_string()));

        assert!(config
            .set_key_to(path, "invalid_prov", "key".to_string())
            .is_err());
    }

    #[test]
    fn test_config_save_merges_without_wiping() {
        let file = NamedTempFile::new().unwrap();
        let path = file.path();

        // 1. Initial config with mistral and openai
        let mut initial = Config::default();
        initial.mistral_api_key = Some("initial_mistral_key".to_string());
        initial.openai_api_key = Some("initial_openai_key".to_string());
        initial.default_provider = Some("mistral".to_string());
        initial.save_to(path).unwrap();

        // 2. Separate session sets openrouter key without knowing mistral or openai keys
        let mut second = Config::default();
        second.openrouter_api_key = Some("new_openrouter_key".to_string());
        second.save_to(path).unwrap();

        // 3. Load merged config: all keys should still exist!
        let loaded = Config::load_from_file(path).unwrap();
        assert_eq!(
            loaded.mistral_api_key.as_deref(),
            Some("initial_mistral_key")
        );
        assert_eq!(loaded.openai_api_key.as_deref(), Some("initial_openai_key"));
        assert_eq!(
            loaded.openrouter_api_key.as_deref(),
            Some("new_openrouter_key")
        );
        assert_eq!(loaded.default_provider.as_deref(), Some("mistral"));
    }
}
