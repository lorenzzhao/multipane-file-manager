//! Bookmarks, recent folders, mounted devices and server connections.
//!
//! Remote servers (SFTP, SMB, FTP) go through GVfs: the share is mounted
//! by GIO and browsed through its local FUSE path, so every operation
//! works on it like on a local folder. This needs `gvfs-backends` and
//! `gvfs-fuse`. Passwords are asked for by GTK's own mount dialog and are
//! never handled by this program.

use crate::ops_ui;
use crate::pane::ActionCtx;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::path::PathBuf;
use std::rc::Rc;

fn row_label(text: &str, bold: bool) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_margin_top(5);
    label.set_margin_bottom(5);
    label.set_margin_start(8);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Start);
    if bold {
        label.add_css_class("heading");
    }
    label
}

/// Ctrl+D: bookmark the current folder.
pub fn add_bookmark(ctx: &ActionCtx) {
    let folder = ctx.src().cwd.borrow().to_string_lossy().into_owned();
    let added = ctx.state.bookmarks.borrow_mut().add(&folder);
    if added {
        ctx.state.save_bookmarks();
        ops_ui::show_info(&ctx.window, "Bookmark added", &folder);
    } else {
        ops_ui::show_info(&ctx.window, "Already bookmarked", &folder);
    }
}

enum Place {
    Path(PathBuf),
    Volume(gio::Volume),
}

/// Ctrl+Shift+M: home, root, mounted devices and mountable volumes.
pub fn mounts_dialog(ctx: &ActionCtx) {
    let tab = ctx.src();
    let window = ctx.window.clone();
    let win = ops_ui::dialog_window(&ctx.window, "Places and devices", 520, 420, false);
    let list = gtk::ListBox::new();
    let mut places: Vec<Place> = Vec::new();
    let mut add = |text: String, place: Place| {
        list.append(&row_label(&text, false));
        places.push(place);
    };

    if let Some(home) = core_config::home_dir() {
        add(format!("Home  ({})", home.display()), Place::Path(home));
    }
    // On Windows the drives show up as mounts below; there is no single root.
    if cfg!(unix) {
        add("File system root  (/)".to_owned(), Place::Path(PathBuf::from("/")));
    }
    let monitor = gio::VolumeMonitor::get();
    for mount in monitor.mounts() {
        if let Some(path) = mount.root().path() {
            add(format!("{}  ({})", mount.name(), path.display()), Place::Path(path));
        }
    }
    for volume in monitor.volumes() {
        if volume.get_mount().is_none() && volume.can_mount() {
            add(format!("{}  (not mounted, Enter to mount)", volume.name()), Place::Volume(volume));
        }
    }

    let weak = win.downgrade();
    list.connect_row_activated(move |_, row| {
        let Some(place) = places.get(row.index() as usize) else { return };
        match place {
            Place::Path(path) => tab.navigate(path.clone()),
            Place::Volume(volume) => {
                let (tab, window, volume_after) = (tab.clone(), window.clone(), volume.clone());
                let operation = gtk::MountOperation::new(Some(&window));
                volume.mount(gio::MountMountFlags::NONE, Some(&operation), gio::Cancellable::NONE, move |result| match result {
                    Ok(()) => {
                        if let Some(path) = volume_after.get_mount().and_then(|m| m.root().path()) {
                            tab.navigate(path);
                        }
                    }
                    Err(e) => ops_ui::show_error(&window, &e.to_string()),
                });
            }
        }
        if let Some(win) = weak.upgrade() {
            win.destroy();
        }
    });
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
    ops_ui::close_on_escape(&win);
    win.present();
    list.grab_focus();
}

use core_app::dialogs::{as_uri, is_server_address, is_smb_server_root};

/// Shows the shares of the SMB server at `address` in the pane, like a folder. Servers that need
/// a login ask for it first.
fn browse_server(window: &gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, address: &str) {
    let server = format!("smb://{}/", address.trim().trim_start_matches("smb://").trim_end_matches('/'));
    let file = gio::File::for_uri(&server);
    let window = window.clone();
    glib::spawn_future_local(async move {
        let operation = gtk::MountOperation::new(Some(&window));
        // "Already mounted" and "not supported" are fine: the share list is browsable anyway.
        let _ = file.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&operation)).await;
        tab.show_uri(server);
    });
}

