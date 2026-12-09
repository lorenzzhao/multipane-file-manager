//! GTK4 front end: pairs of panes (left/right) stacked vertically, each pane
//! with tabs, keyboard driven.
//!
//! Folder listing uses GTK's `DirectoryList`; long-running work goes
//! through `core-ops` / `core-tools` on a worker thread.

// On Windows a program of the console subsystem always opens a command window; this is a window
// program, so it must not (messages that would go to a console are dropped instead).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod clipboard;
mod bookmarks_ui;
mod caption;
mod dnd;
mod ops_ui;
mod pane;
mod places_ui;
mod queue;
mod sessions_ui;
mod settings_ui;
mod screenshot;
mod selftest;
mod stress;
mod tools_ui;
mod vdrop;
#[cfg(windows)]
mod winole;

use core_config::Config;
use core_ops::Conflict;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use ops_ui::OpKind;
use pane::{ActionCtx, AppState, Layout, Pane, Tab};
use std::path::PathBuf;
use std::rc::Rc;

const APP_ID: &str = "io.github.lorenzzhao.MultipaneFileManager";

/// Name of the window-level shortcut controller, so tests can find it.
const SHORTCUTS_CONTROLLER: &str = "mpfm-shortcuts";

#[derive(Clone, Copy)]
enum Action {
    ExtractHere,
    Edit,
    ToggleHidden,
    ToggleThumbs,
    TogglePreview,
    ParentDir,
    Settings,
    ClipCopy,
    ClipCut,
    Paste,
    CopyPath,
    CopyParentPath,
    TaskQueue,
    PairBookmarks,
    SessionManager,
    SelectAll,
    Back,
    Forward,
    FocusAddress,
    NextPane,
    PrevPane,
    NewPair,
    ClosePair,
    Copy,
    Move,
    MakeDir,
    Trash,
    Delete,
    Rename,
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    Filter,
    View,
    Find,
    MultiRename,
    Compare,
    Checksum,
    BookmarkAdd,
    Bookmarks,
    Mounts,
    Connect,
    OpenWith,
    UserActions,
    Pack,
    Extract,
    AddToArchive,
    Quit,
    Shortcuts,
    About,
    /// Index into `Config::actions`.
    User(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    File,
    View,
    Go,
    Tools,
    Help,
    /// Actions with a key binding but no entry in the menu bar.
    Hidden,
}

impl Menu {
    const ALL: [Menu; 5] = [Menu::File, Menu::View, Menu::Go, Menu::Tools, Menu::Help];

    fn title(self) -> &'static str {
        match self {
            Menu::File => "_File",
            Menu::View => "_View",
            Menu::Go => "_Go",
            Menu::Tools => "_Tools",
            Menu::Help => "_Help",
            Menu::Hidden => "",
        }
    }
}

/// One row per action: the single source for key bindings, menu entries and
/// the shortcuts window. `name` is the key in the `[keybindings]` config
/// table; `group` splits a menu into sections (consecutive equal values).
struct ActionInfo {
    action: Action,
    name: &'static str,
    label: &'static str,
    menu: Menu,
    group: u8,
}

const fn info(action: Action, name: &'static str, label: &'static str, menu: Menu, group: u8) -> ActionInfo {
    ActionInfo { action, name, label, menu, group }
}

const ACTIONS: [ActionInfo; 52] = [
    // File
    info(Action::MakeDir, "make_dir", "New folder", Menu::File, 0),
    info(Action::Rename, "rename", "Rename", Menu::File, 0),
    info(Action::MultiRename, "multi_rename", "Multi-rename...", Menu::Hidden, 0),
    info(Action::View, "view", "View file", Menu::File, 0),
    info(Action::OpenWith, "open_with", "Open with...", Menu::File, 0),
    info(Action::ClipCut, "clip_cut", "Cut", Menu::File, 5),
    info(Action::ClipCopy, "clip_copy", "Copy", Menu::File, 5),
    info(Action::Paste, "paste", "Paste", Menu::File, 5),
    info(Action::CopyPath, "copy_path", "Copy path", Menu::File, 5),
    info(Action::CopyParentPath, "copy_parent_path", "Copy parent path", Menu::File, 5),
    info(Action::SelectAll, "select_all", "Select all", Menu::File, 5),
    info(Action::Copy, "copy", "Copy to other pane", Menu::File, 1),
    info(Action::Move, "move", "Move to other pane", Menu::File, 1),
    info(Action::Trash, "delete", "Move to trash", Menu::File, 1),
    info(Action::Delete, "delete_permanent", "Delete permanently...", Menu::File, 1),
    info(Action::Pack, "pack", "Create zip archive...", Menu::File, 2),
    info(Action::ExtractHere, "extract_here", "Extract here", Menu::File, 2),
    info(Action::Edit, "edit", "Edit in text editor", Menu::File, 0),
    info(Action::Extract, "extract", "Extract to the other pane", Menu::File, 2),
    info(Action::AddToArchive, "add_to_archive", "Add to zip archive...", Menu::File, 2),
    info(Action::Bookmarks, "bookmarks", "Bookmarks manager...", Menu::File, 3),
    info(Action::SessionManager, "session_manager", "Session manager...", Menu::File, 3),
    info(Action::Settings, "settings", "Settings...", Menu::File, 3),
    info(Action::Quit, "quit", "Quit", Menu::File, 3),
    // View
    info(Action::ToggleHidden, "toggle_hidden", "Show hidden files", Menu::View, 0),
    info(Action::Filter, "filter", "Filter names", Menu::View, 0),
    info(Action::ToggleThumbs, "toggle_thumbs", "Thumbnails in this tab", Menu::View, 0),
    info(Action::TogglePreview, "toggle_preview", "Preview of the selected photo in this tab", Menu::View, 0),
    info(Action::NewTab, "new_tab", "New tab", Menu::View, 1),
    info(Action::CloseTab, "close_tab", "Close tab", Menu::View, 1),
    info(Action::ReopenTab, "reopen_tab", "Reopen closed tab", Menu::View, 1),
    info(Action::NextTab, "next_tab", "Next tab", Menu::View, 1),
    info(Action::PrevTab, "prev_tab", "Previous tab", Menu::View, 1),
    info(Action::NextPane, "switch_pane", "Next pane", Menu::View, 2),
    info(Action::PrevPane, "prev_pane", "Previous pane", Menu::View, 2),
    info(Action::TaskQueue, "task_queue", "Task queue", Menu::View, 2),
    info(Action::NewPair, "new_pair", "New pair of panes", Menu::View, 2),
    info(Action::ClosePair, "close_pair", "Close pair of panes", Menu::View, 2),
    // Go
    info(Action::ParentDir, "parent_dir", "Parent folder", Menu::Go, 0),
    info(Action::Back, "back", "Back", Menu::Go, 0),
    info(Action::Forward, "forward", "Forward", Menu::Go, 0),
    info(Action::FocusAddress, "focus_address", "Edit address", Menu::Go, 0),
    info(Action::BookmarkAdd, "bookmark_add", "Bookmark this folder", Menu::Go, 1),
    info(Action::PairBookmarks, "pair_bookmarks", "Pane pair bookmarks", Menu::Go, 1),
    info(Action::Mounts, "mounts", "Places and devices...", Menu::Go, 2),
    info(Action::Connect, "connect", "Connect to server...", Menu::Go, 2),
    // Tools
    info(Action::Find, "find", "Find files...", Menu::Tools, 0),
    info(Action::Compare, "compare", "Compare folders...", Menu::Tools, 0),
    info(Action::Checksum, "checksum", "Checksums...", Menu::Tools, 0),
    info(Action::UserActions, "user_actions", "Custom actions...", Menu::Tools, 1),
    // Help
    info(Action::Shortcuts, "shortcuts", "Keyboard shortcuts", Menu::Help, 0),
    info(Action::About, "about", "About", Menu::Help, 0),
];

