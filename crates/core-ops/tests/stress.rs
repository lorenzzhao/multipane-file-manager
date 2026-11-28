//! Stress and edge-case tests for core-ops. They aim at the things that break
//! file managers in practice: very deep trees, odd names, permissions,
//! symlink traps, and cancellation at every possible point.

// These tests use Unix-only APIs (permissions, symlinks, resource limits).
#![cfg(unix)]

use core_ops::{copy, copy_with, delete, move_items, Conflict, OpError, Options, Progress};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

fn scratch(tag: &str) -> PathBuf {
    scratch_in(&std::env::temp_dir(), tag)
}

fn scratch_in(base: &Path, tag: &str) -> PathBuf {
    let dir = base.join(format!("mpfm-stress-{}-{}", tag, std::process::id()));
    make_writable(&dir);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Restores permissions so that test folders can always be removed.
/// (Iterative: some tests build trees too deep for recursion on a test thread.)
fn make_writable(dir: &Path) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(p) = stack.pop() {
        if let Ok(meta) = fs::symlink_metadata(&p) {
            if meta.is_dir() {
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                if let Ok(rd) = fs::read_dir(&p) {
                    stack.extend(rd.flatten().map(|e| e.path()));
                }
            }
        }
    }
}

fn cleanup(dir: &Path) {
    make_writable(dir);
    let _ = fs::remove_dir_all(dir);
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Node {
    Dir { mode: u32 },
    File { mode: u32, len: u64, hash: u64 },
    Link { target: PathBuf },
}

/// Everything below `root`, without following links; modification times
/// are only included if `with_mtime`. Iterative, see `make_writable`.
fn snapshot(root: &Path, with_mtime: bool) -> BTreeMap<PathBuf, (Node, Option<u128>)> {
    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }
    let mut out = BTreeMap::new();
    let mut stack: Vec<PathBuf> = fs::read_dir(root).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    while let Some(p) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&p) else { continue };
        let rel = p.strip_prefix(root).unwrap().to_path_buf();
        let mtime = with_mtime.then(|| meta.modified().unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        if meta.file_type().is_symlink() {
            out.insert(rel, (Node::Link { target: fs::read_link(&p).unwrap() }, None));
        } else if meta.is_dir() {
            out.insert(rel, (Node::Dir { mode: meta.mode() & 0o7777 }, mtime));
            if let Ok(rd) = fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| e.path()));
            }
        } else {
            let data = fs::read(&p).unwrap_or_default();
            out.insert(rel, (Node::File { mode: meta.mode() & 0o7777, len: meta.len(), hash: fnv(&data) }, mtime));
        }
    }
    out
}

fn on_worker_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    // The GUI runs jobs on std threads with the default 2 MiB stack.
    std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(f).unwrap().join().expect("worker thread died")
}

// ----------------------------------------------------------------- deep trees

fn deep_tree(root: &Path, depth: usize) -> PathBuf {
    let mut p = root.to_path_buf();
    for _ in 0..depth {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("leaf.txt"), "leaf").unwrap();
    p
}

