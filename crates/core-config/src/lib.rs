//! Configuration loaded from `~/.config/multipane-file-manager/config.toml`.
//!
//! Missing file or missing keys fall back to defaults, so a partial config
//! (or none at all) always works.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_DIR: &str = "multipane-file-manager";

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn absolute_env(get: Env, name: &str) -> Option<PathBuf> {
    get(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The user's home folder. On Windows `USERPROFILE` wins over `HOME` (MSYS and
/// Git Bash set `HOME` to a path that is not a Windows path).
pub fn home_dir_from(get: Env, windows: bool) -> Option<PathBuf> {
    let non_empty = |name: &str| get(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
    if windows {
        non_empty("USERPROFILE").or_else(|| non_empty("HOME"))
    } else {
        non_empty("HOME")
    }
}

/// Where settings live: `XDG_CONFIG_HOME`, else `%APPDATA%` (Windows), else `~/.config`.
pub fn config_base_from(get: Env, windows: bool) -> Option<PathBuf> {
    absolute_env(get, "XDG_CONFIG_HOME")
        .or_else(|| if windows { absolute_env(get, "APPDATA") } else { None })
        .or_else(|| home_dir_from(get, windows).map(|h| h.join(".config")))
}

/// Where temporary data lives: `XDG_CACHE_HOME`, else `%LOCALAPPDATA%` (Windows), else `~/.cache`.
pub fn cache_base_from(get: Env, windows: bool) -> Option<PathBuf> {
    absolute_env(get, "XDG_CACHE_HOME")
        .or_else(|| if windows { absolute_env(get, "LOCALAPPDATA") } else { None })
        .or_else(|| home_dir_from(get, windows).map(|h| h.join(".cache")))
}

/// Folders a host that has no `HOME`/`XDG_*` environment (Android) sets once at startup.
#[derive(Clone, Debug)]
pub struct BaseDirs {
    pub home: PathBuf,
    pub config: PathBuf,
    pub cache: PathBuf,
}

static BASE_DIRS: std::sync::OnceLock<BaseDirs> = std::sync::OnceLock::new();

/// Makes `home_dir`, `config_base` and `cache_base` return these folders instead of reading the
/// environment. Only the first call has an effect; returns false if folders were already set.
pub fn set_base_dirs(dirs: BaseDirs) -> bool {
    BASE_DIRS.set(dirs).is_ok()
}

pub fn home_dir() -> Option<PathBuf> {
    match BASE_DIRS.get() {
        Some(dirs) => Some(dirs.home.clone()),
        None => home_dir_from(&|n| std::env::var_os(n), cfg!(windows)),
    }
}

pub fn config_base() -> Option<PathBuf> {
    match BASE_DIRS.get() {
        Some(dirs) => Some(dirs.config.clone()),
        None => config_base_from(&|n| std::env::var_os(n), cfg!(windows)),
    }
}

pub fn cache_base() -> Option<PathBuf> {
    match BASE_DIRS.get() {
        Some(dirs) => Some(dirs.cache.clone()),
        None => cache_base_from(&|n| std::env::var_os(n), cfg!(windows)),
    }
}

/// A user-defined command run on the selection. The command is an argument
/// list, never a shell line, so file names cannot inject shell syntax.
///
/// Placeholders inside an argument: `{file}` (first selected file),
/// `{dir}` (current folder), `{other}` (folder of the other pane). An
/// argument that is exactly `{files}` expands to all selected files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserAction {
    pub name: String,
    pub command: Vec<String>,
    /// Optional GTK accelerator, e.g. `<Control>e`.
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub show_hidden: bool,
    /// Reopen the pairs, tabs and folders of the previous run.
    pub restore_session: bool,
    /// Re-read and compare every copied file (slower, safer).
    pub verify_after_copy: bool,
    /// Run copy/move/delete tasks without showing their progress window (they stay in the queue).
    pub auto_hide_progress: bool,
    /// Remove a task from the queue list when it finished successfully.
    pub auto_clear_finished: bool,
    /// Tab captions show the whole path instead of the folder name only.
    pub tab_full_path: bool,
    /// Where a path too long for its tab is cut: in the middle or at the beginning.
    pub tab_caption_ellipsis: CaptionEllipsis,
    /// How many lines a tab caption may take (1 to `MAX_CAPTION_LINES`).
    pub tab_caption_lines: u32,
    /// Less space around the rows of the file lists.
    pub compact_rows: bool,
    /// User-defined commands, `[[actions]]` tables in the config file.
    pub actions: Vec<UserAction>,
    /// Action name -> key accelerator (GTK syntax, e.g. `<Control>h`).
    pub keybindings: BTreeMap<String, String>,
}

/// The most lines a tab caption may take.
pub const MAX_CAPTION_LINES: u32 = 6;

/// Where a tab caption that is too long for its tab is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptionEllipsis {
    Middle,
    Start,
}

impl CaptionEllipsis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Middle => "middle",
            Self::Start => "start",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "middle" => Some(Self::Middle),
            "start" => Some(Self::Start),
            _ => None,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        let keybindings = [
            ("toggle_hidden", "<Control>h"),
            ("parent_dir", "BackSpace"),
            ("settings", "<Control>comma"),
            ("clip_cut", "<Control>x"),
            ("clip_copy", "<Control>c"),
            ("paste", "<Control>v"),
            ("back", "<Alt>Left"),
            ("forward", "<Alt>Right"),
            ("switch_pane", "<Control>Tab"),
            ("copy", "F5"),
            ("move", "F6"),
            ("make_dir", "F7"),
            ("delete", "Delete"),
            ("delete_permanent", "<Shift>Delete"),
            ("rename", "F2"),
            ("new_tab", "<Control>t"),
            ("close_tab", "<Control>w"),
            ("reopen_tab", "<Control><Shift>t"),
            ("next_tab", "Tab"),
            ("prev_tab", "<Shift>Tab"),
            ("filter", "<Control>f"),
            ("view", "F3"),
            ("edit", "F4"),
            ("find", "<Alt>F7"),
            ("multi_rename", "<Control>m"),
            ("compare", "<Control><Shift>d"),
            ("checksum", "<Control>g"),
            ("bookmark_add", "<Control>d"),
            ("bookmarks", "<Control>b"),
            ("task_queue", "<Control><Shift>q"),
            ("pair_bookmarks", "<Control><Shift>b"),
            ("mounts", "<Control><Shift>m"),
            ("connect", "<Control>k"),
            ("open_with", "<Control>o"),
            ("user_actions", "F9"),
            ("pack", "<Control><Shift>p"),
            ("extract", "<Control><Shift>e"),
            ("add_to_archive", "<Control><Shift>a"),
            ("prev_pane", "<Control><Shift>Tab"),
            ("new_pair", "<Control>n"),
            ("close_pair", "<Control><Shift>w"),
            ("focus_address", "<Control>l"),
            ("toggle_thumbs", "<Control>e"),
            ("toggle_preview", "<Control>p"),
            ("quit", "<Control>q"),
            ("shortcuts", "F1"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        Self { show_hidden: true, restore_session: true, verify_after_copy: false, auto_hide_progress: false, auto_clear_finished: false, tab_full_path: false, tab_caption_ellipsis: CaptionEllipsis::Middle, tab_caption_lines: 1, compact_rows: false, actions: Vec::new(), keybindings }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    /// The existing settings file is not valid TOML: it is never overwritten.
    Edit(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "cannot read settings: {e}"),
            ConfigError::Parse(e) => write!(f, "invalid settings: {e}"),
            ConfigError::Edit(e) => write!(f, "cannot update the settings file: {e}"),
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
        if let Some(v) = user.restore_session {
            cfg.restore_session = v;
        }
        if let Some(v) = user.verify_after_copy {
            cfg.verify_after_copy = v;
        }
        if let Some(v) = user.tab_full_path {
            cfg.tab_full_path = v;
        }
        if let Some(v) = user.tab_caption_ellipsis.as_deref().and_then(CaptionEllipsis::parse) {
            cfg.tab_caption_ellipsis = v;
        }
        if let Some(v) = user.tab_caption_lines {
            cfg.tab_caption_lines = v.clamp(1, MAX_CAPTION_LINES);
        }
        if let Some(v) = user.compact_rows {
            cfg.compact_rows = v;
        }
        if let Some(v) = user.auto_clear_finished {
            cfg.auto_clear_finished = v;
        }
        if let Some(v) = user.auto_hide_progress {
            cfg.auto_hide_progress = v;
        }
        cfg.actions = user.actions.unwrap_or_default();
        // User keybindings override individual defaults instead of replacing all of them.
        cfg.keybindings.extend(user.keybindings.unwrap_or_default());
        Ok(cfg)
    }

    /// Loads the settings at `path`; a missing file yields the defaults. For versions before 0.1.1,
    /// which read `config.toml`: if `path` is missing, a `config.toml` next to it is read instead.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match fs::read_to_string(Self::legacy_path(path)) {
                Ok(text) => Self::parse(&text),
                Err(_) => Ok(Config::default()),
            },
            Err(e) => Err(ConfigError::Io(e)),
        }
    }

    /// `settings.toml`: the settings, keybindings and custom actions; edited by hand and by the
    /// Settings window.
    pub fn default_path() -> Option<PathBuf> {
        Some(config_base()?.join(APP_DIR).join("settings.toml"))
    }

    /// The file earlier versions read (`config.toml` next to the settings file). Never written.
    fn legacy_path(settings: &Path) -> PathBuf {
        settings.with_file_name("config.toml")
    }

    /// Sets one top-level yes/no setting in the file at `path` and writes it back. The file is edited
    /// in place: comments, other keys, `[keybindings]` and `[[actions]]` stay as they are. A missing
    /// file is created (starting from a legacy `config.toml`, if there is one, so nothing is lost);
    /// a file that is not valid TOML is left untouched and an error is returned.
    pub fn save_setting(path: &Path, key: &str, value: bool) -> Result<(), ConfigError> {
        Self::save_value(path, key, toml_edit::Value::from(value))
    }

    /// Like [`Config::save_setting`] for a text value.
    pub fn save_text(path: &Path, key: &str, value: &str) -> Result<(), ConfigError> {
        Self::save_value(path, key, toml_edit::Value::from(value))
    }

    /// Like [`Config::save_setting`] for a whole number.
    pub fn save_int(path: &Path, key: &str, value: i64) -> Result<(), ConfigError> {
        Self::save_value(path, key, toml_edit::Value::from(value))
    }

    fn save_value(path: &Path, key: &str, value: toml_edit::Value) -> Result<(), ConfigError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::read_to_string(Self::legacy_path(path)).unwrap_or_default(),
            Err(e) => return Err(ConfigError::Io(e)),
        };
        let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| ConfigError::Edit(e.to_string()))?;
        doc[key] = toml_edit::Item::Value(value);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(ConfigError::Io)?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, doc.to_string()).map_err(ConfigError::Io)?;
        fs::rename(&tmp, path).map_err(ConfigError::Io)
    }
}

