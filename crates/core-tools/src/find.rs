//! Find files by name or content, with optional regular expression, whole-word and case matching,
//! and a size range.
//!
//! Symlinks are not followed. Unreadable folders are skipped silently.
//! Content search handles text files up to 32 MiB (files with a NUL byte
//! in the first 8 KiB count as binary and never match); invalid UTF-8 is read lossily.

use crate::regex::Regex;
use core_ops::OpError;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const CONTENT_LIMIT: u64 = 32 * 1024 * 1024;

/// What the search text is compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    /// File and folder names.
    #[default]
    Names,
    /// The text inside files (folders never match).
    Contents,
    /// Names or contents.
    Both,
}

impl Scope {
    pub fn from_index(i: usize) -> Scope {
        match i {
            1 => Scope::Contents,
            2 => Scope::Both,
            _ => Scope::Names,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Query {
    /// The search text. Plain text means "contains"; for names `*` and `?` are wildcards unless `regex`
    /// is set. Empty matches everything.
    pub text: String,
    pub scope: Scope,
    /// Treat `text` as a regular expression (see [`crate::regex`]).
    pub regex: bool,
    /// Only whole words match (the text must not touch a letter, digit or `_` on either side).
    pub whole_word: bool,
    pub case_sensitive: bool,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub include_hidden: bool,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Plain-text containment with optional whole-word check; `needle` is already folded when `fold` is set.
fn contains_text(haystack: &str, needle: &str, whole_word: bool) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut from = 0;
    while let Some(i) = haystack[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        if !whole_word
            || (!haystack[..start].chars().next_back().is_some_and(word_char)
                && !haystack[end..].chars().next().is_some_and(word_char))
        {
            return true;
        }
        from = start + haystack[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

enum Matcher {
    All,
    Plain { needle: String, fold: bool, whole_word: bool },
    Glob { pattern: String, case_sensitive: bool },
    Re(Regex),
}

impl Matcher {
    fn new(q: &Query, allow_glob: bool) -> Result<Matcher, String> {
        if q.text.is_empty() {
            return Ok(Matcher::All);
        }
        if q.regex {
            let pattern = if q.whole_word { format!(r"\b(?:{})\b", q.text) } else { q.text.clone() };
            return Regex::new(&pattern, !q.case_sensitive).map(Matcher::Re).map_err(|e| e.to_string());
        }
        if allow_glob && q.text.contains(['*', '?']) {
            return Ok(Matcher::Glob { pattern: q.text.clone(), case_sensitive: q.case_sensitive });
        }
        let fold = !q.case_sensitive;
        let needle = if fold { q.text.to_lowercase() } else { q.text.clone() };
        Ok(Matcher::Plain { needle, fold, whole_word: q.whole_word })
    }

    fn is_match(&self, text: &str) -> bool {
        match self {
            Matcher::All => true,
            Matcher::Plain { needle, fold, whole_word } => {
                if *fold {
                    contains_text(&text.to_lowercase(), needle, *whole_word)
                } else {
                    contains_text(text, needle, *whole_word)
                }
            }
            Matcher::Glob { pattern, case_sensitive } => glob_match(pattern, text, *case_sensitive),
            Matcher::Re(re) => re.is_match(text),
        }
    }
}

/// Checks the query (the regular expression) without searching; the message is meant for the user.
pub fn validate(q: &Query) -> Result<(), String> {
    Matcher::new(q, false).map(|_| ())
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

fn file_matches(path: &Path, content: &Matcher) -> bool {
    if matches!(content, Matcher::All) {
        return true;
    }
    let Ok(meta) = fs::metadata(path) else { return false };
    if meta.len() > CONTENT_LIMIT {
        return false;
    }
    let Ok(bytes) = fs::read(path) else { return false };
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return false;
    }
    content.is_match(&String::from_utf8_lossy(&bytes))
}

/// Walks `root` and calls `on_match` for every match. An invalid regular expression gives
/// `OpError::Invalid` before anything is read.
pub fn find(
    root: &Path,
    query: &Query,
    cancel: &AtomicBool,
    on_match: &mut dyn FnMut(&Path),
) -> Result<(), OpError> {
    let name = Matcher::new(query, true).map_err(OpError::Invalid)?;
    let content = Matcher::new(query, false).map_err(OpError::Invalid)?;
    walk(root, query, &name, &content, cancel, on_match)
}

fn walk(
    root: &Path,
    q: &Query,
    name_m: &Matcher,
    content_m: &Matcher,
    cancel: &AtomicBool,
    on_match: &mut dyn FnMut(&Path),
) -> Result<(), OpError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(OpError::Cancelled);
    }
    let by_name = q.scope != Scope::Contents;
    let by_content = q.scope != Scope::Names && !q.text.is_empty();
    let size_filter = q.min_size.is_some() || q.max_size.is_some();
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
            // Folders match on their name only, never together with a size filter or a contents-only search.
            if by_name && !size_filter && !q.text.is_empty() && name_m.is_match(&name) {
                on_match(&path);
            }
            if let Ok(children) = core_ops::list_names(&path) {
                stack.push((path, children.into_iter()));
            }
        } else if file_type.is_file() {
            let size_ok = q.min_size.map_or(true, |min| meta.len() >= min) && q.max_size.map_or(true, |max| meta.len() <= max);
            if !size_ok {
                continue;
            }
            let hit = match q.scope {
                Scope::Names => name_m.is_match(&name),
                Scope::Contents => file_matches(&path, content_m),
                Scope::Both => name_m.is_match(&name) || (by_content && file_matches(&path, content_m)),
            };
            if hit {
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
        assert_eq!(run(&root, &Query { text: "*.rs".into(), ..Query::default() }), ["src/deep/lib.rs", "src/main.rs"]);
        assert_eq!(run(&root, &Query { text: "NOTES".into(), ..Query::default() }), ["notes.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hidden_files_are_opt_in() {
        let root = tree("find-hidden");
        let q = Query { text: "hidden".into(), ..Query::default() };
        assert!(run(&root, &q).is_empty());
        let q = Query { include_hidden: true, ..q };
        assert_eq!(run(&root, &q), [".hidden.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn content_search_skips_binary_and_folds_case() {
        let root = tree("find-content");
        let q = Query { text: "HELLO".into(), scope: Scope::Contents, ..Query::default() };
        assert_eq!(run(&root, &q), ["notes.txt", "src/deep/lib.rs"]);
        let q = Query { text: "HELLO".into(), scope: Scope::Contents, case_sensitive: true, ..Query::default() };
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
        assert_eq!(run(&root, &Query { text: "deep".into(), ..Query::default() }), ["src/deep"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_aborts() {
        let root = tree("find-cancel");
        let r = find(&root, &Query::default(), &AtomicBool::new(true), &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn whole_word_and_regex_options() {
        let root = scratch("find-options");
        fs::write(root.join("a.txt"), "the cat sat").unwrap();
        fs::write(root.join("b.txt"), "concatenate").unwrap();
        fs::write(root.join("Cat-notes.md"), "x").unwrap();
        let contents = |text: &str, regex: bool, whole_word: bool, case_sensitive: bool| {
            run(&root, &Query { text: text.into(), scope: Scope::Contents, regex, whole_word, case_sensitive, ..Query::default() })
        };
        assert_eq!(contents("cat", false, false, false), ["a.txt", "b.txt"]);
        assert_eq!(contents("cat", false, true, false), ["a.txt"]);
        assert_eq!(contents("CAT", false, true, true), Vec::<String>::new());
        assert_eq!(contents(r"c\w+t\b", true, false, true), ["a.txt"]);
        assert_eq!(contents(r"c\w+e\b", true, false, true), ["b.txt"]);
        assert_eq!(contents(r"c.t", true, true, true), ["a.txt"]);
        // names: whole word and regex
        let names = |text: &str, regex: bool, whole_word: bool| {
            run(&root, &Query { text: text.into(), regex, whole_word, ..Query::default() })
        };
        assert_eq!(names("cat", false, true), ["Cat-notes.md"]);
        assert_eq!(names(r"^[ab]\.txt$", true, false), ["a.txt", "b.txt"]);
        // both: a name hit or a content hit
        let both = Query { text: "notes".into(), scope: Scope::Both, ..Query::default() };
        assert_eq!(run(&root, &both), ["Cat-notes.md"]);
        let both = Query { text: "sat".into(), scope: Scope::Both, ..Query::default() };
        assert_eq!(run(&root, &both), ["a.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn invalid_regex_is_reported_not_searched() {
        let q = Query { text: "(".into(), regex: true, ..Query::default() };
        assert!(validate(&q).is_err());
        assert!(validate(&Query { text: "a(b)".into(), regex: true, ..Query::default() }).is_ok());
        let root = tree("find-badre");
        let r = find(&root, &q, &AtomicBool::new(false), &mut |_| panic!("no match expected"));
        assert!(matches!(r, Err(OpError::Invalid(_))));
        let _ = fs::remove_dir_all(&root);
    }
}
