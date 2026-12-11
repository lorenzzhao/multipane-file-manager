//! File-name rules shared by the rename dialogs.

/// A name that can be used for one entry of a folder (no separator, not empty, not `.`/`..`).
pub fn is_valid_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

#[cfg(test)]
mod tests {
    use super::is_valid_file_name;

    #[test]
    fn names_with_separators_or_dots_only_are_rejected() {
        for bad in ["", ".", "..", "a/b", "a\0b"] {
            assert!(!is_valid_file_name(bad), "{bad:?}");
        }
        assert!(is_valid_file_name("photo 1.jpg"));
    }
}