/// Expands a [`UserAction`] command template into an argument list.
///
/// An argument that is exactly `{file}`, `{dir}` or `{other}` becomes that
/// path unchanged (also for non-UTF-8 paths); exactly `{files}` becomes all
/// selected files. Placeholders embedded in longer arguments are replaced
/// using the lossy UTF-8 form of the path.
///
/// Returns `None` if the template is empty or needs a selected file
/// (`{file}`/`{files}`) but none is selected.
pub fn expand_command(
    template: &[String],
    files: &[PathBuf],
    dir: &Path,
    other: &Path,
) -> Option<Vec<std::ffi::OsString>> {
    use std::ffi::OsString;
    if template.is_empty() {
        return None;
    }
    let needs_file = template.iter().any(|a| a.contains("{file}") || a.contains("{files}"));
    if needs_file && files.is_empty() {
        return None;
    }
    let first = files.first().map(PathBuf::as_path).unwrap_or_else(|| Path::new(""));
    let mut out: Vec<OsString> = Vec::new();
    for arg in template {
        match arg.as_str() {
            "{files}" => out.extend(files.iter().map(|f| f.as_os_str().to_owned())),
            "{file}" => out.push(first.as_os_str().to_owned()),
            "{dir}" => out.push(dir.as_os_str().to_owned()),
            "{other}" => out.push(other.as_os_str().to_owned()),
            _ => out.push(
                arg.replace("{file}", &first.to_string_lossy())
                    .replace("{dir}", &dir.to_string_lossy())
                    .replace("{other}", &other.to_string_lossy())
                    .into(),
            ),
        }
    }
    Some(out)
}

