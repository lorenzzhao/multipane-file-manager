//! Data for the quick viewer: text for text files, a hex dump for binary ones.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

const HEX_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    Text(String),
    Hex(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewData {
    pub preview: Preview,
    /// The file is larger than what was read.
    pub truncated: bool,
}

/// Reads up to `max_bytes` of `path`. A file with a NUL byte in its first
/// 8 KiB counts as binary and is shown as a hex dump (at most 256 KiB).
pub fn read_preview(path: &Path, max_bytes: usize) -> io::Result<PreviewData> {
    let mut buf = Vec::new();
    File::open(path)?.take(max_bytes as u64 + 1).read_to_end(&mut buf)?;
    let mut truncated = buf.len() > max_bytes;
    buf.truncate(max_bytes);

    let binary = buf.iter().take(8192).any(|&b| b == 0);
    let preview = if binary {
        if buf.len() > HEX_LIMIT {
            buf.truncate(HEX_LIMIT);
            truncated = true;
        }
        Preview::Hex(hexdump(&buf))
    } else {
        Preview::Text(String::from_utf8_lossy(&buf).into_owned())
    };
    Ok(PreviewData { preview, truncated })
}

pub fn hexdump(data: &[u8]) -> String {
    let mut out = String::new();
    for (line, chunk) in data.chunks(16).enumerate() {
        out.push_str(&format!("{:08x}  ", line * 16));
        for i in 0..16 {
            match chunk.get(i) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            out.push(if (0x20..0x7f).contains(&b) { b as char } else { '.' });
        }
        out.push_str("|\n");
    }
    out
}

/// File extensions the viewer shows as an image.
pub fn is_image(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;
    use std::fs;

    #[test]
    fn text_file_is_text() {
        let root = scratch("prev-text");
        fs::write(root.join("a.txt"), "hello\nworld").unwrap();
        let d = read_preview(&root.join("a.txt"), 1024).unwrap();
        assert_eq!(d.preview, Preview::Text("hello\nworld".into()));
        assert!(!d.truncated);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn truncation_is_reported() {
        let root = scratch("prev-trunc");
        fs::write(root.join("a.txt"), "x".repeat(100)).unwrap();
        let d = read_preview(&root.join("a.txt"), 10).unwrap();
        assert_eq!(d.preview, Preview::Text("x".repeat(10)));
        assert!(d.truncated);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn binary_file_is_hex() {
        let root = scratch("prev-bin");
        fs::write(root.join("b"), [0u8, 1, 2, b'A', 255]).unwrap();
        let d = read_preview(&root.join("b"), 1024).unwrap();
        match d.preview {
            Preview::Hex(h) => {
                assert!(h.starts_with("00000000  00 01 02 41 ff"));
                assert!(h.contains("|...A.|"));
            }
            other => panic!("expected hex, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn image_detection() {
        assert!(is_image(Path::new("/x/Photo.JPG")));
        assert!(!is_image(Path::new("/x/readme.txt")));
    }
}
