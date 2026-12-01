//! Helpers for "virtual files" dropped from other programs (an Explorer window showing a ZIP
//! archive, a mail attachment, ...): such a drop carries a list of names plus the contents per
//! index, no paths. The Windows code in `winole` extracts them into a temporary folder; the pure
//! parts live here so they can be tested everywhere.

#![cfg_attr(not(windows), allow(dead_code))]

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Prefix of the temporary folders a virtual drop is extracted into.
pub const TEMP_PREFIX: &str = "mpfm-drop-";

/// The path inside the extraction folder for an entry name as the source gave it ("a\\b.txt",
/// "dir/x"), or None if the name could leave the folder or is not a plain relative path (drive
/// letter, "..", absolute, device names such as "con"). Characters Windows does not allow in a
/// file name are replaced by "_".
pub fn sanitize_entry(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['\\', '/']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') && part.len() == 2 {
            return None;
        }
        let clean: String = part.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).collect();
        let clean = clean.trim_end_matches([' ', '.']).to_owned();
        if clean.is_empty() || is_device_name(&clean) {
            return None;
        }
        out.push(clean);
    }
    // Only plain components may remain.
    (out.components().count() > 0 && out.components().all(|c| matches!(c, Component::Normal(_)))).then_some(out)
}

fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
}

/// The first path component of each entry, once each, in order: what goes into the drop target.
pub fn top_level(entries: &[PathBuf]) -> Vec<PathBuf> {
    let mut tops: Vec<PathBuf> = Vec::new();
    for entry in entries {
        if let Some(first) = entry.components().next() {
            let first = PathBuf::from(first.as_os_str());
            if !tops.contains(&first) {
                tops.push(first);
            }
        }
    }
    tops
}

/// Removes extraction folders left over from earlier runs (older than `age`).
pub fn sweep_old(temp: &Path, age: Duration) {
    let Ok(entries) = std::fs::read_dir(temp) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(TEMP_PREFIX) {
            continue;
        }
        let old = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d > age);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_names_stay_inside_the_folder() {
        assert_eq!(sanitize_entry("a.txt"), Some(PathBuf::from("a.txt")));
        assert_eq!(sanitize_entry(r"dir\sub/b.txt"), Some(PathBuf::from("dir").join("sub").join("b.txt")));
        assert_eq!(sanitize_entry(r"dir\"), Some(PathBuf::from("dir")));
        assert_eq!(sanitize_entry(r"..\evil"), None);
        assert_eq!(sanitize_entry(r"a\..\..\evil"), None);
        assert_eq!(sanitize_entry(r"C:\evil"), None);
        assert_eq!(sanitize_entry("/etc/passwd"), Some(PathBuf::from("etc").join("passwd")));
        assert_eq!(sanitize_entry(""), None);
        assert_eq!(sanitize_entry("nul.txt"), None);
        assert_eq!(sanitize_entry("COM1"), None);
        assert_eq!(sanitize_entry("a?b*.txt"), Some(PathBuf::from("a_b_.txt")));
        assert_eq!(sanitize_entry("trailing. "), Some(PathBuf::from("trailing")));
    }

    #[test]
    fn top_level_names_are_unique_and_ordered() {
        let entries = ["x/a", "x/b", "y", "x"].map(PathBuf::from);
        assert_eq!(top_level(&entries), vec![PathBuf::from("x"), PathBuf::from("y")]);
    }

    #[test]
    fn only_old_extraction_folders_are_swept() {
        let base = std::env::temp_dir().join(format!("mpfm-vdrop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("mpfm-drop-1")).unwrap();
        std::fs::create_dir_all(base.join("other")).unwrap();
        sweep_old(&base, Duration::from_secs(3600));
        assert!(base.join("mpfm-drop-1").exists(), "a fresh folder stays");
        sweep_old(&base, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
        sweep_old(&base, Duration::ZERO);
        assert!(!base.join("mpfm-drop-1").exists());
        assert!(base.join("other").exists(), "foreign folders stay");
        let _ = std::fs::remove_dir_all(&base);
    }
}
