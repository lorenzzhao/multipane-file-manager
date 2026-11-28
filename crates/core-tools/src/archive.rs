//! Extract `.zip`, `.jar`, `.7z`, `.tar`, `.tar.gz` / `.tgz`; create `.zip`
//! and add files to an existing `.zip`. Password-protected 7z is not supported.
//!
//! Safety: entries that would land outside the destination are skipped
//! (zip: `enclosed_name`, tar: `unpack_in`), and symlinks and hard links
//! inside archives are never created. There is no size limit, so a
//! decompression bomb can fill the disk.

use core_ops::{OpError, Progress, Summary};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Zip,
    SevenZ,
    Tar,
    TarGz,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") || name.ends_with(".jar") {
        Some(Kind::Zip)
    } else if name.ends_with(".7z") {
        Some(Kind::SevenZ)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(Kind::TarGz)
    } else if name.ends_with(".tar") {
        Some(Kind::Tar)
    } else {
        None
    }
}

pub fn is_archive(path: &Path) -> bool {
    kind_of(path).is_some()
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> OpError + '_ {
    move |source| OpError::Io { path: path.to_path_buf(), source }
}

fn bad_archive(path: &Path, e: impl std::fmt::Display) -> OpError {
    OpError::Invalid(format!("{}: {e}", path.display()))
}

fn check(cancel: &AtomicBool) -> Result<(), OpError> {
    if cancel.load(Ordering::Relaxed) {
        Err(OpError::Cancelled)
    } else {
        Ok(())
    }
}

/// Extracts `archive` into the existing folder `dest`.
pub fn extract(
    archive: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    match kind_of(archive) {
        Some(Kind::Zip) => extract_zip(archive, dest, cancel, on_progress),
        Some(Kind::SevenZ) => extract_7z(archive, dest, cancel, on_progress),
        Some(kind) => extract_tar(archive, dest, kind == Kind::TarGz, cancel, on_progress),
        None => Err(OpError::Invalid(format!("{} is not a supported archive", archive.display()))),
    }
}

fn extract_zip(
    archive: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let file = File::open(archive).map_err(io_err(archive))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| bad_archive(archive, e))?;
    let mut summary = Summary::default();
    let mut progress = Progress { items_total: zip.len() as u64, ..Progress::default() };

    for i in 0..zip.len() {
        check(cancel)?;
        let mut entry = zip.by_index(i).map_err(|e| bad_archive(archive, e))?;
        let is_symlink = entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
        let Some(rel) = entry.enclosed_name().filter(|_| !is_symlink) else {
            summary.skipped += 1;
            progress.items_done += 1;
            continue;
        };
        let out = dest.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(io_err(&out))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let mut file = File::create(&out).map_err(io_err(&out))?;
            let copied = io::copy(&mut entry, &mut file).map_err(io_err(&out))?;
            summary.bytes += copied;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&out, fs::Permissions::from_mode(mode & 0o777));
            }
        }
        summary.processed += 1;
        progress.items_done += 1;
        progress.current = out;
        on_progress(&progress);
    }
    Ok(summary)
}

/// A relative path made only of normal components (no `..`, no root).
fn safe_relative(name: &str) -> Option<PathBuf> {
    use std::path::Component;
    let path = Path::new(name);
    let ok = path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    (ok && path.components().any(|c| matches!(c, Component::Normal(_)))).then(|| path.to_path_buf())
}

fn extract_7z(
    archive: &Path,
    dest: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let mut reader = sevenz_rust::SevenZReader::open(archive, sevenz_rust::Password::empty())
        .map_err(|e| bad_archive(archive, e))?;
    let mut summary = Summary::default();
    let mut progress = Progress::default();
    let mut failure: Option<OpError> = None;
    let mut cancelled = false;

    let result = reader.for_each_entries(|entry, data| {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            return Ok(false);
        }
        // Unix mode lives in the high 16 bits when bit 0x8000 is set.
        let is_symlink = entry.has_windows_attributes
            && entry.windows_attributes & 0x8000 != 0
            && (entry.windows_attributes >> 16) & 0o170000 == 0o120000;
        let rel = safe_relative(&entry.name).filter(|_| !is_symlink);
        let Some(rel) = rel else {
            // Solid archives: the data must still be read to reach the next entry.
            io::copy(data, &mut io::sink()).map_err(sevenz_rust::Error::io)?;
            summary.skipped += 1;
            return Ok(true);
        };
        let out = dest.join(rel);
        let step = (|| -> Result<(), OpError> {
            if entry.is_directory() {
                fs::create_dir_all(&out).map_err(io_err(&out))?;
            } else {
                if let Some(parent) = out.parent() {
                    fs::create_dir_all(parent).map_err(io_err(parent))?;
                }
                let mut file = File::create(&out).map_err(io_err(&out))?;
                summary.bytes += io::copy(data, &mut file).map_err(io_err(&out))?;
            }
            Ok(())
        })();
        if let Err(e) = step {
            failure = Some(e);
            return Ok(false);
        }
        summary.processed += 1;
        progress.items_done += 1;
        progress.current = out;
        on_progress(&progress);
        Ok(true)
    });

    if cancelled {
        return Err(OpError::Cancelled);
    }
    if let Some(e) = failure {
        return Err(e);
    }
    result.map_err(|e| bad_archive(archive, e))?;
    Ok(summary)
}

