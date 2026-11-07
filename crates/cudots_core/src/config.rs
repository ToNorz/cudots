use crate::errors::CudotsError;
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
    /// Active color theme slug. Missing values use Night.
    #[serde(default)]
    pub theme: Option<String>,
}

impl Config {
    pub fn default_config_path() -> PathBuf {
        #[cfg(test)]
        {
            if let Ok(custom) = std::env::var("CUDOTS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }
            return std::env::temp_dir().join("cudots_test_default_config.json");
        }

        #[cfg(not(test))]
        {
            if let Ok(custom) = std::env::var("CUDOTS_CONFIG_PATH") {
                return PathBuf::from(custom);
            }

            if let Ok(home) = std::env::var("HOME") {
                return Self::home_credentials_path(Path::new(&home));
            }

            PathBuf::from(".cudots").join("config.json")
        }
    }

    pub fn load() -> Self {
        let config_path = Self::default_config_path();
        let mut cfg = Self::load_from_file(&config_path).unwrap_or_default();

        // Older installs kept credentials in a visible `~/cudots` directory,
        // or under the former `conets` name. Copy any values that are not yet
        // in the hidden credentials file so an upgrade does not look like a
        // fresh install and ask the user to authenticate again.
        let mut migrated = false;
        let mut visible_credentials_to_remove = None;
        for legacy_path in Self::legacy_config_paths() {
            if legacy_path != config_path {
                if let Ok(legacy) = Self::load_from_file(&legacy_path) {
                    cfg.merge_missing_from(&legacy);
                    if legacy_path.exists() {
                        migrated = true;
                        if Self::is_visible_credentials_path(&legacy_path) {
                            visible_credentials_to_remove = Some(legacy_path);
                        }
                    }
                }
            }
        }

        // Environment variables are defaults only. A value explicitly saved
        // by the user in the UI must remain authoritative across launches.
        if cfg
            .gemini_api_key
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(key) = std::env::var("GEMINI_API_KEY") {
                if !key.trim().is_empty() {
                    cfg.gemini_api_key = Some(key);
                }
            }
        }
        if cfg
            .openai_api_key
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(key) = std::env::var("OPENAI_API_KEY")
                .or_else(|_| std::env::var("CHATGPT_API_KEY"))
                .or_else(|_| std::env::var("OPENAI_ACCESS_TOKEN"))
                .or_else(|_| std::env::var("CHATGPT_ACCESS_TOKEN"))
            {
                if !key.trim().is_empty() {
                    cfg.openai_api_key = Some(key);
                }
            }
        }
        if cfg
            .openrouter_api_key
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(key) = std::env::var("OPENROUTER_API_KEY") {
                if !key.trim().is_empty() {
                    cfg.openrouter_api_key = Some(key);
                }
            }
        }
        if cfg
            .mistral_api_key
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(key) = std::env::var("MISTRAL_API_KEY") {
                if !key.trim().is_empty() {
                    cfg.mistral_api_key = Some(key);
                }
            }
        }
        if cfg
            .default_provider
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(provider) = std::env::var("CUDOTS_DEFAULT_PROVIDER") {
                if !provider.trim().is_empty() {
                    cfg.default_provider = Some(provider);
                }
            }
        }
        if cfg
            .default_model
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Ok(model) = std::env::var("CUDOTS_DEFAULT_MODEL") {
                if !model.trim().is_empty() {
                    cfg.default_model = Some(model);
                }
            }
        }
        if let Ok(val) = std::env::var("CUDOTS_VERIFICATION_ENABLED") {
            if let Ok(b) = val.parse::<bool>() {
                cfg.verification_enabled = Some(b);
            }
        }
        if let Ok(val) = std::env::var("CUDOTS_VERIFICATION_MAX_REPAIR_ROUNDS") {
            if let Ok(n) = val.parse::<usize>() {
                cfg.verification_max_repair_rounds = Some(n);
            }
        }
        if let Ok(val) = std::env::var("CUDOTS_VERIFICATION_SANDBOX_MODE") {
            if !val.trim().is_empty() {
                cfg.verification_sandbox_mode = Some(val.trim().to_lowercase());
            }
        }
        if let Ok(val) = std::env::var("CUDOTS_VERIFICATION_NETWORK_ENABLED") {
            if let Ok(b) = val.parse::<bool>() {
                cfg.verification_network_enabled = Some(b);
            }
        }

        if migrated && cfg.save_to(&config_path).is_ok() {
            // Drop the visible copy only after the hidden file is written.
            if let Some(legacy) = visible_credentials_to_remove {
                Self::remove_visible_credentials_store(&legacy);
            }
        }

        cfg
    }

    /// `~/.cudots/credentials.json` — a hidden directory in the user's home.
    fn home_credentials_path(home: &Path) -> PathBuf {
        home.join(".cudots").join("credentials.json")
    }

    /// Previous location, `~/cudots/credentials.json`, which shows up in a
    /// normal directory listing.
    fn visible_credentials_path(home: &Path) -> PathBuf {
        home.join("cudots").join("credentials.json")
    }

    fn is_visible_credentials_path(path: &Path) -> bool {
        path.file_name()
            .is_some_and(|name| name == "credentials.json")
            && path
                .parent()
                .and_then(|dir| dir.file_name())
                .is_some_and(|name| name == "cudots")
    }

    fn remove_visible_credentials_store(legacy: &Path) {
        if !Self::is_visible_credentials_path(legacy) {
            return;
        }
        if legacy.exists() {
            let _ = fs::remove_file(legacy);
        }
        // Remove `~/cudots` only when this file was its last entry.
        if let Some(parent) = legacy.parent() {
            if parent.exists() {
                if let Ok(entries) = fs::read_dir(parent) {
                    if entries.count() == 0 {
                        let _ = fs::remove_dir(parent);
                    }
                }
            }
        }
    }

    fn legacy_config_paths() -> Vec<PathBuf> {
        #[cfg(not(test))]
        {
            if std::env::var_os("CUDOTS_CONFIG_PATH").is_some() {
                return Vec::new();
            }
            let Some(home) = std::env::var_os("HOME") else {
                return Vec::new();
            };
            let home = PathBuf::from(home);
            vec![
                // Most recent previous store. Listed first so its values win
                // over older filenames when several legacy files exist.
                Self::visible_credentials_path(&home),
                home.join(".cudots").join("config.json"),
                home.join(".config").join("cudots").join("config.json"),
                home.join(".config").join("conets").join("config.json"),
            ]
        }

        #[cfg(test)]
        {
            Vec::new()
        }
    }

    fn merge_missing_from(&mut self, other: &Self) {
        macro_rules! fill {
            ($field:ident) => {
                if self.$field.is_none() {
                    self.$field = other.$field.clone();
                }
            };
        }

        fill!(gemini_api_key);
        fill!(openai_api_key);
        fill!(openai_auth_type);
        fill!(openrouter_api_key);
        fill!(mistral_api_key);
        fill!(default_provider);
        fill!(default_model);
        fill!(verification_enabled);
        fill!(verification_max_repair_rounds);
        fill!(verification_timeout_secs);
        fill!(verification_total_timeout_secs);
        fill!(verification_sandbox_mode);
        fill!(verification_network_enabled);
        fill!(theme);
    }

    pub fn load_from_file(path: &Path) -> Result<Self, CudotsError> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let content = fs::read_to_string(path).map_err(|e| {
            CudotsError::ConfigError(format!("Failed to read configuration: {}", e.kind()))
        })?;

        let cfg: Config = serde_json::from_str(&content).map_err(|_| {
            CudotsError::ConfigError("Configuration file could not be parsed.".to_string())
        })?;

        Ok(cfg)
    }

    pub fn save(&self) -> Result<(), CudotsError> {
        self.save_to(&Self::default_config_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), CudotsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                CudotsError::ConfigError(format!(
                    "Failed to create configuration directory: {}",
                    e.kind()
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
                if self.theme.is_some() {
                    merged.theme = self.theme.clone();
                }
                merged
            } else {
                self.clone()
            }
        } else {
            self.clone()
        };

        let json = serde_json::to_string_pretty(&to_save)
            .map_err(|_| CudotsError::ConfigError("Failed to encode configuration.".to_string()))?;

        fs::write(path, json).map_err(|e| {
            CudotsError::ConfigError(format!("Failed to write configuration: {}", e.kind()))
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
    ) -> Result<(), CudotsError> {
        let key = key.trim().to_string();
        if key.is_empty() {
            return Err(CudotsError::ConfigError(
                "API key cannot be empty or whitespace".to_string(),
            ));
        }
        match provider.to_lowercase().as_str() {
            "gemini" => self.gemini_api_key = Some(key),
            "openai" | "chatgpt" => self.openai_api_key = Some(key),
            "openrouter" => self.openrouter_api_key = Some(key),
            "mistral" => self.mistral_api_key = Some(key),
            _ => {
                return Err(CudotsError::ConfigError(format!(
                    "Unsupported provider: {}. Supported providers are gemini, openai, openrouter, mistral",
                    provider
                )))
            }
        }
        self.save_to(path)
    }

    pub fn set_key(&mut self, provider: &str, key: String) -> Result<(), CudotsError> {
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

    #[test]
    fn test_saved_values_are_not_overridden_by_environment() {
        let file = NamedTempFile::new().unwrap();
        let path = file.path();

        let mut saved = Config::default();
        saved.openai_api_key = Some("saved-key".to_string());
        saved.default_provider = Some("openai".to_string());
        saved.save_to(path).unwrap();

        std::env::set_var("CUDOTS_CONFIG_PATH", path);
        std::env::set_var("OPENAI_API_KEY", "environment-key");
        std::env::set_var("CUDOTS_DEFAULT_PROVIDER", "gemini");

        let loaded = Config::load();

        assert_eq!(loaded.openai_api_key.as_deref(), Some("saved-key"));
        assert_eq!(loaded.default_provider.as_deref(), Some("openai"));

        std::env::remove_var("CUDOTS_CONFIG_PATH");
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("CUDOTS_DEFAULT_PROVIDER");
    }

    #[test]
    fn credentials_are_stored_in_a_hidden_home_directory() {
        let home = Path::new("/Users/example");
        let path = Config::home_credentials_path(home);
        assert_eq!(path, home.join(".cudots").join("credentials.json"));
        assert_ne!(path, Config::visible_credentials_path(home));
        assert!(path
            .parent()
            .and_then(|dir| dir.file_name())
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with('.')));
    }
}
