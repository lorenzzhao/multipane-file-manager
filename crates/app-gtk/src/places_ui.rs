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

/// Ctrl+B: the favorites manager. Bookmarks can be opened (Enter or double click), moved up and
/// down (the buttons, or Alt+Up / Alt+Down) and removed (the button, or Delete); below them the
/// recent folders.
pub fn bookmarks_dialog(ctx: &ActionCtx) {
    let tab = ctx.src();
    let state = ctx.state.clone();
    let win = ops_ui::dialog_window(&ctx.window, "Favorites", 560, 560, false);
    let list = gtk::ListBox::new();
    // Row index -> (is_bookmark, folder); headers and placeholders are None.
    let entries: Rc<RefCell<Vec<Option<(bool, String)>>>> = Rc::default();
    // The rebuild function is needed by the buttons it creates: held weakly to avoid a cycle.
    let holder: Rc<RefCell<Option<std::rc::Weak<dyn Fn()>>>> = Rc::default();

    let rebuild: Rc<dyn Fn()> = {
        let (list, entries, state, holder) = (list.clone(), entries.clone(), state.clone(), holder.clone());
        Rc::new(move || {
            let selected = list.selected_row().map(|r| r.index());
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let mut entries = entries.borrow_mut();
            entries.clear();
            let data = state.bookmarks.borrow();
            let again = {
                let holder = holder.clone();
                move || {
                    let rebuild = holder.borrow().as_ref().and_then(|w| w.upgrade());
                    if let Some(rebuild) = rebuild {
                        glib::idle_add_local_once(move || rebuild());
                    }
                }
            };
            list.append(&header_row("Favorites"));
            entries.push(None);
            if data.bookmarks.is_empty() {
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_label("(none: Ctrl+D adds the current folder)", false)));
                row.set_activatable(false);
                row.set_selectable(false);
                list.append(&row);
                entries.push(None);
            }
            let count = data.bookmarks.len();
            for (index, folder) in data.bookmarks.iter().enumerate() {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                let label = row_label(&core_tools::address::display_address(std::path::Path::new(folder)), false);
                label.set_hexpand(true);
                label.set_tooltip_text(Some(folder));
                line.append(&label);
                for (icon, tip, enabled, action) in [
                    ("go-up-symbolic", "Move up (Alt+Up)", index > 0, Some(-1isize)),
                    ("go-down-symbolic", "Move down (Alt+Down)", index + 1 < count, Some(1)),
                    ("edit-delete-symbolic", "Remove from the favorites (Delete)", true, None),
                ] {
                    let button = gtk::Button::from_icon_name(icon);
                    button.add_css_class("flat");
                    button.set_tooltip_text(Some(tip));
                    button.set_sensitive(enabled);
                    button.set_focusable(false);
                    let (state, again) = (state.clone(), again.clone());
                    button.connect_clicked(move |_| {
                        match action {
                            Some(delta) => {
                                let to = (index as isize + delta).max(0) as usize;
                                state.bookmarks.borrow_mut().move_bookmark(index, to);
                            }
                            None => {
                                let folder = state.bookmarks.borrow().bookmarks.get(index).cloned();
                                if let Some(folder) = folder {
                                    state.bookmarks.borrow_mut().remove(&folder);
                                }
                            }
                        }
                        state.save_bookmarks();
                        again();
                    });
                    line.append(&button);
                }
                list.append(&line);
                entries.push(Some((true, folder.clone())));
            }
            list.append(&header_row("Recent folders"));
            entries.push(None);
            if data.recent.is_empty() {
                let row = gtk::ListBoxRow::new();
                row.set_child(Some(&row_label("(none)", false)));
                row.set_activatable(false);
                row.set_selectable(false);
                list.append(&row);
                entries.push(None);
            }
            for folder in &data.recent {
                list.append(&row_label(&core_tools::address::display_address(std::path::Path::new(folder)), false));
                entries.push(Some((false, folder.clone())));
            }
            if let Some(row) = selected.and_then(|i| list.row_at_index(i)) {
                list.select_row(Some(&row));
            }
        })
    };
    *holder.borrow_mut() = Some(Rc::downgrade(&rebuild));
    rebuild();

    {
        let (entries, weak) = (entries.clone(), win.downgrade());
        list.connect_row_activated(move |_, row| {
            let entry = entries.borrow().get(row.index() as usize).cloned().flatten();
            if let Some((_, folder)) = entry {
                let tab = tab.clone();
                glib::idle_add_local_once(move || tab.open_text(&folder));
                if let Some(win) = weak.upgrade() {
                    win.destroy();
                }
            }
        });
    }
    {
        let (list_in, entries, rebuild, state) = (list.clone(), entries.clone(), rebuild.clone(), state.clone());
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let selected = list_in.selected_row().map(|r| r.index() as usize);
            let entry = selected.and_then(|i| entries.borrow().get(i).cloned().flatten());
            let Some((true, folder)) = entry else { return glib::Propagation::Proceed };
            let index = state.bookmarks.borrow().bookmarks.iter().position(|b| *b == folder);
            let alt = modifiers.contains(gtk::gdk::ModifierType::ALT_MASK);
            match (key, index) {
                (gtk::gdk::Key::Delete, _) => {
                    state.bookmarks.borrow_mut().remove(&folder);
                }
                (gtk::gdk::Key::Up, Some(i)) if alt && i > 0 => {
                    state.bookmarks.borrow_mut().move_bookmark(i, i - 1);
                }
                (gtk::gdk::Key::Down, Some(i)) if alt => {
                    state.bookmarks.borrow_mut().move_bookmark(i, i + 1);
                }
                _ => return glib::Propagation::Proceed,
            }
            state.save_bookmarks();
            rebuild();
            // Keep the moved favorite selected.
            let moved = state.bookmarks.borrow().bookmarks.iter().position(|b| *b == folder);
            if let Some(row) = moved.and_then(|i| list_in.row_at_index(i as i32 + 1)) {
                list_in.select_row(Some(&row));
                row.grab_focus();
            }
            glib::Propagation::Stop
        });
        list.add_controller(keys);
    }

    let hint = gtk::Label::new(Some("Enter: open    Alt+Up/Down: reorder    Delete: remove    Ctrl+D: add the current folder"));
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
    // The window keeps the rebuild function alive as long as it is open.
    win.connect_destroy(move |_| drop(rebuild.clone()));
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
    let address = address.trim().to_owned();
    if !is_server_address(&address) || address.contains(char::is_whitespace) {
        return ops_ui::show_error(window, "Use an address starting with sftp://, smb:// or ftp://");
    }
    if is_smb_server_root(&address) {
        return browse_server(window, tab, &address);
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
        assert!(!is_smb_server_root("smb://server.example/share"));
        assert!(!is_smb_server_root("smb://"));
        assert!(!is_smb_server_root("sftp://host"));
    }
}