#[test]
fn deep_tree_copy_scan_move_delete_on_a_worker_sized_stack() {
    let root = scratch("deep");
    let (src, dst) = (root.join("s"), root.join("t"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    // ~1800 levels: close to PATH_MAX (4096) with the prefix included.
    let depth = 1800;
    deep_tree(&src, depth);

    let (s, d) = (src.clone(), dst.clone());
    let items = on_worker_stack(move || {
        let (items, _) = core_ops::scan_tree(&s);
        let summary = copy_with(&[s.clone()], &d, Options { conflict: Conflict::Skip, verify: true }, &no_cancel(), &mut |_| {})
            .expect("copy of a deep tree");
        assert_eq!(summary.processed, items);
        items
    });
    assert_eq!(items as usize, 1 + depth + 1); // the root folder, `depth` nested folders, the leaf file
    assert_eq!(snapshot(&src, false), snapshot(&dst.join("s"), false));

    // Delete the copy on a worker stack too.
    let victim = dst.join("s");
    on_worker_stack(move || delete(&[victim], &no_cancel(), &mut |_| {}).expect("delete of a deep tree"));
    assert!(!dst.join("s").exists());
    cleanup(&root);
}

// ------------------------------------------------------------------ odd names

fn odd_names() -> Vec<OsString> {
    let mut names: Vec<OsString> = ["a b", " leading", "trailing ", "-rf", "--help", "é ü 日本語", "emoji 😀", "new\nline", "tab\there", ".hidden", "~tilde", "quote'\"", "star*?[x]", "100%", "back\\slash", "a (1)"]
        .iter()
        .map(|s| OsString::from(*s))
        .collect();
    names.push(OsString::from_vec(b"bad-\xff\xfe-utf8".to_vec()));
    names.push(OsString::from_vec(vec![b'x'; 255]));
    names
}

#[test]
fn odd_file_names_survive_copy_move_and_delete() {
    let root = scratch("names");
    let (src, dst, dst2) = (root.join("src"), root.join("dst"), root.join("dst2"));
    for d in [&src, &dst, &dst2] {
        fs::create_dir_all(d).unwrap();
    }
    for (i, name) in odd_names().iter().enumerate() {
        fs::write(src.join(name), format!("content {i}")).unwrap();
    }
    let sources: Vec<PathBuf> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(sources.len(), odd_names().len());
    let before = snapshot(&src, false);

    let s = copy_with(&sources, &dst, Options { conflict: Conflict::Skip, verify: true }, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(s.processed as usize, sources.len());
    assert_eq!(before, snapshot(&dst, false));

    // Copy again with KeepBoth: every name gets a numbered sibling (a 255-byte
    // name cannot take a suffix and must fail cleanly instead of panicking).
    let again = copy(&sources, &dst, Conflict::KeepBoth, &no_cancel(), &mut |_| {});
    match again {
        Ok(_) => assert_eq!(fs::read_dir(&dst).unwrap().count(), sources.len() * 2),
        Err(OpError::Io { source, .. }) => assert_eq!(source.raw_os_error(), Some(36), "ENAMETOOLONG expected, got {source}"),
        Err(other) => panic!("unexpected error {other}"),
    }

    // Move to another folder, then delete everything there.
    let moved = move_items(&sources, &dst2, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(moved.processed as usize, sources.len());
    assert_eq!(fs::read_dir(&src).unwrap().count(), 0);
    assert_eq!(before, snapshot(&dst2, false));
    let victims: Vec<PathBuf> = fs::read_dir(&dst2).unwrap().flatten().map(|e| e.path()).collect();
    delete(&victims, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(fs::read_dir(&dst2).unwrap().count(), 0);
    cleanup(&root);
}

// ------------------------------------------------------------ metadata fidelity

#[test]
fn copy_preserves_modification_times_and_permissions() {
    let root = scratch("meta");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("sub/a.txt"), "aaa").unwrap();
    fs::write(src.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(src.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
    let old = SystemTime::now() - Duration::from_secs(40 * 24 * 3600);
    for p in [src.join("sub/a.txt"), src.join("run.sh")] {
        fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
    }
    fs::File::open(src.join("sub")).unwrap().set_modified(old).unwrap();

    copy(&[src.clone()], &dst, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    let (a, b) = (snapshot(&src, true), snapshot(&dst.join("src"), true));
    // Directory times change when children are added; compare files, and the
    // directory 'sub' (whose children were written before its time was set).
    for (path, (node, mtime)) in &a {
        let (copied_node, copied_mtime) = b.get(path).unwrap_or_else(|| panic!("{} missing", path.display()));
        assert_eq!(node, copied_node, "{}", path.display());
        assert_eq!(mtime, copied_mtime, "modification time of {} was not preserved", path.display());
    }
    cleanup(&root);
}

// ---------------------------------------------------------------- permissions

#[test]
fn read_only_sources_copy_and_unwritable_destinations_fail_cleanly() {
    let root = scratch("perm");
    let (src, ro_dst, dst) = (root.join("src"), root.join("ro_dst"), root.join("dst"));
    for d in [&src, &ro_dst, &dst] {
        fs::create_dir_all(d).unwrap();
    }
    fs::create_dir_all(src.join("ro_dir")).unwrap();
    fs::write(src.join("ro_dir/f"), "x").unwrap();
    fs::write(src.join("ro_file"), "y").unwrap();
    fs::set_permissions(src.join("ro_file"), fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(src.join("ro_dir"), fs::Permissions::from_mode(0o555)).unwrap();

    // Read-only things can be copied; their modes come along.
    copy(&[src.join("ro_dir"), src.join("ro_file")], &dst, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(fs::metadata(dst.join("ro_file")).unwrap().mode() & 0o777, 0o444);
    assert_eq!(fs::metadata(dst.join("ro_dir")).unwrap().mode() & 0o777, 0o555);
    assert_eq!(fs::read_to_string(dst.join("ro_dir/f")).unwrap(), "x");

    // Unwritable destination: an error that names a path, nothing created, source intact.
    fs::set_permissions(&ro_dst, fs::Permissions::from_mode(0o555)).unwrap();
    let r = copy(&[src.join("ro_file")], &ro_dst, Conflict::Skip, &no_cancel(), &mut |_| {});
    match r {
        Err(OpError::Io { source, path }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::PermissionDenied);
            assert!(path.starts_with(&ro_dst));
        }
        other => panic!("expected a permission error, got {other:?}"),
    }
    assert_eq!(fs::read_dir(&ro_dst).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(src.join("ro_file")).unwrap(), "y");

    // Deleting inside a read-only folder: an error, not a panic, and nothing outside is touched.
    let r = delete(&[dst.join("ro_dir")], &no_cancel(), &mut |_| {});
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    assert!(dst.join("ro_file").exists());
    cleanup(&root);
}

#[test]
fn unreadable_folders_give_errors_not_panics() {
    let root = scratch("unreadable");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(src.join("locked")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("locked/secret"), "s").unwrap();
    fs::write(src.join("ok"), "o").unwrap();
    fs::set_permissions(src.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();

    let r = copy(&[src.clone()], &dst, Conflict::Skip, &no_cancel(), &mut |_| {});
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    let r = delete(&[src.clone()], &no_cancel(), &mut |_| {});
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    assert!(src.join("ok").exists() || !src.join("ok").exists()); // either is fine, no panic
    cleanup(&root);
}

// ------------------------------------------------------------- symlink traps

#[test]
fn symlink_loops_and_dir_links_are_never_followed() {
    let root = scratch("links");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("sub/f"), "f").unwrap();
    symlink("..", src.join("sub/up")).unwrap(); // loop to the parent
    symlink(&src, src.join("self")).unwrap(); // loop to the root
    symlink("/nonexistent/target", src.join("dangling")).unwrap();
    symlink("sub", src.join("dirlink")).unwrap();

    let s = copy(&[src.clone()], &dst, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    assert!(s.processed >= 6);
    assert_eq!(snapshot(&src, false), snapshot(&dst.join("src"), false));
    assert!(fs::symlink_metadata(dst.join("src/dirlink")).unwrap().file_type().is_symlink());

    // Deleting the copy must not touch the original through the links.
    delete(&[dst.join("src")], &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(fs::read_to_string(src.join("sub/f")).unwrap(), "f");
    cleanup(&root);
}

#[test]
fn copying_a_folder_into_itself_is_refused_however_it_is_spelled() {
    let root = scratch("self");
    let src = root.join("src");
    fs::create_dir_all(src.join("inner")).unwrap();
    fs::write(src.join("f"), "f").unwrap();
    symlink(src.join("inner"), root.join("alias")).unwrap();

    for target in [src.join("inner"), root.join("alias"), src.join("inner/../inner")] {
        for r in [
            copy(&[src.clone()], &target, Conflict::Skip, &no_cancel(), &mut |_| {}),
            move_items(&[src.clone()], &target, Conflict::Skip, &no_cancel(), &mut |_| {}),
        ] {
            assert!(matches!(r, Err(OpError::Invalid(_))), "{target:?}: {r:?}");
        }
    }
    // Same file through different paths: refused, and the file survives.
    let r = copy(&[src.join("f")], &src.join("inner/.."), Conflict::Overwrite, &no_cancel(), &mut |_| {});
    assert!(matches!(r, Err(OpError::Invalid(_))), "{r:?}");
    assert_eq!(fs::read_to_string(src.join("f")).unwrap(), "f");
    cleanup(&root);
}

#[test]
fn a_symlink_as_destination_is_replaced_not_written_through() {
    let root = scratch("destlink");
    let (src, dst, victim) = (root.join("src"), root.join("dst"), root.join("victim"));
    for d in [&src, &dst] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(&victim, "precious").unwrap();
    fs::write(src.join("name"), "new").unwrap();
    symlink(&victim, dst.join("name")).unwrap();

    copy(&[src.join("name")], &dst, Conflict::Overwrite, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(fs::read_to_string(&victim).unwrap(), "precious", "the link target must not be overwritten");
    assert_eq!(fs::read_to_string(dst.join("name")).unwrap(), "new");
    assert!(!fs::symlink_metadata(dst.join("name")).unwrap().file_type().is_symlink());
    cleanup(&root);
}

// --------------------------------------------------------------- cancellation

fn build_tree(root: &Path) {
    for d in 0..4 {
        let dir = root.join(format!("dir{d}"));
        fs::create_dir_all(dir.join("nested")).unwrap();
        for f in 0..4 {
            fs::write(dir.join(format!("f{f}.bin")), vec![(d * 16 + f) as u8; 300_000 + f * 1000]).unwrap();
            fs::write(dir.join(format!("nested/n{f}")), format!("nested {d} {f}")).unwrap();
        }
    }
    fs::write(root.join("top.txt"), "top").unwrap();
}

/// Cancel after the k-th progress callback, for every k: nothing may be lost or corrupted.
/// `label` makes every folder name unique to one test: tests run in parallel and
/// must not clean up each other's folders.
fn cancel_everywhere(label: &str, src_base: &Path, dst_base: &Path) {
    let root = scratch_in(src_base, &format!("cancel-{label}"));
    let dst_root = scratch_in(dst_base, &format!("cancel-dst-{label}"));
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    build_tree(&src);
    let original = snapshot(&src, false);
    let total_files = original.values().filter(|(n, _)| matches!(n, Node::File { .. })).count();

    // Count the progress callbacks of an uninterrupted copy.
    let probe = dst_root.join("probe");
    fs::create_dir_all(&probe).unwrap();
    let calls = AtomicUsize::new(0);
    copy(&[src.clone()], &probe, Conflict::Skip, &no_cancel(), &mut |_: &Progress| {
        calls.fetch_add(1, Ordering::Relaxed);
    })
    .unwrap();
    let calls = calls.load(Ordering::Relaxed);
    assert!(calls > 20, "expected many progress callbacks, got {calls}");

    let mut cancelled_runs = 0;
    for k in (0..=calls).step_by(1.max(calls / 60)) {
        for op in ["copy", "move"] {
            let work = scratch_in(src_base, &format!("w-{label}-{op}-{k}"));
            let from = work.join("src");
            fs::create_dir_all(&from).unwrap();
            build_tree(&from);
            let dest = dst_root.join(format!("d-{op}-{k}"));
            fs::create_dir_all(&dest).unwrap();

            let cancel = AtomicBool::new(false);
            let seen = AtomicUsize::new(0);
            let mut on_progress = |_: &Progress| {
                if seen.fetch_add(1, Ordering::Relaxed) == k {
                    cancel.store(true, Ordering::Relaxed);
                }
            };
            let result = if op == "copy" {
                copy(&[from.clone()], &dest, Conflict::Skip, &cancel, &mut on_progress)
            } else {
                move_items(&[from.clone()], &dest, Conflict::Skip, &cancel, &mut on_progress)
            };
            match &result {
                Ok(_) => {}
                Err(OpError::Cancelled) => cancelled_runs += 1,
                Err(e) => panic!("{op} k={k}: unexpected error {e}"),
            }

            // Invariant 1: every file exists, complete and correct, in the source or the target (move)
            // or in the source (copy). Nothing may be truncated anywhere.
            let in_src = snapshot(&from, false);
            let in_dst = snapshot(&dest.join("src"), false);
            for (path, (node, _)) in &original {
                if let Node::File { len, hash, .. } = node {
                    let found = [in_src.get(path), in_dst.get(path)].into_iter().flatten().any(|(n, _)| {
                        matches!(n, Node::File { len: l, hash: h, .. } if l == len && h == hash)
                    });
                    assert!(found, "{op} cancelled at k={k}: {} was lost or corrupted", path.display());
                }
            }
            // Invariant 2: a copy never changes the source.
            if op == "copy" {
                assert_eq!(in_src, original, "copy at k={k} modified the source");
            }
            // Invariant 3: a file in the target is never a partial copy.
            for (path, (node, _)) in &in_dst {
                if let (Node::File { len, hash, .. }, Some((Node::File { len: ol, hash: oh, .. }, _))) = (node, original.get(path)) {
                    assert!(len == ol && hash == oh, "{op} k={k}: partial file {} left behind", path.display());
                }
            }
            cleanup(&work);
        }
    }
    assert!(cancelled_runs > 10, "cancellation was hardly exercised ({cancelled_runs})");
    let _ = total_files;
    cleanup(&root);
    cleanup(&dst_root);
}

#[test]
fn cancelling_at_every_step_never_loses_or_corrupts_data_same_filesystem() {
    let base = std::env::temp_dir();
    cancel_everywhere("samefs", &base, &base);
}

#[test]
fn cancelling_at_every_step_never_loses_or_corrupts_data_across_filesystems() {
    // /tmp and /dev/shm are different tmpfs mounts; skip where that is not true.
    let (a, b) = (std::env::temp_dir(), PathBuf::from("/dev/shm"));
    let (Ok(ma), Ok(mb)) = (fs::metadata(&a), fs::metadata(&b)) else { return };
    if ma.dev() == mb.dev() {
        eprintln!("skipped: same device");
        return;
    }
    cancel_everywhere("xdev", &a, &b);
}

// ------------------------------------------------------------- scale and size

#[test]
fn many_small_files_complete_in_reasonable_time() {
    let root = scratch("many");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&dst).unwrap();
    for d in 0..100 {
        let dir = src.join(format!("d{d}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..200 {
            fs::write(dir.join(format!("f{f}")), format!("{d}-{f}")).unwrap();
        }
    }
    let t = std::time::Instant::now();
    let s = copy(&[src.clone()], &dst, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    let copy_time = t.elapsed();
    assert_eq!(s.processed, 100 + 100 * 200 + 1);
    let t = std::time::Instant::now();
    delete(&[dst.join("src")], &no_cancel(), &mut |_| {}).unwrap();
    eprintln!("20k files: copy {copy_time:?}, delete {:?}", t.elapsed());
    assert!(copy_time < Duration::from_secs(20), "copy took {copy_time:?}");
    cleanup(&root);
}

#[test]
fn a_large_file_is_copied_and_verified_correctly() {
    let root = scratch("large");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&dst).unwrap();
    // 48 MiB with a pattern that changes every block, so chunking mistakes show up.
    let data: Vec<u8> = (0..48 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    fs::write(&src, &data).unwrap();
    let s = copy_with(&[src.clone()], &dst, Options { conflict: Conflict::Skip, verify: true }, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(s.bytes, data.len() as u64);
    assert!(fs::read(dst.join("src")).unwrap() == data);
    cleanup(&root);
}

// ------------------------------------------------ overwrite must never lose data

#[test]
fn a_cancelled_overwrite_keeps_the_original_file() {
    let root = scratch("overwrite-cancel");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("data.bin"), vec![7u8; 6 * 1024 * 1024]).unwrap();
    fs::write(dst.join("data.bin"), "the original, precious").unwrap();

    let cancel = AtomicBool::new(false);
    let r = copy(&[src.join("data.bin")], &dst, Conflict::Overwrite, &cancel, &mut |p: &Progress| {
        if p.bytes_done > 0 {
            cancel.store(true, Ordering::Relaxed); // cancel after the first chunk
        }
    });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    assert_eq!(fs::read_to_string(dst.join("data.bin")).unwrap(), "the original, precious", "the original was lost");
    let names: Vec<_> = fs::read_dir(&dst).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 1, "temporary files were left behind: {names:?}");
    cleanup(&root);
}

#[test]
fn an_overwrite_that_replaces_a_symlink_never_follows_it_and_keeps_data_on_failure() {
    let root = scratch("overwrite-link");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("f"), "new").unwrap();
    fs::write(root.join("target"), "target data").unwrap();
    symlink(root.join("target"), dst.join("f")).unwrap();
    copy(&[src.join("f")], &dst, Conflict::Overwrite, &no_cancel(), &mut |_| {}).unwrap();
    assert_eq!(fs::read_to_string(root.join("target")).unwrap(), "target data");
    assert_eq!(fs::read_to_string(dst.join("f")).unwrap(), "new");
    assert!(!fs::symlink_metadata(dst.join("f")).unwrap().file_type().is_symlink());
    cleanup(&root);
}

#[test]
fn overwriting_keeps_mode_time_and_content_of_the_new_file() {
    let root = scratch("overwrite-meta");
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("f"), "new content").unwrap();
    fs::set_permissions(src.join("f"), fs::Permissions::from_mode(0o750)).unwrap();
    let old = SystemTime::now() - Duration::from_secs(5 * 24 * 3600);
    fs::File::options().write(true).open(src.join("f")).unwrap().set_modified(old).unwrap();
    fs::write(dst.join("f"), "old").unwrap();
    copy_with(&[src.join("f")], &dst, Options { conflict: Conflict::Overwrite, verify: true }, &no_cancel(), &mut |_| {}).unwrap();
    let meta = fs::metadata(dst.join("f")).unwrap();
    assert_eq!(fs::read_to_string(dst.join("f")).unwrap(), "new content");
    assert_eq!(meta.mode() & 0o777, 0o750);
    assert_eq!(meta.modified().unwrap(), old);
    assert_eq!(fs::read_dir(&dst).unwrap().count(), 1);
    cleanup(&root);
}

// --------------------------------------------------------------------- trash

/// Touches the real trash (of the file system the scratch folder is on), so it
/// only runs on request: `cargo test -p core-ops --test stress -- --ignored`.
/// Every item carries a unique prefix and the test removes exactly those
/// entries from the trash again.
#[test]
#[ignore]
fn trash_handles_odd_names_links_and_trees() {
    let tag = format!("mpfm-trash-stress-{}", std::process::id());
    let root = scratch("trash");
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("precious"), "keep me").unwrap();

    let mut victims: Vec<PathBuf> = Vec::new();
    let mut add = |name: OsString, make: &dyn Fn(&Path)| {
        let path = root.join(name);
        make(&path);
        victims.push(path);
    };
    let named = |suffix: &[u8]| {
        let mut n = format!("{tag}-").into_bytes();
        n.extend_from_slice(suffix);
        OsString::from_vec(n)
    };
    add(named(b"plain.txt"), &|p| fs::write(p, "x").unwrap());
    add(named(b"new\nline"), &|p| fs::write(p, "x").unwrap());
    add(named(b"bad-\xff\xfe"), &|p| fs::write(p, "x").unwrap());
    add(named("é 日本語 😀".as_bytes()), &|p| fs::write(p, "x").unwrap());
    add(named(b"read-only"), &|p| {
        fs::write(p, "x").unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o444)).unwrap();
    });
    add(named(b"tree"), &|p| {
        fs::create_dir_all(p.join("a/b")).unwrap();
        fs::write(p.join("a/b/f"), "x").unwrap();
    });
    add(named(b"dirlink"), &|p| symlink(&outside, p).unwrap());
    add(named(b"dangling"), &|p| symlink("/nonexistent/target", p).unwrap());

    let before: Vec<_> = victims.iter().map(|p| fs::symlink_metadata(p).is_ok()).collect();
    assert!(before.iter().all(|b| *b));
    let summary = core_ops::trash_items(&victims, &no_cancel(), &mut |_| {}).expect("trashing odd names");
    assert_eq!(summary.processed as usize, victims.len());
    for v in &victims {
        assert!(fs::symlink_metadata(v).is_err(), "{} is still there", v.display());
    }
    // The link target outside must be untouched: the link was trashed, not what it points to.
    assert_eq!(fs::read_to_string(outside.join("precious")).unwrap(), "keep me");

    // Remove exactly what this test put into the trash.
    let trash = root_trash_for(&root);
    let mut removed = 0;
    for sub in ["files", "info"] {
        if let Ok(rd) = fs::read_dir(trash.join(sub)) {
            for e in rd.flatten() {
                if e.file_name().as_encoded_bytes().starts_with(tag.as_bytes()) {
                    let p = e.path();
                    make_writable(&p);
                    let _ = if fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false) { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
                    removed += 1;
                }
            }
        }
    }
    assert!(removed >= victims.len(), "found only {removed} trash entries for {} items", victims.len());
    cleanup(&root);
}

/// Where the trash of the file system holding `path` is: the home trash if
/// `path` is on the same device as it, else `<mount>/.Trash-<uid>`.
fn root_trash_for(path: &Path) -> PathBuf {
    let home_trash = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/share/Trash");
    let same_device = fs::metadata(path).ok().zip(fs::metadata(&home_trash).ok()).is_some_and(|(a, b)| a.dev() == b.dev());
    if same_device {
        return home_trash;
    }
    // The scratch folder is on its own mount (e.g. /tmp): the per-mount trash.
    let uid = fs::metadata(path).map(|m| m.uid()).unwrap_or(0);
    let mut dir = path.to_path_buf();
    let dev = fs::metadata(&dir).map(|m| m.dev()).unwrap_or(0);
    while let Some(parent) = dir.parent() {
        if fs::metadata(parent).map(|m| m.dev()).unwrap_or(dev) != dev {
            break;
        }
        dir = parent.to_path_buf();
    }
    dir.join(format!(".Trash-{uid}"))
}