pub const MAX_PAIRS: usize = 8;
pub const MAX_TABS: usize = 16;

/// Tabs of one pane: folders plus which tab was current.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSession {
    pub tabs: Vec<String>,
    pub current: usize,
    /// Sort order of each tab: "name", "size" or "modified", with ":desc" for descending.
    /// Missing entries mean name, ascending.
    pub sorts: Vec<String>,
    /// Per tab: thumbnails in the list. Missing entries mean off.
    pub thumbs: Vec<bool>,
    /// Per tab: the preview area under the list. Missing entries mean off.
    pub previews: Vec<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PairSession {
    pub left: PaneSession,
    pub right: PaneSession,
}

/// The window layout (pairs of panes, top to bottom), stored in `session.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub pairs: Vec<PairSession>,
}

impl Session {
    pub fn single_pair(left: &str, right: &str) -> Self {
        let pane = |folder: &str| PaneSession { tabs: vec![folder.to_owned()], current: 0, ..Default::default() };
        Session { pairs: vec![PairSession { left: pane(left), right: pane(right) }] }
    }

    pub fn default_path() -> Option<PathBuf> {
        Config::default_path().map(|p| p.with_file_name("session.toml"))
    }

    /// `None` if the file is missing or not valid.
    pub fn load(path: &Path) -> Option<Self> {
        fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok())
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    /// Makes a loaded session safe to use: limits the numbers of pairs and
    /// tabs, replaces folders that no longer exist by `home`, and guarantees
    /// at least one pair with one tab per pane. A damaged file never breaks
    /// the start.
    pub fn sanitized(mut self, home: &str, is_dir: impl Fn(&str) -> bool) -> Self {
        self.pairs.truncate(MAX_PAIRS);
        if self.pairs.is_empty() {
            return Session::single_pair(home, home);
        }
        let fix = |pane: &mut PaneSession| {
            pane.tabs.truncate(MAX_TABS);
            for tab in &mut pane.tabs {
                if !is_dir(tab) {
                    *tab = home.to_owned();
                }
            }
            if pane.tabs.is_empty() {
                pane.tabs.push(home.to_owned());
            }
            pane.current = pane.current.min(pane.tabs.len() - 1);
        };
        for pair in &mut self.pairs {
            fix(&mut pair.left);
            fix(&mut pair.right);
        }
        self
    }
}

