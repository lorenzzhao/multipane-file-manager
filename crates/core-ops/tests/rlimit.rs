//! Write errors (a full disk, a file size limit) must be reported cleanly and
//! must not destroy data or leave partial files behind.
//!
//! In its own test binary because the limit applies to the whole process.

// These tests use Unix-only APIs (permissions, symlinks, resource limits).
#![cfg(unix)]

use core_ops::{copy, Conflict, OpError};
use std::fs;
use std::sync::atomic::AtomicBool;

#[test]
fn write_errors_keep_the_original_and_leave_no_partial_files() {
    let root = std::env::temp_dir().join(format!("mpfm-rlimit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (src, dst) = (root.join("src"), root.join("dst"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("big.bin"), vec![1u8; 3 * 1024 * 1024]).unwrap();
    fs::write(src.join("other.bin"), vec![2u8; 3 * 1024 * 1024]).unwrap();
    fs::write(dst.join("big.bin"), "original that must survive").unwrap();

    // From here on no file may grow beyond 1 MiB; writes past that fail with EFBIG.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        let limit = libc::rlimit { rlim_cur: 1024 * 1024, rlim_max: 1024 * 1024 };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
    let cancel = AtomicBool::new(false);

    // Overwrite: the original must survive the failed copy.
    let r = copy(&[src.join("big.bin")], &dst, Conflict::Overwrite, &cancel, &mut |_| {});
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    assert_eq!(fs::read_to_string(dst.join("big.bin")).unwrap(), "original that must survive");

    // New file: no partial copy may remain.
    let r = copy(&[src.join("other.bin")], &dst, Conflict::Skip, &cancel, &mut |_| {});
    assert!(matches!(r, Err(OpError::Io { .. })), "{r:?}");
    let leftovers: Vec<_> = fs::read_dir(&dst).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(leftovers, [std::ffi::OsString::from("big.bin")], "partial or temporary files were left behind");

    let _ = fs::remove_dir_all(&root);
}
