//! SHA-256 hashing of files, with cooperative cancellation.

use crate::{io_err, OpError, CHUNK};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lower-case hex SHA-256 of the file at `path`.
pub fn sha256_file(path: &Path, cancel: &AtomicBool) -> Result<String, OpError> {
    let mut file = File::open(path).map_err(io_err(path))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(OpError::Cancelled);
        }
        let n = file.read(&mut buf).map_err(io_err(path))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vector() {
        let path = std::env::temp_dir().join(format!("mpfm-hash-{}", std::process::id()));
        std::fs::write(&path, "abc").unwrap();
        let hash = sha256_file(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(matches!(sha256_file(&path, &AtomicBool::new(true)), Err(OpError::Cancelled)));
        let _ = std::fs::remove_file(&path);
    }
}