/// GAction names allow letters, digits, '-' and '.', not '_'.
fn gaction_name(config_name: &str) -> String {
    config_name.replace('_', "-")
}

fn menu_item(label: &str, action: &str, binding: Option<&String>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), Some(&format!("win.{action}")));
    if let Some(binding) = binding {
        // Shown next to the entry; the key itself is handled by our own controller.
        item.set_attribute_value("accel", Some(&binding.to_variant()));
    }
    item
}

fn build_menu_model(config: &Config, sessions_menu: &gio::Menu) -> gio::Menu {
    let bar = gio::Menu::new();
    for menu in Menu::ALL {
        let submenu = gio::Menu::new();
        let mut section = gio::Menu::new();
        let mut group = None;
        for entry in ACTIONS.iter().filter(|i| i.menu == menu) {
            if group.is_some_and(|g| g != entry.group) {
                submenu.append_section(None, &section);
                section = gio::Menu::new();
                // The saved sessions sit right before the last group of the File menu.
                if menu == Menu::File && entry.group == 3 {
                    let sessions = gio::Menu::new();
                    sessions.append_submenu(Some("Session"), sessions_menu);
                    submenu.append_section(None, &sessions);
                }
            }
            group = Some(entry.group);
            section.append_item(&menu_item(entry.label, &gaction_name(entry.name), config.keybindings.get(entry.name)));
        }
        submenu.append_section(None, &section);
        if menu == Menu::Tools && !config.actions.is_empty() {
            let custom = gio::Menu::new();
            for (index, action) in config.actions.iter().enumerate() {
                custom.append_item(&menu_item(&action.name, &format!("user-action-{index}"), action.key.as_ref()));
            }
            submenu.append_section(None, &custom);
        }
        bar.append_submenu(Some(menu.title()), &submenu);
    }
    bar
}

fn accelerator(binding: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    gtk::accelerator_parse(binding)
}

/// Index of the pane that currently holds keyboard focus.
fn active_pane(window: &gtk::ApplicationWindow, panes: &[Rc<Pane>]) -> Option<usize> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    panes.iter().position(|p| focus.is_ancestor(&p.root) || focus == p.root)
}

/// While a text field has the focus, only shortcuts with Ctrl/Alt/Super and
/// the function keys stay active. Plain keys (Backspace, Tab, Delete, ...)
/// and Shift+key belong to the text field.
fn binding_allowed_while_typing(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    let command = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
    // Ctrl+C/X/V/A in a text field belong to the field (copy, cut, paste, select all of the text).
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK)
        && matches!(key.to_lower(), gdk::Key::c | gdk::Key::x | gdk::Key::v | gdk::Key::a)
    {
        return false;
    }
    if modifiers.intersects(command) {
        return true;
    }
    matches!(
        key,
        gdk::Key::F1
            | gdk::Key::F2
            | gdk::Key::F3
            | gdk::Key::F4
            | gdk::Key::F5
            | gdk::Key::F6
            | gdk::Key::F7
            | gdk::Key::F8
            | gdk::Key::F9
            | gdk::Key::F10
            | gdk::Key::F11
            | gdk::Key::F12
    )
}

/// True if the keyboard focus is in a text field (address bar, filter, dialog entry).
fn typing_in_text_field(window: &gtk::ApplicationWindow) -> bool {
    gtk::prelude::GtkWindowExt::focus(window).is_some_and(|w| w.dynamic_cast_ref::<gtk::Editable>().is_some())
}

