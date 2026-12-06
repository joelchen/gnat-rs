//! Application configuration, connection profiles, bookmarks, and custom user commands.

pub mod themes;
pub mod xdg;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use themes::DEFAULT_THEME;
pub use xdg::{config_dir, config_path, ensure_config_dir, resolve_config_dir};

/// Errors returned by configuration operations.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("reading config: {0}")]
    Read(#[from] std::io::Error),
    #[error("parsing config: {0}")]
    Yaml(#[from] serde_yaml::Error),
    #[error("no profiles configured")]
    NoProfiles,
    #[error("profile {0:?} not found")]
    ProfileNotFound(String),
    #[error("cannot delete active profile {0:?}")]
    DeleteActiveProfile(String),
}

/// Defines how custom user command output should be displayed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CommandOutputType {
    #[default]
    Log,
    Json,
    Streams,
    Consumers,
}

impl CommandOutputType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Json => "json",
            Self::Streams => "streams",
            Self::Consumers => "consumers",
        }
    }
}

/// User-configured shell command template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CommandConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    pub cmd: String,
    #[serde(default)]
    pub output: CommandOutputType,
    #[serde(default)]
    pub confirm: bool,
}

/// TLS connection settings for NATS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TLSConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cert: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ca: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_name: String,
    #[serde(default)]
    pub skip_verify: bool,
}

/// NATS connection profile settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionConfig {
    #[serde(default = "default_nats_url")]
    pub url: String,
    #[serde(default)]
    pub tls: TLSConfig,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub credentials: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nkey: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub domain: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commands: BTreeMap<String, CommandConfig>,
}

fn default_nats_url() -> String {
    "nats://localhost:4222".to_string()
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            url: default_nats_url(),
            tls: TLSConfig::default(),
            credentials: String::new(),
            token: String::new(),
            user: String::new(),
            password: String::new(),
            nkey: String::new(),
            domain: String::new(),
            commands: BTreeMap::new(),
        }
    }
}

/// Expands `$VAR` and `${VAR}` references in `input` using process environment variables,
/// plus leading `~/` home directory expansion.
pub fn expand_env_str(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let tilde_expanded = if let Some(rest) = input.strip_prefix("~/") {
        if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
            format!("{home}/{rest}")
        } else {
            input.to_string()
        }
    } else {
        input.to_string()
    };

    let mut out = String::with_capacity(tilde_expanded.len());
    let chars: Vec<char> = tilde_expanded.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            if chars[i + 1] == '{' {
                let mut end = i + 2;
                while end < chars.len() && chars[end] != '}' {
                    end += 1;
                }
                if end < chars.len() {
                    let var_name: String = chars[i + 2..end].iter().collect();
                    if let Ok(val) = env::var(&var_name) {
                        out.push_str(&val);
                    }
                    i = end + 1;
                    continue;
                }
            } else if chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_' {
                let mut end = i + 1;
                while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_')
                {
                    end += 1;
                }
                let var_name: String = chars[i + 1..end].iter().collect();
                if let Ok(val) = env::var(&var_name) {
                    out.push_str(&val);
                }
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

impl ConnectionConfig {
    /// Expands environment variables in sensitive and path fields.
    pub fn expand_env(&self) -> Self {
        Self {
            url: self.url.clone(),
            tls: TLSConfig {
                cert: expand_env_str(&self.tls.cert),
                key: expand_env_str(&self.tls.key),
                ca: expand_env_str(&self.tls.ca),
                server_name: self.tls.server_name.clone(),
                skip_verify: self.tls.skip_verify,
            },
            credentials: expand_env_str(&self.credentials),
            token: expand_env_str(&self.token),
            user: self.user.clone(),
            password: expand_env_str(&self.password),
            nkey: expand_env_str(&self.nkey),
            domain: self.domain.clone(),
            commands: self.commands.clone(),
        }
    }
}

/// Saved resource shortcut (`"stream"`, `"consumer"`, `"kv"`, `"object"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    #[serde(rename = "type")]
    pub resource_type: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stream: String,
}

/// Top-level `gnat` configuration persisted in `config.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_theme_string")]
    pub theme: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_profile: String,
    #[serde(default)]
    pub profiles: BTreeMap<String, ConnectionConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub commands: BTreeMap<String, CommandConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<Bookmark>,
}

fn default_theme_string() -> String {
    DEFAULT_THEME.to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self::default_config()
    }
}

impl Config {
    /// Returns a configuration populated with default values (`tokyonight-night`, `default` profile).
    pub fn default_config() -> Self {
        let mut profiles = BTreeMap::new();
        profiles.insert("default".to_string(), ConnectionConfig::default());
        Self {
            theme: DEFAULT_THEME.to_string(),
            active_profile: "default".to_string(),
            profiles,
            commands: BTreeMap::new(),
            bookmarks: Vec::new(),
        }
    }

