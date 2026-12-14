//! Settings shared by the `drawer` command and the Mac app, kept in a small TOML file.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, region::Region};

/// The settings.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    let home = std::env::var_os("HOME").ok_or_else(|| Error::Config("HOME is not set".into()))?;
    let home = PathBuf::from(home);
    if cfg!(target_os = "macos") {
        return Ok(home.join("Library/Application Support/Wii Disc Drawer/config.toml"));
    }
    let base =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    Ok(base.join("wii-disc-drawer/config.toml"))
}

/// Reads the settings from [`path`]; a missing file gives the defaults.
pub fn load() -> Result<Config> {
    load_from(&path()?)
}

/// Writes the settings to [`path`].
pub fn save(config: &Config) -> Result<()> {
    save_to(&path()?, config)
}

/// Reads the settings from `path`; a missing file gives the defaults.
pub fn load_from(path: &Path) -> Result<Config> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text)
            .map_err(|e| Error::Config(format!("reading {}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(Error::Config(format!("reading {}: {e}", path.display()))),
    }
}

/// Writes the settings to `path`, through a temporary file next to it, so the command and the
/// app never read half a file.
pub fn save_to(path: &Path, config: &Config) -> Result<()> {
    let text = toml::to_string(config).map_err(|e| Error::Config(e.to_string()))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = fs::write(&tmp, text).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| Error::Config(format!("writing {}: {e}", path.display())))
}

/// A GameTDB language code (two to four letters, such as `NL` or `ZHTW`), or `none` to reset.
pub fn parse_language(code: &str) -> Result<Option<String>> {
    let code = code.trim();
    if code.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if !(2..=4).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(Error::Config(format!(
            "{code} is no language code: use one such as nl, en, de, fr, es, it, ja or ko"
        )));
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

    #[test]
    fn saves_and_loads_through_a_file() {
        let dir = std::env::temp_dir().join(format!("drawer-config-{}", std::process::id()));
        let path = dir.join("nested/config.toml");
        assert_eq!(load_from(&path).unwrap(), Config::default());
        let cfg = Config { console: Some(Region::NtscU), language: Some("NL".into()) };
        save_to(&path, &cfg).unwrap();
        assert_eq!(load_from(&path).unwrap(), cfg);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn broken_file_is_an_error_not_the_defaults() {
        let dir = std::env::temp_dir().join(format!("drawer-config-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        fs::write(&path, "console = 12").unwrap();
        assert!(matches!(load_from(&path), Err(Error::Config(_))));
        fs::remove_dir_all(&dir).unwrap();
    }
}
