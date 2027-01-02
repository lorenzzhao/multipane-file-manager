//! File operations: copy, move and delete with progress reporting,
//! cooperative cancellation and a conflict policy.
//!
//! All functions are blocking. The GUI runs them on a worker thread and
//! flips the `cancel` flag from the main thread.
//!
//! Safety rules:
//! * Symlinks are never followed; they are copied as links.
//! * A directory is never copied or moved into itself.
//! * `Overwrite` refuses to replace a directory with a file or vice versa.
//! * A moved source is only deleted when nothing in it was skipped.

pub mod hash;

use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) const CHUNK: usize = 256 * 1024;

/// What to do when the destination already exists.
/// Directories that exist on both sides are always merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Conflict {
    #[default]
    Skip,
    Overwrite,
    /// Keep both: the new item becomes `name (1).ext`, `name (2).ext`, ...
    KeepBoth,
}

/// Options for [`copy_with`] and [`move_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    pub conflict: Conflict,
    /// Re-read every copied file and compare its SHA-256 with the source.
    pub verify: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Progress {
    pub items_done: u64,
    pub items_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: PathBuf,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Files, directories and links that were created or removed.
    pub processed: u64,
    pub skipped: u64,
    pub bytes: u64,
}

#[derive(Debug)]
pub enum OpError {
    Cancelled,
    Io { path: PathBuf, source: io::Error },
    Invalid(String),
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpError::Cancelled => write!(f, "operation cancelled"),
            OpError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            OpError::Invalid(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for OpError {}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> OpError + '_ {
    move |source| OpError::Io { path: path.to_path_buf(), source }
}

struct Ctx<'a> {
    conflict: Conflict,
    verify: bool,
    cancel: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(&Progress),
    progress: Progress,
    summary: Summary,
}

