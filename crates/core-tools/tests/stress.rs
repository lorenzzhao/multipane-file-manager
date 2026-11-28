//! Stress and edge-case tests for core-tools: hostile archives, deep trees,
//! pathological inputs, and consistency between copy, compare and sync.

// These tests use Unix-only APIs (permissions, symlinks, resource limits).
#![cfg(unix)]

use core_ops::{copy, Conflict, OpError};
use core_tools::{address, archive, checksum, compare, find, preview, rename};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mpfm-tstress-{}-{}", tag, std::process::id()));
    make_writable(&dir);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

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

fn on_worker_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    // The GUI runs jobs on std threads with the default 2 MiB stack.
    std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(f).unwrap().join().expect("worker thread died")
}

fn deep_tree(root: &Path, depth: usize) -> PathBuf {
    let mut p = root.to_path_buf();
    for _ in 0..depth {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("needle.txt"), "needle").unwrap();
    p
}

// ------------------------------------------------------------------ deep trees

#[test]
fn find_compare_and_zip_handle_deep_trees_on_a_worker_stack() {
    let root = scratch("deep");
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let depth = 1700;
    deep_tree(&a, depth);
    deep_tree(&b, depth);
    fs::write(b.join("only_right.txt"), "r").unwrap();

    let (a2, b2, root2) = (a.clone(), b.clone(), root.clone());
    on_worker_stack(move || {
        // find
        let mut hits = 0;
        find::find(&a2, &find::Query { name: "needle".into(), ..find::Query::default() }, &no_cancel(), &mut |_| hits += 1).unwrap();
        assert_eq!(hits, 1);
        // compare
        let diffs = compare::compare_dirs(&a2, &b2, false, &no_cancel()).unwrap();
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].kind, compare::DiffKind::OnlyRight);
        // zip create + add + extract
        let zip = root2.join("deep.zip");
        archive::create_zip(&[a2.clone()], &zip, &no_cancel(), &mut |_| {}).expect("create_zip on a deep tree");
        let extra = root2.join("extra");
        fs::create_dir_all(&extra).unwrap();
        fs::write(extra.join("x.txt"), "x").unwrap();
        archive::add_to_zip(&zip, &[extra.join("x.txt")], &no_cancel(), &mut |_| {}).expect("add_to_zip");
        let out = root2.join("out");
        fs::create_dir_all(&out).unwrap();
        archive::extract(&zip, &out, &no_cancel(), &mut |_| {}).expect("extract a deep zip");
        assert!(out.join("x.txt").exists());
    });
    cleanup(&root);
}

// --------------------------------------------------------------------- rename

#[test]
fn counter_overflow_and_absurd_widths_do_not_crash_or_blow_up() {
    let names: Vec<String> = (0..5).map(|i| format!("f{i}.txt")).collect();
    let spec = rename::RenameSpec { template: "[C]-[N].[E]".into(), start: u64::MAX - 1, step: u64::MAX, ..rename::RenameSpec::default() };
    let out = rename::preview(&names, &spec);
    assert_eq!(out.len(), 5); // must not panic (debug builds trap on overflow)

    for width in ["99999999999999999999", "18446744073709551615", "4294967296", "100000000"] {
        let spec = rename::RenameSpec { template: format!("x[C:{width}]"), ..rename::RenameSpec::default() };
        let t = Instant::now();
        let out = rename::preview(&names, &spec);
        assert!(t.elapsed() < Duration::from_secs(1), "width {width} was slow");
        assert!(out.iter().all(|n| n.len() < 1024), "width {width} produced a huge name ({} bytes)", out[0].len());
    }
}

#[test]
fn rename_plans_survive_hostile_names() {
    let root = scratch("rename");
    for name in ["a", "b"] {
        fs::write(root.join(name), name).unwrap();
    }
    let old = vec!["a".to_owned(), "b".to_owned()];
    for evil in ["../x", "x/y", "..", ".", "", "a\0b", "/abs"] {
        let new = vec![evil.to_owned(), "ok".to_owned()];
        assert!(rename::plan_renames(&root, &old, &new).is_err(), "{evil:?} must be rejected");
    }
    // A name that is too long for the file system fails at apply time, and rolls back.
    let long = "x".repeat(300);
    let plan = rename::plan_renames(&root, &old, &[long, "ok".to_owned()]).unwrap();
    assert!(rename::apply_renames(&plan).is_err());
    assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
    assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
    cleanup(&root);
}

// ------------------------------------------------- copy / compare / sync agree

