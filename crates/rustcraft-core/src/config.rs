//! User configuration: permissions, UI preferences and model providers.
//!
//! Configuration is stored as TOML in the platform config directory. API keys
//! are never written to disk: providers reference an environment variable name
//! (or the OS keychain in a later phase).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{error::CoreError, permissions::PermissionRules};

/// Root configuration document.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RustCraftConfig {
    #[serde(default)]
    pub permissions: PermissionRules,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub plugins: PluginsConfig,
}

/// Plugin preferences.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PluginsConfig {
    /// Plugin ids the user disabled (everything installed runs otherwise).
    #[serde(default)]
    pub disabled: Vec<String>,
}

/// UI preferences.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UiConfig {
    /// `dark` or `light` (dark is the default identity).
    pub theme: String,
    /// Restore the last workspace mode (IDE vs agent workspace).
    pub restore_workspace_mode: bool,
    /// Show the home screen when the application starts.
    #[serde(default = "default_true")]
    pub show_home: bool,
}

fn default_true() -> bool {
    true
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            restore_workspace_mode: true,
            show_home: true,
        }
    }
}

/// Agent and model provider settings.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Provider id of the default model, e.g. `ollama/llama3`.
    pub default_model: Option<String>,
    /// Configured providers. Credentials are referenced, never embedded.
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    /// Base URL of the OpenCode server used by the OpenCode AI backend.
    #[serde(default)]
    pub opencode_url: Option<String>,
    /// AI backend selected in the assistant.
    #[serde(default)]
    pub preferred_backend: ChatBackend,
}

/// Which AI backend the assistant talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatBackend {
    /// RustCraft's built-in agent and model providers.
    #[default]
    RustCraft,
    /// An external OpenCode server working on the same project.
    OpenCode,
}

impl ChatBackend {
    pub fn label(self) -> &'static str {
        match self {
            ChatBackend::RustCraft => "RustCraft",
            ChatBackend::OpenCode => "OpenCode",
        }
    }
}

/// A configured model provider.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// Stable id, e.g. `openrouter`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Base URL of an OpenAI-compatible endpoint.
    pub base_url: String,
    /// Environment variable holding the API key (empty for local servers).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Model identifiers known to be available for this provider.
    #[serde(default)]
    pub models: Vec<String>,
}

impl RustCraftConfig {
    /// Platform configuration directory: `<config dir>/RustCraft`.
    pub fn config_dir() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "rustcraft", "RustCraft")
            .map(|dirs| dirs.config_dir().to_path_buf())
    }

    /// Location of the configuration file: `<config dir>/RustCraft/config.toml`.
    pub fn default_path() -> Option<PathBuf> {
        Self::config_dir().map(|dir| dir.join("config.toml"))
    }

    /// Load configuration from `path`, returning defaults when it is absent.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(toml::from_str(&raw)?)
    }

    /// Save configuration to `path`, creating parent directories.
    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        fs::write(path, raw)?;
        Ok(())
    }

    /// Load from the platform config location, if it can be determined.
    pub fn load_default() -> Result<Self, CoreError> {
        match Self::default_path() {
            Some(path) => Self::load(&path),
            None => Ok(Self::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::Capability;

    #[test]
    fn roundtrips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut config = RustCraftConfig::default();
        config.agent.default_model = Some("ollama/llama3".into());
        config.agent.providers.push(ProviderConfig {
            id: "ollama".into(),
            name: "Ollama".into(),
            base_url: "http://localhost:11434/v1".into(),
            api_key_env: None,
            models: vec!["llama3".into()],
        });
        config.save(&path).unwrap();

        let loaded = RustCraftConfig::load(&path).unwrap();
        assert_eq!(loaded.agent.default_model.as_deref(), Some("ollama/llama3"));
        assert_eq!(loaded.agent.providers.len(), 1);
        assert_eq!(
            loaded.permissions.get(Capability::EditFiles),
            crate::permissions::PermissionLevel::Ask
        );
    }

    #[test]
    fn missing_file_yields_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let config = RustCraftConfig::load(&dir.path().join("nope.toml")).unwrap();
        assert_eq!(config.ui.theme, "dark");
    }
}
