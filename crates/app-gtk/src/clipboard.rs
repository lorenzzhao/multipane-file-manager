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

pub use core_app::clipboard::parse_file_list;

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
