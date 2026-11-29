//! Copy, cut and paste of files through the desktop clipboard.
//!
//! The clipboard holds a file list in the formats other programs understand: GTK's file list
//! (`text/uri-list`), the GNOME/Nautilus `x-special/gnome-copied-files` (which also says whether the
//! files were copied or cut) and the plain paths as text. Pasting reads the same formats, so files
//! can be exchanged with other file managers.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::path::PathBuf;

const GNOME_FORMAT: &str = "x-special/gnome-copied-files";

fn clipboard() -> Option<gdk::Clipboard> {
    gdk::Display::default().map(|d| d.clipboard())
}

/// Puts `paths` on the clipboard; `cut` marks them to be moved when pasted.
pub fn copy_files(paths: &[PathBuf], cut: bool) {
    if paths.is_empty() {
        return;
    }
    let Some(clipboard) = clipboard() else { return };
    let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
    let uris: Vec<String> = files.iter().map(|f| f.uri().to_string()).collect();
    let gnome = format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n"));
    let text = paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
    let providers = [
        gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()),
        gdk::ContentProvider::for_bytes(GNOME_FORMAT, &glib::Bytes::from_owned(gnome.into_bytes())),
        gdk::ContentProvider::for_bytes("text/plain;charset=utf-8", &glib::Bytes::from_owned(text.into_bytes())),
    ];
    let _ = clipboard.set_content(Some(&gdk::ContentProvider::new_union(&providers)));
}

/// Puts plain text (for example paths) on the clipboard.
pub fn copy_text(text: &str) {
    if let Some(clipboard) = clipboard() {
        clipboard.set_text(text);
    }
}

/// Empties the clipboard (after a cut was pasted: the files are gone from where they were).
pub fn clear() {
    if let Some(clipboard) = clipboard() {
        let _ = clipboard.set_content(None::<&gdk::ContentProvider>);
    }
}

/// Parses clipboard text in the GNOME format (`copy` or `cut`, then one URI per line) or as a plain
/// `text/uri-list` (`#` lines are comments). Returns the local files and whether they were cut.
pub fn parse_file_list(text: &str, gnome_format: bool) -> (Vec<PathBuf>, bool) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let mut cut = false;
    let mut items: Vec<&str> = Vec::new();
    if gnome_format {
        match lines.next() {
            Some("cut") => cut = true,
            Some("copy") => {}
            Some(first) => items.push(first), // no action word: treat as a URI
            None => {}
        }
    }
    items.extend(lines.filter(|l| !l.starts_with('#')));
    let files = items.into_iter().filter_map(|uri| gio::File::for_uri(uri).path()).collect();
    (files, cut)
}

/// Reads the files on the clipboard and calls `done(files, cut)` (never called when there are none).
pub fn read_files(done: impl FnOnce(Vec<PathBuf>, bool) + 'static) {
    let Some(clipboard) = clipboard() else { return };
    glib::spawn_future_local(async move {
        let Ok((stream, mime)) = clipboard.read_future(&[GNOME_FORMAT, "text/uri-list"], glib::Priority::DEFAULT).await else {
            return;
        };
        let mut data = Vec::new();
        loop {
            match stream.read_bytes_future(16 * 1024, glib::Priority::DEFAULT).await {
                Ok(chunk) if !chunk.is_empty() => {
                    data.extend_from_slice(&chunk);
                    if data.len() > 8 * 1024 * 1024 {
                        return; // not a file list
                    }
                }
                _ => break,
            }
        }
        let (files, cut) = parse_file_list(&String::from_utf8_lossy(&data), mime.as_str() == GNOME_FORMAT);
        if !files.is_empty() {
            done(files, cut);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::parse_file_list;
    use std::path::PathBuf;

    #[test]
    fn gnome_format_says_copy_or_cut() {
        let (files, cut) = parse_file_list("cut\nfile:///tmp/a%20b\nfile:///tmp/c\n", true);
        assert!(cut);
        assert_eq!(files, [PathBuf::from("/tmp/a b"), PathBuf::from("/tmp/c")]);
        let (files, cut) = parse_file_list("copy\nfile:///tmp/x\n", true);
        assert!(!cut);
        assert_eq!(files, [PathBuf::from("/tmp/x")]);
    }

    #[test]
    fn uri_list_skips_comments_and_remote_locations() {
        let (files, cut) = parse_file_list("# list\nfile:///tmp/a\nsmb://host/share/file\n\nfile:///tmp/b\n", false);
        assert!(!cut);
        assert_eq!(files, [PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]);
    }
}