/// Refuses `what` if `tab` shows the read-only copy of an archive: anything
/// done there would only change the temporary extraction and be lost.
fn refuse_in_archive_view(ctx: &ActionCtx, tab: &Tab, what: &str) -> bool {
    if !tab.in_archive_view() {
        return false;
    }
    ops_ui::show_info(
        &ctx.window,
        "This is a read-only view of an archive",
        &format!(
            "{what} would only change a temporary copy and be lost.\n\
             Use \"Add to zip archive\" (Ctrl+Shift+A) to put files into a .zip, or extract the archive first."
        ),
    );
    true
}

/// Renames `path` to `new_name` (a file name in the same folder).
///
/// `shown` is the name the dialog was opened with. A name that is not valid
/// UTF-8 is shown with replacement characters, so confirming it untouched
/// must do nothing rather than rename the file to the mangled text.
fn rename_to(path: &std::path::Path, shown: &str, new_name: &str) -> Result<(), String> {
    if new_name == shown {
        return Ok(());
    }
    if !valid_name(new_name) {
        return Err("That is not a valid name.".into());
    }
    let target = path.with_file_name(new_name);
    if target == path {
        return Ok(());
    }
    if target.symlink_metadata().is_ok() {
        return Err(format!("{new_name} already exists."));
    }
    std::fs::rename(path, &target).map_err(|e| e.to_string())
}

fn valid_name(name: &str) -> bool {
    core_tools::rename::is_valid_file_name(name)
}

fn perform(action: Action, ctx: &ActionCtx) {
    let window = &ctx.window;
    let src = ctx.src();
    let dst = ctx.dst();

    // A pane that lists the shares of a server has no folder to work in.
    let needs_folder = matches!(
        action,
        Action::Copy
            | Action::Move
            | Action::Trash
            | Action::Delete
            | Action::MakeDir
            | Action::Rename
            | Action::MultiRename
            | Action::Pack
            | Action::Extract
            | Action::AddToArchive
            | Action::View
            | Action::OpenWith
            | Action::Edit
            | Action::ExtractHere
            | Action::Checksum
            | Action::Find
            | Action::Compare
            | Action::ClipCut
            | Action::Paste
    );
    if needs_folder && (src.is_virtual() || dst.is_virtual()) {
        return ops_ui::show_info(window, "Open a share first", "A pane lists the shares of a server. Open one of them (Enter) to work with its files.");
    }

    match action {
        Action::ToggleHidden => {
            let on = !ctx.state.show_hidden.get();
            if let Err(message) = ctx.state.set_setting("show_hidden", on) {
                ops_ui::show_error(window, &message);
            }
            ctx.panes.iter().for_each(|p| p.refilter());
        }
        Action::Settings => settings_ui::show(ctx),
        Action::ParentDir => src.go_parent(),
        Action::Back => src.go_history(-1),
        Action::Forward => src.go_history(1),
        Action::FocusAddress => src.focus_address(),
        Action::NextPane => {
            ctx.panes[(ctx.active + 1) % ctx.panes.len()].current().view.grab_focus();
        }
        Action::PrevPane => {
            ctx.panes[(ctx.active + ctx.panes.len() - 1) % ctx.panes.len()].current().view.grab_focus();
        }
        Action::NewPair => {
            let (left, right) = ctx.pair();
            let (left_dir, right_dir) = (left.current().persistent_dir(), right.current().persistent_dir());
            if !ctx.layout.add_pair_below(ctx.active / 2, left_dir, right_dir) {
                ops_ui::show_info(window, "Maximum number of pairs reached", &format!("At most {} pairs are supported.", core_config::MAX_PAIRS));
            }
        }
        Action::ClosePair => {
            let (pair, side) = (ctx.active / 2, ctx.active % 2);
            if ctx.layout.close_pair(pair) {
                // Keep the focus on the same side, in the pair that took its place.
                let panes = ctx.layout.panes();
                let target = pair.min(panes.len() / 2 - 1) * 2 + side;
                panes[target].current().view.grab_focus();
            }
        }
        Action::ClipCopy => clipboard::copy_files(&src.selected_paths(), false),
        Action::ClipCut => {
            if !refuse_in_archive_view(ctx, &src, "Cutting") {
                clipboard::copy_files(&src.selected_paths(), true);
            }
        }
        Action::CopyParentPath => {
            let mut parents: Vec<String> = Vec::new();
            let selected = src.selected_paths();
            let folders = if selected.is_empty() { vec![src.cwd.borrow().clone()] } else { selected };
            for folder in &folders {
                if let Some(parent) = folder.parent().or(Some(folder.as_path())) {
                    let text = parent.to_string_lossy().into_owned();
                    if !parents.contains(&text) {
                        parents.push(text);
                    }
                }
            }
            clipboard::copy_text(&parents.join("\n"));
        }
        Action::TaskQueue => ctx.layout.show_queue(ctx.active / 2),
        Action::PairBookmarks => ctx.layout.show_pair_bookmarks(ctx.active / 2),
        Action::SessionManager => sessions_ui::session_manager(ctx),
        Action::CopyPath => {
            let text = src.selected_paths().iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
            if !text.is_empty() {
                clipboard::copy_text(&text);
            }
        }
        Action::SelectAll => src.select_all(),
        Action::Paste => paste(ctx, &src),
        Action::Copy => transfer(ctx, OpKind::Copy, &src, &dst),
        Action::Move => transfer(ctx, OpKind::Move, &src, &dst),
        Action::NewTab => ctx.panes[ctx.active].add_tab(src.cwd.borrow().clone()),
        Action::CloseTab => ctx.panes[ctx.active].close_tab(),
        Action::ReopenTab => {
            ctx.panes[ctx.active].reopen_closed_tab();
        }
        Action::NextTab => ctx.panes[ctx.active].cycle_tab(1),
        Action::PrevTab => ctx.panes[ctx.active].cycle_tab(-1),
        Action::Filter => src.toggle_filter(),
        Action::ToggleThumbs => src.set_thumbs(!src.thumbs()),
        Action::TogglePreview => src.set_preview(!src.preview()),
        Action::View => tools_ui::view_file(ctx),
        Action::Find => tools_ui::find_dialog(ctx),
        Action::MultiRename => tools_ui::multi_rename(ctx),
        Action::Compare => tools_ui::compare_panes(ctx),
        Action::Checksum => tools_ui::checksums(ctx),
        Action::BookmarkAdd => places_ui::add_bookmark(ctx),
        Action::Bookmarks => bookmarks_ui::manager(ctx),
        Action::Mounts => places_ui::mounts_dialog(ctx),
        Action::Connect => places_ui::connect_dialog(ctx),
        Action::OpenWith => tools_ui::open_with(ctx),
        Action::UserActions => tools_ui::user_actions_menu(ctx),
        Action::Pack => {
            if !refuse_in_archive_view(ctx, &dst, "Saving an archive there") {
                tools_ui::pack(ctx)
            }
        }
        Action::Extract => {
            if !refuse_in_archive_view(ctx, &dst, "Extracting there") {
                tools_ui::extract(ctx, false)
            }
        }
        Action::ExtractHere => {
            if !refuse_in_archive_view(ctx, &src, "Extracting here") {
                tools_ui::extract(ctx, true)
            }
        }
        Action::Edit => tools_ui::edit_file(ctx),
        Action::Quit => {
            let running = ctx.layout.active_task_count();
            if running == 0 {
                window.close();
            } else {
                let win = window.clone();
                ops_ui::confirm(window, "Tasks are still running", &format!("{running} copy/move/delete task(s) are not finished. Quit anyway?"), "Quit", move || win.close());
            }
        }
        Action::Shortcuts => show_shortcuts(ctx),
        Action::About => show_about(window),
        Action::AddToArchive => {
            if !refuse_in_archive_view(ctx, &dst, "Changing an archive there") {
                tools_ui::add_to_archive(ctx)
            }
        }
        Action::User(index) => {
            if let Some(user_action) = ctx.state.config.actions.get(index) {
                tools_ui::run_user_action(ctx, user_action);
            }
        }
        Action::MakeDir => {
            if refuse_in_archive_view(ctx, &src, "Creating a folder") {
                return;
            }
            let cwd = src.cwd.borrow().clone();
            let win = window.clone();
            ops_ui::ask_text(window, "New folder", "Folder name:", "", move |name| {
                if !valid_name(&name) {
                    ops_ui::show_error(&win, "That is not a valid folder name.");
                } else if let Err(e) = std::fs::create_dir(cwd.join(&name)) {
                    ops_ui::show_error(&win, &e.to_string());
                }
            });
        }
        Action::Rename => {
            if refuse_in_archive_view(ctx, &src, "Renaming") {
                return;
            }
            let selected = src.selected_paths();
            let [path] = selected.as_slice() else { return };
            let path = path.clone();
            let initial = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let win = window.clone();
            let shown = initial.clone();
            ops_ui::ask_text(window, "Rename", "New name:", &initial, move |name| {
                if let Err(message) = rename_to(&path, &shown, &name) {
                    ops_ui::show_error(&win, &message);
                }
            });
        }
        Action::Trash => {
            let sources = src.selected_paths();
            if sources.is_empty() || refuse_in_archive_view(ctx, &src, "Deleting") {
                return;
            }
            let cwd = src.cwd.borrow().clone();
            if sources.iter().any(|p| on_gvfs_mount(p)) {
                // Network shares, phones and cameras have no trash: offer deleting instead.
                return confirm_delete(ctx, sources, cwd, Some("Network locations have no trash."));
            }
            ops_ui::run(window, &ctx.queue(), OpKind::Trash, sources, cwd, Conflict::Skip, false);
        }
        Action::Delete => {
            let sources = src.selected_paths();
            if sources.is_empty() || refuse_in_archive_view(ctx, &src, "Deleting") {
                return;
            }
            let cwd = src.cwd.borrow().clone();
            confirm_delete(ctx, sources, cwd, None);
        }
    }
}

