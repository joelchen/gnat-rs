//! XDG Base Directory specification paths for `gnat`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Returns the configuration directory path following the XDG specification.
///
/// Priority: `$XDG_CONFIG_HOME/gnat` > `~/.config/gnat` > `~/.gnat`
pub fn config_dir() -> PathBuf {
    let xdg = env::var("XDG_CONFIG_HOME").ok();
    let home = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .ok()
        .map(PathBuf::from);
    resolve_config_dir(xdg.as_deref(), home.as_deref())
}

/// Resolves the configuration directory given optional `$XDG_CONFIG_HOME` and `$HOME` values.
pub fn resolve_config_dir(xdg_config_home: Option<&str>, home_dir: Option<&Path>) -> PathBuf {
    if let Some(xdg) = xdg_config_home
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("gnat");
    }

    let Some(home) = home_dir else {
        return PathBuf::from(".gnat");
    };

    let dot_config = home.join(".config");
    if dot_config.is_dir() {
        return dot_config.join("gnat");
    }

    home.join(".gnat")
}

/// Returns the full path to the `config.yaml` file.
pub fn config_path() -> PathBuf {
    config_dir().join("config.yaml")
}

/// Creates the configuration directory if it does not exist.
pub fn ensure_config_dir() -> io::Result<()> {
    fs::create_dir_all(config_dir())
}