/// A named pair of folders: the left and the right pane.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PairBookmark {
    pub name: String,
    pub left: String,
    pub right: String,
}

/// A named, saved window layout.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSession {
    pub name: String,
    pub pairs: Vec<PairSession>,
}

/// Named sessions the user saved, stored in `sessions.toml` (the session of the last run is in
/// `session.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sessions {
    pub sessions: Vec<SavedSession>,
}

impl Sessions {
    pub fn default_path() -> Option<PathBuf> {
        Config::default_path().map(|p| p.with_file_name("sessions.toml"))
    }

    /// A missing or unreadable file yields no sessions.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    /// Saves `session` under `name`, replacing a session of that name. False if the name is empty.
    pub fn put(&mut self, name: &str, session: &Session) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let saved = SavedSession { name: name.to_owned(), pairs: session.pairs.clone() };
        match self.sessions.iter_mut().find(|s| s.name == name) {
            Some(existing) => *existing = saved,
            None => self.sessions.push(saved),
        }
        true
    }

    pub fn remove(&mut self, name: &str) {
        self.sessions.retain(|s| s.name != name);
    }

    /// Renames a session. False if `to` is empty or taken, or `from` does not exist.
    pub fn rename(&mut self, from: &str, to: &str) -> bool {
        let to = to.trim();
        if to.is_empty() || (to != from && self.sessions.iter().any(|s| s.name == to)) {
            return false;
        }
        match self.sessions.iter_mut().find(|s| s.name == from) {
            Some(s) => {
                s.name = to.to_owned();
                true
            }
            None => false,
        }
    }

    pub fn get(&self, name: &str) -> Option<Session> {
        self.sessions.iter().find(|s| s.name == name).map(|s| Session { pairs: s.pairs.clone() })
    }
}

const RECENT_LIMIT: usize = 20;

/// Saved folders plus the most recently visited ones, stored in
/// `bookmarks.toml` next to the config file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmarks {
    pub bookmarks: Vec<String>,
    /// Bookmarks of two folders at once (left and right pane).
    pub pairs: Vec<PairBookmark>,
    pub recent: Vec<String>,
}

impl Bookmarks {
    pub fn default_path() -> Option<PathBuf> {
        Config::default_path().map(|p| p.with_file_name("bookmarks.toml"))
    }

    /// A missing or unreadable file yields empty bookmarks: losing a hotlist
    /// must never stop the program from starting.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    /// Writes atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)
    }

    pub fn is_bookmarked(&self, folder: &str) -> bool {
        self.bookmarks.iter().any(|b| b == folder)
    }

    /// Returns false if the folder was already bookmarked.
    pub fn add(&mut self, folder: &str) -> bool {
        if self.is_bookmarked(folder) {
            return false;
        }
        self.bookmarks.push(folder.to_owned());
        true
    }

    pub fn remove(&mut self, folder: &str) {
        self.bookmarks.retain(|b| b != folder);
    }

    /// Moves the bookmark at `from` to position `to` (counted before the move; clamped to the
    /// list). Returns false if `from` is not a bookmark.
    pub fn move_bookmark(&mut self, from: usize, to: usize) -> bool {
        if from >= self.bookmarks.len() {
            return false;
        }
        let item = self.bookmarks.remove(from);
        self.bookmarks.insert(to.min(self.bookmarks.len()), item);
        true
    }

    /// Adds a pane pair bookmark. False if the name is empty or taken.
    pub fn add_pair(&mut self, name: &str, left: &str, right: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.pairs.iter().any(|p| p.name == name) {
            return false;
        }
        self.pairs.push(PairBookmark { name: name.to_owned(), left: left.to_owned(), right: right.to_owned() });
        true
    }

    /// Moves the pair bookmark at `from` to position `to`.
    pub fn move_pair(&mut self, from: usize, to: usize) -> bool {
        if from >= self.pairs.len() {
            return false;
        }
        let item = self.pairs.remove(from);
        self.pairs.insert(to.min(self.pairs.len()), item);
        true
    }

    /// Replaces the folder bookmark `old` by `new` (keeps its position). False if `old` is not
    /// bookmarked, `new` is empty, or `new` is already bookmarked as another entry.
    pub fn replace(&mut self, old: &str, new: &str) -> bool {
        let new = new.trim();
        if new.is_empty() || (new != old && self.is_bookmarked(new)) {
            return false;
        }
        match self.bookmarks.iter_mut().find(|b| *b == old) {
            Some(b) => {
                *b = new.to_owned();
                true
            }
            None => false,
        }
    }

    /// Most recent first, no duplicates, capped.
    pub fn push_recent(&mut self, folder: &str) {
        self.recent.retain(|r| r != folder);
        self.recent.insert(0, folder.to_owned());
        self.recent.truncate(RECENT_LIMIT);
    }
}

