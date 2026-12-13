//! Settings of the command line tool, kept in a small TOML file.

use std::{fs, path::PathBuf};

use anyhow::{Context, Result, bail};
use drawer_core::region::Region;
use serde::{Deserialize, Serialize};

/// The settings.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// Region of the user's Wii, for the region check.
    pub console: Option<Region>,
    /// Language for game titles and covers from GameTDB, such as `NL`. English when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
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

/// A GameTDB language code (two to four letters, such as `NL` or `ZHTW`), or `none` to reset.
pub fn parse_language(code: &str) -> Result<Option<String>> {
    let code = code.trim();
    if code.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if !(2..=4).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        bail!("{code} is no language code: use one such as nl, en, de, fr, es, it, ja or ko");
    }
    Ok(Some(code.to_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes() {
        assert_eq!(parse_language("nl").unwrap().as_deref(), Some("NL"));
        assert_eq!(parse_language(" zhtw ").unwrap().as_deref(), Some("ZHTW"));
        assert_eq!(parse_language("None").unwrap(), None);
        assert!(parse_language("x").is_err());
        assert!(parse_language("../x").is_err());
        assert!(parse_language("dutch").is_err());
    }

    #[test]
    fn old_settings_without_language_still_load() {
        let cfg: Config = toml::from_str("console = \"pal\"\n").unwrap();
        assert_eq!(cfg.language, None);
        assert!(!toml::to_string(&cfg).unwrap().contains("language"));
    }
}
