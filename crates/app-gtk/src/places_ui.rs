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
use std::cell::RefCell;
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

fn header_row(text: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&row_label(text, true)));
    row.set_activatable(false);
    row.set_selectable(false);
    row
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

/// Ctrl+B: bookmarks and recent folders. Enter opens, Delete removes a bookmark.
pub fn bookmarks_dialog(ctx: &ActionCtx) {
    let tab = ctx.src();
    let state = ctx.state.clone();
    let win = ops_ui::dialog_window(&ctx.window, "Bookmarks", 480, 520, false);
    let list = gtk::ListBox::new();
    // Row index -> (is_bookmark, folder); headers are None.
    let entries: Rc<RefCell<Vec<Option<(bool, String)>>>> = Rc::default();

    let rebuild: Rc<dyn Fn()> = {
        let (list, entries, state) = (list.clone(), entries.clone(), state.clone());
        Rc::new(move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let mut entries = entries.borrow_mut();
            entries.clear();
            let data = state.bookmarks.borrow();
            let sections = [("Bookmarks", true, &data.bookmarks), ("Recent folders", false, &data.recent)];
            for (title, is_bookmark, folders) in sections {
                list.append(&header_row(title));
                entries.push(None);
                if folders.is_empty() {
                    let row = gtk::ListBoxRow::new();
                    row.set_child(Some(&row_label("(none)", false)));
                    row.set_activatable(false);
                    row.set_selectable(false);
                    list.append(&row);
                    entries.push(None);
                }
                for folder in folders {
                    list.append(&row_label(folder, false));
                    entries.push(Some((is_bookmark, folder.clone())));
                }
            }
        })
    };
    rebuild();

    {
        let (entries, weak) = (entries.clone(), win.downgrade());
        list.connect_row_activated(move |_, row| {
            let entry = entries.borrow().get(row.index() as usize).cloned().flatten();
            if let Some((_, folder)) = entry {
                tab.navigate(PathBuf::from(folder));
                if let Some(win) = weak.upgrade() {
                    win.destroy();
                }
            }
        });
    }
    {
        let (list_in, entries, rebuild, state) = (list.clone(), entries.clone(), rebuild.clone(), state.clone());
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Delete {
                return glib::Propagation::Proceed;
            }
            let selected = list_in.selected_row().map(|r| r.index() as usize);
            let entry = selected.and_then(|i| entries.borrow().get(i).cloned().flatten());
            if let Some((true, folder)) = entry {
                state.bookmarks.borrow_mut().remove(&folder);
                state.save_bookmarks();
                rebuild();
            }
            glib::Propagation::Stop
        });
        list.add_controller(keys);
    }

    let hint = gtk::Label::new(Some("Enter: open    Delete: remove bookmark    Ctrl+D: bookmark current folder"));
    hint.add_css_class("dim-label");
    hint.set_margin_top(6);
    hint.set_margin_bottom(6);
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    vbox.append(&hint);
    win.set_child(Some(&vbox));
    ops_ui::close_on_escape(&win);
    win.present();
    list.grab_focus();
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

/// True for addresses that need mounting first (sftp://, smb://, ftp://).
pub fn is_server_address(address: &str) -> bool {
    ["sftp://", "smb://", "ftp://"].iter().any(|scheme| address.starts_with(scheme))
}

/// True for `smb://host` and `smb://host/`: a server without a share. Such an address cannot be
/// mounted (and has no local path); it can only be browsed for the list of shares.
pub fn is_smb_server_root(address: &str) -> bool {
    address.trim().strip_prefix("smb://").is_some_and(|rest| {
        let rest = rest.trim_end_matches('/');
        !rest.is_empty() && !rest.contains('/')
    })
}

/// Lists the shares of the SMB server at `address` and connects to the one picked.
fn choose_share(window: &gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, address: &str) {
    let server = format!("smb://{}/", address.trim().trim_start_matches("smb://").trim_end_matches('/'));
    let file = gio::File::for_uri(&server);
    let window = window.clone();
    glib::spawn_future_local(async move {
        let operation = gtk::MountOperation::new(Some(&window));
        // Servers that need a login ask for it here; "already mounted" or "not supported" is fine.
        let _ = file.mount_enclosing_volume_future(gio::MountMountFlags::NONE, Some(&operation)).await;
        let listing = async {
            let children = file
                .enumerate_children_future("standard::name,standard::display-name", gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
                .await?;
            let infos = children.next_files_future(1000, glib::Priority::DEFAULT).await?;
            Ok::<_, glib::Error>(infos)
        };
        let infos = match listing.await {
            Ok(infos) => infos,
            Err(e) => return ops_ui::show_error(&window, &format!("Cannot list the shares of {server}: {e}")),
        };
        let mut shares: Vec<String> = infos.iter().map(|i| i.name().to_string_lossy().into_owned()).collect();
        shares.sort_by_key(|n| n.to_lowercase());
        if shares.is_empty() {
            return ops_ui::show_error(&window, &format!("{server} offers no shares."));
        }
        let win = ops_ui::dialog_window(&window, &format!("Shares on {server}"), 420, 360, false);
        let list = gtk::ListBox::new();
        for share in &shares {
            list.append(&row_label(share, false));
        }
        let weak = win.downgrade();
        let (window2, server2) = (window.clone(), server.clone());
        list.connect_row_activated(move |_, row| {
            if let Some(share) = shares.get(row.index() as usize) {
                connect_to(&window2, tab.clone(), &format!("{server2}{share}"));
            }
            if let Some(win) = weak.upgrade() {
                win.destroy();
            }
        });
        win.set_child(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
        ops_ui::close_on_escape(&win);
        win.present();
        list.grab_focus();
    });
}

/// Mounts the server location `address` through GVfs and shows it in `tab`.
pub fn connect_to(window: &gtk::ApplicationWindow, tab: Rc<crate::pane::Tab>, address: &str) {
    let address = address.trim().to_owned();
    if !is_server_address(&address) || address.contains(char::is_whitespace) {
        return ops_ui::show_error(window, "Use an address starting with sftp://, smb:// or ftp://");
    }
    if is_smb_server_root(&address) {
        return choose_share(window, tab, &address);
    }
    let file = gio::File::for_uri(&address);
    let operation = gtk::MountOperation::new(Some(window));
    let (file_after, window) = (file.clone(), window.clone());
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
        match file_after.path() {
            Some(path) => tab.navigate(path),
            None => ops_ui::show_error(
                &window,
                "Connected, but the location has no local path. Install gvfs-fuse and log in again.",
            ),
        }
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

#[cfg(test)]
mod tests {
    use super::is_smb_server_root;

    #[test]
    fn smb_server_without_share_is_recognised() {
        assert!(is_smb_server_root("smb://server.example"));
        assert!(is_smb_server_root("smb://server.example/"));
        assert!(!is_smb_server_root("smb://server.example/docs"));
        assert!(!is_smb_server_root("smb://"));
        assert!(!is_smb_server_root("sftp://host"));
    }
}
