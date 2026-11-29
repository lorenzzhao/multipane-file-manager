//! Directory compare and one-way sync.
//!
//! Compare finds what exists only on one side and which files differ.
//! Sync copies from one side to the other; it never deletes anything.
//! Entries whose type differs (file vs folder) are reported as `Different`
//! and left alone by sync.

use core_ops::hash::sha256_file;
use core_ops::{Conflict, OpError, Progress, Summary};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, SystemTime};

/// Modification times closer than this count as equal (FAT has 2 s resolution).
const TIME_TOLERANCE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// Differs, but neither side is newer (or the entry types differ).
    Different,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    /// Path relative to both roots.
    pub rel: PathBuf,
    pub kind: DiffKind,
    pub is_dir: bool,
}

fn check(cancel: &AtomicBool) -> Result<(), OpError> {
    if cancel.load(AtomicOrdering::Relaxed) {
        Err(OpError::Cancelled)
    } else {
        Ok(())
    }
}

/// Names in `dir`; a folder that does not exist counts as empty, but one that
/// cannot be read is an error: treating it as empty would report everything on
/// the other side as "only there", and a sync could act on that.
fn names_in(dir: &Path) -> Result<BTreeSet<OsString>, OpError> {
    match core_ops::list_names(dir) {
        Ok(names) => Ok(names.into_iter().collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(source) => Err(OpError::Io { path: dir.to_path_buf(), source }),
    }
}

fn time_order(a: Option<SystemTime>, b: Option<SystemTime>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => match a.duration_since(b) {
            Ok(d) if d > TIME_TOLERANCE => Ordering::Greater,
            Ok(_) => Ordering::Equal,
            Err(e) if e.duration() > TIME_TOLERANCE => Ordering::Less,
            Err(_) => Ordering::Equal,
        },
        _ => Ordering::Equal,
    }
}

fn kind_from_time(order: Ordering) -> DiffKind {
    match order {
        Ordering::Greater => DiffKind::LeftNewer,
        Ordering::Less => DiffKind::RightNewer,
        Ordering::Equal => DiffKind::Different,
    }
}

fn compare_files(
    left: &Path,
    right: &Path,
    lm: &fs::Metadata,
    rm: &fs::Metadata,
    by_content: bool,
    cancel: &AtomicBool,
) -> Result<Option<DiffKind>, OpError> {
    let order = time_order(lm.modified().ok(), rm.modified().ok());
    if lm.len() != rm.len() {
        return Ok(Some(kind_from_time(order)));
    }
    let identical = if by_content {
        sha256_file(left, cancel)? == sha256_file(right, cancel)?
    } else {
        order == Ordering::Equal
    };
    Ok((!identical).then(|| kind_from_time(order)))
}

