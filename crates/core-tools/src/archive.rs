//! Extract `.zip`, `.jar`, `.tar`, `.tar.gz` / `.tgz` and create `.zip`.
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
    Tar,
    TarGz,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") || name.ends_with(".jar") {
        Some(Kind::Zip)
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

    let result = write_zip(sources, out, &partial, cancel, on_progress);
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
    sources: &[PathBuf],
    out: &Path,
    partial: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(&Progress),
) -> Result<Summary, OpError> {
    let file = File::create(partial).map_err(io_err(partial))?;
    let (items_total, bytes_total) = sources
        .iter()
        .map(|s| core_ops::scan_tree(s))
        .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let mut job = ZipJob {
        writer: zip::ZipWriter::new(file),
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

fn add_entry(job: &mut ZipJob, path: &Path, name: &str) -> Result<(), OpError> {
    check(job.cancel)?;
    if path == job.out || path == job.partial {
        return Ok(()); // never zip the archive into itself
    }
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if meta.file_type().is_symlink() {
        job.summary.skipped += 1;
        return Ok(());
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

    if meta.is_dir() {
        job.writer
            .add_directory(format!("{name}/"), options)
            .map_err(|e| bad_archive(path, e))?;
        for entry in fs::read_dir(path).map_err(io_err(path))? {
            let entry = entry.map_err(io_err(path))?;
            let child = format!("{name}/{}", entry.file_name().to_string_lossy());
            add_entry(job, &entry.path(), &child)?;
        }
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
        return Ok(());
    }
    job.progress.items_done += 1;
    job.summary.processed += 1;
    (job.on_progress)(&job.progress);
    Ok(())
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
        for yes in ["a.zip", "A.ZIP", "x.tar.gz", "x.tgz", "x.tar", "app.jar"] {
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
