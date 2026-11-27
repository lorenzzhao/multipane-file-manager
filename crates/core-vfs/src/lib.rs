//! UI-independent virtual file system layer.
//!
//! Every backend (local disk, archives, SFTP, SMB, ...) implements [`Vfs`].
//! Only [`LocalVfs`] exists so far.

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Other,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// Kind of the link target for symlinks (`Other` if the link is broken).
    pub kind: EntryKind,
    pub is_symlink: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

pub trait Vfs: Send + Sync {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>>;
    fn stat(&self, path: &Path) -> io::Result<Entry>;
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Removes a file, a symlink or an empty directory.
    fn remove(&self, path: &Path) -> io::Result<()>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LocalVfs;

impl LocalVfs {
    fn entry_for(path: &Path) -> io::Result<Entry> {
        let link_meta = fs::symlink_metadata(path)?;
        let is_symlink = link_meta.file_type().is_symlink();
        let meta = if is_symlink { fs::metadata(path).ok() } else { Some(link_meta.clone()) };
        let kind = match &meta {
            Some(m) if m.is_dir() => EntryKind::Dir,
            Some(m) if m.is_file() => EntryKind::File,
            _ => EntryKind::Other,
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        Ok(Entry {
            hidden: name.starts_with('.'),
            name,
            path: path.to_path_buf(),
            kind,
            is_symlink,
            size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
            modified: meta.and_then(|m| m.modified().ok()),
        })
    }
}

impl Vfs for LocalVfs {
    fn list(&self, dir: &Path) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for item in fs::read_dir(dir)? {
            // An entry that vanishes or is unreadable must not break the listing.
            if let Ok(item) = item {
                if let Ok(entry) = Self::entry_for(&item.path()) {
                    entries.push(entry);
                }
            }
        }
        Ok(entries)
    }

    fn stat(&self, path: &Path) -> io::Result<Entry> {
        Self::entry_for(path)
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        fs::create_dir(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_dir() {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    }
}

/// Default ordering: directories first, then case-insensitive by name.
pub fn default_order(a: &Entry, b: &Entry) -> Ordering {
    b.is_dir()
        .cmp(&a.is_dir())
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mpfm-vfs-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_and_sorts_dirs_first() {
        let root = scratch_dir("list");
        fs::write(root.join("b.txt"), b"hello").unwrap();
        fs::write(root.join("A.txt"), b"x").unwrap();
        fs::create_dir(root.join("zdir")).unwrap();
        fs::write(root.join(".hidden"), b"").unwrap();

        let vfs = LocalVfs;
        let mut entries = vfs.list(&root).unwrap();
        entries.sort_by(default_order);
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zdir", ".hidden", "A.txt", "b.txt"]);
        assert!(entries[1].hidden);
        assert_eq!(entries.iter().find(|e| e.name == "b.txt").unwrap().size, 5);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_rename_remove() {
        let root = scratch_dir("ops");
        let vfs = LocalVfs;
        let d = root.join("d");
        vfs.create_dir(&d).unwrap();
        let d2 = root.join("d2");
        vfs.rename(&d, &d2).unwrap();
        assert!(vfs.stat(&d2).unwrap().is_dir());
        vfs.remove(&d2).unwrap();
        assert!(vfs.stat(&d2).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn broken_symlink_does_not_break_listing() {
        let root = scratch_dir("link");
        std::os::unix::fs::symlink(root.join("missing"), root.join("dangling")).unwrap();
        let entries = LocalVfs.list(&root).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_symlink);
        assert_eq!(entries[0].kind, EntryKind::Other);
        let _ = fs::remove_dir_all(&root);
    }
}