/// True for files GVfs shows through its FUSE folder (network shares, phones, cameras).
fn on_gvfs_mount(path: &std::path::Path) -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| PathBuf::from(dir).join("gvfs"))
        .is_some_and(|gvfs| core_tools::address::is_on_gvfs_mount(path, &gvfs))
}

/// Asks before deleting `sources` permanently; `why` says why this is not the trash.
fn confirm_delete(ctx: &ActionCtx, sources: Vec<PathBuf>, cwd: PathBuf, why: Option<&str>) {
    let window = &ctx.window;
    let mut detail: Vec<String> = sources
        .iter()
        .take(8)
        .map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
        .collect();
    if sources.len() > 8 {
        detail.push(format!("... and {} more", sources.len() - 8));
    }
    let why = why.map(|w| format!("{w} ")).unwrap_or_default();
    let detail = format!("{}\n\n{why}This cannot be undone.", detail.join("\n"));
    let win = window.clone();
    let queue = ctx.queue();
    ops_ui::confirm(
        window,
        &format!("Permanently delete {} item(s)?", sources.len()),
        &detail,
        "Delete",
        move || ops_ui::run(&win, &queue, OpKind::Delete, sources, cwd, Conflict::Skip, false),
    );
}

fn show_about(window: &gtk::ApplicationWindow) {
    let about = gtk::AboutDialog::builder()
        .transient_for(window)
        .modal(true)
        .program_name("multipane-file-manager")
        .version(env!("CARGO_PKG_VERSION"))
        .comments("A lightweight, keyboard-driven multi-pane file manager.")
        .license_type(gtk::License::MitX11)
        .build();
    about.present();
}