    /// Reads the configuration file from the XDG path, or returns defaults if missing.
    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from_path(&config_path())
    }

    /// Reads the configuration file from `path`, returning defaults if it does not exist.
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default_config());
        }
        let data = fs::read_to_string(path)?;
        let mut cfg: Self = serde_yaml::from_str(&data)?;
        cfg.ensure_defaults();
        Ok(cfg)
    }

    /// Ensures at least one profile and a valid `active_profile` and `theme` exist.
    pub fn ensure_defaults(&mut self) {
        if self.theme.trim().is_empty() {
            self.theme = DEFAULT_THEME.to_string();
        }
        if self.profiles.is_empty() {
            self.profiles
                .insert("default".to_string(), ConnectionConfig::default());
            self.active_profile = "default".to_string();
        } else if self.active_profile.is_empty()
            || !self.profiles.contains_key(&self.active_profile)
        {
            if let Some(first_name) = self.profiles.keys().next().cloned() {
                self.active_profile = first_name;
            }
        }
    }

    /// Writes the configuration to the XDG `config.yaml` path.
    pub fn save(&self) -> Result<(), ConfigError> {
        ensure_config_dir()?;
        self.save_to_path(&config_path())
    }

    /// Writes the configuration to `path`.
    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml = serde_yaml::to_string(self)?;
        fs::write(path, yaml)?;
        Ok(())
    }

    /// Looks up a connection profile by name.
    pub fn get_profile(&self, name: &str) -> Option<ConnectionConfig> {
        self.profiles.get(name).cloned()
    }

    /// Returns the active profile name and its `ConnectionConfig`.
    pub fn get_active_profile(&self) -> (String, ConnectionConfig) {
        if self.profiles.is_empty() || self.active_profile.is_empty() {
            return ("default".to_string(), ConnectionConfig::default());
        }
        if let Some(profile) = self.profiles.get(&self.active_profile) {
            return (self.active_profile.clone(), profile.clone());
        }
        if let Some((name, cfg)) = self.profiles.iter().next() {
            return (name.clone(), cfg.clone());
        }
        ("default".to_string(), ConnectionConfig::default())
    }

    /// Sets the active profile by name.
    pub fn set_active_profile(&mut self, name: &str) -> Result<(), ConfigError> {
        if self.profiles.is_empty() {
            return Err(ConfigError::NoProfiles);
        }
        if !self.profiles.contains_key(name) {
            return Err(ConfigError::ProfileNotFound(name.to_string()));
        }
        self.active_profile = name.to_string();
        Ok(())
    }

    /// Inserts or updates a named connection profile.
    pub fn save_profile(&mut self, name: impl Into<String>, cfg: ConnectionConfig) {
        self.profiles.insert(name.into(), cfg);
    }

    /// Deletes a profile by name, refusing to delete the currently active profile.
    pub fn delete_profile(&mut self, name: &str) -> Result<(), ConfigError> {
        if !self.profiles.contains_key(name) {
            return Err(ConfigError::ProfileNotFound(name.to_string()));
        }
        if self.active_profile == name {
            return Err(ConfigError::DeleteActiveProfile(name.to_string()));
        }
        self.profiles.remove(name);
        Ok(())
    }

    /// Returns a sorted list of profile names.
    pub fn list_profiles(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }

    /// Returns `true` if a profile with `name` exists.
    pub fn profile_exists(&self, name: &str) -> bool {
        self.profiles.contains_key(name)
    }

    /// Merges global commands with profile-specific commands (profile overrides global).
    pub fn get_merged_commands(&self, profile_name: &str) -> BTreeMap<String, CommandConfig> {
        let mut merged = self.commands.clone();
        if let Some(profile) = self.profiles.get(profile_name) {
            for (k, v) in &profile.commands {
                merged.insert(k.clone(), v.clone());
            }
        }
        merged
    }

    /// Returns a sorted list of all command names available for `profile_name`.
    pub fn list_command_names(&self, profile_name: &str) -> Vec<String> {
        self.get_merged_commands(profile_name).into_keys().collect()
    }

    /// Adds a bookmark if it does not already exist; returns `true` if added.
    pub fn add_bookmark(&mut self, b: Bookmark) -> bool {
        if self.bookmarks.iter().any(|existing| {
            existing.resource_type == b.resource_type
                && existing.name == b.name
                && existing.stream == b.stream
        }) {
            return false;
        }
        self.bookmarks.push(b);
        true
    }

    /// Removes a bookmark by index if within bounds.
    pub fn remove_bookmark(&mut self, index: usize) {
        if index < self.bookmarks.len() {
            self.bookmarks.remove(index);
        }
    }

    /// Removes a bookmark matching `b`'s type, name, and stream; returns `true` if removed.
    pub fn remove_bookmark_match(&mut self, b: &Bookmark) -> bool {
        if let Some(idx) = self.bookmarks.iter().position(|existing| {
            existing.resource_type == b.resource_type
                && existing.name == b.name
                && existing.stream == b.stream
        }) {
            self.bookmarks.remove(idx);
            true
        } else {
            false
        }
    }
}