impl<'a> Ctx<'a> {
    fn new(
        conflict: Conflict,
        cancel: &'a AtomicBool,
        on_progress: &'a mut dyn FnMut(&Progress),
        sources: &[PathBuf],
    ) -> Self {
        let (items_total, bytes_total) = sources.iter().map(|s| scan(s)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        let progress = Progress { items_total, bytes_total, ..Progress::default() };
        Ctx { conflict, verify: false, cancel, on_progress, progress, summary: Summary::default() }
    }

    fn check(&self) -> Result<(), OpError> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(OpError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn report(&mut self) {
        (self.on_progress)(&self.progress);
    }

    fn item_done(&mut self) {
        self.progress.items_done += 1;
        self.summary.processed += 1;
        self.report();
    }
}

/// Number of items (files, dirs, links) and total file bytes below `path`.
/// Names (not paths) of everything in `dir`. The directory is closed again
/// at once, so walking a very deep tree cannot run out of file descriptors.
pub fn list_names(dir: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(dir)?.map(|entry| entry.map(|e| e.file_name())).collect()
}

fn scan(path: &Path) -> (u64, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else { return (0, 0) };
    let (mut items, mut bytes) = (1u64, if meta.is_file() { meta.len() } else { 0 });
    if !meta.is_dir() {
        return (items, bytes);
    }
    // Explicit stack instead of recursion: a deep tree must not overflow the
    // (small) stack of a worker thread.
    let mut stack = vec![(path.to_path_buf(), list_names(path).unwrap_or_default().into_iter())];
    while let Some((dir, names)) = stack.last_mut() {
        let Some(name) = names.next() else {
            stack.pop();
            continue;
        };
        let child = dir.join(&name);
        let Ok(meta) = fs::symlink_metadata(&child) else { continue };
        items += 1;
        if meta.is_dir() {
            let names = list_names(&child).unwrap_or_default().into_iter();
            stack.push((child, names));
        } else if meta.is_file() {
            bytes += meta.len();
        }
    }
    (items, bytes)
}

/// Number of items (files, dirs, links) and total file bytes below `path`.
pub fn scan_tree(path: &Path) -> (u64, u64) {
    scan(path)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.is_dir()).unwrap_or(false)
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

fn file_name(path: &Path) -> Result<&std::ffi::OsStr, OpError> {
    path.file_name()
        .ok_or_else(|| OpError::Invalid(format!("{} has no file name", path.display())))
}

fn check_dest_dir(dest_dir: &Path) -> Result<(), OpError> {
    if is_real_dir(dest_dir) || fs::metadata(dest_dir).map(|m| m.is_dir()).unwrap_or(false) {
        Ok(())
    } else {
        Err(OpError::Invalid(format!("{} is not a directory", dest_dir.display())))
    }
}

fn check_not_into_itself(src: &Path, dest_dir: &Path) -> Result<(), OpError> {
    if is_real_dir(src) {
        if let (Ok(s), Ok(d)) = (fs::canonicalize(src), fs::canonicalize(dest_dir)) {
            if d.starts_with(&s) {
                return Err(OpError::Invalid(format!(
                    "cannot copy or move {} into itself",
                    src.display()
                )));
            }
        }
    }
    Ok(())
}

/// `name (1).ext`, `name (2).ext`, ... — the first one that does not exist.
fn unique_name(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
    (1u32..)
        .map(|n| match &ext {
            Some(ext) => parent.join(format!("{stem} ({n}).{ext}")),
            None => parent.join(format!("{stem} ({n})")),
        })
        .find(|candidate| !exists(candidate))
        .expect("u32 range exhausted")
}

fn remove_path(path: &Path) -> Result<(), OpError> {
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if !meta.is_dir() {
        return fs::remove_file(path).map_err(io_err(path));
    }
    remove_tree(path, &mut |_| {})
}

/// Removes a directory tree without recursion; `on_item` sees every removed path.
fn remove_tree(root: &Path, on_item: &mut dyn FnMut(&Path)) -> Result<(), OpError> {
    let mut stack = vec![(root.to_path_buf(), list_names(root).map_err(io_err(root))?.into_iter())];
    while let Some((dir, names)) = stack.last_mut() {
        let Some(name) = names.next() else {
            let (done, _) = stack.pop().expect("stack is not empty");
            fs::remove_dir(&done).map_err(io_err(&done))?;
            on_item(&done);
            continue;
        };
        let child = dir.join(&name);
        let meta = fs::symlink_metadata(&child).map_err(io_err(&child))?;
        if meta.is_dir() {
            let names = list_names(&child).map_err(io_err(&child))?.into_iter();
            stack.push((child, names));
        } else {
            fs::remove_file(&child).map_err(io_err(&child))?;
            on_item(&child);
        }
    }
    Ok(())
}

/// A name for a temporary file next to `dst` (same folder, so that the final
/// rename stays on one file system and is atomic).
fn temp_sibling(dst: &Path) -> PathBuf {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    dst.with_file_name(format!(".mpfm-tmp-{}-{n}", std::process::id()))
}

/// Replaces `dst` safely: `write` creates the new content at a temporary path,
/// which is renamed over `dst` only if everything worked. On any error the
/// temporary file is removed and `dst` is untouched (an Overwrite that fails or
/// is cancelled must not cost the user the original).
fn replace_with(dst: &Path, write: impl FnOnce(&Path) -> Result<(), OpError>) -> Result<(), OpError> {
    let tmp = temp_sibling(dst);
    let result = write(&tmp).and_then(|()| fs::rename(&tmp, dst).map_err(io_err(dst)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// A directory that has been created in the destination and is being filled.
struct DirFrame {
    src: PathBuf,
    dst: PathBuf,
    meta: fs::Metadata,
    names: std::vec::IntoIter<OsString>,
}

/// Copies one item. A directory is only created (and its names listed): the
/// frame to fill it is returned, so that the caller can walk the tree with an
/// explicit stack.
fn begin_entry(ctx: &mut Ctx, src: &Path, dst: &Path) -> Result<Option<DirFrame>, OpError> {
    ctx.check()?;
    ctx.progress.current = src.to_path_buf();
    let meta = fs::symlink_metadata(src).map_err(io_err(src))?;
    let mut dst = dst.to_path_buf();
    // Set for Overwrite: the new content is written next to the destination and
    // renamed over it when complete, so a failed or cancelled copy loses nothing.
    let mut replace = false;

    if exists(&dst) && !(meta.is_dir() && is_real_dir(&dst)) {
        // Copying an item onto itself is only meaningful as "keep both".
        if same_file(src, &dst) && ctx.conflict != Conflict::KeepBoth {
            return Err(OpError::Invalid(format!(
                "source and destination are the same: {}",
                src.display()
            )));
        }
        match ctx.conflict {
            Conflict::Skip => {
                let (items, bytes) = scan(src);
                ctx.summary.skipped += items;
                ctx.progress.items_done += items;
                ctx.progress.bytes_done += bytes;
                ctx.report();
                return Ok(None);
            }
            Conflict::Overwrite => {
                if meta.is_dir() || is_real_dir(&dst) {
                    return Err(OpError::Invalid(format!(
                        "refusing to overwrite {} with an item of a different type",
                        dst.display()
                    )));
                }
                replace = true;
            }
            Conflict::KeepBoth => dst = unique_name(&dst),
        }
    }

    if meta.file_type().is_symlink() && !cfg!(unix) {
        // Creating symbolic links needs special privileges on Windows: skip them
        // (and say so in the summary) instead of failing the whole copy.
        ctx.summary.skipped += 1;
        ctx.progress.items_done += 1;
        ctx.report();
    } else if meta.file_type().is_symlink() {
        if replace {
            replace_with(&dst, |tmp| copy_symlink(src, tmp))?;
        } else {
            copy_symlink(src, &dst)?;
        }
        ctx.item_done();
    } else if meta.is_dir() {
        if !is_real_dir(&dst) {
            fs::create_dir(&dst).map_err(io_err(&dst))?;
        }
        let names = list_names(src).map_err(io_err(src))?.into_iter();
        return Ok(Some(DirFrame { src: src.to_path_buf(), dst, meta, names }));
    } else if meta.is_file() {
        if replace {
            replace_with(&dst, |tmp| copy_file(ctx, src, tmp, &meta))?;
        } else {
            copy_file(ctx, src, &dst, &meta)?;
        }
        ctx.item_done();
    } else {
        // Sockets, devices, fifos: not copied.
        ctx.summary.skipped += 1;
        ctx.progress.items_done += 1;
        ctx.report();
    }
    Ok(None)
}

/// A directory is complete: give it the source's modification time and mode.
/// (Time first: a mode without write permission would not matter for the
/// time, but a mode without read permission would stop us opening it.)
fn finish_dir(ctx: &mut Ctx, frame: DirFrame) {
    if let Ok(modified) = frame.meta.modified() {
        let _ = fs::File::open(&frame.dst).and_then(|dir| dir.set_modified(modified));
    }
    let _ = fs::set_permissions(&frame.dst, frame.meta.permissions());
    ctx.item_done();
}

/// Copies `src` to `dst`, walking directories with an explicit stack (deep
/// trees must not overflow the stack of a worker thread).
fn copy_entry(ctx: &mut Ctx, src: &Path, dst: &Path) -> Result<(), OpError> {
    let mut stack: Vec<DirFrame> = Vec::new();
    if let Some(root) = begin_entry(ctx, src, dst)? {
        stack.push(root);
    }
    while let Some(frame) = stack.last_mut() {
        ctx.check()?;
        let next = frame.names.next().map(|name| (frame.src.join(&name), frame.dst.join(&name)));
        match next {
            Some((child_src, child_dst)) => {
                if let Some(child) = begin_entry(ctx, &child_src, &child_dst)? {
                    stack.push(child);
                }
            }
            None => {
                let done = stack.pop().expect("stack is not empty");
                finish_dir(ctx, done);
            }
        }
    }
    Ok(())
}

/// Copies one file. If anything fails after the output file was created (disk
/// full, unreadable source, cancel, failed verification) the partial output is
/// removed again.
fn copy_file(ctx: &mut Ctx, src: &Path, dst: &Path, meta: &fs::Metadata) -> Result<(), OpError> {
    let result = copy_file_inner(ctx, src, dst, meta);
    if result.is_err() {
        let _ = fs::remove_file(dst);
    }
    result
}

fn copy_file_inner(ctx: &mut Ctx, src: &Path, dst: &Path, meta: &fs::Metadata) -> Result<(), OpError> {
    let mut input = File::open(src).map_err(io_err(src))?;
    let mut output = File::create(dst).map_err(io_err(dst))?;
    let mut buf = vec![0u8; CHUNK];
    let mut hasher = ctx.verify.then(Sha256::new);
    loop {
        if let Err(e) = ctx.check() {
            drop(output);
            let _ = fs::remove_file(dst);
            return Err(e);
        }
        let n = input.read(&mut buf).map_err(io_err(src))?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n]).map_err(io_err(dst))?;
        if let Some(h) = hasher.as_mut() {
            h.update(&buf[..n]);
        }
        ctx.progress.bytes_done += n as u64;
        ctx.summary.bytes += n as u64;
        ctx.report();
    }
    if let Ok(modified) = meta.modified() {
        let _ = output.set_modified(modified);
    }
    drop(output);
    if let Some(h) = hasher {
        let expected = hash::to_hex(&h.finalize());
        let actual = match hash::sha256_file(dst, ctx.cancel) {
            Ok(a) => a,
            Err(e) => {
                let _ = fs::remove_file(dst);
                return Err(e);
            }
        };
        if expected != actual {
            let _ = fs::remove_file(dst);
            return Err(OpError::Invalid(format!("verification failed for {}", dst.display())));
        }
    }
    let _ = fs::set_permissions(dst, meta.permissions());
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(src: &Path, dst: &Path) -> Result<(), OpError> {
    let target = fs::read_link(src).map_err(io_err(src))?;
    std::os::unix::fs::symlink(target, dst).map_err(io_err(dst))
}

#[cfg(not(unix))]
fn copy_symlink(src: &Path, _dst: &Path) -> Result<(), OpError> {
    Err(OpError::Invalid(format!("copying symlinks is not supported here: {}", src.display())))
}

/// Copies `sources` into `dest_dir` (no verification).
pub fn copy(
    sources: &[PathBuf],
    dest_dir: &Path,
    conflict: Conflict,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    copy_with(sources, dest_dir, Options { conflict, verify: false }, cancel, on_progress)
}

/// Copies `sources` into `dest_dir`.
pub fn copy_with(
    sources: &[PathBuf],
    dest_dir: &Path,
    opts: Options,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    check_dest_dir(dest_dir)?;
    let mut ctx = Ctx::new(opts.conflict, cancel, on_progress, sources);
    ctx.verify = opts.verify;
    for src in sources {
        check_not_into_itself(src, dest_dir)?;
        let dst = dest_dir.join(file_name(src)?);
        copy_entry(&mut ctx, src, &dst)?;
    }
    Ok(ctx.summary)
}

/// The network location (share, phone ...) of `path` if GVfs shows it in its FUSE folder:
/// `/run/user/1000/gvfs/smb-share:server=nas,share=docs/a` is in `smb-share:server=nas,share=docs`.
fn gvfs_mount(path: &Path) -> Option<OsString> {
    let mut parts = path.components().map(|c| c.as_os_str());
    parts.find(|c| *c == "gvfs" || *c == ".gvfs")?;
    parts.next().filter(|mount| mount.to_string_lossy().contains(':')).map(OsString::from)
}

/// True if moving `src` into `dest_dir` goes from one GVfs location to another. All of them are on
/// the same FUSE file system, so a rename does not fail there: GVfs copies the whole file within
/// that one call, without progress or cancel, and every program that looks into the folders hangs
/// (and cannot even be killed) until it is done.
fn between_gvfs_mounts(src: &Path, dest_dir: &Path) -> bool {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let from = gvfs_mount(&real(src.parent().unwrap_or(src)));
    from.is_some() && from != gvfs_mount(&real(dest_dir))
}

/// Moves `sources` into `dest_dir` (no verification).
pub fn move_items(
    sources: &[PathBuf],
    dest_dir: &Path,
    conflict: Conflict,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    move_with(sources, dest_dir, Options { conflict, verify: false }, cancel, on_progress)
}

/// Moves `sources` into `dest_dir`: rename when possible, otherwise (another drive or
/// another network location) copy (verified if requested) and then delete the source, only if
/// nothing was skipped.
pub fn move_with(
    sources: &[PathBuf],
    dest_dir: &Path,
    opts: Options,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    check_dest_dir(dest_dir)?;
    let mut ctx = Ctx::new(opts.conflict, cancel, on_progress, sources);
    ctx.verify = opts.verify;
    for src in sources {
        ctx.check()?;
        check_not_into_itself(src, dest_dir)?;
        let dst = dest_dir.join(file_name(src)?);
        let (items, bytes) = scan(src);

        if exists(&dst) && same_file(src, &dst) {
            // Moving an item into the folder it is already in.
            ctx.summary.skipped += items;
            ctx.progress.items_done += items;
            ctx.progress.bytes_done += bytes;
            ctx.report();
            continue;
        }

        if !exists(&dst) && !between_gvfs_mounts(src, dest_dir) {
            match fs::rename(src, &dst) {
                Ok(()) => {
                    ctx.progress.items_done += items;
                    ctx.progress.bytes_done += bytes;
                    ctx.summary.processed += items;
                    ctx.report();
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(OpError::Io { path: src.clone(), source: e }),
            }
        }

        let skipped_before = ctx.summary.skipped;
        copy_entry(&mut ctx, src, &dst)?;
        if ctx.summary.skipped == skipped_before {
            remove_path(src)?;
        }
    }
    Ok(ctx.summary)
}

/// Permanently deletes `paths` (directories recursively, links not followed).
pub fn delete(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let mut ctx = Ctx::new(Conflict::Skip, cancel, on_progress, paths);
    for path in paths {
        delete_tree(&mut ctx, path)?;
    }
    Ok(ctx.summary)
}

/// Moves `paths` to the system trash (freedesktop trash on Linux, Recycle Bin
/// on Windows). Cancel is checked between items.
pub fn trash_items(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let mut ctx = Ctx::new(Conflict::Skip, cancel, on_progress, &[]);
    ctx.progress.items_total = paths.len() as u64;
    for path in paths {
        ctx.check()?;
        ctx.progress.current = path.clone();
        move_to_system_trash(path)?;
        ctx.item_done();
    }
    Ok(ctx.summary)
}

#[cfg(feature = "trash")]
fn move_to_system_trash(path: &Path) -> Result<(), OpError> {
    trash::delete(path).map_err(|e| OpError::Invalid(format!("cannot move {} to the trash: {e}", path.display())))
}

#[cfg(not(feature = "trash"))]
fn move_to_system_trash(_path: &Path) -> Result<(), OpError> {
    Err(OpError::Invalid("This system has no trash.".into()))
}

fn delete_tree(ctx: &mut Ctx, path: &Path) -> Result<(), OpError> {
    ctx.check()?;
    ctx.progress.current = path.to_path_buf();
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if !meta.is_dir() {
        fs::remove_file(path).map_err(io_err(path))?;
        ctx.progress.bytes_done += if meta.is_file() { meta.len() } else { 0 };
        ctx.item_done();
        return Ok(());
    }
    // Same walk as `remove_tree`, but with cancel checks and progress.
    let mut stack = vec![(path.to_path_buf(), list_names(path).map_err(io_err(path))?.into_iter())];
    while let Some((dir, names)) = stack.last_mut() {
        ctx.check()?;
        let Some(name) = names.next() else {
            let (done, _) = stack.pop().expect("stack is not empty");
            fs::remove_dir(&done).map_err(io_err(&done))?;
            ctx.item_done();
            continue;
        };
        let child = dir.join(&name);
        ctx.progress.current = child.clone();
        let meta = fs::symlink_metadata(&child).map_err(io_err(&child))?;
        if meta.is_dir() {
            let names = list_names(&child).map_err(io_err(&child))?.into_iter();
            stack.push((child, names));
        } else {
            fs::remove_file(&child).map_err(io_err(&child))?;
            ctx.progress.bytes_done += if meta.is_file() { meta.len() } else { 0 };
            ctx.item_done();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mpfm-ops-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn read(p: impl AsRef<Path>) -> String {
        fs::read_to_string(p).unwrap()
    }

    #[test]
    fn copies_file_and_reports_progress() {
        let root = scratch("copy-file");
        fs::write(root.join("a.txt"), "hello").unwrap();
        fs::create_dir(root.join("dest")).unwrap();
        let mut last = Progress::default();
        let summary = copy(
            &[root.join("a.txt")],
            &root.join("dest"),
            Conflict::Skip,
            &no_cancel(),
            &mut |p| last = p.clone(),
        )
        .unwrap();
        assert_eq!(read(root.join("dest/a.txt")), "hello");
        assert_eq!(summary, Summary { processed: 1, skipped: 0, bytes: 5 });
        assert_eq!((last.items_done, last.items_total), (1, 1));
        assert_eq!((last.bytes_done, last.bytes_total), (5, 5));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn verified_copy_succeeds_and_matches() {
        let root = scratch("verify");
        fs::write(root.join("a.bin"), vec![42u8; CHUNK * 2 + 17]).unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let opts = Options { conflict: Conflict::Skip, verify: true };
        let s = copy_with(&[root.join("a.bin")], &root.join("d"), opts, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.bytes, (CHUNK * 2 + 17) as u64);
        assert_eq!(fs::read(root.join("d/a.bin")).unwrap(), fs::read(root.join("a.bin")).unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_directory_tree() {
        let root = scratch("copy-tree");
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("src/one"), "1").unwrap();
        fs::write(root.join("src/sub/two"), "22").unwrap();
        fs::create_dir(root.join("dest")).unwrap();
        let s = copy(&[root.join("src")], &root.join("dest"), Conflict::Skip, &no_cancel(), &mut |_| {})
            .unwrap();
        assert_eq!(read(root.join("dest/src/one")), "1");
        assert_eq!(read(root.join("dest/src/sub/two")), "22");
        assert_eq!(s.processed, 4); // src, sub, one, two
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_skip_keeps_existing() {
        let root = scratch("skip");
        fs::write(root.join("a"), "new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/a"), "old").unwrap();
        let s = copy(&[root.join("a")], &root.join("d"), Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("d/a")), "old");
        assert_eq!((s.processed, s.skipped), (0, 1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_overwrite_replaces() {
        let root = scratch("overwrite");
        fs::write(root.join("a"), "new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/a"), "old").unwrap();
        copy(&[root.join("a")], &root.join("d"), Conflict::Overwrite, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("d/a")), "new");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn overwrite_refuses_type_mismatch() {
        let root = scratch("mismatch");
        fs::write(root.join("x"), "file").unwrap();
        fs::create_dir_all(root.join("d/x")).unwrap();
        fs::write(root.join("d/x/keep"), "keep").unwrap();
        let r = copy(&[root.join("x")], &root.join("d"), Conflict::Overwrite, &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));
        assert_eq!(read(root.join("d/x/keep")), "keep");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_keep_both_numbers_the_copy() {
        let root = scratch("keepboth");
        fs::write(root.join("a.txt"), "new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/a.txt"), "old").unwrap();
        fs::write(root.join("d/a (1).txt"), "older").unwrap();
        copy(&[root.join("a.txt")], &root.join("d"), Conflict::KeepBoth, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("d/a.txt")), "old");
        assert_eq!(read(root.join("d/a (1).txt")), "older");
        assert_eq!(read(root.join("d/a (2).txt")), "new");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_directories_are_merged() {
        let root = scratch("merge");
        fs::create_dir_all(root.join("src/d")).unwrap();
        fs::write(root.join("src/d/new"), "n").unwrap();
        fs::create_dir_all(root.join("dest/d")).unwrap();
        fs::write(root.join("dest/d/old"), "o").unwrap();
        copy(&[root.join("src/d")], &root.join("dest"), Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("dest/d/new")), "n");
        assert_eq!(read(root.join("dest/d/old")), "o");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn directory_into_itself_is_rejected() {
        let root = scratch("self");
        fs::create_dir_all(root.join("d/inner")).unwrap();
        let r = copy(&[root.join("d")], &root.join("d/inner"), Conflict::Skip, &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));
        let r = move_items(&[root.join("d")], &root.join("d/inner"), Conflict::Skip, &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn overwrite_onto_itself_never_destroys_the_file() {
        let root = scratch("same");
        fs::write(root.join("a"), "data").unwrap();
        let r = copy(&[root.join("a")], &root, Conflict::Overwrite, &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));
        assert_eq!(read(root.join("a")), "data");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_copied_as_links_not_followed() {
        let root = scratch("symlink");
        fs::create_dir(root.join("dest")).unwrap();
        fs::write(root.join("target"), "t").unwrap();
        std::os::unix::fs::symlink("target", root.join("link")).unwrap();
        copy(&[root.join("link")], &root.join("dest"), Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
        let meta = fs::symlink_metadata(root.join("dest/link")).unwrap();
        assert!(meta.file_type().is_symlink());
        assert_eq!(fs::read_link(root.join("dest/link")).unwrap(), PathBuf::from("target"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_renames_and_removes_source() {
        let root = scratch("move");
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("src/sub/f"), "x").unwrap();
        fs::create_dir(root.join("dest")).unwrap();
        let s = move_items(&[root.join("src")], &root.join("dest"), Conflict::Skip, &no_cancel(), &mut |_| {})
            .unwrap();
        assert!(!exists(&root.join("src")));
        assert_eq!(read(root.join("dest/src/sub/f")), "x");
        assert_eq!(s.processed, 3);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(unix)]
    fn moving_between_network_locations_copies_instead_of_renaming() {
        use std::os::unix::fs::MetadataExt;
        let dir = scratch("gvfs-move");
        let (docs, photos) = (dir.join("gvfs/smb-share:server=nas,share=docs"), dir.join("gvfs/smb-share:server=nas,share=photos"));
        fs::create_dir_all(docs.join("sub")).unwrap();
        fs::create_dir_all(&photos).unwrap();
        let big = vec![7u8; 3 * CHUNK];
        fs::write(docs.join("big"), &big).unwrap();
        let inode = |p: PathBuf| fs::metadata(p).unwrap().ino();
        let original = inode(docs.join("big"));

        // Within one share the file is renamed.
        move_items(&[docs.join("big")], &docs.join("sub"), Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(inode(docs.join("sub/big")), original);

        // To another share (here through a link to it) it is copied: cancelling in the middle keeps
        // the source and leaves nothing behind.
        let link = dir.join("link");
        std::os::unix::fs::symlink(&photos, &link).unwrap();
        let cancel = no_cancel();
        let result = move_items(&[docs.join("sub/big")], &link, Conflict::Skip, &cancel, &mut |p| {
            if p.bytes_done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(matches!(result, Err(OpError::Cancelled)), "{result:?}");
        assert_eq!(inode(docs.join("sub/big")), original);
        assert_eq!(fs::read_dir(&photos).unwrap().count(), 0);

        let mut steps = 0;
        move_items(&[docs.join("sub/big")], &link, Conflict::Skip, &no_cancel(), &mut |p| steps += u32::from(p.bytes_done > 0 && p.bytes_done < big.len() as u64)).unwrap();
        assert!(steps > 0, "no progress within the file");
        assert!(fs::read(photos.join("big")).unwrap() == big);
        assert!(!docs.join("sub/big").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn move_with_skipped_conflict_keeps_source() {
        let root = scratch("move-skip");
        fs::write(root.join("a"), "new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/a"), "old").unwrap();
        move_items(&[root.join("a")], &root.join("d"), Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("a")), "new");
        assert_eq!(read(root.join("d/a")), "old");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_with_overwrite_replaces_and_removes_source() {
        let root = scratch("move-over");
        fs::write(root.join("a"), "new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        fs::write(root.join("d/a"), "old").unwrap();
        move_items(&[root.join("a")], &root.join("d"), Conflict::Overwrite, &no_cancel(), &mut |_| {})
            .unwrap();
        assert!(!exists(&root.join("a")));
        assert_eq!(read(root.join("d/a")), "new");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_into_own_folder_is_a_noop() {
        let root = scratch("move-same");
        fs::write(root.join("a"), "data").unwrap();
        let s = move_items(&[root.join("a")], &root, Conflict::KeepBoth, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(read(root.join("a")), "data");
        assert_eq!((s.processed, s.skipped), (0, 1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_removes_trees_without_following_links() {
        let root = scratch("delete");
        fs::create_dir_all(root.join("outside")).unwrap();
        fs::write(root.join("outside/precious"), "keep").unwrap();
        fs::create_dir_all(root.join("victim/sub")).unwrap();
        fs::write(root.join("victim/sub/f"), "x").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("outside"), root.join("victim/link")).unwrap();
        let mut last = Progress::default();
        delete(&[root.join("victim")], &no_cancel(), &mut |p| last = p.clone()).unwrap();
        assert!(!exists(&root.join("victim")));
        assert_eq!(read(root.join("outside/precious")), "keep");
        assert_eq!(last.items_done, last.items_total);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(not(feature = "trash"))]
    #[test]
    fn without_a_system_trash_the_error_is_clear() {
        let root = scratch("no-trash");
        fs::write(root.join("a"), "x").unwrap();
        let r = trash_items(&[root.join("a")], &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(ref m)) if m.contains("no trash")));
        assert!(exists(&root.join("a")), "nothing was removed");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn trash_respects_cancel_before_touching_anything() {
        let root = scratch("trash-cancel");
        fs::write(root.join("a"), "x").unwrap();
        let cancel = AtomicBool::new(true);
        let r = trash_items(&[root.join("a")], &cancel, &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        assert!(exists(&root.join("a")));
        let _ = fs::remove_dir_all(&root);
    }

    /// Touches the real user trash, so it only runs on request:
    /// `cargo test -p core-ops -- --ignored`
    #[cfg(feature = "trash")]
    #[test]
    #[ignore]
    fn trash_moves_a_real_file_out_of_place() {
        let root = scratch("trash-real");
        let victim = root.join(format!("mpfm-trash-test-{}.txt", std::process::id()));
        fs::write(&victim, "x").unwrap();
        let s = trash_items(&[victim.clone()], &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.processed, 1);
        assert!(!exists(&victim));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_stops_before_anything_is_created() {
        let root = scratch("cancel");
        fs::write(root.join("a"), "x").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let cancel = AtomicBool::new(true);
        let r = copy(&[root.join("a")], &root.join("d"), Conflict::Skip, &cancel, &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        assert!(!exists(&root.join("d/a")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cancel_mid_copy_removes_partial_file() {
        let root = scratch("cancel-mid");
        fs::write(root.join("big"), vec![7u8; CHUNK * 4]).unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let cancel = AtomicBool::new(false);
        let r = copy(&[root.join("big")], &root.join("d"), Conflict::Skip, &cancel, &mut |p| {
            if p.bytes_done >= CHUNK as u64 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(matches!(r, Err(OpError::Cancelled)));
        assert!(!exists(&root.join("d/big")));
        assert!(exists(&root.join("big")));
        let _ = fs::remove_dir_all(&root);
    }
}