/// Lists every action with its current key, as in the menus.
fn show_shortcuts(ctx: &ActionCtx) {
    let mut text = String::new();
    for menu in Menu::ALL {
        text.push_str(&format!("{}\n", menu.title().replace('_', "")));
        for entry in ACTIONS.iter().filter(|i| i.menu == menu) {
            let key = ctx
                .state
                .config
                .keybindings
                .get(entry.name)
                .and_then(|b| accelerator(b))
                .map(|(key, mods)| gtk::accelerator_get_label(key, mods).to_string())
                .unwrap_or_default();
            text.push_str(&format!("  {:<28}{key}\n", entry.label));
        }
        text.push('\n');
    }
    for action in &ctx.state.config.actions {
        let key = action.key.as_deref().and_then(accelerator).map(|(k, m)| gtk::accelerator_get_label(k, m).to_string());
        text.push_str(&format!("  {:<28}{}\n", action.name, key.unwrap_or_default()));
    }
    let win = ops_ui::dialog_window(&ctx.window, "Keyboard shortcuts", 460, 640, false);
    let view = gtk::TextView::builder().editable(false).cursor_visible(false).monospace(true).left_margin(12).top_margin(8).build();
    view.buffer().set_text(&text);
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&view).build()));
    ops_ui::close_on_escape(&win);
    win.present();
}

/// Ctrl+V: copy or move (after Ctrl+X) the files on the clipboard into the folder of `dst`.
fn paste(ctx: &ActionCtx, dst: &Rc<Tab>) {
    let dest = dst.cwd.borrow().clone();
    if refuse_in_archive_view(ctx, dst, "Pasting into it") {
        return;
    }
    let (window, layout, state, active) = (ctx.window.clone(), ctx.layout.clone(), ctx.state.clone(), ctx.active);
    clipboard::read_files(move |files, cut| {
        let ctx = ActionCtx::new(window.clone(), &layout, &state, active);
        if files.iter().all(|f| f.parent() == Some(dest.as_path())) {
            return ops_ui::show_info(&window, "Already in this folder", "The files on the clipboard are already here.");
        }
        let kind = if cut { OpKind::Move } else { OpKind::Copy };
        transfer_paths(&ctx, kind, files, dest.clone());
        if cut {
            clipboard::clear();
        }
    });
}

/// Copy or move the selection of `src` into the folder shown in `dst`.
fn transfer(ctx: &ActionCtx, kind: OpKind, src: &Tab, dst: &Tab) {
    let sources = src.selected_paths();
    let dest = dst.cwd.borrow().clone();
    if sources.is_empty() {
        return;
    }
    let what = if kind == OpKind::Move { "Moving" } else { "Copying" };
    if refuse_in_archive_view(ctx, dst, &format!("{what} into it")) {
        return;
    }
    if kind == OpKind::Move && refuse_in_archive_view(ctx, src, "Moving out of it") {
        return;
    }
    if dest == *src.cwd.borrow() {
        return ops_ui::show_info(
            &ctx.window,
            "Both panes show the same folder",
            "Open a different folder in the other pane, then try again.",
        );
    }
    transfer_paths(ctx, kind, sources, dest);
}

/// Copies or moves `sources` into `dest`, asking what to do about files that exist there.
fn transfer_paths(ctx: &ActionCtx, kind: OpKind, sources: Vec<PathBuf>, dest: PathBuf) {
    let conflicts: Vec<String> = sources
        .iter()
        .filter_map(|s| s.file_name())
        .filter(|name| dest.join(name).symlink_metadata().is_ok())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    let win = ctx.window.clone();
    let verify = ctx.state.verify_after_copy.get();
    let queue = ctx.queue();
    let start = move |conflict: Conflict| ops_ui::run(&win, &queue, kind, sources, dest, conflict, verify);
    if conflicts.is_empty() {
        start(Conflict::Skip);
    } else {
        ops_ui::choose_conflict(&ctx.window, &conflicts, start);
    }
}

/// Context for an action started from a menu: the menu popover took the
/// keyboard focus away, so fall back to the pane that had it last.
fn ctx_for(window: &gtk::ApplicationWindow, layout: &Rc<Layout>, state: &Rc<AppState>) -> ActionCtx {
    let active = active_pane(window, &layout.panes()).unwrap_or_else(|| layout.last_active());
    ActionCtx::new(window.clone(), layout, state, active)
}

