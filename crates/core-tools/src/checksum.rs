//! SHA-256 checksums: compute for files, write and verify `SHA256SUMS` files.

use core_ops::hash::sha256_file;
use core_ops::OpError;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyStatus {
    Ok,
    Mismatch,
    Missing,
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyResult {
    pub path: PathBuf,
    pub status: VerifyStatus,
}

/// Hashes every file. An unreadable file yields an `Err(message)` entry;
/// only cancellation aborts the whole run.
pub fn checksum_files(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    on_each: &mut dyn FnMut(&Path),
) -> Result<Vec<(PathBuf, Result<String, String>)>, OpError> {
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        on_each(path);
        match sha256_file(path, cancel) {
            Ok(hash) => out.push((path.clone(), Ok(hash))),
            Err(OpError::Cancelled) => return Err(OpError::Cancelled),
            Err(e) => out.push((path.clone(), Err(e.to_string()))),
        }
    }
    Ok(out)
}

/// `hash  name` lines, as written by `sha256sum`.
pub fn format_sums(entries: &[(String, String)]) -> String {
    entries.iter().map(|(hash, name)| format!("{hash}  {name}\n")).collect()
}

/// Parses `sha256sum`-style text. Lines that do not look like
/// `<64 hex chars> <name>` (optionally `*name` for binary mode) are ignored.
pub fn parse_sums(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (hash, rest) = line.split_once(char::is_whitespace)?;
            if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let name = rest.trim_start().trim_start_matches('*');
            (!name.is_empty()).then(|| (hash.to_ascii_lowercase(), name.to_owned()))
        })
        .collect()
}

pub fn looks_like_sums_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.ends_with(".sha256") || name.ends_with(".sha256sum") || name == "sha256sums"
}

/// Verifies every entry of a sums file; names are relative to the file's folder.
pub fn verify_sums_file(sums: &Path, cancel: &AtomicBool) -> Result<Vec<VerifyResult>, OpError> {
    let text = std::fs::read_to_string(sums)
        .map_err(|source| OpError::Io { path: sums.to_path_buf(), source })?;
    let base = sums.parent().unwrap_or_else(|| Path::new("."));
    let mut results = Vec::new();
    for (expected, name) in parse_sums(&text) {
        let path = base.join(&name);
        let status = if std::fs::symlink_metadata(&path).is_err() {
            VerifyStatus::Missing
        } else {
            match sha256_file(&path, cancel) {
                Ok(actual) if actual == expected => VerifyStatus::Ok,
                Ok(_) => VerifyStatus::Mismatch,
                Err(OpError::Cancelled) => return Err(OpError::Cancelled),
                Err(e) => VerifyStatus::Unreadable(e.to_string()),
            }
        };
        results.push(VerifyResult { path, status });
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use std::fs;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn parse_and_format_round_trip() {
        let text = format!("# comment\n{ABC}  a.txt\n{ABC} *b.bin\nnot a line\n{}  short\n", "ab");
        let parsed = parse_sums(&text);
        assert_eq!(parsed, vec![(ABC.to_owned(), "a.txt".to_owned()), (ABC.to_owned(), "b.bin".to_owned())]);
        assert_eq!(format_sums(&parsed), format!("{ABC}  a.txt\n{ABC}  b.bin\n"));
    }

    #[test]
    fn verify_reports_ok_mismatch_and_missing() {
        let root = scratch("verify-sums");
        fs::write(root.join("good"), "abc").unwrap();
        fs::write(root.join("bad"), "tampered").unwrap();
        let sums = format!("{ABC}  good\n{ABC}  bad\n{ABC}  gone\n");
        fs::write(root.join("SHA256SUMS"), sums).unwrap();
        let r = verify_sums_file(&root.join("SHA256SUMS"), &AtomicBool::new(false)).unwrap();
        let status: Vec<_> = r.iter().map(|x| x.status.clone()).collect();
        assert_eq!(status, vec![VerifyStatus::Ok, VerifyStatus::Mismatch, VerifyStatus::Missing]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn checksum_files_keeps_going_after_unreadable_file() {
        let root = scratch("sums-files");
        fs::write(root.join("a"), "abc").unwrap();
        let out = checksum_files(
            &[root.join("missing"), root.join("a")],
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert!(out[0].1.is_err());
        assert_eq!(out[1].1.as_deref(), Ok(ABC));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sums_file_names() {
        assert!(looks_like_sums_file(Path::new("/x/SHA256SUMS")));
        assert!(looks_like_sums_file(Path::new("/x/app.tar.gz.sha256")));
        assert!(!looks_like_sums_file(Path::new("/x/readme.txt")));
    }
}
