//! UI-independent tools: find, directory compare/sync,
//! checksums, archives and file preview.

pub mod address;
pub mod archive;
pub mod checksum;
pub mod compare;
pub mod find;
pub mod regex;
pub mod preview;
pub mod rename;

pub use core_ops::{OpError, Progress, Summary};

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::path::PathBuf;

    pub fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mpfm-tools-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
