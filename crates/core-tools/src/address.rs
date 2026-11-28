//! Address bar logic: turning typed text into a path, and completing folder
//! names like a shell does.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Turns text typed into the address bar into an absolute, lexically
/// normalised path: `~` and `~/x` use `home`, relative paths start at `cwd`,
/// `.` and `..` are resolved without touching the file system. `None` for
/// empty input.
pub fn resolve_address(text: &str, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    resolve_address_for(text, cwd, home, cfg!(windows))
}

/// A path separator: `/`, and `\\` as well on Windows.
fn is_separator(c: char, windows: bool) -> bool {
    c == '/' || (windows && c == '\\')
}

fn resolve_address_for(text: &str, cwd: &Path, home: Option<&Path>, windows: bool) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let expanded: PathBuf = if text == "~" {
        home?.to_path_buf()
    } else if let Some(rest) =
        text.strip_prefix("~/").or_else(|| if windows { text.strip_prefix("~\\") } else { None })
    {
        home?.join(rest)
    } else {
        PathBuf::from(text)
    };
    let absolute = if expanded.is_absolute() { expanded } else { cwd.join(expanded) };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// The folders that could complete what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The typed text up to and including the last `/` (kept as typed, so
    /// `~/Do` completes to `~/Documents/`).
    pub base: String,
    /// Matching folder names, sorted case-insensitively. Never empty.
    pub candidates: Vec<String>,
    /// Longest prefix shared by all candidates, at least as long as what was typed.
    pub common: String,
}

fn common_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else { return String::new() };
    let mut len = first.chars().count();
    for name in &names[1..] {
        len = len.min(first.chars().zip(name.chars()).take_while(|(a, b)| a == b).count());
    }
    first.chars().take(len).collect()
}