/// The window-level shortcut handler: runs in the capture phase so that
/// shortcuts work whatever has the focus. Shared by the real app and the
/// test modes, so they exercise the same code.
fn install_keys(window: &gtk::ApplicationWindow, layout: &Rc<Layout>, state: &Rc<AppState>) {
    // Built-in actions first, then user-defined ones that have a key.
    let mut bindings: Vec<(Action, gdk::Key, gdk::ModifierType)> = ACTIONS
        .iter()
        .filter_map(|entry| {
            let binding = state.config.keybindings.get(entry.name)?;
            accelerator(binding).map(|(k, m)| (entry.action, k, m))
        })
        .collect();
    // Ctrl+PageDown / Ctrl+PageUp also switch tabs (as in browsers), unless the user bound them.
    for (action, key) in [(Action::NextTab, gdk::Key::Page_Down), (Action::PrevTab, gdk::Key::Page_Up)] {
        if !bindings.iter().any(|(_, k, m)| *k == key && *m == gdk::ModifierType::CONTROL_MASK) {
            bindings.push((action, key, gdk::ModifierType::CONTROL_MASK));
        }
    }
    for (index, user_action) in state.config.actions.iter().enumerate() {
        match user_action.key.as_deref().and_then(accelerator) {
            Some((key, mods)) => bindings.push((Action::User(index), key, mods)),
            None if user_action.key.is_some() => {
                eprintln!("mpfm: invalid key for action \"{}\"", user_action.name)
            }
            None => {}
        }
    }

    // Capture phase so shortcuts work regardless of the focused child.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.set_name(Some(SHORTCUTS_CONTROLLER));
    let window_weak = window.downgrade();
    let state = state.clone();
    let layout_for_keys = layout.clone();
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let modifiers = modifiers & gtk::accelerator_get_default_mod_mask();
        // Shift+Tab arrives as ISO_Left_Tab; bindings are written as <Shift>Tab.
        let pressed = if key == gdk::Key::ISO_Left_Tab { gdk::Key::Tab } else { key.to_lower() };
        let action = bindings
            .iter()
            .find(|(_, k, m)| *k == pressed && *m == modifiers)
            .map(|(action, _, _)| *action);
        match (action, window_weak.upgrade()) {
            (Some(_), Some(window)) if typing_in_text_field(&window) && !binding_allowed_while_typing(pressed, modifiers) => {
                glib::Propagation::Proceed
            }
            (Some(action), Some(window)) => {
                perform(action, &ctx_for(&window, &layout_for_keys, &state));
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(keys);
}

fn make_window(app: &gtk::Application, layout: &Rc<Layout>, state: &Rc<AppState>) -> gtk::ApplicationWindow {
    state.refresh_sessions_menu();
    // Files dropped on a pane run like a copy/move between panes (queue, conflicts, verify).
    {
        let (weak_state, weak_layout) = (Rc::downgrade(state), Rc::downgrade(layout));
        *state.drop_handler.borrow_mut() = Some(Rc::new(move |tab, kind, sources, dest| {
            let (Some(state), Some(layout), Some(window)) = (weak_state.upgrade(), weak_layout.upgrade(), tab.window()) else { return };
            let ctx = ctx_for(&window, &layout, &state);
            if refuse_in_archive_view(&ctx, tab, "Dropping files into it") {
                return;
            }
            if kind == OpKind::Move && sources.iter().any(|s| state.is_archive_path(s)) {
                return ops_ui::show_info(&window, "This is a read-only view of an archive", "Moving out of it would only change a temporary copy. Copy the files instead.");
            }
            transfer_paths(&ctx, kind, sources, dest);
        }));
    }
    let menubar = gtk::PopoverMenuBar::from_model(Some(&build_menu_model(&state.config, &state.sessions_menu)));
    menubar.set_hexpand(true);
    // Menu bar on the left, quick toggles for settings on the right.
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.append(&menubar);
    let toggle = |icon: &str, tip: &str, key: &str| {
        let button = gtk::ToggleButton::new();
        button.set_icon_name(icon);
        button.set_tooltip_text(Some(tip));
        button.add_css_class("flat");
        button.set_focusable(false);
        button.set_focus_on_click(false);
        button.set_valign(gtk::Align::Center);
        button.set_margin_end(4);
        button.set_active(state.setting(key));
        bar.append(&button);
        button
    };
    // Quick toggles for settings, right-aligned in the menu bar.
    let view_options = gtk::Button::from_icon_name("view-grid-symbolic");
    view_options.set_tooltip_text(Some("Thumbnails in the active tab (Ctrl+E). Right click: thumbnails and preview options."));
    view_options.add_css_class("flat");
    view_options.set_focusable(false);
    view_options.set_focus_on_click(false);
    view_options.set_valign(gtk::Align::Center);
    view_options.set_margin_end(4);
    bar.append(&view_options);
    let tab_path = toggle("folder-open-symbolic", "Tab captions: full path (off: folder name only). Right click for more options.", "tab_full_path");
    let hidden = toggle("view-reveal-symbolic", "Show hidden files (Ctrl+H)", "show_hidden");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&bar);
    content.append(&layout.root);
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("multipane-file-manager")
        .default_width(1100)
        .default_height(800)
        .child(&content)
        .build();

    // Debugging aid for the sash: fullscreen (so window and screen coordinates agree) and report
    // where the first left/right sash is, once the window has settled.
    if std::env::var_os("MPFM_TRACE_SASH").is_some() {
        window.fullscreen();
        let (weak, layout) = (window.downgrade(), layout.clone());
        glib::timeout_add_local(std::time::Duration::from_secs(3), move || {
            if let (Some(window), Some(row)) = (weak.upgrade(), layout.row_paned(0)) {
                if let (Some(a), Some(b)) = (row.start_child(), row.end_child()) {
                    let (a, b) = (a.compute_bounds(&window), b.compute_bounds(&window));
                    if let (Some(a), Some(b)) = (a, b) {
                        eprintln!("SASH x={} y={} position={} width={}", (a.x() + a.width() + b.x()) / 2.0, a.y() + a.height() / 2.0, row.position(), row.width());
                    }
                }
            }
            glib::ControlFlow::Break
        });
    }

    // One GAction per menu entry; each runs the same code as its key binding.
    let weak_window = window.downgrade();
    let run = |action: Action| {
        let (weak_window, layout, state) = (weak_window.clone(), layout.clone(), state.clone());
        move |_: &gio::SimpleAction, _: Option<&glib::Variant>| {
            if let Some(window) = weak_window.upgrade() {
                perform(action, &ctx_for(&window, &layout, &state));
            }
        }
    };
    for entry in &ACTIONS {
        let gaction = gio::SimpleAction::new(&gaction_name(entry.name), None);
        gaction.connect_activate(run(entry.action));
        window.add_action(&gaction);
    }
    for index in 0..state.config.actions.len() {
        let gaction = gio::SimpleAction::new(&format!("user-action-{index}"), None);
        gaction.connect_activate(run(Action::User(index)));
        window.add_action(&gaction);
    }

    // The toggle runs the same action as the menu entry and follows changes from anywhere.
    {
        let (weak_window, state_for_toggle) = (window.downgrade(), state.clone());
        hidden.connect_toggled(move |button| {
            if button.is_active() != state_for_toggle.show_hidden.get() {
                if let Some(window) = weak_window.upgrade() {
                    gio::prelude::ActionGroupExt::activate_action(&window, "toggle-hidden", None);
                }
            }
        });
        let weak_button = hidden.downgrade();
        state.on_setting_changed("show_hidden", move |on| {
            if let Some(button) = weak_button.upgrade() {
                button.set_active(on);
            }
        });
        // The caption toggle changes the setting directly; the setting updates the tabs and the toggle.
        let state_for_tabs = state.clone();
        tab_path.connect_toggled(move |button| {
            if button.is_active() != state_for_tabs.tab_full_path.get() {
                if let Err(message) = state_for_tabs.set_setting("tab_full_path", button.is_active()) {
                    eprintln!("mpfm: {message}");
                }
            }
        });
        let (weak_button, weak_layout) = (tab_path.downgrade(), Rc::downgrade(layout));
        state.on_setting_changed("tab_full_path", move |on| {
            if let Some(button) = weak_button.upgrade() {
                button.set_active(on);
            }
            if let Some(layout) = weak_layout.upgrade() {
                layout.refresh_titles();
            }
        });
        let weak_layout = Rc::downgrade(layout);
        state.on_caption_style_changed(move || {
            if let Some(layout) = weak_layout.upgrade() {
                layout.refresh_titles();
            }
        });
        // Right click on the folder button: all caption options.
        {
            let popover = settings_ui::caption_popover(state, &tab_path);
            let owned = popover.clone();
            tab_path.connect_destroy(move |_| owned.unparent());
            let right = gtk::GestureClick::new();
            right.set_button(gdk::BUTTON_SECONDARY);
            right.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                popover.popup();
            });
            tab_path.add_controller(right);
        }
        // The view options icon: click toggles thumbnails of the active tab; right click opens
        // a menu with thumbnails and preview, which apply to that tab only.
        {
            let (weak_window, layout, state) = (window.downgrade(), layout.clone(), state.clone());
            let active_tab = move || {
                let window = weak_window.upgrade()?;
                Some(ctx_for(&window, &layout, &state).src().clone())
            };
            let active_tab = Rc::new(active_tab);
            let click_tab = active_tab.clone();
            view_options.connect_clicked(move |_| {
                if let Some(tab) = click_tab() {
                    tab.set_thumbs(!tab.thumbs());
                }
            });
            let popover = gtk::Popover::new();
            popover.set_parent(&view_options);
            let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for margin in [6] {
                menu.set_margin_top(margin);
                menu.set_margin_bottom(margin);
                menu.set_margin_start(margin);
                menu.set_margin_end(margin);
            }
            let title = gtk::Label::new(Some("View of this tab"));
            title.set_xalign(0.0);
            title.add_css_class("heading");
            menu.append(&title);
            let thumbs = gtk::CheckButton::with_label("Thumbnails (Ctrl+E)");
            let preview = gtk::CheckButton::with_label("Preview of the selected photo (Ctrl+P)");
            menu.append(&thumbs);
            menu.append(&preview);
            popover.set_child(Some(&menu));
            let syncing = Rc::new(std::cell::Cell::new(false));
            for (check, is_thumbs) in [(&thumbs, true), (&preview, false)] {
                let (tab_of, syncing, popover) = (active_tab.clone(), syncing.clone(), popover.clone());
                check.connect_toggled(move |check| {
                    if syncing.get() {
                        return;
                    }
                    if let Some(tab) = tab_of() {
                        if is_thumbs {
                            tab.set_thumbs(check.is_active());
                        } else {
                            tab.set_preview(check.is_active());
                        }
                    }
                    popover.popdown();
                });
            }
            let (tab_of, syncing_show) = (active_tab.clone(), syncing.clone());
            let (thumbs_show, preview_show) = (thumbs.clone(), preview.clone());
            popover.connect_show(move |_| {
                syncing_show.set(true);
                if let Some(tab) = tab_of() {
                    thumbs_show.set_active(tab.thumbs());
                    preview_show.set_active(tab.preview());
                }
                syncing_show.set(false);
            });
            let owned = popover.clone();
            view_options.connect_destroy(move |_| owned.unparent());
            let right = gtk::GestureClick::new();
            right.set_button(gdk::BUTTON_SECONDARY);
            right.connect_pressed(move |gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                popover.popup();
            });
            view_options.add_controller(right);
        }
        let weak_layout = Rc::downgrade(layout);
        state.on_setting_changed("compact_rows", move |on| {
            if let Some(layout) = weak_layout.upgrade() {
                layout.set_compact(on);
            }
        });
    }
    // Loading a saved session by its name (the "Session" submenu).
    {
        let load = gio::SimpleAction::new("load-session", Some(glib::VariantTy::STRING));
        let (weak_window, layout, state) = (window.downgrade(), layout.clone(), state.clone());
        load.connect_activate(move |_, parameter| {
            let (Some(window), Some(name)) = (weak_window.upgrade(), parameter.and_then(|p| p.get::<String>())) else { return };
            sessions_ui::load_named(&window, &layout, &state, &name);
        });
        window.add_action(&load);
    }

    // Highlight the path bar of the pane that has the focus.
    let weak = Rc::downgrade(layout);
    window.connect_focus_widget_notify(move |window| {
        if let Some(layout) = weak.upgrade() {
            layout.revert_unfocused_addresses(window);
            layout.update_active(window);
        }
    });
    install_keys(&window, layout, state);
    let weak = Rc::downgrade(layout);
    ops_ui::set_after_job_hook(move || {
        if let Some(layout) = weak.upgrade() {
            layout.repair_missing_folders();
        }
    });
    window
}