fn extract_tar(
    archive: &Path,
    dest: &Path,
    gzip: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let file = File::open(archive).map_err(io_err(archive))?;
    let reader: Box<dyn Read> =
        if gzip { Box::new(flate2::read::GzDecoder::new(file)) } else { Box::new(file) };
    let mut tar = tar::Archive::new(reader);
    let mut summary = Summary::default();
    // Entry count is unknown without a second pass: leave totals at zero.
    let mut progress = Progress::default();

    for entry in tar.entries().map_err(io_err(archive))? {
        check(cancel)?;
        let mut entry = entry.map_err(io_err(archive))?;
        let kind = entry.header().entry_type();
        if kind.is_symlink() || kind.is_hard_link() {
            summary.skipped += 1;
            continue;
        }
        let size = entry.header().size().unwrap_or(0);
        let unpacked = entry.unpack_in(dest).map_err(io_err(archive))?;
        if unpacked {
            summary.processed += 1;
            summary.bytes += size;
            progress.items_done += 1;
            if let Ok(p) = entry.path() {
                progress.current = dest.join(p);
            }
            on_progress(&progress);
        } else {
            summary.skipped += 1;
        }
    }
    Ok(summary)
}

/// Creates the new file `out` (a zip) from `sources`. Refuses to overwrite.
/// Symlinks are skipped. The archive is written to `<out>.partial` first.
pub fn create_zip(
    sources: &[PathBuf],
    out: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    if fs::symlink_metadata(out).is_ok() {
        return Err(OpError::Invalid(format!("{} already exists", out.display())));
    }
    let mut partial = out.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);

    let result = File::create(&partial)
        .map_err(io_err(&partial))
        .and_then(|file| write_zip(zip::ZipWriter::new(file), sources, out, &partial, cancel, on_progress));
    match result {
        Ok(summary) => {
            fs::rename(&partial, out).map_err(io_err(out))?;
            Ok(summary)
        }
        Err(e) => {
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// Adds `sources` to the existing zip `archive`. The archive is rewritten via
/// a copy (`<archive>.partial`) and only replaced when everything worked.
/// Refuses to add an entry whose name already exists in the archive.
pub fn add_to_zip(
    archive: &Path,
    sources: &[PathBuf],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    if kind_of(archive) != Some(Kind::Zip) {
        return Err(OpError::Invalid(format!("only .zip archives can be modified: {}", archive.display())));
    }
    let mut new_names = Vec::new();
    for source in sources {
        let name = source
            .file_name()
            .ok_or_else(|| OpError::Invalid(format!("{} has no file name", source.display())))?
            .to_string_lossy()
            .into_owned();
        collect_names(source, &name, &mut new_names);
    }
    let existing: std::collections::HashSet<String> = {
        let file = File::open(archive).map_err(io_err(archive))?;
        let zip = zip::ZipArchive::new(file).map_err(|e| bad_archive(archive, e))?;
        zip.file_names().map(str::to_owned).collect()
    };
    if let Some(dup) = new_names.iter().find(|n| existing.contains(*n)) {
        return Err(OpError::Invalid(format!("{dup} already exists in {}", archive.display())));
    }

    let mut partial = archive.as_os_str().to_owned();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    fs::copy(archive, &partial).map_err(io_err(&partial))?;
    let result = append_zip(&partial, sources, archive, cancel, on_progress);
    match result {
        Ok(summary) => {
            fs::rename(&partial, archive).map_err(io_err(archive))?;
            Ok(summary)
        }
        Err(e) => {
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn append_zip(
    partial: &Path,
    sources: &[PathBuf],
    archive: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let file = fs::OpenOptions::new().read(true).write(true).open(partial).map_err(io_err(partial))?;
    let writer = zip::ZipWriter::new_append(file).map_err(|e| bad_archive(archive, e))?;
    write_zip(writer, sources, archive, partial, cancel, on_progress)
}

/// The zip entry names `add_entry` will create for `path`.
fn collect_names(path: &Path, name: &str, out: &mut Vec<String>) {
    // Explicit stack: deep trees must not overflow a worker thread's stack.
    let mut stack = vec![(path.to_path_buf(), name.to_owned())];
    while let Some((path, name)) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if meta.is_dir() {
            out.push(format!("{name}/"));
            if let Ok(children) = core_ops::list_names(&path) {
                for child in children {
                    stack.push((path.join(&child), format!("{name}/{}", child.to_string_lossy())));
                }
            }
        } else if meta.is_file() {
            out.push(name);
        }
    }
}

struct ZipJob<'a> {
    writer: zip::ZipWriter<File>,
    out: &'a Path,
    partial: &'a Path,
    cancel: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(&Progress),
    progress: Progress,
    summary: Summary,
}

fn write_zip(
    writer: zip::ZipWriter<File>,
    sources: &[PathBuf],
    out: &Path,
    partial: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let (items_total, bytes_total) = sources
        .iter()
        .map(|s| core_ops::scan_tree(s))
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let mut job = ZipJob {
        writer,
        out,
        partial,
        cancel,
        on_progress,
        progress: Progress { items_total, bytes_total, ..Progress::default() },
        summary: Summary::default(),
    };
    for source in sources {
        let name = source
            .file_name()
            .ok_or_else(|| OpError::Invalid(format!("{} has no file name", source.display())))?
            .to_string_lossy()
            .into_owned();
        add_entry(&mut job, source, &name)?;
    }
    job.writer.finish().map_err(|e| bad_archive(out, e))?;
    Ok(job.summary)
}

/// Adds `path` and everything below it. Walks with an explicit stack.
fn add_entry(job: &mut ZipJob, path: &Path, name: &str) -> Result<(), OpError> {
    type Level = (PathBuf, String, std::vec::IntoIter<std::ffi::OsString>);
    let mut stack: Vec<Level> = Vec::new();
    if let Some(children) = add_one(job, path, name)? {
        stack.push((path.to_path_buf(), name.to_owned(), children.into_iter()));
    }
    while let Some((dir, dir_name, children)) = stack.last_mut() {
        let Some(child) = children.next() else {
            stack.pop();
            continue;
        };
        let child_path = dir.join(&child);
        let child_name = format!("{dir_name}/{}", child.to_string_lossy());
        if let Some(grandchildren) = add_one(job, &child_path, &child_name)? {
            stack.push((child_path, child_name, grandchildren.into_iter()));
        }
    }
    Ok(())
}

/// Adds one entry. For a folder, returns the names of its children.
fn add_one(job: &mut ZipJob, path: &Path, name: &str) -> Result<Option<Vec<std::ffi::OsString>>, OpError> {
    check(job.cancel)?;
    if path == job.out || path == job.partial {
        return Ok(None); // never zip the archive into itself
    }
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if meta.file_type().is_symlink() {
        job.summary.skipped += 1;
        return Ok(None);
    }
    let mut options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(meta.len() > u32::MAX as u64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        options = options.unix_permissions(meta.mode() & 0o777);
    }
    job.progress.current = path.to_path_buf();

    let mut children = None;
    if meta.is_dir() {
        job.writer
            .add_directory(format!("{name}/"), options)
            .map_err(|e| bad_archive(path, e))?;
        children = Some(core_ops::list_names(path).map_err(io_err(path))?);
    } else if meta.is_file() {
        job.writer.start_file(name, options).map_err(|e| bad_archive(path, e))?;
        let mut input = File::open(path).map_err(io_err(path))?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            check(job.cancel)?;
            let n = input.read(&mut buf).map_err(io_err(path))?;
            if n == 0 {
                break;
            }
            job.writer.write_all(&buf[..n]).map_err(io_err(path))?;
            job.progress.bytes_done += n as u64;
            job.summary.bytes += n as u64;
            (job.on_progress)(&job.progress);
        }
    } else {
        job.summary.skipped += 1;
        return Ok(None);
    }
    job.progress.items_done += 1;
    job.summary.processed += 1;
    (job.on_progress)(&job.progress);
    Ok(children)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;

    fn no_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn detects_archive_names() {
        for yes in ["a.zip", "A.ZIP", "x.tar.gz", "x.tgz", "x.tar", "app.jar", "p.7z"] {
            assert!(is_archive(Path::new(yes)), "{yes}");
        }
        for no in ["a.txt", "zip", "a.gz"] {
            assert!(!is_archive(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn zip_round_trip() {
        let root = scratch("zip-rt");
        fs::create_dir_all(root.join("data/sub")).unwrap();
        fs::write(root.join("data/a.txt"), "alpha").unwrap();
        fs::write(root.join("data/sub/b.txt"), "beta").unwrap();
        fs::write(root.join("single.txt"), "one").unwrap();

        let out = root.join("pack.zip");
        let s = create_zip(&[root.join("data"), root.join("single.txt")], &out, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.bytes, 12);
        assert!(!root.join("pack.zip.partial").exists());

        let dest = root.join("out");
        fs::create_dir(&dest).unwrap();
        extract(&out, &dest, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(dest.join("data/a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(dest.join("data/sub/b.txt")).unwrap(), "beta");
        assert_eq!(fs::read_to_string(dest.join("single.txt")).unwrap(), "one");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_zip_refuses_to_overwrite_and_cleans_up_on_cancel() {
        let root = scratch("zip-guard");
        fs::write(root.join("a"), "x").unwrap();
        fs::write(root.join("exists.zip"), "").unwrap();
        let r = create_zip(&[root.join("a")], &root.join("exists.zip"), &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));

        let cancel = AtomicBool::new(true);
        let r = create_zip(&[root.join("a")], &root.join("new.zip"), &cancel, &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        assert!(!root.join("new.zip").exists());
        assert!(!root.join("new.zip.partial").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_slip_entries_are_skipped() {
        let root = scratch("zip-slip");
        let archive = root.join("evil.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&archive).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("../escaped.txt", o).unwrap();
            w.write_all(b"bad").unwrap();
            w.start_file("ok.txt", o).unwrap();
            w.write_all(b"good").unwrap();
            w.finish().unwrap();
        }
        let dest = root.join("dest");
        fs::create_dir(&dest).unwrap();
        let s = extract(&archive, &dest, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.skipped, 1);
        assert!(!root.join("escaped.txt").exists());
        assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "good");
        let _ = fs::remove_dir_all(&root);
    }

    fn make_7z(src_dir: &Path, out: &Path) {
        sevenz_rust::compress_to_path(src_dir, out).unwrap();
    }

    #[test]
    fn sevenz_round_trip_including_solid_archives() {
        let root = scratch("7z-rt");
        fs::create_dir_all(root.join("data/sub")).unwrap();
        fs::write(root.join("data/a.txt"), "alpha").unwrap();
        fs::write(root.join("data/sub/b.txt"), "bravo bravo").unwrap();
        fs::write(root.join("data/empty"), "").unwrap();
        make_7z(&root.join("data"), &root.join("pack.7z"));
        assert!(is_archive(&root.join("pack.7z")));

        let dest = root.join("out");
        fs::create_dir(&dest).unwrap();
        let s = extract(&root.join("pack.7z"), &dest, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "alpha");
        assert_eq!(fs::read_to_string(dest.join("sub/b.txt")).unwrap(), "bravo bravo");
        assert!(dest.join("empty").exists());
        assert_eq!(s.bytes, 16);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sevenz_path_traversal_is_skipped_and_following_entries_survive() {
        let root = scratch("7z-slip");
        let archive = root.join("evil.7z");
        {
            let mut w = sevenz_rust::SevenZWriter::create(&archive).unwrap();
            let (mut entries, mut readers) = (Vec::new(), Vec::new());
            for (i, (name, body)) in [("../escaped.txt", "bad"), ("ok.txt", "good")].into_iter().enumerate() {
                let src = root.join(format!("tmp_entry{i}"));
                fs::write(&src, body).unwrap();
                entries.push(sevenz_rust::SevenZArchiveEntry::from_path(&src, name.to_owned()));
                readers.push(sevenz_rust::SourceReader::new(File::open(&src).unwrap()));
            }
            // One call = one solid block: skipped data must still be consumed.
            w.push_archive_entries(entries, sevenz_rust::SeqReader::new(readers)).unwrap();
            w.finish().unwrap();
        }
        let dest = root.join("dest");
        fs::create_dir(&dest).unwrap();
        let s = extract(&archive, &dest, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.skipped, 1);
        assert!(!root.join("escaped.txt").exists());
        assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "good");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sevenz_corrupt_file_errors_and_cancel_works() {
        let root = scratch("7z-bad");
        fs::write(root.join("broken.7z"), "not a 7z archive at all").unwrap();
        assert!(extract(&root.join("broken.7z"), &root, &no_cancel(), &mut |_| {}).is_err());
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("d/a"), "x").unwrap();
        make_7z(&root.join("d"), &root.join("ok.7z"));
        let r = extract(&root.join("ok.7z"), &root, &AtomicBool::new(true), &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn add_to_zip_appends_and_keeps_old_entries() {
        let root = scratch("zip-add");
        fs::write(root.join("old.txt"), "old").unwrap();
        fs::write(root.join("new.txt"), "new").unwrap();
        fs::create_dir_all(root.join("dir/inner")).unwrap();
        fs::write(root.join("dir/inner/f.txt"), "deep").unwrap();
        let zip = root.join("a.zip");
        create_zip(&[root.join("old.txt")], &zip, &no_cancel(), &mut |_| {}).unwrap();

        let s = add_to_zip(&zip, &[root.join("new.txt"), root.join("dir")], &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(s.bytes, 3 + 4);
        assert!(!root.join("a.zip.partial").exists());

        let dest = root.join("out");
        fs::create_dir(&dest).unwrap();
        extract(&zip, &dest, &no_cancel(), &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(dest.join("old.txt")).unwrap(), "old");
        assert_eq!(fs::read_to_string(dest.join("new.txt")).unwrap(), "new");
        assert_eq!(fs::read_to_string(dest.join("dir/inner/f.txt")).unwrap(), "deep");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn add_to_zip_refuses_duplicates_and_other_formats_and_leaves_archive_intact() {
        let root = scratch("zip-add-guard");
        fs::write(root.join("a.txt"), "first").unwrap();
        let zip = root.join("a.zip");
        create_zip(&[root.join("a.txt")], &zip, &no_cancel(), &mut |_| {}).unwrap();
        let before = fs::read(&zip).unwrap();

        // Same name again -> refused, archive unchanged, no leftovers.
        let r = add_to_zip(&zip, &[root.join("a.txt")], &no_cancel(), &mut |_| {});
        assert!(matches!(r, Err(OpError::Invalid(_))));
        assert_eq!(fs::read(&zip).unwrap(), before);
        assert!(!root.join("a.zip.partial").exists());

        // Cancel mid-way -> archive unchanged, partial removed.
        fs::write(root.join("b.txt"), "second").unwrap();
        let r = add_to_zip(&zip, &[root.join("b.txt")], &AtomicBool::new(true), &mut |_| {});
        assert!(matches!(r, Err(OpError::Cancelled)));
        assert_eq!(fs::read(&zip).unwrap(), before);
        assert!(!root.join("a.zip.partial").exists());

        // Not a zip.
        fs::write(root.join("x.7z"), "").unwrap();
        assert!(matches!(add_to_zip(&root.join("x.7z"), &[root.join("b.txt")], &no_cancel(), &mut |_| {}), Err(OpError::Invalid(_))));
        let _ = fs::remove_dir_all(&root);
    }

    fn build_tar(path: &Path, gzip: bool) {
        let file = File::create(path).unwrap();
        let writer: Box<dyn Write> = if gzip {
            Box::new(flate2::write::GzEncoder::new(file, flate2::Compression::default()))
        } else {
            Box::new(file)
        };
        let mut b = tar::Builder::new(writer);
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o644);
        header.set_cksum();
        b.append_data(&mut header, "dir/f.txt", &b"hello"[..]).unwrap();
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        b.append_link(&mut link, "dir/link", "/etc/passwd").unwrap();
        b.into_inner().unwrap().flush().unwrap();
    }

    #[test]
    fn tar_and_tgz_extract_without_links() {
        for (name, gzip) in [("t.tar", false), ("t.tar.gz", true)] {
            let root = scratch(&format!("tar-{gzip}"));
            let archive = root.join(name);
            build_tar(&archive, gzip);
            let dest = root.join("dest");
            fs::create_dir(&dest).unwrap();
            let s = extract(&archive, &dest, &no_cancel(), &mut |_| {}).unwrap();
            assert_eq!(fs::read_to_string(dest.join("dir/f.txt")).unwrap(), "hello");
            assert!(fs::symlink_metadata(dest.join("dir/link")).is_err());
            assert_eq!(s.skipped, 1);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn unsupported_and_corrupt_archives_error() {
        let root = scratch("zip-bad");
        fs::write(root.join("a.txt"), "x").unwrap();
        fs::write(root.join("broken.zip"), "not a zip").unwrap();
        assert!(extract(&root.join("a.txt"), &root, &no_cancel(), &mut |_| {}).is_err());
        assert!(extract(&root.join("broken.zip"), &root, &no_cancel(), &mut |_| {}).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