#[derive(Deserialize)]
struct PartialConfig {
    show_hidden: Option<bool>,
    verify_after_copy: Option<bool>,
    auto_hide_progress: Option<bool>,
    auto_clear_finished: Option<bool>,
    tab_full_path: Option<bool>,
    tab_caption_ellipsis: Option<String>,
    tab_caption_lines: Option<u32>,
    compact_rows: Option<bool>,
    restore_session: Option<bool>,
    actions: Option<Vec<UserAction>>,
    keybindings: Option<BTreeMap<String, String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_bookmarks_and_sessions_round_trip() {
        let mut b = Bookmarks::default();
        assert!(b.add_pair("work", "/a", "/b"));
        assert!(!b.add_pair("work", "/c", "/d"), "names are unique");
        assert!(!b.add_pair("  ", "/c", "/d"));
        assert!(b.add_pair("x", "/c", "/d"));
        assert!(b.move_pair(1, 0));
        assert_eq!(b.pairs[0].name, "x");
        assert!(b.add("/a") && b.add("/b"));
        assert!(!b.replace("/a", "/b") && b.replace("/a", "/z") && b.bookmarks[0] == "/z");
        let again: Bookmarks = toml::from_str(&toml::to_string_pretty(&b).unwrap()).unwrap();
        assert_eq!(again, b);

        let mut s = Sessions::default();
        let session = Session::single_pair("/a", "/b");
        assert!(s.put("one", &session) && !s.put(" ", &session));
        assert!(s.put("one", &Session::single_pair("/c", "/d")));
        assert_eq!(s.sessions.len(), 1);
        assert!(s.put("two", &session));
        assert!(!s.rename("one", "two") && s.rename("one", "uno"));
        assert_eq!(s.get("uno").unwrap().pairs[0].left.tabs[0], "/c");
        let again: Sessions = toml::from_str(&toml::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(again, s);
        s.remove("uno");
        assert!(s.get("uno").is_none());
    }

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
    fn user_actions_and_verify_flag_parse() {
        let cfg = Config::parse(
            "verify_after_copy = true\n[[actions]]\nname = \"Edit\"\ncommand = [\"gedit\", \"{files}\"]\nkey = \"<Control>e\"\n\n[[actions]]\nname = \"Term\"\ncommand = [\"xterm\"]\n",
        )
        .unwrap();
        assert!(cfg.verify_after_copy);
        assert_eq!(cfg.actions.len(), 2);
        assert_eq!(cfg.actions[0].command, ["gedit", "{files}"]);
        assert_eq!(cfg.actions[0].key.as_deref(), Some("<Control>e"));
        assert_eq!(cfg.actions[1].key, None);
    }

    #[test]
    fn expand_command_placeholders() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let files = vec![PathBuf::from("/d/a b.txt"), PathBuf::from("/d/c.txt")];
        let (dir, other) = (Path::new("/d"), Path::new("/o"));
        let args = expand_command(&t(&["ed", "{files}", "--to={other}"]), &files, dir, other).unwrap();
        assert_eq!(args, ["ed", "/d/a b.txt", "/d/c.txt", "--to=/o"]);
        let args = expand_command(&t(&["x", "{file}", "{dir}"]), &files, dir, other).unwrap();
        assert_eq!(args, ["x", "/d/a b.txt", "/d"]);
        // A file name with shell syntax stays a single, literal argument.
        let evil = vec![PathBuf::from("/d/; rm -rf ~")];
        let args = expand_command(&t(&["x", "{file}"]), &evil, dir, other).unwrap();
        assert_eq!(args, ["x", "/d/; rm -rf ~"]);
        // Needs a file but none selected, or empty template.
        assert!(expand_command(&t(&["x", "{file}"]), &[], dir, other).is_none());
        assert!(expand_command(&t(&["x", "{dir}"]), &[], dir, other).is_some());
        assert!(expand_command(&[], &files, dir, other).is_none());
    }