fn build_ui(app: &gtk::Application, state: &Rc<AppState>) {
    let home = core_config::home_dir().unwrap_or_else(|| PathBuf::from(std::path::MAIN_SEPARATOR_STR));
    let layout = Layout::new(state, &state.initial_session(&home));
    let window = make_window(app, &layout, state);

    window.present();
    dnd::install_virtual_drop(&window, Rc::downgrade(&layout));
    // After the window is mapped; also shows the active-pane highlight.
    let first = layout.panes()[0].current();
    glib::idle_add_local_once(move || {
        first.view.grab_focus();
    });
}

fn main() -> glib::ExitCode {
    // GTK's Vulkan renderer prints "VK_SUBOPTIMAL_KHR" warnings whenever the window is resized;
    // the OpenGL renderer is just as fast for this program. A GSK_RENDERER set by the user wins.
    // Not on Windows: there GTK picks the renderer itself (forcing OpenGL fails for popup surfaces
    // that lack Direct Composition: "Failed to realize renderer 'GskGLRenderer'").
    if cfg!(not(windows)) && std::env::var_os("GSK_RENDERER").is_none() {
        std::env::set_var("GSK_RENDERER", "gl");
    }
    let selftest = std::env::var_os("MPFM_SELFTEST").is_some();
    let screenshot_dir = std::env::var_os("MPFM_SCREENSHOT").map(PathBuf::from);
    let stress_spec = std::env::var("MPFM_STRESS").ok();
    if selftest || screenshot_dir.is_some() || stress_spec.is_some() {
        // Isolated config and cache: the self-test must not touch the user's files.
        let sandbox = std::env::temp_dir().join(format!("mpfm-selftest-home-{}", std::process::id()));
        std::env::set_var("XDG_CONFIG_HOME", sandbox.join("config"));
        std::env::set_var("XDG_CACHE_HOME", sandbox.join("cache"));
    }
    let config = match Config::default_path() {
        Some(path) => Config::load(&path).unwrap_or_else(|e| {
            eprintln!("mpfm: {e}; using defaults");
            Config::default()
        }),
        None => Config::default(),
    };
    let state = AppState::new(config);

    // Test modes must never hand over to (and open windows in) a running instance.
    let flags = if selftest || screenshot_dir.is_some() || stress_spec.is_some() || state.startup_pair.is_some() {
        gio::ApplicationFlags::NON_UNIQUE
    } else {
        gio::ApplicationFlags::default()
    };
    let app = gtk::Application::builder().application_id(APP_ID).flags(flags).build();
    // The icon of the windows (and of the dash, once packaging/install-desktop-entry.sh was run).
    app.connect_startup(|_| gtk::Window::set_default_icon_name(APP_ID));
    {
        let state = state.clone();
        app.connect_activate(move |app| {
            if selftest {
                selftest::start(app, &state)
            } else if let Some(spec) = &stress_spec {
                stress::start(app, &state, spec)
            } else if let Some(dir) = &screenshot_dir {
                screenshot::start(app, &state, dir)
            } else {
                build_ui(app, &state)
            }
        });
    }
    app.connect_shutdown(move |_| state.shutdown());
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keeps_only_command_shortcuts_and_function_keys() {
        let none = gdk::ModifierType::empty();
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        // Editing keys must reach the text field.
        assert!(!binding_allowed_while_typing(gdk::Key::BackSpace, none));
        assert!(!binding_allowed_while_typing(gdk::Key::Tab, none));
        assert!(!binding_allowed_while_typing(gdk::Key::Tab, gdk::ModifierType::SHIFT_MASK));
        assert!(!binding_allowed_while_typing(gdk::Key::Delete, none));
        // Delete and Shift+Delete (trash, delete permanently) stay with a focused text field.
        assert!(!binding_allowed_while_typing(gdk::Key::Delete, gdk::ModifierType::SHIFT_MASK));
        // Commands still work while typing.
        assert!(binding_allowed_while_typing(gdk::Key::l, ctrl));
        assert!(binding_allowed_while_typing(gdk::Key::t, ctrl));
        assert!(binding_allowed_while_typing(gdk::Key::F5, none));
        // Ctrl+C/X/V/A are the text field's own copy, cut, paste and select-all.
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        assert!(!binding_allowed_while_typing(gdk::Key::c, ctrl));
        assert!(!binding_allowed_while_typing(gdk::Key::V, ctrl | gdk::ModifierType::SHIFT_MASK));
        assert!(binding_allowed_while_typing(gdk::Key::n, ctrl));
        assert!(binding_allowed_while_typing(gdk::Key::F8, gdk::ModifierType::SHIFT_MASK));
    }

    #[test]
    fn renaming_handles_unchanged_invalid_and_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;
        let dir = std::env::temp_dir().join(format!("mpfm-rename-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // A file whose name is not valid UTF-8: the dialog shows it lossily.
        let raw = dir.join(std::ffi::OsString::from_vec(b"bad-\xff-name".to_vec()));
        std::fs::write(&raw, "x").unwrap();
        let shown = raw.file_name().unwrap().to_string_lossy().into_owned();
        assert!(shown.contains('\u{fffd}'));
        // Pressing OK without editing must leave the file alone.
        assert_eq!(rename_to(&raw, &shown, &shown), Ok(()));
        assert!(raw.exists(), "an untouched name must not rename the file");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Real renames, and the refusals.
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("taken.txt"), "t").unwrap();
        assert_eq!(rename_to(&dir.join("a.txt"), "a.txt", "b.txt"), Ok(()));
        assert!(dir.join("b.txt").exists() && !dir.join("a.txt").exists());
        assert!(rename_to(&dir.join("b.txt"), "b.txt", "taken.txt").is_err());
        for bad in ["", ".", "..", "x/y", "x\0y"] {
            assert!(rename_to(&dir.join("b.txt"), "b.txt", bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("taken.txt")).unwrap(), "t");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
