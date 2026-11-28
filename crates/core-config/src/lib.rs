//! Configuration loaded from `~/.config/multipane-file-manager/config.toml`.
//!
//! Missing file or missing keys fall back to defaults, so a partial config
//! (or none at all) always works.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_DIR: &str = "multipane-file-manager";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub show_hidden: bool,
    /// Action name -> key accelerator (GTK syntax, e.g. `<Control>h`).
    pub keybindings: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        let keybindings = [
            ("toggle_hidden", "<Control>h"),
            ("parent_dir", "BackSpace"),
            ("switch_pane", "Tab"),
            ("copy", "F5"),
            ("move", "F6"),
            ("make_dir", "F7"),
            ("delete", "F8"),
            ("delete_permanent", "<Shift>F8"),
            ("rename", "F2"),
            ("new_tab", "<Control>t"),
            ("close_tab", "<Control>w"),
            ("next_tab", "<Control>Page_Down"),
            ("prev_tab", "<Control>Page_Up"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        Self { show_hidden: false, keybindings }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(toml::de::Error),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "cannot read config: {e}"),
            ConfigError::Parse(e) => write!(f, "invalid config: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let mut cfg = Config::default();
        let user: PartialConfig = toml::from_str(text).map_err(ConfigError::Parse)?;
        if let Some(v) = user.show_hidden {
            cfg.show_hidden = v;
        }
        // User keybindings override individual defaults instead of replacing all of them.
        cfg.keybindings.extend(user.keybindings.unwrap_or_default());
        Ok(cfg)
    }

    /// Loads the config at `path`; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ConfigError::Io(e)),
        }
    }

    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join(APP_DIR).join("config.toml"))
    }
}

#[derive(Deserialize)]
struct PartialConfig {
    show_hidden: Option<bool>,
    keybindings: Option<BTreeMap<String, String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_gives_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn user_values_override_defaults_individually() {
        let cfg = Config::parse(
            "show_hidden = true\n[keybindings]\nparent_dir = \"<Alt>Up\"\nnew_action = \"F9\"\n",
        )
        .unwrap();
        assert!(cfg.show_hidden);
        assert_eq!(cfg.keybindings["parent_dir"], "<Alt>Up");
        assert_eq!(cfg.keybindings["toggle_hidden"], "<Control>h");
        assert_eq!(cfg.keybindings["new_action"], "F9");
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(Config::parse("show_hidden = [").is_err());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let cfg = Config::load(Path::new("/nonexistent/mpfm/config.toml")).unwrap();
        assert_eq!(cfg, Config::default());
    }
}