pub fn compare_dirs(
    left: &Path,
    right: &Path,
    by_content: bool,
    cancel: &AtomicBool,
) -> Result<Vec<Diff>, OpError> {
    let mut out = Vec::new();
    // Explicit stack instead of recursion (deep trees, small worker stacks).
    let mut stack = vec![open_level(left, right, PathBuf::new())?];
    while let Some(level) = stack.last_mut() {
        check(cancel)?;
        let Some(name) = level.names.next() else {
            stack.pop();
            continue;
        };
        let child = level.rel.join(&name);
        let (lp, rp) = (left.join(&child), right.join(&child));
        let (lm, rm) = (fs::symlink_metadata(&lp).ok(), fs::symlink_metadata(&rp).ok());
        match (lm, rm) {
            (Some(l), None) => out.push(Diff { rel: child, kind: DiffKind::OnlyLeft, is_dir: l.is_dir() }),
            (None, Some(r)) => out.push(Diff { rel: child, kind: DiffKind::OnlyRight, is_dir: r.is_dir() }),
            (Some(l), Some(r)) if l.is_dir() && r.is_dir() => stack.push(open_level(left, right, child)?),
            (Some(l), Some(r)) if l.is_file() && r.is_file() => {
                if let Some(kind) = compare_files(&lp, &rp, &l, &r, by_content, cancel)? {
                    out.push(Diff { rel: child, kind, is_dir: false });
                }
            }
            (Some(l), Some(r)) if l.file_type().is_symlink() && r.file_type().is_symlink() => {
                if fs::read_link(&lp).ok() != fs::read_link(&rp).ok() {
                    out.push(Diff { rel: child, kind: DiffKind::Different, is_dir: false });
                }
            }
            (Some(_), Some(_)) => out.push(Diff { rel: child, kind: DiffKind::Different, is_dir: false }),
            (None, None) => {}
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// One folder level of the walk: the names found on either side.
struct Level {
    rel: PathBuf,
    names: std::collections::btree_set::IntoIter<OsString>,
}

fn open_level(left: &Path, right: &Path, rel: PathBuf) -> Result<Level, OpError> {
    let mut names = names_in(&left.join(&rel))?;
    names.extend(names_in(&right.join(&rel))?);
    Ok(Level { rel, names: names.into_iter() })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

/// Copy `src` into the folder `dst_dir`, replacing a file of the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncItem {
    pub src: PathBuf,
    pub dst_dir: PathBuf,
}

/// Items that make the target side catch up: entries only on the source
/// side and files that are newer on the source side.
pub fn plan_sync(left: &Path, right: &Path, diffs: &[Diff], direction: Direction) -> Vec<SyncItem> {
    let (src_root, dst_root, only, newer) = match direction {
        Direction::LeftToRight => (left, right, DiffKind::OnlyLeft, DiffKind::LeftNewer),
        Direction::RightToLeft => (right, left, DiffKind::OnlyRight, DiffKind::RightNewer),
    };
    diffs
        .iter()
        .filter(|d| d.kind == only || d.kind == newer)
        .filter_map(|d| {
            Some(SyncItem {
                src: src_root.join(&d.rel),
                dst_dir: dst_root.join(&d.rel).parent()?.to_path_buf(),
            })
        })
        .collect()
}

pub fn execute_sync(
    items: &[SyncItem],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let mut summary = Summary::default();
    let mut progress = Progress { items_total: items.len() as u64, ..Progress::default() };
    for item in items {
        check(cancel)?;
        progress.current = item.src.clone();
        on_progress(&progress);
        let s = core_ops::copy(std::slice::from_ref(&item.src), &item.dst_dir, Conflict::Overwrite, cancel, &mut |_| {})?;
        summary.processed += s.processed;
        summary.skipped += s.skipped;
        summary.bytes += s.bytes;
        progress.items_done += 1;
        on_progress(&progress);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use std::fs::File;

    fn set_mtime(path: &Path, secs_ago: u64) {
        let t = SystemTime::now() - Duration::from_secs(secs_ago);
        File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    fn pair(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = scratch(tag);
        fs::create_dir_all(root.join("L/sub")).unwrap();
        fs::create_dir_all(root.join("R/sub")).unwrap();
        (root.clone(), root.join("L"), root.join("R"))
    }

    fn diffs(l: &Path, r: &Path, by_content: bool) -> Vec<(String, DiffKind)> {
        compare_dirs(l, r, by_content, &AtomicBool::new(false))
            .unwrap()
            .into_iter()
            .map(|d| (d.rel.to_string_lossy().replace('\\', "/"), d.kind)) // same text on every platform
            .collect()
    }

    #[test]
    fn finds_only_and_newer() {
        let (root, l, r) = pair("cmp-basic");
        fs::write(l.join("same"), "x").unwrap();
        fs::write(r.join("same"), "x").unwrap();
        set_mtime(&l.join("same"), 1000);
        set_mtime(&r.join("same"), 1000);
        fs::write(l.join("only_l"), "l").unwrap();
        fs::write(r.join("only_r"), "r").unwrap();
        fs::write(l.join("sub/new_l"), "new!").unwrap();
        fs::write(r.join("sub/new_l"), "old").unwrap();
        set_mtime(&l.join("sub/new_l"), 10);
        set_mtime(&r.join("sub/new_l"), 5000);
        fs::create_dir(l.join("only_dir")).unwrap();
        fs::write(l.join("only_dir/inner"), "i").unwrap();

        assert_eq!(
            diffs(&l, &r, false),
            [
                ("only_dir".to_owned(), DiffKind::OnlyLeft),
                ("only_l".to_owned(), DiffKind::OnlyLeft),
                ("only_r".to_owned(), DiffKind::OnlyRight),
                ("sub/new_l".to_owned(), DiffKind::LeftNewer),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn by_content_detects_same_size_changes() {
        let (root, l, r) = pair("cmp-content");
        fs::write(l.join("f"), "aaaa").unwrap();
        fs::write(r.join("f"), "bbbb").unwrap();
        set_mtime(&l.join("f"), 100);
        set_mtime(&r.join("f"), 100);
        assert!(diffs(&l, &r, false).is_empty());
        assert_eq!(diffs(&l, &r, true), [("f".to_owned(), DiffKind::Different)]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn type_mismatch_is_different_and_not_synced() {
        let (root, l, r) = pair("cmp-type");
        fs::write(l.join("x"), "file").unwrap();
        fs::create_dir(r.join("x")).unwrap();
        let d = compare_dirs(&l, &r, false, &AtomicBool::new(false)).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].kind, DiffKind::Different);
        assert!(plan_sync(&l, &r, &d, Direction::LeftToRight).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sync_copies_missing_and_newer_but_never_deletes() {
        let (root, l, r) = pair("cmp-sync");
        fs::write(l.join("only_l"), "l").unwrap();
        fs::write(r.join("only_r"), "r").unwrap();
        fs::write(l.join("sub/f"), "new").unwrap();
        fs::write(r.join("sub/f"), "old!!").unwrap();
        set_mtime(&l.join("sub/f"), 10);
        set_mtime(&r.join("sub/f"), 9000);
        fs::create_dir(l.join("dir")).unwrap();
        fs::write(l.join("dir/inner"), "i").unwrap();

        let d = compare_dirs(&l, &r, false, &AtomicBool::new(false)).unwrap();
        let plan = plan_sync(&l, &r, &d, Direction::LeftToRight);
        assert_eq!(plan.len(), 3);
        execute_sync(&plan, &AtomicBool::new(false), &mut |_| {}).unwrap();

        assert_eq!(fs::read_to_string(r.join("only_l")).unwrap(), "l");
        assert_eq!(fs::read_to_string(r.join("sub/f")).unwrap(), "new");
        assert_eq!(fs::read_to_string(r.join("dir/inner")).unwrap(), "i");
        assert_eq!(fs::read_to_string(r.join("only_r")).unwrap(), "r");
        assert!(!l.join("only_r").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn right_to_left_direction() {
        let (root, l, r) = pair("cmp-rtl");
        fs::write(r.join("only_r"), "r").unwrap();
        let d = compare_dirs(&l, &r, false, &AtomicBool::new(false)).unwrap();
        let plan = plan_sync(&l, &r, &d, Direction::RightToLeft);
        assert_eq!(plan, [SyncItem { src: r.join("only_r"), dst_dir: l.clone() }]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_aborts() {
        let (root, l, r) = pair("cmp-cancel");
        assert!(matches!(compare_dirs(&l, &r, false, &AtomicBool::new(true)), Err(OpError::Cancelled)));
        let _ = fs::remove_dir_all(&root);
    }
}