fn populate(root: &Path) {
    fs::create_dir_all(root.join("sub/deeper")).unwrap();
    for (i, name) in ["a.txt", "b.bin", "sub/c.txt", "sub/deeper/d.txt", "é ü.txt"].iter().enumerate() {
        fs::write(root.join(name), format!("content {i}").repeat(100 + i * 50)).unwrap();
        let t = SystemTime::now() - Duration::from_secs(3600 * (i as u64 + 1));
        File::options().write(true).open(root.join(name)).unwrap().set_modified(t).unwrap();
    }
}

#[test]
fn a_copy_compares_as_identical_and_sync_converges() {
    let root = scratch("converge");
    let (a, b) = (root.join("a"), root.join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    populate(&a);

    // A fresh copy must compare as identical: otherwise every sync would "fix" everything again.
    copy(&[a.join("a.txt"), a.join("sub"), a.join("b.bin"), a.join("é ü.txt")], &b, Conflict::Skip, &no_cancel(), &mut |_| {}).unwrap();
    let diffs = compare::compare_dirs(&a, &b, false, &no_cancel()).unwrap();
    assert!(diffs.is_empty(), "a copy shows differences: {diffs:?}");
    let by_content = compare::compare_dirs(&a, &b, true, &no_cancel()).unwrap();
    assert!(by_content.is_empty(), "{by_content:?}");

    // Change things on both sides, sync both ways, and compare again: nothing left.
    fs::write(a.join("a.txt"), "changed on the left, and longer").unwrap(); // newer on the left
    fs::write(a.join("only_left.txt"), "l").unwrap();
    fs::write(b.join("only_right.txt"), "r").unwrap();
    let old = SystemTime::now() - Duration::from_secs(10 * 24 * 3600);
    File::options().write(true).open(b.join("b.bin")).unwrap().set_modified(old + Duration::from_secs(5 * 24 * 3600)).unwrap();
    fs::write(b.join("b.bin"), "changed on the right").unwrap(); // newer on the right

    let diffs = compare::compare_dirs(&a, &b, false, &no_cancel()).unwrap();
    for direction in [compare::Direction::LeftToRight, compare::Direction::RightToLeft] {
        let plan = compare::plan_sync(&a, &b, &diffs, direction);
        compare::execute_sync(&plan, &no_cancel(), &mut |_| {}).unwrap();
    }
    let after = compare::compare_dirs(&a, &b, false, &no_cancel()).unwrap();
    assert!(after.is_empty(), "sync did not converge: {after:?}");
    assert_eq!(fs::read_to_string(b.join("a.txt")).unwrap(), "changed on the left, and longer");
    assert_eq!(fs::read_to_string(a.join("b.bin")).unwrap(), "changed on the right");
    assert!(a.join("only_right.txt").exists() && b.join("only_left.txt").exists());
    cleanup(&root);
}

#[test]
fn compare_reports_unreadable_folders_instead_of_pretending_they_are_empty() {
    let root = scratch("cmp-unreadable");
    let (a, b) = (root.join("a"), root.join("b"));
    for side in [&a, &b] {
        fs::create_dir_all(side.join("locked")).unwrap();
        fs::write(side.join("locked/x"), "x").unwrap();
    }
    fs::set_permissions(a.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let r = compare::compare_dirs(&a, &b, false, &no_cancel());
    // Reporting everything under b/locked as "only right" would be a lie that sync could act on.
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    cleanup(&root);
}

// ---------------------------------------------------------- hostile archives

fn stray_files(outside: &Path, allowed: &[&str]) -> Vec<String> {
    fs::read_dir(outside)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !allowed.contains(&n.as_str()))
        .collect()
}

#[test]
fn hostile_zip_entries_never_write_outside_the_destination() {
    let root = scratch("zip-evil");
    let archive_path = root.join("evil.zip");
    {
        let mut w = zip::ZipWriter::new(File::create(&archive_path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for name in [
            "../up1.txt", "../../up2.txt", "a/../../up3.txt", "/abs_up4.txt", "..\\win_up5.txt", "C:\\win_up6.txt",
            "dir/../ok_inner.txt", "./ok_dot.txt", "ok//double.txt", "a/./b/../ok_norm.txt", "plain.txt",
        ] {
            w.start_file(name, o).unwrap();
            w.write_all(b"payload").unwrap();
        }
        w.add_directory("../evil_dir/", o).unwrap();
        w.finish().unwrap();
    }
    let dest = root.join("dest");
    fs::create_dir(&dest).unwrap();
    let before_root = stray_files(&root, &["evil.zip", "dest"]);
    assert!(before_root.is_empty());

    let r = archive::extract(&archive_path, &dest, &no_cancel(), &mut |_| {});
    assert!(r.is_ok() || matches!(r, Err(OpError::Invalid(_)) | Err(OpError::Io { .. })), "{r:?}");
    assert_eq!(stray_files(&root, &["evil.zip", "dest"]), Vec::<String>::new(), "something was written outside the destination");
    assert!(!Path::new("/abs_up4.txt").exists());
    assert!(!root.parent().unwrap().join("up2.txt").exists());
    cleanup(&root);
}

fn raw_tar_entry(builder: &mut tar::Builder<File>, name: &[u8], kind: tar::EntryType, link: Option<&[u8]>, body: &[u8]) {
    let mut h = tar::Header::new_gnu();
    {
        let gnu = h.as_gnu_mut().unwrap();
        gnu.name[..name.len()].copy_from_slice(name);
        if let Some(l) = link {
            gnu.linkname[..l.len()].copy_from_slice(l);
        }
    }
    h.set_entry_type(kind);
    h.set_size(body.len() as u64);
    h.set_mode(0o644);
    h.set_cksum();
    builder.append(&h, body).unwrap();
}

#[test]
fn hostile_tar_entries_never_write_outside_the_destination() {
    let root = scratch("tar-evil");
    let archive_path = root.join("evil.tar");
    {
        let mut b = tar::Builder::new(File::create(&archive_path).unwrap());
        raw_tar_entry(&mut b, b"../up1.txt", tar::EntryType::Regular, None, b"payload");
        raw_tar_entry(&mut b, b"a/../../up2.txt", tar::EntryType::Regular, None, b"payload");
        raw_tar_entry(&mut b, b"/abs_up3.txt", tar::EntryType::Regular, None, b"payload");
        // A link out of the destination, then a file written "through" it.
        raw_tar_entry(&mut b, b"escape", tar::EntryType::Symlink, Some(b".."), b"");
        raw_tar_entry(&mut b, b"escape/through.txt", tar::EntryType::Regular, None, b"payload");
        raw_tar_entry(&mut b, b"hard", tar::EntryType::Link, Some(b"/etc/passwd"), b"");
        raw_tar_entry(&mut b, b"ok.txt", tar::EntryType::Regular, None, b"good");
        b.finish().unwrap();
    }
    let dest = root.join("dest");
    fs::create_dir(&dest).unwrap();
    let r = archive::extract(&archive_path, &dest, &no_cancel(), &mut |_| {});
    assert!(r.is_ok() || matches!(r, Err(OpError::Invalid(_)) | Err(OpError::Io { .. })), "{r:?}");
    assert_eq!(stray_files(&root, &["evil.tar", "dest"]), Vec::<String>::new(), "something was written outside the destination");
    assert!(!Path::new("/abs_up3.txt").exists());
    // The symlink entry is skipped; "escape/through.txt" then just creates an ordinary folder.
    let escape = fs::symlink_metadata(dest.join("escape"));
    assert!(escape.map_or(true, |m| !m.file_type().is_symlink()), "symlinks from archives must not be created");
    assert!(!root.join("through.txt").exists());
    assert!(fs::symlink_metadata(dest.join("hard")).is_err());
    assert_eq!(fs::read_to_string(dest.join("ok.txt")).unwrap(), "good");
    cleanup(&root);
}

#[test]
fn truncated_and_garbage_archives_fail_cleanly() {
    let root = scratch("archive-garbage");
    // A valid zip cut at every length: never a panic.
    fs::write(root.join("a.txt"), "hello world ".repeat(200)).unwrap();
    archive::create_zip(&[root.join("a.txt")], &root.join("ok.zip"), &no_cancel(), &mut |_| {}).unwrap();
    let bytes = fs::read(root.join("ok.zip")).unwrap();
    for cut in (0..bytes.len()).step_by(7) {
        let path = root.join("cut.zip");
        fs::write(&path, &bytes[..cut]).unwrap();
        let dest = root.join(format!("d{cut}"));
        fs::create_dir(&dest).unwrap();
        let _ = archive::extract(&path, &dest, &no_cancel(), &mut |_| {}); // Ok or Err, never a panic
    }
    // Pseudo-random garbage with archive names.
    let mut x = 0x1234_5678_9abc_def0u64;
    for name in ["g.zip", "g.7z", "g.tar", "g.tar.gz"] {
        let data: Vec<u8> = (0..5000).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect();
        fs::write(root.join(name), &data).unwrap();
        let dest = root.join(format!("out-{name}"));
        fs::create_dir(&dest).unwrap();
        assert!(archive::extract(&root.join(name), &dest, &no_cancel(), &mut |_| {}).is_err(), "{name}");
    }
    cleanup(&root);
}

// ------------------------------------------------------- scale and pathologies

#[test]
fn find_scales_and_does_not_follow_symlink_loops() {
    let root = scratch("find-scale");
    for d in 0..100 {
        let dir = root.join(format!("d{d}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..200 {
            fs::write(dir.join(format!("file{f}.txt")), format!("line {d} {f}\nneedle{}\n", f % 7)).unwrap();
        }
        symlink("..", dir.join("loop")).unwrap();
    }
    fs::write(root.join("bad\u{0}name"[..3].to_string() + "x"), "x").unwrap();
    fs::write(root.join(std::ffi::OsString::from_vec(b"bytes-\xff\xfe.txt".to_vec())), "needle0").unwrap();

    let t = Instant::now();
    let (mut by_name, mut by_content) = (0, 0);
    find::find(&root, &find::Query { name: "file1*.txt".into(), ..find::Query::default() }, &no_cancel(), &mut |_| by_name += 1).unwrap();
    find::find(&root, &find::Query { content: Some("needle3".into()), ..find::Query::default() }, &no_cancel(), &mut |_| by_content += 1).unwrap();
    eprintln!("find over 20k files: {:?}", t.elapsed());
    assert_eq!(by_name, 100 * 111); // file1, file10-19, file100-199
    assert!(by_content >= 100 * 28);
    assert!(t.elapsed() < Duration::from_secs(20));
    cleanup(&root);
}

#[test]
fn pathological_glob_patterns_stay_fast() {
    let text = "a".repeat(5000);
    let t = Instant::now();
    for pattern in ["a*a*a*a*a*a*a*a*a*a*b", "*a*a*a*a*a*a*a*a*a*a*a*a*b", "?*?*?*?*?*?*?*?*?*?*?*?*?*c"] {
        assert!(!find::glob_match(pattern, &text, true));
    }
    assert!(t.elapsed() < Duration::from_secs(2), "glob matching took {:?}", t.elapsed());
}

#[test]
fn address_completion_in_a_huge_folder_is_quick() {
    let root = scratch("complete-huge");
    for i in 0..20_000 {
        fs::create_dir(root.join(format!("folder-{i:05}"))).unwrap();
    }
    let t = Instant::now();
    let c = address::complete_folders("folder-1999", &root, None, false).unwrap();
    assert_eq!(c.candidates.len(), 10);
    assert_eq!(c.common, "folder-1999");
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    cleanup(&root);
}

// ------------------------------------------------------ parsing and previewing

#[test]
fn checksum_file_parsing_is_tolerant_and_never_panics() {
    let h = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let text = format!("{h}  with space.txt\r\n{}  UPPER.bin\r\n{h} *star.bin\n\n   \n#c\n{h}\n{h}  \n\u{feff}{h}  bom.txt\n", h.to_uppercase());
    let parsed = checksum::parse_sums(&text);
    let names: Vec<&str> = parsed.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(names, ["with space.txt", "UPPER.bin", "star.bin"]);
    assert!(parsed.iter().all(|(hash, _)| hash == h));
    // Garbage and huge lines.
    let huge = "x".repeat(2_000_000);
    assert!(checksum::parse_sums(&huge).is_empty());
    let _ = checksum::parse_sums(&format!("{h}  {huge}"));
    let _ = checksum::parse_sums("\u{0}\u{1}\u{2}  \u{ffff}");
}

#[test]
fn preview_handles_every_kind_of_file() {
    let root = scratch("preview");
    fs::write(root.join("empty"), "").unwrap();
    fs::write(root.join("latin1"), [0x68, 0xe9, 0x6c, 0x6c, 0x6f]).unwrap(); // invalid UTF-8, no NUL
    let mut nul_late = vec![b'a'; 8192];
    nul_late.push(0); // a NUL just beyond the 8 KiB sniffing window: counts as text
    fs::write(root.join("nul_late"), &nul_late).unwrap();
    let mut nul_early = vec![b'a'; 8191];
    nul_early.push(0); // the last byte of the window: binary
    fs::write(root.join("nul_early"), &nul_early).unwrap();
    fs::write(root.join("one_huge_line"), "x".repeat(3_000_000)).unwrap();
    fs::create_dir(root.join("dir")).unwrap();

    use preview::Preview::{Hex, Text};
    assert_eq!(preview::read_preview(&root.join("empty"), 100).unwrap().preview, Text(String::new()));
    assert!(matches!(preview::read_preview(&root.join("latin1"), 100).unwrap().preview, Text(t) if t.contains('\u{fffd}')));
    assert!(matches!(preview::read_preview(&root.join("nul_late"), 1 << 20).unwrap().preview, Text(_)));
    assert!(matches!(preview::read_preview(&root.join("nul_early"), 1 << 20).unwrap().preview, Hex(_)));
    let d = preview::read_preview(&root.join("one_huge_line"), 1 << 20).unwrap();
    assert!(d.truncated);
    assert!(preview::read_preview(&root.join("dir"), 100).is_err());
    assert!(preview::read_preview(&root.join("missing"), 100).is_err());
    cleanup(&root);
}
