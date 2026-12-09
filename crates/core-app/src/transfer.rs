//! Rules for moving files between places (drag and drop, copy and move between panes).

use std::path::{Path, PathBuf};

/// True if `dest` is `source` or lies inside it (a folder cannot be put into itself).
pub fn is_inside(dest: &Path, source: &Path) -> bool {
    dest.starts_with(source)
}

/// Which drive or share a Windows path is on ("c:", "unc:server\\share"), lower case; None for a
/// relative path. Pure text, so it can be tested everywhere.
pub fn volume_key(path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    let path = path.strip_prefix("\\\\?\\").map(|rest| rest.strip_prefix("UNC\\").map_or(rest.to_owned(), |r| format!("\\\\{r}"))).unwrap_or(path);
    if let Some(unc) = path.strip_prefix("\\\\") {
        let mut parts = unc.split('\\').filter(|p| !p.is_empty());
        let (server, share) = (parts.next()?, parts.next()?);
        return Some(format!("unc:{server}\\{share}").to_lowercase());
    }
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then(|| path[..2].to_lowercase())
}

/// True if the first of `sources` lives on the same drive as the folder `dest`: then a plain drop
/// moves, else it copies.
pub fn same_device(sources: &[PathBuf], dest: &Path) -> bool {
    let parent = sources.first().and_then(|s| s.parent());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (parent.and_then(|p| std::fs::metadata(p).ok()), std::fs::metadata(dest).ok()) {
            (Some(a), Some(b)) => a.dev() == b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (parent.and_then(|p| volume_key(&p.to_string_lossy())), volume_key(&dest.to_string_lossy())) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_drives_and_shares_are_told_apart() {
        assert_eq!(volume_key(r"C:\Users\a").as_deref(), Some("c:"));
        assert_eq!(volume_key("c:/x"), volume_key(r"C:\y"));
        assert_ne!(volume_key(r"C:\x"), volume_key(r"D:\x"));
        assert_eq!(volume_key(r"\\?\D:\very\long").as_deref(), Some("d:"));
        assert_eq!(volume_key(r"\\Server\Share\a\b").as_deref(), Some(r"unc:server\share"));
        assert_eq!(volume_key(r"\\?\UNC\server\share\a"), volume_key(r"\\SERVER\SHARE"));
        assert_ne!(volume_key(r"\\server\one\a"), volume_key(r"\\server\two\a"));
        assert_eq!(volume_key("relative/path"), None);
        assert_eq!(volume_key("/home/x"), None);
    }

    #[test]
    fn a_folder_is_inside_itself_and_its_children_only() {
        assert!(is_inside(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_inside(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a/bc"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a"), Path::new("/a/b")));
    }
}
