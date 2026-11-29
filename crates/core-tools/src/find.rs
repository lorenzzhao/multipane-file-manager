//! Find files by name pattern, size and content.
//!
//! Symlinks are not followed. Unreadable folders are skipped silently.
//! Content search handles text files up to 32 MiB (files with a NUL byte
//! in the first 8 KiB count as binary and never match) and folds case for
//! ASCII only.

use core_ops::OpError;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const CONTENT_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Query {
    /// `*` and `?` wildcards; without wildcards: "name contains". Empty matches all.
    pub name: String,
    pub content: Option<String>,
    pub case_sensitive: bool,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub include_hidden: bool,
}

impl Default for Query {
    fn default() -> Self {
        Query {
            name: String::new(),
            content: None,
            case_sensitive: false,
            min_size: None,
            max_size: None,
            include_hidden: false,
        }
    }
}

pub fn glob_match(pattern: &str, text: &str, case_sensitive: bool) -> bool {
    let fold = |s: &str| -> Vec<char> {
        if case_sensitive {
            s.chars().collect()
        } else {
            s.chars().flat_map(char::to_lowercase).collect()
        }
    };
    let (p, t) = (fold(pattern), fold(text));
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn name_matches(q: &Query, name: &str) -> bool {
    if q.name.is_empty() {
        true
    } else if q.name.contains(['*', '?']) {
        glob_match(&q.name, name, q.case_sensitive)
    } else if q.case_sensitive {
        name.contains(&q.name)
    } else {
        name.to_lowercase().contains(&q.name.to_lowercase())
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}

fn file_contains(path: &Path, needle: &str, case_sensitive: bool) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    if meta.len() > CONTENT_LIMIT {
        return false;
    }
    let Ok(mut bytes) = fs::read(path) else { return false };
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return false;
    }
    if case_sensitive {
        contains_bytes(&bytes, needle.as_bytes())
    } else {
        bytes.make_ascii_lowercase();
        contains_bytes(&bytes, needle.to_ascii_lowercase().as_bytes())
    }
}

/// Walks `root` and calls `on_match` for every match.
pub fn find(
    root: &Path,
    query: &Query,
    cancel: &AtomicBool,
    on_match: &mut dyn FnMut(&Path),
) -> Result<(), OpError> {
    walk(root, query, cancel, on_match)
}

fn walk(
    root: &Path,
    q: &Query,
    cancel: &AtomicBool,
    on_match: &mut dyn FnMut(&Path),
) -> Result<(), OpError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(OpError::Cancelled);
    }
    // Explicit stack instead of recursion: a deep tree must not overflow a
    // worker thread's stack. Unreadable folders are skipped silently.
    let Ok(names) = core_ops::list_names(root) else { return Ok(()) };
    let mut stack = vec![(root.to_path_buf(), names.into_iter())];
    while let Some((dir, names)) = stack.last_mut() {
        if cancel.load(Ordering::Relaxed) {
            return Err(OpError::Cancelled);
        }
        let Some(name_os) = names.next() else {
            stack.pop();
            continue;
        };
        let name = name_os.to_string_lossy().into_owned();
        if !q.include_hidden && name.starts_with('.') {
            continue;
        }
        let path = dir.join(&name_os);
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        let file_type = meta.file_type();
        if file_type.is_dir() {
            // Folders only match on name, and only when no file-level filter is set.
            let name_only = q.content.is_none() && q.min_size.is_none() && q.max_size.is_none();
            if name_only && !q.name.is_empty() && name_matches(q, &name) {
                on_match(&path);
            }
            if let Ok(children) = core_ops::list_names(&path) {
                stack.push((path, children.into_iter()));
            }
        } else if file_type.is_file() && name_matches(q, &name) {
            let size_ok = q.min_size.map_or(true, |min| meta.len() >= min) && q.max_size.map_or(true, |max| meta.len() <= max);
            let content_ok = q.content.as_deref().map_or(true, |c| file_contains(&path, c, q.case_sensitive));
            if size_ok && content_ok {
                on_match(&path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use std::path::PathBuf;

    fn run(root: &Path, q: &Query) -> Vec<String> {
        let mut found = Vec::new();
        find(root, q, &AtomicBool::new(false), &mut |p| {
            found.push(p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")) // same text on every platform
        })
        .unwrap();
        found.sort();
        found
    }

    fn tree(tag: &str) -> PathBuf {
        let root = scratch(tag);
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("notes.txt"), "Hello World").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src/deep/lib.rs"), "pub fn hello() {}").unwrap();
        fs::write(root.join(".hidden.txt"), "hello").unwrap();
        fs::write(root.join("blob.bin"), [0u8, 1, 2, b'h', b'e', b'l', b'l', b'o']).unwrap();
        root
    }

    #[test]
    fn glob_basics() {
        assert!(glob_match("*.rs", "main.rs", false));
        assert!(glob_match("*.RS", "main.rs", false));
        assert!(!glob_match("*.RS", "main.rs", true));
        assert!(glob_match("m??n.*", "main.rs", true));
        assert!(glob_match("*", "", true));
        assert!(!glob_match("a*b", "acd", true));
        assert!(glob_match("a*b*c", "aXbYbZc", true));
    }

    #[test]
    fn finds_by_glob_and_substring() {
        let root = tree("find-name");
        assert_eq!(run(&root, &Query { name: "*.rs".into(), ..Query::default() }), ["src/deep/lib.rs", "src/main.rs"]);
        assert_eq!(run(&root, &Query { name: "NOTES".into(), ..Query::default() }), ["notes.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hidden_files_are_opt_in() {
        let root = tree("find-hidden");
        let q = Query { name: "hidden".into(), ..Query::default() };
        assert!(run(&root, &q).is_empty());
        let q = Query { include_hidden: true, ..q };
        assert_eq!(run(&root, &q), [".hidden.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn content_search_skips_binary_and_folds_ascii_case() {
        let root = tree("find-content");
        let q = Query { content: Some("HELLO".into()), ..Query::default() };
        assert_eq!(run(&root, &q), ["notes.txt", "src/deep/lib.rs"]);
        let q = Query { content: Some("HELLO".into()), case_sensitive: true, ..Query::default() };
        assert!(run(&root, &q).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn size_filters() {
        let root = tree("find-size");
        let q = Query { min_size: Some(15), ..Query::default() };
        assert_eq!(run(&root, &q), ["src/deep/lib.rs"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn directories_match_by_name() {
        let root = tree("find-dirs");
        assert_eq!(run(&root, &Query { name: "deep".into(), ..Query::default() }), ["src/deep"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_aborts() {
        let root = tree("find-cancel");
        let r = find(&root, &Query::default(), &AtomicBool::new(true), &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        let _ = fs::remove_dir_all(&root);
    }
}