/// Mounts the server location `address` through GVfs and shows it in `tab`.
pub fn connect_to(window: &gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, address: &str) {
    let address = as_uri(address.trim());
    // The address bar shows folders with their spaces (`smb://server/share/my folder`).
    let address = match address.split_once("://").and_then(|(scheme, rest)| Some((scheme, rest.split_once('/')?))) {
        Some((scheme, (host, path))) => format!("{scheme}://{host}/{}", path.replace(' ', "%20")),
        None => address,
    };
    if !is_server_address(&address) || address.contains(char::is_whitespace) {
        return ops_ui::show_error(window, "Use an address starting with sftp://, smb://, ftp://, mtp:// or gphoto2://");
    }
    if is_smb_server_root(&address) {
        return browse_server(window, tab, &address);
    }
    let file = gio::File::for_uri(&address);
    let operation = gtk::MountOperation::new(Some(window));
    let (file_after, window, address) = (file.clone(), window.clone(), address.clone());
    file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&operation), gio::Cancellable::NONE, move |result| {
        let usable = match &result {
            Ok(()) => true,
            Err(e) => e.matches(gio::IOErrorEnum::AlreadyMounted),
        };
        if !usable {
            if let Err(e) = result {
                ops_ui::show_error(&window, &e.to_string());
            }
            return;
        }
        wait_for_local_path(file_after, address, window, tab, 0);
    });
}

/// Opens `path`, a folder below GVfs' FUSE folder that does not exist because its share or
/// server is not mounted: mounts it (asking for a login if needed), then shows the folder.
/// False if `path` is no such location, so there is nothing to mount.
pub fn mount_and_open(window: &gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, path: &std::path::Path) -> bool {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs")) else { return false };
    let Some((uri, rest)) = core_tools::address::gvfs_mount_uri(path, &dir) else { return false };
    let file = gio::File::for_uri(&uri);
    let operation = gtk::MountOperation::new(Some(window));
    let (file_after, window, path) = (file.clone(), window.clone(), path.to_path_buf());
    file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&operation), gio::Cancellable::NONE, move |result| {
        match result {
            Err(e) if !e.matches(gio::IOErrorEnum::AlreadyMounted) => ops_ui::show_error(&window, &e.to_string()),
            _ => wait_for_folder(file_after, uri, rest, path, window, tab, 0),
        }
    });
    true
}

/// Opens the folder `rest` of the freshly mounted `uri` as soon as GVfs-FUSE shows it.
fn wait_for_folder(file: gio::File, uri: String, rest: PathBuf, path: PathBuf, window: gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, tries: u32) {
    let root = local_path(&file, &uri);
    // GVfs may name the mount folder differently than last time (user name, letter case).
    let found = [Some(path.clone()), root.as_ref().map(|r| r.join(&rest))].into_iter().flatten().find(|p| p.is_dir());
    if let Some(found) = found {
        return tab.navigate(found);
    }
    // The share is there but not the folder, or it never appeared.
    if root.is_some_and(|r| r.is_dir()) || tries >= 30 {
        return ops_ui::show_error(&window, &format!("No such folder: {}", core_tools::address::display_address(&path)));
    }
    glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
        wait_for_folder(file, uri, rest, path, window, tab, tries + 1);
    });
}

/// The local path of a mounted server location: GIO's own, or the folder GVfs-FUSE shows it in (GIO can lack the path for a while, or for good in a long-running program).
fn local_path(file: &gio::File, address: &str) -> Option<PathBuf> {
    if let Some(path) = file.path() {
        return Some(path);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"))?;
    core_tools::address::gvfs_uri_fuse_path(address, &dir).filter(|p| p.exists())
}

/// Opens the mounted location in `tab` as soon as it has a local path; asks again for a few
/// seconds, because the mount may not be known to this program yet.
fn wait_for_local_path(file: gio::File, address: String, window: gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, tries: u32) {
    if let Some(path) = local_path(&file, &address) {
        return tab.navigate(path);
    }
    if tries >= 30 {
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"));
        let tried = dir.and_then(|d| core_tools::address::gvfs_uri_fuse_path(&address, &d)).map_or_else(String::new, |p| format!("\n(looked for {})", p.display()));
        return ops_ui::show_error(
            &window,
            &format!("Connected, but the location has no local path. Install gvfs-fuse and log in again.{tried}"),
        );
    }
    glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
        wait_for_local_path(file, address, window, tab, tries + 1);
    });
}

/// Ctrl+K: ask for a server address and open it. (The address bar of a pane
/// accepts the same addresses.)
pub fn connect_dialog(ctx: &ActionCtx) {
    let tab = ctx.src();
    let window = ctx.window.clone();
    ops_ui::ask_text(
        &ctx.window,
        "Connect to server",
        "Address, e.g. sftp://user@host/path or smb://server/share\n(do not put a password in the address, you will be asked for it)",
        "sftp://",
        move |address| connect_to(&window, tab.clone(), &address),
    );
}
