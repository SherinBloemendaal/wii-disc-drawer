//! Settings of the command line tool, kept in a small TOML file.

use std::{fs, path::PathBuf};

use anyhow::{Context, Result};
use drawer_core::region::Region;
use serde::{Deserialize, Serialize};

/// The settings.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// Region of the user's Wii, for the region check.
    pub console: Option<Region>,
}

/// Where the settings live: `~/Library/Application Support/Wii Disc Drawer/config.toml` on
/// macOS, `$XDG_CONFIG_HOME/wii-disc-drawer/config.toml` elsewhere.
pub fn path() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let home = PathBuf::from(home);
    if cfg!(target_os = "macos") {
        return Ok(home.join("Library/Application Support/Wii Disc Drawer/config.toml"));
    }
    let base =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    Ok(base.join("wii-disc-drawer/config.toml"))
}

/// Reads the settings; a missing file gives the defaults.
pub fn load() -> Result<Config> {
    let path = path()?;
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("reading {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Writes the settings.
pub fn save(config: &Config) -> Result<()> {
    let path = path()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&path, toml::to_string(config)?)
        .with_context(|| format!("writing {}", path.display()))
}