/// Completes the last path component of `text` with folder names.
///
/// Matching is case-sensitive; only if nothing matches that way, case is
/// ignored. Hidden folders are offered when `show_hidden` is set or the typed
/// part starts with a dot. Files are never offered, and neither are server
/// addresses (`sftp://...`). Returns `None` if there is nothing to complete.
pub fn complete_folders(text: &str, cwd: &Path, home: Option<&Path>, show_hidden: bool) -> Option<Completion> {
    if text.contains("://") {
        return None;
    }
    let split = text.rfind(|c| is_separator(c, cfg!(windows))).map_or(0, |i| i + 1);
    let (base, typed) = text.split_at(split);
    let dir = if base.is_empty() { cwd.to_path_buf() } else { resolve_address(base, cwd, home)? };

    let hidden_ok = show_hidden || typed.starts_with('.');
    let folders: Vec<String> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false);
            (is_dir && (hidden_ok || !name.starts_with('.'))).then_some(name)
        })
        .collect();

    let mut candidates: Vec<String> = folders.iter().filter(|n| n.starts_with(typed)).cloned().collect();
    if candidates.is_empty() {
        let lower = typed.to_lowercase();
        candidates = folders.into_iter().filter(|n| n.to_lowercase().starts_with(&lower)).collect();
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by_key(|n| (n.to_lowercase(), n.clone()));
    let mut common = common_prefix(&candidates);
    if common.chars().count() < typed.chars().count() {
        common = typed.to_owned(); // case-insensitive match: do not shorten what was typed
    }
    Some(Completion { base: base.to_owned(), candidates, common })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;

    #[test]
    fn address_resolution() {
        let (cwd, home) = (Path::new("/work/proj"), Some(Path::new("/home/me")));
        let r = |t: &str| resolve_address(t, cwd, home);
        assert_eq!(r("/etc/"), Some(PathBuf::from("/etc")));
        assert_eq!(r("  /usr//lib  "), Some(PathBuf::from("/usr/lib")));
        assert_eq!(r("~"), Some(PathBuf::from("/home/me")));
        assert_eq!(r("~/docs"), Some(PathBuf::from("/home/me/docs")));
        assert_eq!(r("sub/dir"), Some(PathBuf::from("/work/proj/sub/dir")));
        assert_eq!(r(".."), Some(PathBuf::from("/work")));
        assert_eq!(r("./a/../b"), Some(PathBuf::from("/work/proj/b")));
        assert_eq!(r("/a/b/../../.."), Some(PathBuf::from("/")));
        assert_eq!(r("/"), Some(PathBuf::from("/")));
        assert_eq!(r(""), None);
        assert_eq!(r("   "), None);
        // Without a home folder `~` cannot be resolved.
        assert_eq!(resolve_address("~", cwd, None), None);
    }

    fn tree(tag: &str) -> PathBuf {
        let root = scratch(tag);
        for dir in ["alpha", "alpine", "Beta", "zeta1", "zeta2", ".hidden", "only"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        fs::write(root.join("alfile.txt"), "x").unwrap();
        fs::create_dir(root.join("alpha/inner")).unwrap();
        root
    }

    fn complete(root: &Path, text: &str) -> Option<Completion> {
        complete_folders(text, root, Some(root), false)
    }

    #[test]
    fn windows_separators_are_recognised_only_on_windows() {
        assert!(is_separator('/', false) && is_separator('/', true));
        assert!(!is_separator('\\', false) && is_separator('\\', true));
        // `~\docs` expands on Windows; on Unix it is just a strange file name.
        let (cwd, home) = (Path::new("/work"), Some(Path::new("/home/me")));
        assert_eq!(resolve_address_for("~\\docs", cwd, home, true), Some(PathBuf::from("/home/me/docs")));
        assert_eq!(resolve_address_for("~\\docs", cwd, home, false), Some(PathBuf::from("/work/~\\docs")));
    }

    #[test]
    fn single_match_and_common_prefix() {
        let root = tree("complete-basic");
        let c = complete(&root, "on").unwrap();
        assert_eq!((c.base.as_str(), c.candidates.as_slice(), c.common.as_str()), ("", &["only".to_owned()][..], "only"));

        let c = complete(&root, "al").unwrap();
        assert_eq!(c.candidates, ["alpha", "alpine"]); // the file "alfile.txt" is not offered
        assert_eq!(c.common, "alp");

        let c = complete(&root, "ze").unwrap();
        assert_eq!(c.candidates, ["zeta1", "zeta2"]);
        assert_eq!(c.common, "zeta");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn base_is_kept_as_typed_and_nested_dirs_work() {
        let root = tree("complete-base");
        let c = complete(&root, "alpha/in").unwrap();
        assert_eq!((c.base.as_str(), c.candidates.as_slice()), ("alpha/", &["inner".to_owned()][..]));
        let c = complete(&root, "~/alph").unwrap();
        assert_eq!(c.base, "~/");
        let abs = format!("{}/zeta", root.display());
        let c = complete(&root, &abs).unwrap();
        assert_eq!(c.base, format!("{}/", root.display()));
        assert_eq!(c.candidates.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_text_lists_the_current_folders_without_hidden_ones() {
        let root = tree("complete-empty");
        let c = complete(&root, "").unwrap();
        assert_eq!(c.candidates, ["alpha", "alpine", "Beta", "only", "zeta1", "zeta2"]);
        assert_eq!(c.common, "");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hidden_folders_need_a_dot_or_the_setting() {
        let root = tree("complete-hidden");
        assert!(complete(&root, "hid").is_none());
        assert_eq!(complete(&root, ".hi").unwrap().candidates, [".hidden"]);
        assert_eq!(complete_folders("hid", &root, Some(&root), true), None); // prefix is "hid", not ".hid"
        let c = complete_folders("", &root, Some(&root), true).unwrap();
        assert!(c.candidates.contains(&".hidden".to_owned()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn case_is_only_ignored_when_nothing_matches_exactly() {
        let root = tree("complete-case");
        assert_eq!(complete(&root, "be").unwrap().candidates, ["Beta"]);
        // Typed case is kept when it does not match the folder's case.
        assert_eq!(complete(&root, "be").unwrap().common, "Beta");
        // Exact-case matches win over case-insensitive ones.
        fs::create_dir(root.join("beta-lower")).unwrap();
        assert_eq!(complete(&root, "be").unwrap().candidates, ["beta-lower"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_to_complete() {
        let root = tree("complete-none");
        assert!(complete(&root, "qqq").is_none());
        assert!(complete(&root, "nosuchdir/x").is_none());
        assert!(complete(&root, "sftp://host/pa").is_none());
        assert!(complete(&root, "alfile").is_none()); // only a file matches
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_to_folders_count_as_folders() {
        let root = tree("complete-link");
        std::os::unix::fs::symlink(root.join("only"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("alfile.txt"), root.join("flink")).unwrap();
        assert_eq!(complete(&root, "li").unwrap().candidates, ["link"]);
        assert!(complete(&root, "fl").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn common_prefix_is_by_character() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(common_prefix(&names(&["äpfel", "äpfelmus"])), "äpfel");
        assert_eq!(common_prefix(&names(&["a", "b"])), "");
        assert_eq!(common_prefix(&[]), "");
    }
}