    #[test]
    fn session_round_trip_and_sanitizing() {
        let dir = std::env::temp_dir().join(format!("mpfm-session-{}", std::process::id()));
        let path = dir.join("session.toml");
        let session = Session {
            pairs: vec![
                PairSession {
                    left: PaneSession { tabs: vec!["/a".into(), "/b".into()], current: 1, sorts: vec!["size:desc".into(), "name".into()], thumbs: vec![true, false], previews: vec![false, true] },
                    right: PaneSession { tabs: vec!["/c".into()], current: 0, ..Default::default() },
                },
                PairSession::default(),
            ],
        };
        session.save(&path).unwrap();
        assert_eq!(Session::load(&path), Some(session.clone()));

        // /b is gone; the empty pair gets a tab; current is clamped.
        let fixed = session.sanitized("/home/x", |p| p != "/b");
        assert_eq!(fixed.pairs[0].left.tabs, ["/a", "/home/x"]);
        assert_eq!(fixed.pairs[1].left.tabs, ["/home/x"]);
        assert_eq!(fixed.pairs[1].right.current, 0);

        std::fs::write(&path, "pairs = [[[").unwrap();
        assert_eq!(Session::load(&path), None);
        assert_eq!(Session::load(&dir.join("missing.toml")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizing_limits_sizes_and_never_returns_nothing() {
        let many = Session {
            pairs: (0..20)
                .map(|_| PairSession {
                    left: PaneSession { tabs: vec!["/t".into(); 40], current: 99, ..Default::default() },
                    right: PaneSession::default(),
                })
                .collect(),
        };
        let fixed = many.sanitized("/h", |_| true);
        assert_eq!(fixed.pairs.len(), MAX_PAIRS);
        assert_eq!(fixed.pairs[0].left.tabs.len(), MAX_TABS);
        assert_eq!(fixed.pairs[0].left.current, MAX_TABS - 1);
        assert_eq!(Session::default().sanitized("/h", |_| true), Session::single_pair("/h", "/h"));
    }

    #[test]
    fn restore_session_flag_defaults_on() {
        assert!(Config::default().restore_session);
        assert!(!Config::parse("restore_session = false").unwrap().restore_session);
    }

    #[test]
    fn bookmarks_add_remove_and_recent_order() {
        let mut b = Bookmarks::default();
        assert!(b.add("/a"));
        assert!(!b.add("/a"));
        assert!(b.add("/b"));
        b.remove("/a");
        assert_eq!(b.bookmarks, ["/b"]);

        for i in 0..30 {
            b.push_recent(&format!("/r{i}"));
        }
        b.push_recent("/r25");
        assert_eq!(b.recent.len(), 20);
        assert_eq!(b.recent[0], "/r25");
        assert_eq!(b.recent.iter().filter(|r| *r == "/r25").count(), 1);
    }

    #[test]
    fn bookmarks_save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("mpfm-bm-{}", std::process::id()));
        let path = dir.join("bookmarks.toml");
        let mut b = Bookmarks::default();
        b.add("/home/x/docs");
        b.push_recent("/tmp");
        b.save(&path).unwrap();
        assert_eq!(Bookmarks::load(&path), b);
        std::fs::write(&path, "this is [not toml").unwrap();
        assert_eq!(Bookmarks::load(&path), Bookmarks::default());
        assert_eq!(Bookmarks::load(&dir.join("missing.toml")), Bookmarks::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- hostile or damaged files: never a crash, never a refusal to start ----

    #[test]
    fn absurdly_nested_toml_is_an_error_not_a_stack_overflow() {
        // Runs on a test thread (2 MiB stack), like a worker would.
        for depth in [1_000, 100_000] {
            let arrays = format!("show_hidden = {}", "[".repeat(depth));
            assert!(Config::parse(&arrays).is_err());
            let inline = format!("[keybindings]\nx = {}1{}", "{ a = ".repeat(depth), " }".repeat(depth));
            let _ = Config::parse(&inline);
            let tables = format!("{}\nx = 1", (0..depth.min(2000)).map(|i| format!("[a{i}]")).collect::<Vec<_>>().join("."));
            let _ = Config::parse(&tables);
        }
        let dir = std::env::temp_dir().join(format!("mpfm-cfg-nest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.toml");
        std::fs::write(&path, format!("pairs = {}", "[".repeat(50_000))).unwrap();
        assert_eq!(Session::load(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_state_files_fall_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("mpfm-cfg-damaged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Not UTF-8, empty, binary garbage, a directory in place of the file.
        for (i, bytes) in [vec![0xffu8, 0xfe, 0x00, 0x80], vec![], (0..4096u32).map(|n| (n * 31) as u8).collect::<Vec<_>>()].into_iter().enumerate() {
            let path = dir.join(format!("f{i}.toml"));
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(Bookmarks::load(&path), Bookmarks::default());
            let session = Session::load(&path);
            // An empty file is valid TOML (an empty session); garbage is not. Either way: usable after sanitizing.
            let usable = session.unwrap_or_default().sanitized("/home/x", |_| true);
            assert_eq!(usable.pairs.len(), 1);
        }
        let as_dir = dir.join("is_a_dir.toml");
        std::fs::create_dir(&as_dir).unwrap();
        assert_eq!(Bookmarks::load(&as_dir), Bookmarks::default());
        assert!(Config::load(&as_dir).is_err() || Config::load(&as_dir).is_ok()); // must not panic
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_huge_session_and_huge_bookmark_list_are_bounded() {
        let pairs = "[[pairs]]\n[pairs.left]\ntabs = [\"/a\"]\n[pairs.right]\ntabs = [\"/b\"]\n".repeat(20_000);
        let session: Session = toml::from_str(&pairs).unwrap();
        assert_eq!(session.pairs.len(), 20_000);
        assert_eq!(session.sanitized("/h", |_| true).pairs.len(), MAX_PAIRS);

        let mut b = Bookmarks::default();
        for i in 0..100_000 {
            b.push_recent(&format!("/r{i}"));
        }
        assert_eq!(b.recent.len(), 20);
    }

    #[test]
    fn user_action_templates_are_robust() {
        use std::path::PathBuf;
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let files: Vec<PathBuf> = (0..50_000).map(|i| PathBuf::from(format!("/d/f{i}"))).collect();
        let args = expand_command(&t(&["cmd", "{files}"]), &files, Path::new("/d"), Path::new("/o")).unwrap();
        assert_eq!(args.len(), 50_001);
        // Placeholders that are not ours, nested braces and an empty argument stay literal.
        let args = expand_command(&t(&["x", "{unknown}", "{{file}}", "", "{file"]), &files[..1], Path::new("/d"), Path::new("/o")).unwrap();
        assert_eq!(args[1], "{unknown}");
        assert_eq!(args[2], "{/d/f0}");
        assert_eq!(args[3], "");
        assert_eq!(args[4], "{file");
        // Command-looking file names are just data.
        let evil = vec![PathBuf::from("/d/$(rm -rf ~)"), PathBuf::from("/d/--option=1"), PathBuf::from("/d/-rf")];
        let args = expand_command(&t(&["x", "{files}"]), &evil, Path::new("/d"), Path::new("/o")).unwrap();
        assert_eq!(args[1..], ["/d/$(rm -rf ~)", "/d/--option=1", "/d/-rf"]);
    }

    #[test]
    fn user_folders_follow_the_platform_conventions() {
        use std::collections::HashMap;
        let env = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, OsString> = pairs.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
            move |name: &str| map.get(name).cloned()
        };
        // Linux conventions (the example paths are only absolute on Unix hosts).
        if cfg!(unix) {
            // Linux: XDG wins, else ~/.config and ~/.cache; relative XDG values are ignored.
            let linux = env(&[("HOME", "/home/me"), ("XDG_CONFIG_HOME", "/cfg")]);
            assert_eq!(config_base_from(&linux, false), Some(PathBuf::from("/cfg")));
            assert_eq!(cache_base_from(&linux, false), Some(PathBuf::from("/home/me/.cache")));
            let relative = env(&[("HOME", "/home/me"), ("XDG_CONFIG_HOME", "relative/dir")]);
            assert_eq!(config_base_from(&relative, false), Some(PathBuf::from("/home/me/.config")));
            assert_eq!(config_base_from(&env(&[]), false), None);
        }
        // Windows: USERPROFILE beats an MSYS-style HOME; APPDATA / LOCALAPPDATA are used.
        let abs = if cfg!(windows) { "C:\\Users\\me" } else { "/Users/me" };
        let win = env(&[("USERPROFILE", abs), ("HOME", "/home/msys"), ("APPDATA", abs), ("LOCALAPPDATA", abs)]);
        assert_eq!(home_dir_from(&win, true), Some(PathBuf::from(abs)));
        assert_eq!(home_dir_from(&win, false), Some(PathBuf::from("/home/msys")));
        assert_eq!(config_base_from(&win, true), Some(PathBuf::from(abs)));
        assert_eq!(cache_base_from(&win, true), Some(PathBuf::from(abs)));
        // An empty HOME is no home.
        assert_eq!(home_dir_from(&env(&[("HOME", "")]), false), None);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mpfm-cfg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saving_a_setting_creates_the_file_and_keeps_comments_and_tables() {
        let dir = temp_dir("save");
        let path = dir.join("sub").join("settings.toml");
        Config::save_setting(&path, "auto_hide_progress", true).unwrap();
        assert!(Config::load(&path).unwrap().auto_hide_progress);
        Config::save_setting(&path, "auto_clear_finished", true).unwrap();
        assert!(Config::load(&path).unwrap().auto_clear_finished);
        let defaults = Config::default();
        assert!(!defaults.auto_clear_finished && !defaults.tab_full_path && !defaults.compact_rows);
        Config::save_setting(&path, "tab_full_path", true).unwrap();
        Config::save_text(&path, "tab_caption_ellipsis", "start").unwrap();
        Config::save_int(&path, "tab_caption_lines", 3).unwrap();
        Config::save_setting(&path, "compact_rows", true).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(loaded.tab_full_path && loaded.compact_rows);
        assert_eq!((defaults.tab_caption_ellipsis, defaults.tab_caption_lines), (CaptionEllipsis::Middle, 1));
        assert_eq!((loaded.tab_caption_ellipsis, loaded.tab_caption_lines), (CaptionEllipsis::Start, 3));
        // Out-of-range and unknown values fall back / are clamped.
        Config::save_int(&path, "tab_caption_lines", 99).unwrap();
        Config::save_text(&path, "tab_caption_ellipsis", "sideways").unwrap();
        let odd = Config::load(&path).unwrap();
        assert_eq!((odd.tab_caption_ellipsis, odd.tab_caption_lines), (CaptionEllipsis::Middle, MAX_CAPTION_LINES));
        Config::save_int(&path, "tab_caption_lines", 0).unwrap();
        assert_eq!(Config::load(&path).unwrap().tab_caption_lines, 1);
        Config::save_text(&path, "tab_caption_ellipsis", "start").unwrap();
        Config::save_int(&path, "tab_caption_lines", 3).unwrap();
        assert_eq!(defaults.keybindings["delete"], "Delete");
        assert_eq!(defaults.keybindings["delete_permanent"], "<Shift>Delete");

        let hand_written = "# my settings\nshow_hidden = false # I like it tidy\n\n[keybindings]\n# copy is on F5\ncopy = \"F5\"\n\n[[actions]]\nname = \"Edit\"\ncommand = [\"gedit\", \"{file}\"]\n";
        fs::write(&path, hand_written).unwrap();
        Config::save_setting(&path, "verify_after_copy", true).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        for kept in ["# my settings", "show_hidden = false # I like it tidy", "# copy is on F5", "copy = \"F5\"", "name = \"Edit\""] {
            assert!(after.contains(kept), "lost {kept:?} in:\n{after}");
        }
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.verify_after_copy && !cfg.show_hidden);
        assert_eq!(cfg.keybindings["copy"], "F5");
        assert_eq!(cfg.actions.len(), 1);
        Config::save_setting(&path, "show_hidden", true).unwrap();
        assert!(Config::load(&path).unwrap().show_hidden);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_settings_file_is_never_overwritten() {
        let dir = temp_dir("broken");
        let path = dir.join("settings.toml");
        fs::write(&path, "show_hidden = [").unwrap();
        assert!(Config::save_setting(&path, "show_hidden", true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "show_hidden = [");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_config_toml_is_read_and_carried_over_but_never_modified() {
        let dir = temp_dir("legacy");
        let (settings, legacy) = (dir.join("settings.toml"), dir.join("config.toml"));
        fs::write(&legacy, "# old\nverify_after_copy = true\n[keybindings]\ncopy = \"F4\"\n").unwrap();
        let cfg = Config::load(&settings).unwrap();
        assert!(cfg.verify_after_copy);
        assert_eq!(cfg.keybindings["copy"], "F4");
        Config::save_setting(&settings, "auto_hide_progress", true).unwrap();
        let cfg = Config::load(&settings).unwrap();
        assert!(cfg.auto_hide_progress && cfg.verify_after_copy, "the old values were carried over");
        assert_eq!(cfg.keybindings["copy"], "F4");
        assert_eq!(fs::read_to_string(&legacy).unwrap(), "# old\nverify_after_copy = true\n[keybindings]\ncopy = \"F4\"\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmarks_can_be_reordered() {
        let mut b = Bookmarks::default();
        for f in ["/a", "/b", "/c", "/d"] {
            b.add(f);
        }
        assert!(b.move_bookmark(0, 2));
        assert_eq!(b.bookmarks, ["/b", "/c", "/a", "/d"]);
        assert!(b.move_bookmark(3, 0));
        assert_eq!(b.bookmarks, ["/d", "/b", "/c", "/a"]);
        assert!(b.move_bookmark(1, 99), "a target past the end goes last");
        assert_eq!(b.bookmarks, ["/d", "/c", "/a", "/b"]);
        assert!(!b.move_bookmark(4, 0));
        assert_eq!(b.bookmarks.len(), 4);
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
