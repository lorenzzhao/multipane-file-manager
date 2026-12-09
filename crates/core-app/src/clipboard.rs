//! Reading file lists from the clipboard text formats of file managers.

use std::path::PathBuf;

/// The local path of a `file://` URI (percent-decoded); `None` for any other kind of address.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') {
        return None;
    }
    let bytes = path.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            let value = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok());
            if let Some(value) = value {
                decoded.push(value);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        Some(PathBuf::from(String::from_utf8_lossy(&decoded).into_owned()))
    }
}

/// Parses clipboard text in the GNOME format (`copy` or `cut`, then one URI per line) or as a plain
/// `text/uri-list` (`#` lines are comments). Returns the local files and whether they were cut.
pub fn parse_file_list(text: &str, gnome_format: bool) -> (Vec<PathBuf>, bool) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut cut = false;
    let mut items: Vec<&str> = Vec::new();
    if gnome_format {
        match lines.next() {
            Some("cut") => cut = true,
            Some("copy") => {}
            Some(first) => items.push(first), // no action word: treat as a URI
            None => {}
        }
    }
    items.extend(lines.filter(|l| !l.starts_with('#')));
    let files = items.into_iter().filter_map(file_uri_to_path).collect();
    (files, cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn gnome_format_says_copy_or_cut() {
        let (files, cut) = parse_file_list("cut\nfile:///tmp/a%20b\nfile:///tmp/c\n", true);
        assert!(cut);
        assert_eq!(files, [PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]);
        let (files, cut) = parse_file_list("copy\nfile:///tmp/x\n", true);
        assert!(!cut);
        assert_eq!(files, [PathBuf::from("/tmp/x")]);
    }

    #[test]
    fn uri_list_skips_comments_and_remote_locations() {
        let (files, cut) = parse_file_list("# list\nfile:///tmp/a\nsmb://host/share/file\n\nfile:///tmp/b\n", false);
        assert!(!cut);
        assert_eq!(files, [PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]);
    }
}

#[cfg(test)]
mod uri_tests {
    use super::*;

    #[test]
    fn file_uris_are_decoded() {
        assert_eq!(file_uri_to_path("file:///tmp/a%20b%C3%A4"), Some(PathBuf::from("/tmp/a bä")));
        assert_eq!(file_uri_to_path("file://localhost/tmp/x"), Some(PathBuf::from("/tmp/x")));
        assert_eq!(file_uri_to_path("file:///tmp/100%"), Some(PathBuf::from("/tmp/100%")));
        assert_eq!(file_uri_to_path("smb://host/share"), None);
        assert_eq!(file_uri_to_path("file://otherhost/tmp"), None);
    }
}
