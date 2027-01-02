//! Panes, tabs and the shared application state.

use crate::queue::TaskQueue;
use crate::{ops_ui, tools_ui};
use core_config::{Bookmarks, CaptionEllipsis, Config, PairSession, PaneSession, Session, Sessions, MAX_PAIRS};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::size,standard::is-hidden,standard::fast-content-type,time::modified";

/// State shared by all panes and dialogs.
pub struct AppState {
    pub config: Config,
    pub show_hidden: Cell<bool>,
    /// The other yes/no settings (see `settings.toml`); they can change while the program runs.
    pub verify_after_copy: Cell<bool>,
    pub restore_session: Cell<bool>,
    pub auto_hide_progress: Cell<bool>,
    pub auto_clear_finished: Cell<bool>,
    pub tab_full_path: Cell<bool>,
    pub tab_caption_ellipsis: Cell<CaptionEllipsis>,
    pub tab_caption_lines: Cell<u32>,
    pub compact_rows: Cell<bool>,
    settings_path: Option<PathBuf>,
    pub bookmarks: RefCell<Bookmarks>,
    bookmarks_path: Option<PathBuf>,
    /// Sessions the user saved by name (`sessions.toml`) and the "Session" submenu of the File menu.
    pub sessions: RefCell<Sessions>,
    sessions_path: Option<PathBuf>,
    pub sessions_menu: gio::Menu,
    /// Started by "open in new program instance": the two folders to show, and it must not
    /// overwrite the files the first instance owns.
    pub startup_pair: Option<(String, String)>,
    /// Called with the new value whenever the named yes/no setting changes (keeps toggles and views in step).
    setting_listeners: RefCell<Vec<(&'static str, Box<dyn Fn(bool)>)>>,
    caption_listeners: RefCell<Vec<Box<dyn Fn()>>>,
    archive_root: PathBuf,
    /// Runs a drop of files onto a pane (copy or move into a folder, with conflict handling and the
    /// task queue); set by the window.
    pub drop_handler: RefCell<Option<Rc<dyn Fn(&Rc<Tab>, crate::ops_ui::OpKind, Vec<PathBuf>, PathBuf)>>>,
    archive_counter: Cell<u32>,
    session_path: Option<PathBuf>,
    /// The window layout, so that shutdown can save it.
    layout: RefCell<Weak<Layout>>,
}

impl AppState {
    pub fn new(config: Config) -> Rc<Self> {
        let bookmarks_path = Bookmarks::default_path();
        let bookmarks = bookmarks_path.as_deref().map(Bookmarks::load).unwrap_or_default();
        let sessions_path = Sessions::default_path();
        let sessions = sessions_path.as_deref().map(Sessions::load).unwrap_or_default();
        let startup_pair = if std::env::var_os("MPFM_NEW_INSTANCE").is_some() {
            Some((
                std::env::var("MPFM_LEFT").unwrap_or_default(),
                std::env::var("MPFM_RIGHT").unwrap_or_default(),
            ))
        } else {
            None
        };
        let cache_base = core_config::cache_base().unwrap_or_else(std::env::temp_dir);
        let archives = cache_base.join(core_config::APP_DIR).join("archives");
        remove_stale_archive_dirs(&archives);
        Rc::new(AppState {
            show_hidden: Cell::new(config.show_hidden),
            verify_after_copy: Cell::new(config.verify_after_copy),
            restore_session: Cell::new(config.restore_session),
            auto_hide_progress: Cell::new(config.auto_hide_progress),
            auto_clear_finished: Cell::new(config.auto_clear_finished),
            tab_full_path: Cell::new(config.tab_full_path),
            tab_caption_ellipsis: Cell::new(config.tab_caption_ellipsis),
            tab_caption_lines: Cell::new(config.tab_caption_lines),
            compact_rows: Cell::new(config.compact_rows),
            settings_path: Config::default_path(),
            config,
            bookmarks: RefCell::new(bookmarks),
            bookmarks_path,
            sessions: RefCell::new(sessions),
            sessions_path,
            sessions_menu: gio::Menu::new(),
            startup_pair,
            setting_listeners: RefCell::new(Vec::new()),
            caption_listeners: RefCell::new(Vec::new()),
            archive_root: archives.join(std::process::id().to_string()),
            drop_handler: RefCell::new(None),
            archive_counter: Cell::new(0),
            session_path: Session::default_path(),
            layout: RefCell::new(Weak::new()),
        })
    }

    /// The current value of a yes/no setting from `settings.toml`.
    pub fn setting(&self, key: &str) -> bool {
        match key {
            "show_hidden" => self.show_hidden.get(),
            "restore_session" => self.restore_session.get(),
            "verify_after_copy" => self.verify_after_copy.get(),
            "auto_hide_progress" => self.auto_hide_progress.get(),
            "auto_clear_finished" => self.auto_clear_finished.get(),
            "tab_full_path" => self.tab_full_path.get(),
            "compact_rows" => self.compact_rows.get(),
            _ => false,
        }
    }

    /// Changes a yes/no setting now and saves it into `settings.toml` (edited in place). The change
    /// stays in effect for this run even if saving fails; the error text says why it did not stick.
    pub fn set_setting(&self, key: &str, value: bool) -> Result<(), String> {
        match key {
            "show_hidden" => self.show_hidden.set(value),
            "restore_session" => self.restore_session.set(value),
            "verify_after_copy" => self.verify_after_copy.set(value),
            "auto_hide_progress" => self.auto_hide_progress.set(value),
            "auto_clear_finished" => self.auto_clear_finished.set(value),
            "tab_full_path" => self.tab_full_path.set(value),
            "compact_rows" => self.compact_rows.set(value),
            _ => return Err(format!("unknown setting {key}")),
        }
        for (name, listener) in self.setting_listeners.borrow().iter() {
            if *name == key {
                listener(value);
            }
        }
        match &self.settings_path {
            Some(path) => Config::save_setting(path, key, value).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// Where long tab captions are cut. Saved into `settings.toml`; the tabs follow at once.
    pub fn set_tab_caption_ellipsis(&self, value: CaptionEllipsis) -> Result<(), String> {
        self.tab_caption_ellipsis.set(value);
        self.caption_changed();
        self.save_with(|path| Config::save_text(path, "tab_caption_ellipsis", value.as_str()))
    }

    /// How many lines a tab caption may take (clamped to 1..=`MAX_CAPTION_LINES`).
    pub fn set_tab_caption_lines(&self, lines: u32) -> Result<(), String> {
        let lines = lines.clamp(1, core_config::MAX_CAPTION_LINES);
        self.tab_caption_lines.set(lines);
        self.caption_changed();
        self.save_with(|path| Config::save_int(path, "tab_caption_lines", i64::from(lines)))
    }

    fn save_with(&self, save: impl FnOnce(&Path) -> Result<(), core_config::ConfigError>) -> Result<(), String> {
        match &self.settings_path {
            Some(path) => save(path).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn caption_changed(&self) {
        for listener in self.caption_listeners.borrow().iter() {
            listener();
        }
    }

    /// Calls `listener` whenever the style of the tab captions (ellipsis, lines) changes.
    pub fn on_caption_style_changed(&self, listener: impl Fn() + 'static) {
        self.caption_listeners.borrow_mut().push(Box::new(listener));
    }

    /// Calls `listener` with the new value whenever the setting `key` changes.
    pub fn on_setting_changed(&self, key: &'static str, listener: impl Fn(bool) + 'static) {
        self.setting_listeners.borrow_mut().push((key, Box::new(listener)));
    }

    /// Saves the named sessions and refreshes the "Session" submenu.
    pub fn save_sessions(&self) {
        if let Some(path) = &self.sessions_path {
            if let Err(e) = self.sessions.borrow().save(path) {
                eprintln!("mpfm: cannot save sessions: {e}");
            }
        }
        self.refresh_sessions_menu();
    }

    pub fn refresh_sessions_menu(&self) {
        self.sessions_menu.remove_all();
        let sessions = self.sessions.borrow();
        if sessions.sessions.is_empty() {
            // No such action: shown greyed out.
            self.sessions_menu.append(Some("(no saved sessions)"), Some("win.no-sessions"));
        }
        for session in &sessions.sessions {
            let item = gio::MenuItem::new(Some(&session.name), None);
            item.set_action_and_target_value(Some("win.load-session"), Some(&session.name.to_variant()));
            self.sessions_menu.append_item(&item);
        }
    }

    /// Opens another instance of the program showing these two folders.
    pub fn spawn_instance(&self, left: &str, right: &str) -> std::io::Result<()> {
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .env("MPFM_NEW_INSTANCE", "1")
            .env("MPFM_LEFT", left)
            .env("MPFM_RIGHT", right)
            .spawn()?;
        // Reap it when it ends, so it does not stay a zombie.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    pub fn save_bookmarks(&self) {
        if let Some(path) = &self.bookmarks_path {
            if let Err(e) = self.bookmarks.borrow().save(path) {
                eprintln!("mpfm: cannot save bookmarks: {e}");
            }
        }
    }

    pub fn record_recent(&self, folder: &Path) {
        self.bookmarks.borrow_mut().push_recent(&folder.to_string_lossy());
    }

    /// True for a path inside the temporary copy of an archive being browsed (read-only view).
    pub fn is_archive_path(&self, path: &Path) -> bool {
        path.starts_with(&self.archive_root)
    }

    /// Fresh folder (named like the archive) to extract an archive into for browsing.
    pub fn new_archive_dir(&self, archive: &Path) -> std::io::Result<PathBuf> {
        let n = self.archive_counter.get() + 1;
        self.archive_counter.set(n);
        let dir = self.archive_root.join(n.to_string()).join(archive.file_name().unwrap_or_default());
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// The layout to start with: the previous run's (if enabled and readable),
    /// otherwise one pair in the home folder.
    pub fn initial_session(&self, home: &Path) -> Session {
        let home_str = home.to_string_lossy().into_owned();
        if let Some((left, right)) = &self.startup_pair {
            let session = Session::single_pair(left, right);
            return session.sanitized(&home_str, |folder| Path::new(folder).is_dir());
        }
        let restored = if self.restore_session.get() {
            self.session_path.as_deref().and_then(Session::load)
        } else {
            None
        };
        restored
            .unwrap_or_default()
            .sanitized(&home_str, |folder| Path::new(folder).is_dir())
    }

    pub fn shutdown(&self) {
        // An extra instance would overwrite what the first one saved.
        if self.startup_pair.is_none() {
            self.save_bookmarks();
        } else {
            let _ = fs::remove_dir_all(&self.archive_root);
            return;
        }
        if let (Some(path), Some(layout)) = (&self.session_path, self.layout.borrow().upgrade()) {
            if let Err(e) = layout.snapshot().save(path) {
                eprintln!("mpfm: cannot save session: {e}");
            }
        }
        let _ = fs::remove_dir_all(&self.archive_root);
    }
}

/// Archive folders of crashed instances (their pid no longer exists).
fn remove_stale_archive_dirs(base: &Path) {
    if !Path::new("/proc/self").exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let pid = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok());
        if let Some(pid) = pid {
            if !Path::new(&format!("/proc/{pid}")).exists() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// Everything an action needs: the window, both panes and which one is active.
#[derive(Clone)]
pub struct ActionCtx {
    pub window: gtk::ApplicationWindow,
    pub layout: Rc<Layout>,
    /// All panes in Tab order: pair 0 left, pair 0 right, pair 1 left, ...
    /// Pane `i` and pane `i ^ 1` form a pair.
    pub panes: Vec<Rc<Pane>>,
    pub state: Rc<AppState>,
    pub active: usize,
}

impl ActionCtx {
    pub fn new(window: gtk::ApplicationWindow, layout: &Rc<Layout>, state: &Rc<AppState>, active: usize) -> Self {
        let panes = layout.panes();
        let active = active.min(panes.len().saturating_sub(1));
        ActionCtx { window, layout: layout.clone(), panes, state: state.clone(), active }
    }

    /// The task queue of the pair of the active pane.
    pub fn queue(&self) -> Rc<TaskQueue> {
        self.layout.queue_for_pane(self.active)
    }

    pub fn src(&self) -> Rc<Tab> {
        self.panes[self.active].current()
    }

    /// The other pane of the active pair: target of copy, move, pack, extract.
    pub fn dst(&self) -> Rc<Tab> {
        self.panes[self.active ^ 1].current()
    }

    /// (left, right) pane of the active pair.
    pub fn pair(&self) -> (Rc<Pane>, Rc<Pane>) {
        let base = self.active & !1;
        (self.panes[base].clone(), self.panes[base + 1].clone())
    }
}

/// Opens a file in the default text editor (whatever the file's own type is); without one, as
/// `open_with_default` does.
pub fn open_in_text_editor(window: &gtk::ApplicationWindow, path: &Path) {
    #[cfg(unix)]
    if let Some(app) = gio::AppInfo::default_for_type("text/plain", false) {
        return launch_application(window, &app, &gio::File::for_path(path));
    }
    open_with_default(window, path, false);
}

/// Opens a file with the default application (or asks which one).
///
/// Not through `gtk::FileLauncher` on Linux: that goes through the desktop portal, which may answer
/// "No Apps Available" although a default application exists. This program is not sandboxed, so it
/// asks GIO for the default application itself.
pub fn open_with_default(window: &gtk::ApplicationWindow, path: &Path, always_ask: bool) {
    #[cfg(unix)]
    {
        let file = gio::File::for_path(path);
        let win = window.clone();
        if always_ask {
            return choose_application(&win, file);
        }
        glib::spawn_future_local(async move {
            let content_type = file
                .query_info_future("standard::content-type", gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT)
                .await
                .ok()
                .and_then(|info| info.content_type());
            match content_type.and_then(|t| gio::AppInfo::default_for_type(&t, false)) {
                Some(app) => launch_application(&win, &app, &file),
                // No default application: let the user pick one.
                None => choose_application(&win, file),
            }
        });
    }
    #[cfg(not(unix))]
    {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        launcher.set_always_ask(always_ask);
        let win = window.clone();
        launcher.launch(Some(window), gio::Cancellable::NONE, move |result| {
            if let Err(e) = result {
                if !e.matches(gtk::DialogError::Dismissed) {
                    ops_ui::show_error(&win, &e.to_string());
                }
            }
        });
    }
}

#[cfg(unix)]
fn launch_application(window: &gtk::ApplicationWindow, app: &gio::AppInfo, file: &gio::File) {
    let context = WidgetExt::display(window).app_launch_context();
    if let Err(e) = app.launch(&[file.clone()], Some(&context)) {
        ops_ui::show_error(window, &format!("Cannot start {}: {e}", app.name()));
    }
}

/// The list of installed applications that can open `file`; the chosen one is started.
#[cfg(unix)]
#[allow(deprecated)]
fn choose_application(window: &gtk::ApplicationWindow, file: gio::File) {
    let dialog = gtk::AppChooserDialog::new(Some(window), gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT, &file);
    let win = window.clone();
    dialog.connect_response(move |dialog, response| {
        if response == gtk::ResponseType::Ok {
            if let Some(app) = dialog.app_info() {
                launch_application(&win, &app, &file);
            }
        }
        dialog.destroy();
    });
    dialog.present();
}

/// Matches being cycled through with repeated Tab in the address bar.
struct CompletionCycle {
    /// Typed text up to and including the last `/`.
    base: String,
    candidates: Vec<String>,
    /// The candidate currently shown; `None` before the first cycle step.
    index: Option<usize>,
}

/// A place a tab has shown: a folder, or the share list of a server.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Location {
    Path(PathBuf),
    Server(String),
}

/// A deletion started in a tab, to move the focus when its rows disappear.
struct Deletion {
    /// Names shown when it started, in display order, and those being deleted.
    rows: Vec<String>,
    deleted: HashSet<String>,
    /// The job is over (rows may still take a moment to disappear).
    finished: Cell<bool>,
}

/// One folder view (a tab inside a pane).
/// How the search of a search tab is going.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SearchRun {
    Idle,
    Running,
    Done,
    Stopped,
    Limit,
}

/// What a tab owns while it shows search results instead of a folder.
struct SearchTab {
    bar: Rc<crate::search_ui::SearchBar>,
    /// The hits, as `FileInfo`s named by their path below the search folder.
    store: gio::ListStore,
    run: Cell<SearchRun>,
}

pub struct Tab {
    /// Set while the tab shows the results of a search (see `search_ui.rs`).
    search: RefCell<Option<Rc<SearchTab>>>,
    pub root: gtk::Box,
    pub title: gtk::Label,
    pub view: gtk::ColumnView,
    /// Editable path bar: Enter opens the typed folder, Esc restores it.
    pub address: gtk::Entry,
    list: gtk::DirectoryList,
    /// Filters `list`; while the folder is listed again it filters a copy of the old rows
    /// instead, so the view never shows an empty list in between (see `reload_listing`).
    filtered: gtk::FilterListModel,
    filter: gtk::CustomFilter,
    filter_entry: gtk::SearchEntry,
    selection: gtk::MultiSelection,
    /// Holds the ".." row (one level up) while the folder has a parent; it comes before the sorted files.
    parent_row: gio::ListStore,
    pub cwd: RefCell<PathBuf>,
    /// Set while the pane lists the shares of an SMB server (`smb://server/`) instead of a folder;
    /// `cwd` then still holds the folder shown before and file operations are refused.
    virtual_uri: RefCell<Option<String>>,
    /// Folders visited in this tab (for Back/Forward) and the position in that list.
    history: RefCell<core_app::history::History<Location>>,
    /// True while Back/Forward itself navigates, so that it does not add history entries.
    walking: Cell<bool>,
    /// The pane the tab is in; it changes when the tab moves to another pane.
    owner: RefCell<Weak<Pane>>,
    /// Called when the history changed (updates the Back/Forward buttons).
    history_changed: RefCell<Option<Box<dyn Fn()>>>,
    /// After navigating with the keyboard focus in the list: put it back once the new listing
    /// replaced the rows (GTK would otherwise move it to some other widget, maybe another pane).
    refocus: Cell<bool>,
    /// The row that was focused when a place was left, by place.
    left_rows: RefCell<HashMap<Location, String>>,
    /// The row to focus and select once the listing being loaded is complete.
    pending_row: RefCell<Option<String>>,
    deletion: RefCell<Option<Rc<Deletion>>>,
    /// A look at the rows a deletion removed is already scheduled.
    deletion_queued: Cell<bool>,
    state: Rc<AppState>,
    /// While browsing an extracted archive: (extracted root, folder to return to).
    archive_origin: RefCell<Option<(PathBuf, PathBuf)>>,
    completion: RefCell<Option<CompletionCycle>>,
    /// True while the program itself changes the address text.
    completing: Cell<bool>,
    /// "42 items, 86 GB free" under the list.
    status: gtk::Label,
    /// Shown over an empty list ("This folder is empty ...").
    empty_label: gtk::Label,
    /// Free space of the drive of the shown folder, once known.
    free_space: Cell<Option<u64>>,
    /// The full text of the tab caption (the label shows it broken into lines and cut to fit).
    caption: RefCell<String>,
    /// What the label was last fitted for: (width, style flags, lines, cut), to refit only on change.
    caption_key: Cell<(i32, u32, u32, u8)>,
    /// True while a comparison of the list with the folder on disk runs (see `sync_listing`).
    syncing: Cell<bool>,
    /// The last comparison found other names than the list shows; a second one in a row reloads.
    out_of_sync: Cell<bool>,
    /// Our own watch on the folder (GTK's list misses renames, which is how copies arrive).
    fs_monitor: RefCell<Option<gio::FileMonitor>>,
    /// A comparison with the disk is already scheduled after a change.
    sync_queued: Cell<bool>,
    /// Sort column (0 name, 1 size, 2 modified) and direction, as set by the column headers.
    sort_by: Rc<Cell<(usize, bool)>>,
    columns: Vec<gtk::ColumnViewColumn>,
    /// Thumbnails instead of small icons for photos (read by the row factory).
    thumbs: Rc<Cell<bool>>,
    /// List above, preview below; the sash between them sets the relation.
    split: gtk::Paned,
    preview_box: gtk::Overlay,
    preview_pic: gtk::Picture,
    preview_note: gtk::Label,
    /// Which preview request is the latest (older answers are dropped).
    preview_gen: Cell<u32>,
    /// The sash was placed once (later toggles keep what the user dragged).
    split_placed: Cell<bool>,
}

impl Drop for Tab {
    /// A closed tab must not leave its folder listing running: an asynchronous
    /// GIO query that finishes after the tab is gone has been seen to fail GIO
    /// assertions. Clearing the file cancels pending work and stops monitoring.
    fn drop(&mut self) {
        self.list.set_monitored(false);
        self.list.set_file(None::<&gio::File>);
    }
}

impl Tab {
    fn new(start: PathBuf, state: Rc<AppState>) -> Rc<Self> {
        let list = gtk::DirectoryList::new(Some(ATTRIBUTES), Some(&gio::File::for_path(core_tools::address::listing_path(&start))));
        // Pick up changes made by file operations and other programs.
        list.set_monitored(true);

        // Lower-cased text of the quick filter.
        let filter_text: Rc<RefCell<String>> = Rc::default();
        let filter = {
            let state = state.clone();
            let text = filter_text.clone();
            gtk::CustomFilter::new(move |obj| {
                let Some(info) = obj.downcast_ref::<gio::FileInfo>() else { return true };
                if !state.show_hidden.get() && info.is_hidden() {
                    return false;
                }
                let text = text.borrow();
                text.is_empty() || info.display_name().to_lowercase().contains(text.as_str())
            })
        };
        let filtered = gtk::FilterListModel::new(Some(list.clone()), Some(filter.clone()));
        // Sort column (0 name, 1 size, 2 modified) and direction, set by clicking a column header.
        let sort_by: Rc<Cell<(usize, bool)>> = Rc::new(Cell::new((0, false)));
        let sorter = {
            let sort_by = sort_by.clone();
            gtk::CustomSorter::new(move |a, b| {
                let (column, descending) = sort_by.get();
                compare_by(a, b, column, descending)
            })
        };
        let sorted = gtk::SortListModel::new(Some(filtered.clone()), Some(sorter.clone()));
        let parent_row = gio::ListStore::new::<gio::FileInfo>();
        let parts = gio::ListStore::new::<gio::ListModel>();
        parts.append(&parent_row);
        parts.append(&sorted);
        let selection = gtk::MultiSelection::new(Some(gtk::FlattenListModel::new(Some(parts))));

        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.set_hexpand(true);
        view.set_vexpand(true);
        view.set_show_row_separators(false);
        // Right click on a row (or on the empty area, position `None`) opens the file menu.
        let tab_cell: Rc<RefCell<Weak<Tab>>> = Rc::default();
        let on_context: Rc<dyn Fn(Option<u32>, &gtk::Widget, f64, f64)> = {
            let tab_cell = tab_cell.clone();
            Rc::new(move |position, anchor, x, y| {
                if let Some(tab) = tab_cell.borrow().upgrade() {
                    tab.row_menu(position, anchor, x, y);
                }
            })
        };
        let thumbs: Rc<Cell<bool>> = Rc::default();
        let columns = [
            text_column("Name", true, true, None, false, |i| i.display_name().to_string(), on_context.clone(), tab_cell.clone(), thumbs.clone()),
            text_column("Size", false, false, Some("size-cell"), true, size_text, on_context.clone(), tab_cell.clone(), thumbs.clone()),
            text_column("Modified", false, false, Some("modified-cell"), false, modified_text, on_context.clone(), tab_cell.clone(), thumbs.clone()),
        ];
        for column in &columns {
            // The header click and its arrow are the column view's; the real ordering (folders
            // always first) is done by `sorter` above, told about the choice below.
            column.set_sorter(Some(&gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal)));
            view.append_column(column);
        }
        if let Some(header_sorter) = view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            let (sort_by, sorter, columns) = (sort_by.clone(), sorter.clone(), columns.clone());
            header_sorter.connect_changed(move |header_sorter, _| {
                let column = header_sorter.primary_sort_column().and_then(|c| columns.iter().position(|x| *x == c)).unwrap_or(0);
                let descending = header_sorter.primary_sort_order() == gtk::SortType::Descending;
                sort_by.set((column, descending));
                sorter.changed(gtk::SorterChange::Different);
            });
        }
        view.sort_by_column(Some(&columns[0]), gtk::SortType::Ascending);
        {
            // The empty area below the rows (rows claim their own clicks).
            let click = gtk::GestureClick::new();
            click.set_button(gdk::BUTTON_SECONDARY);
            let on_context = on_context.clone();
            click.connect_released(move |gesture, _, x, y| {
                if let Some(widget) = gesture.widget() {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    on_context(None, &widget, x, y);
                }
            });
            view.add_controller(click);
        }
        add_type_ahead(&view, &selection);
        crate::dnd::install_view(&view, tab_cell.clone());
        align_header_right(view.upcast_ref(), "Size");
        // The header buttons of some views only exist once the view is shown.
        view.connect_map(|view| {
            align_header_right(view.upcast_ref(), "Size");
            let weak = view.downgrade();
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(view) = weak.upgrade() {
                    align_header_right(view.upcast_ref(), "Size");
                }
            });
        });

        let address = gtk::Entry::new();
        address.set_has_frame(false);
        address.set_hexpand(true);
        address.set_width_chars(1);
        address.add_css_class("pane-path");
        address.set_tooltip_text(Some("Address: Ctrl+L to edit, Tab completes folders, Enter opens, Esc cancels"));

        let filter_entry = gtk::SearchEntry::new();
        filter_entry.set_placeholder_text(Some("Filter (Esc to close)"));
        filter_entry.set_visible(false);
        {
            let filter = filter.clone();
            filter_entry.connect_changed(move |entry| {
                *filter_text.borrow_mut() = entry.text().to_lowercase();
                filter.changed(gtk::FilterChange::Different);
            });
        }

        let scrolled = gtk::ScrolledWindow::builder().child(&view).vexpand(true).build();
        let empty_label = gtk::Label::new(None);
        empty_label.add_css_class("dim-label");
        empty_label.add_css_class("empty-state");
        empty_label.set_wrap(true);
        empty_label.set_justify(gtk::Justification::Center);
        empty_label.set_halign(gtk::Align::Center);
        empty_label.set_valign(gtk::Align::Center);
        empty_label.set_margin_start(16);
        empty_label.set_margin_end(16);
        empty_label.set_can_target(false);
        empty_label.set_visible(false);
        let list_area = gtk::Overlay::new();
        list_area.set_child(Some(&scrolled));
        list_area.add_overlay(&empty_label);
        list_area.set_vexpand(true);
        let status = gtk::Label::new(None);
        status.add_css_class("pane-status");
        status.set_xalign(0.0);
        status.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let preview_pic = gtk::Picture::new();
        preview_pic.set_content_fit(gtk::ContentFit::Contain);
        preview_pic.set_can_shrink(true);
        let preview_note = gtk::Label::new(Some("No preview"));
        preview_note.add_css_class("dim-label");
        preview_note.set_can_target(false);
        let preview_box = gtk::Overlay::new();
        preview_box.set_child(Some(&preview_pic));
        preview_box.add_overlay(&preview_note);
        preview_box.set_size_request(-1, 80);
        preview_box.add_css_class("preview-area");
        preview_box.set_visible(false);
        let split = gtk::Paned::new(gtk::Orientation::Vertical);
        split.set_start_child(Some(&list_area));
        split.set_end_child(Some(&preview_box));
        split.set_resize_start_child(true);
        split.set_resize_end_child(true);
        split.set_shrink_start_child(false);
        split.set_shrink_end_child(false);
        split.set_vexpand(true);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&address);
        root.append(&filter_entry);
        root.append(&split);
        root.append(&status);
        view.add_css_class(if state.compact_rows.get() { "compact" } else { "comfortable" });

        let title_text = tab_caption(&core_tools::address::display_address(&start), state.tab_full_path.get(), cfg!(windows));
        let title = gtk::Label::new(Some(&title_text));
        title.set_tooltip_text(Some(&core_tools::address::display_address(&start)));
        title.set_width_chars(8);
        title.set_max_width_chars(40);
        title.set_hexpand(true);
        style_caption(&title, &state);

        let tab = Rc::new(Tab {
            search: RefCell::new(None),
            root,
            title,
            view,
            address,
            list,
            filtered,
            filter,
            filter_entry,
            selection,
            parent_row,
            cwd: RefCell::new(start.clone()),
            virtual_uri: RefCell::new(None),
            history: RefCell::new(core_app::history::History::new(Location::Path(start.clone()))),
            walking: Cell::new(false),
            owner: RefCell::default(),
            history_changed: RefCell::new(None),
            refocus: Cell::new(false),
            left_rows: RefCell::default(),
            pending_row: RefCell::new(None),
            deletion: RefCell::new(None),
            deletion_queued: Cell::new(false),
            state,
            archive_origin: RefCell::new(None),
            completion: RefCell::new(None),
            completing: Cell::new(false),
            status,
            empty_label,
            free_space: Cell::new(None),
            caption: RefCell::new(title_text),
            caption_key: Cell::new((-1, 0, 0, 0)),
            syncing: Cell::new(false),
            out_of_sync: Cell::new(false),
            fs_monitor: RefCell::new(None),
            sync_queued: Cell::new(false),
            sort_by,
            columns: columns.to_vec(),
            thumbs,
            split,
            preview_box,
            preview_pic,
            preview_note,
            preview_gen: Cell::new(0),
            split_placed: Cell::new(false),
        });
        tab.watch_folder();
        {
            // Safety net for what the folder monitor does not report: files that grow while
            // they are written (downloads) and any change it missed.
            let weak = Rc::downgrade(&tab);
            glib::timeout_add_local(Duration::from_secs(2), move || match weak.upgrade() {
                Some(tab) => {
                    tab.sync_listing();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
        }
        {
            // The status line and the empty-folder text follow the list.
            let weak = Rc::downgrade(&tab);
            let update = move || {
                if let Some(tab) = weak.upgrade() {
                    tab.update_status();
                }
            };
            let again = update.clone();
            tab.selection.connect_selection_changed(move |_, _, _| again());
            let weak = Rc::downgrade(&tab);
            tab.selection.connect_selection_changed(move |_, _, _| {
                if let Some(tab) = weak.upgrade() {
                    tab.update_preview();
                }
            });
            let again = update.clone();
            tab.selection.connect_items_changed(move |_, _, _, _| again());
            let again = update.clone();
            tab.list.connect_notify_local(Some("loading"), move |_, _| again());
            tab.list.connect_notify_local(Some("error"), move |_, _| update());
        }
        {
            // The caption is fitted to the width the tab gives it, also when that changes.
            let weak = Rc::downgrade(&tab);
            tab.title.add_tick_callback(move |_, _| match weak.upgrade() {
                Some(tab) => {
                    tab.refit_caption();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
        }
        tab.update_status();
        tab.refresh_free_space();
        tab.address.set_text(&core_tools::address::display_address(&start));
        *tab_cell.borrow_mut() = Rc::downgrade(&tab);
        tab.update_parent_row();

        // The tab says (and shows in green) that its list is filtered.
        let weak = Rc::downgrade(&tab);
        tab.filter_entry.connect_changed(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.update_title();
            }
        });

        // Enter / double click opens a folder, an archive or a file.
        let weak = Rc::downgrade(&tab);
        tab.view.connect_activate(move |_, position| {
            if let Some(tab) = weak.upgrade() {
                tab.activate_row(position);
            }
        });

        // Focus back into the list after a listing was replaced (see `refocus`).
        let weak = Rc::downgrade(&tab);
        tab.list.connect_loading_notify(move |list| {
            if list.is_loading() {
                return;
            }
            if let Some(tab) = weak.upgrade() {
                let refocus = tab.refocus.replace(false);
                if refocus {
                    tab.focus_list_if_in_window();
                }
                let row = tab.pending_row.take();
                // Unless the user has picked a row while the folder was loading.
                if let Some(row) = row.filter(|_| tab.selected_names().is_empty()) {
                    tab.focus_row(&row, true, refocus || tab.list_has_focus());
                }
            }
        });
        // Rows of a deletion disappeared: move the focus before GTK picks some other widget.
        let weak = Rc::downgrade(&tab);
        tab.selection.connect_items_changed(move |_, _, removed, _| {
            let Some(tab) = weak.upgrade() else { return };
            if removed > 0 && tab.deletion.borrow().is_some() && !tab.deletion_queued.replace(true) {
                let weak = weak.clone();
                glib::idle_add_local_full(glib::Priority::HIGH, move || {
                    if let Some(tab) = weak.upgrade() {
                        tab.rows_removed();
                    }
                    glib::ControlFlow::Break
                });
            }
        });

        // A click on a folder name in the address bar (while it is not being edited) opens that
        // folder; a click anywhere else in it starts editing.
        let editing = Rc::new(Cell::new(false));
        let focus = gtk::EventControllerFocus::new();
        {
            let (a, b) = (editing.clone(), editing.clone());
            focus.connect_enter(move |_| a.set(true));
            focus.connect_leave(move |_| b.set(false));
        }
        tab.address.add_controller(focus);
        let weak = Rc::downgrade(&tab);
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let editing = editing.clone();
            click.connect_pressed(move |gesture, _, x, y| {
                if editing.get() {
                    return;
                }
                let Some(tab) = weak.upgrade() else { return };
                if let Some(target) = tab.address_segment_at(x, y) {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    tab.open_text(&target);
                }
            });
        }
        tab.address.add_controller(click);
        let weak = Rc::downgrade(&tab);
        let motion = gtk::EventControllerMotion::new();
        {
            let editing = editing.clone();
            motion.connect_motion(move |_, x, y| {
                if let Some(tab) = weak.upgrade() {
                    // The cursor of the text inside the entry decides what is shown, so it is
                    // set there (not on the entry itself).
                    let name = tab.address_cursor_name(editing.get(), x, y);
                    match tab.address.delegate().and_downcast::<gtk::Text>() {
                        Some(text) => text.set_cursor_from_name(Some(name)),
                        None => tab.address.set_cursor_from_name(Some(name)),
                    }
                }
            });
            let weak = Rc::downgrade(&tab);
            motion.connect_leave(move |_| {
                if let Some(text) = weak.upgrade().and_then(|t| t.address.delegate()).and_downcast::<gtk::Text>() {
                    text.set_cursor_from_name(Some("text"));
                }
            });
        }
        tab.address.add_controller(motion);

        // Quick filter: Enter or Esc hands the focus back to the list.
        let weak = Rc::downgrade(&tab);
        tab.filter_entry.connect_activate(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.view.grab_focus();
            }
        });
        let weak = Rc::downgrade(&tab);
        tab.filter_entry.connect_stop_search(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.close_filter();
            }
        });

        // Address bar: Enter opens, Esc cancels.
        let weak = Rc::downgrade(&tab);
        tab.address.connect_activate(move |_| {
            if let Some(tab) = weak.upgrade() {
                tab.open_address();
            }
        });
        let weak = Rc::downgrade(&tab);
        let escape = gtk::EventControllerKey::new();
        escape.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(tab) = weak.upgrade() {
                tab.cancel_address();
            }
            glib::Propagation::Stop
        });
        tab.address.add_controller(escape);

        // Tab / Shift+Tab complete folder names while the address bar has the
        // focus (capture phase, before GTK moves the focus). Any edit by the
        // user ends the current cycle.
        let weak = Rc::downgrade(&tab);
        let complete_keys = gtk::EventControllerKey::new();
        complete_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        complete_keys.connect_key_pressed(move |_, key, _, state| {
            let command = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
            let is_tab = matches!(key, gdk::Key::Tab | gdk::Key::ISO_Left_Tab);
            if !is_tab || state.intersects(command) {
                return glib::Propagation::Proceed;
            }
            let backwards = key == gdk::Key::ISO_Left_Tab || state.contains(gdk::ModifierType::SHIFT_MASK);
            if let Some(tab) = weak.upgrade() {
                tab.complete_address(backwards);
            }
            glib::Propagation::Stop
        });
        tab.address.add_controller(complete_keys);
        let weak = Rc::downgrade(&tab);
        tab.address.connect_changed(move |_| {
            if let Some(tab) = weak.upgrade() {
                if !tab.completing.get() {
                    tab.completion.borrow_mut().take();
                }
            }
        });

        tab
    }

    pub fn thumbs(&self) -> bool {
        self.thumbs.get()
    }

    pub fn preview(&self) -> bool {
        self.preview_box.is_visible()
    }

    /// Thumbnails of photos in the list (this tab only).
    pub fn set_thumbs(self: &Rc<Self>, on: bool) {
        if self.thumbs.get() == on {
            return;
        }
        self.thumbs.set(on);
        if on {
            self.view.add_css_class("thumbs");
        } else {
            self.view.remove_css_class("thumbs");
        }
        // Rebuild the rows (they pick the icon size when they are bound), keeping selection and position.
        let had_focus = self.list_has_focus();
        let selected = self.selected_names();
        let scroll = self.view.vadjustment().map_or(0.0, |a| a.value());
        // Detaching and re-attaching the model makes the view create and bind every row again
        // (emitting items_changed does not rebind rows).
        self.view.set_model(None::<&gtk::SelectionModel>);
        self.view.set_model(Some(&self.selection));
        self.select_names(&selected);
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(tab) = weak.upgrade() {
                if let Some(adjustment) = tab.view.vadjustment() {
                    adjustment.set_value(scroll);
                }
                if had_focus {
                    tab.view.grab_focus();
                }
            }
        });
    }

    /// The preview area under the list (this tab only).
    pub fn set_preview(self: &Rc<Self>, on: bool) {
        self.preview_box.set_visible(on);
        if on {
            self.place_split(40);
            self.update_preview();
        }
    }

    /// The first time the preview shows: list 55%, preview 45%. Waits for the first layout.
    fn place_split(self: &Rc<Self>, tries: u32) {
        if self.split_placed.get() {
            return;
        }
        let height = self.split.height();
        if height > 0 {
            self.split.set_position(height * 55 / 100);
            self.split_placed.set(true);
        } else if tries > 0 {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(tab) = weak.upgrade() {
                    tab.place_split(tries - 1);
                }
            });
        }
    }

    /// Shows the first selected photo in the preview area.
    fn update_preview(self: &Rc<Self>) {
        if !self.preview_box.is_visible() {
            return;
        }
        let generation = self.preview_gen.get().wrapping_add(1);
        self.preview_gen.set(generation);
        let target = (0..self.selection.n_items())
            .filter(|&i| self.selection.is_selected(i))
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
            .find_map(|info| image_path(self, &info).map(|p| (p, info_mtime(&info))));
        let Some((path, mtime)) = target else {
            self.preview_pic.set_paintable(None::<&gdk::Paintable>);
            self.preview_note.set_visible(true);
            return;
        };
        let weak = Rc::downgrade(self);
        load_texture(path, PREVIEW_SIZE, mtime, move |texture| {
            let Some(tab) = weak.upgrade() else { return };
            if tab.preview_gen.get() != generation {
                return;
            }
            tab.preview_note.set_visible(texture.is_none());
            tab.preview_pic.set_paintable(texture.as_ref());
        });
    }

    /// Selects only the file `name` (for tests).
    pub fn select_for_test(&self, name: &str) {
        self.selection.unselect_all();
        self.select_names(&HashSet::from([name.to_owned()]));
    }

    /// True once the preview area shows a picture (for tests).
    pub fn preview_shows_picture(&self) -> bool {
        self.preview_pic.paintable().is_some()
    }

    /// The sort order as stored in the session: "name", "size" or "modified", plus ":desc".
    pub fn sort_key(&self) -> String {
        let (column, descending) = self.sort_by.get();
        core_app::listing::sort_key(column, descending)
    }

    /// Applies a sort order written by `sort_key`; anything unknown leaves it unchanged.
    pub fn set_sort_key(&self, key: &str) {
        let Some((column, descending)) = core_app::listing::parse_sort_key(key) else { return };
        let order = if descending { gtk::SortType::Descending } else { gtk::SortType::Ascending };
        self.view.sort_by_column(Some(&self.columns[column]), order);
    }

    /// Name of the item in row `position` (for tests).
    pub fn selection_item_name(&self, position: u32) -> Option<String> {
        self.selection.item(position).and_downcast::<gio::FileInfo>().map(|i| i.name().to_string_lossy().into_owned())
    }

    /// The folder of the address bar's text that a click at (x, y) would open: the part of the path
    /// up to the name under the pointer. `None` outside the text.
    fn address_segment_at(&self, x: f64, y: f64) -> Option<String> {
        // Which character is under the pointer? The text widget knows where each cursor position
        // is, with its scrolling taken into account.
        let text = self.address.delegate()?.downcast::<gtk::Text>().ok()?;
        let origin = text.compute_bounds(&self.address)?;
        let tx = x - f64::from(origin.x());
        let _ = y;
        let content = text.text();
        let chars: Vec<(usize, char)> = content.char_indices().collect();
        let cursor_x = |i: usize| f64::from(text.compute_cursor_extents(i).0.x());
        if chars.is_empty() || tx < cursor_x(0) || tx >= cursor_x(chars.len()) {
            return None;
        }
        let at = (0..chars.len()).rev().find(|&i| cursor_x(i) <= tx)?;
        core_tools::address::path_prefix_at(content.as_str(), chars[at].0)
    }

    /// The mouse cursor over the address bar at (x, y): the hand over a folder name while the bar is
    /// not being edited, the text cursor everywhere else.
    pub fn address_cursor_name(&self, editing: bool, x: f64, y: f64) -> &'static str {
        if !editing && self.address_segment_at(x, y).is_some() {
            "pointer"
        } else {
            "text"
        }
    }

    /// Opens row `position`: a folder, an archive, a file, or a share of the listed server.
    pub fn activate_row(self: &Rc<Self>, position: u32) {
        let info = self.selection.item(position).and_downcast::<gio::FileInfo>();
        let Some(info) = info else { return };
        if is_parent_row(&info) {
            return self.go_parent();
        }
        let server = self.virtual_uri.borrow().clone();
        if let (Some(server), Some(window)) = (server, self.window()) {
            // A share of the server: mount it and show it like a folder.
            let share = core_tools::address::smb_share_uri(&server, &info.name().to_string_lossy());
            crate::places_ui::connect_to(&window, self.clone(), &share);
            return;
        }
        let path = self.cwd.borrow().join(info.name());
        self.activate_path(&path, info.file_type() == gio::FileType::Directory);
    }

    /// Right-click menu: for the row `position` (which is selected first, unless it already is
    /// part of the selection) or, with `None`, for the empty area.
    pub fn row_menu(self: &Rc<Self>, position: Option<u32>, anchor: &gtk::Widget, x: f64, y: f64) {
        if self.is_virtual() {
            return;
        }
        let on_parent_row = position.and_then(|p| self.selection.item(p)).and_downcast::<gio::FileInfo>().is_some_and(|i| is_parent_row(&i));
        if let (Some(position), false) = (position, on_parent_row) {
            if !self.selection.is_selected(position) {
                self.selection.unselect_all();
                self.selection.select_item(position, true);
            }
        }
        self.view.grab_focus();
        let single = self.selected_paths().len() == 1;
        let has_selection = position.is_some();
        let archives = self.selected_paths().iter().any(|p| core_tools::archive::is_archive(p));
        // (label, action name or None for "Open"/"Select all", enabled)
        let entries: Vec<Option<(&str, &str, bool)>> = if on_parent_row {
            vec![Some(("Open", "open", true))]
        } else if has_selection {
            vec![
                Some(("Open", "open", true)),
                Some(("Open with...", "open-with", single)),
                Some(("Edit in text editor (F4)", "edit", single)),
                None,
                Some(("Cut", "clip-cut", true)),
                Some(("Copy", "clip-copy", true)),
                Some(("Paste", "paste", true)),
                None,
                Some(("Rename", "rename", single)),
                Some(("New folder", "make-dir", true)),
                Some(("Copy path", "copy-path", true)),
                Some(("Copy parent path", "copy-parent-path", true)),
                None,
                Some(("Move to trash", "delete", true)),
                Some(("Delete permanently...", "delete-permanent", true)),
            ]
        } else {
            vec![Some(("Paste", "paste", true)), Some(("New folder", "make-dir", true)), Some(("Select all", "select-all", true))]
        };
        let mut entries = entries;
        if archives && !on_parent_row {
            // After "Open with...", "Edit": extract into this pane or into the other one.
            let at = entries.iter().position(|e| matches!(e, Some(("Cut", _, _)))).unwrap_or(entries.len());
            entries.splice(at..at, [Some(("Extract here", "extract-here", true)), Some(("Extract to the other pane", "extract", true)), None]);
        }
        let popover = gtk::Popover::new();
        popover.set_parent(&self.root);
        popover.set_has_arrow(false);
        let at = anchor.compute_point(&self.root, &gtk::graphene::Point::new(x as f32, y as f32));
        let at = at.map_or((x as i32, y as i32), |p| (p.x() as i32, p.y() as i32));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(at.0, at.1, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for entry in entries {
            let Some((title, action, enabled)) = entry else {
                menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                continue;
            };
            let item = gtk::Button::with_label(title);
            item.add_css_class("flat");
            item.set_sensitive(enabled);
            if let Some(label) = item.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            let (weak, popover) = (Rc::downgrade(self), popover.clone());
            item.connect_clicked(move |_| {
                popover.popdown();
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    let Some(tab) = weak.upgrade() else { return };
                    match action {
                        "open" => {
                            if let Some(position) = position {
                                tab.activate_row(position);
                            }
                        }
                        "select-all" => tab.select_all(),
                        name => {
                            if let Some(window) = tab.window() {
                                gio::prelude::ActionGroupExt::activate_action(&window, name, None);
                            }
                        }
                    }
                });
            });
            menu.append(&item);
        }
        // A menu that fits neither above nor below the pointer would be pushed over the pointer,
        // and the popover then closes at once (the file menu of a row in the middle of a window).
        // So it is put on the roomier side and scrolls if even that is too small.
        let natural = menu.measure(gtk::Orientation::Vertical, -1).1;
        let window_height = self.root.root().map_or(0, |r| r.height());
        let pointer_y = self.root.root().and_then(|r| anchor.compute_point(&r, &gtk::graphene::Point::new(x as f32, y as f32))).map_or(0.0, |p| p.y() as f64);
        let (below, above) = (window_height as f64 - pointer_y - 12.0, pointer_y - 12.0);
        let (position, room) = if natural as f64 <= below || below >= above { (gtk::PositionType::Bottom, below) } else { (gtk::PositionType::Top, above) };
        popover.set_position(position);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height((room as i32).max(120));
        scroller.set_child(Some(&menu));
        popover.set_child(Some(&scroller));
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    /// Ctrl+L: put the cursor into the address bar with the path selected.
    pub fn focus_address(&self) {
        self.address.grab_focus();
        self.address.select_region(0, -1);
    }

    fn set_address_text(&self, text: &str) {
        self.completing.set(true);
        self.address.set_text(text);
        self.address.set_position(-1);
        self.completing.set(false);
    }

    /// Tab in the address bar. One match: complete it and add `/`. Several:
    /// first extend to the common prefix, then each further Tab shows the next
    /// match (Shift+Tab the previous one). Typing anything starts over.
    pub fn complete_address(&self, backwards: bool) {
        let text = self.address.text().to_string();
        let mut cycle = self.completion.borrow_mut();
        if cycle.is_none() {
            let home = core_config::home_dir();
            let found = core_tools::address::complete_folders(
                &text,
                &self.cwd.borrow(),
                home.as_deref(),
                self.state.show_hidden.get(),
            );
            let Some(found) = found else {
                #[allow(deprecated)]
                self.address.error_bell();
                return;
            };
            if let [only] = found.candidates.as_slice() {
                self.set_address_text(&format!("{}{}/", found.base, only));
                return;
            }
            let typed = text.chars().count() - found.base.chars().count();
            let extends = found.common.chars().count() > typed;
            let extended = format!("{}{}", found.base, found.common);
            *cycle = Some(CompletionCycle { base: found.base, candidates: found.candidates, index: None });
            if extends {
                self.set_address_text(&extended);
                return;
            }
        }
        let Some(state) = cycle.as_mut() else { return };
        let count = state.candidates.len();
        let next = match (state.index, backwards) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(i), false) => (i + 1) % count,
            (Some(i), true) => (i + count - 1) % count,
        };
        state.index = Some(next);
        let shown = format!("{}{}/", state.base, state.candidates[next]);
        drop(cycle);
        self.set_address_text(&shown);
    }

    /// Shows the tab's folder again if the address bar holds text that was
    /// typed but never opened. Used when the focus moves away: the bar must
    /// always say where the pane really is.
    /// The address of what this tab shows: the server URI while listing shares, otherwise the
    /// folder (a GVfs mount appears as `smb://server/share/...`, not as its FUSE path).
    fn shown_address(&self) -> String {
        match &*self.virtual_uri.borrow() {
            Some(uri) => uri.clone(),
            None => core_tools::address::display_address(&self.cwd.borrow()),
        }
    }

    pub fn revert_address_text(&self) {
        let shown = self.shown_address();
        if self.address.text().as_str() != shown {
            self.set_address_text(&shown);
        }
        self.completion.borrow_mut().take();
    }

    /// Forgets what was typed and gives the focus back to the list.
    pub fn cancel_address(&self) {
        self.address.set_text(&self.shown_address());
        self.address.set_position(-1);
        self.view.grab_focus();
    }

    /// Opens what is typed in the address bar: a folder, a file's folder, or
    /// an sftp://, smb://, ftp:// location. Anything else is reported and
    /// the text stays for correction.
    pub fn open_address(self: &Rc<Self>) {
        let text = self.address.text().to_string();
        if text.trim().is_empty() {
            return self.cancel_address();
        }
        self.open_text(&text);
    }

    /// Opens the folder or server location `text` (typed, or taken from a click on the address bar).
    pub fn open_text(self: &Rc<Self>, text: &str) {
        let Some(window) = self.window() else { return };
        let text = text.to_owned();
        if core_app::dialogs::is_server_address(text.trim()) {
            crate::places_ui::connect_to(&window, self.clone(), &text);
            self.view.grab_focus();
            return;
        }
        let home = core_config::home_dir();
        let target = core_tools::address::resolve_address(&text, &self.cwd.borrow(), home.as_deref());
        match target {
            Some(path) if path.is_dir() => {
                self.navigate(path);
                self.view.grab_focus();
            }
            Some(path) if path.is_file() => {
                if let Some(parent) = path.parent() {
                    self.navigate(parent.to_path_buf());
                    self.view.grab_focus();
                }
            }
            // A favorite or recent folder on a share that is not mounted (any more): mount it.
            Some(path) if crate::places_ui::mount_and_open(&window, self.clone(), &path) => {
                self.view.grab_focus();
            }
            _ => ops_ui::show_error(&window, &format!("No such folder: {}", text.trim())),
        }
    }

    /// Focuses the list, but only while this tab is still part of a window:
    /// deferred focus requests can arrive after the tab was closed.
    pub fn focus_list_if_in_window(&self) {
        if self.view.root().is_some() {
            self.view.grab_focus();
        }
    }

    /// If this tab's folder no longer exists (deleted or moved away, for example
    /// from the other pane), show the nearest folder that still does.
    /// Returns true if the tab moved.
    pub fn repair_if_missing(self: &Rc<Self>) -> bool {
        let cwd = self.cwd.borrow().clone();
        if cwd.is_dir() || self.in_archive_view() {
            return false;
        }
        let nearest = cwd.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf);
        match nearest {
            Some(path) => {
                self.navigate(path);
                true
            }
            None => false,
        }
    }

    /// One-line description of the widget state, for diagnostics.
    pub fn debug_state(&self) -> String {
        format!(
            "[filter_visible={} filter_text={:?} address={:?} addr_focus={} list_focus={} selected={} archive_view={} cycle={}]",
            self.filter_entry.is_visible(),
            self.filter_entry.text().as_str(),
            self.address.text().as_str(),
            self.address.has_focus() || self.address.focus_child().is_some(),
            self.view.has_focus() || self.view.focus_child().is_some(),
            self.selected_paths().len(),
            self.in_archive_view(),
            self.completion.borrow().is_some(),
        )
    }

    /// Marks the path bar of the pane that has the keyboard focus.
    pub fn set_active(&self, active: bool) {
        if active {
            self.address.add_css_class("pane-active");
        } else {
            self.address.remove_css_class("pane-active");
        }
    }

    pub fn window(&self) -> Option<gtk::ApplicationWindow> {
        self.view.root().and_then(|root| root.downcast::<gtk::ApplicationWindow>().ok())
    }

    fn activate_path(self: &Rc<Self>, path: &Path, is_dir: bool) {
        if is_dir {
            self.navigate(path.to_path_buf());
        } else if let Some(window) = self.window() {
            if core_tools::archive::is_archive(path) {
                tools_ui::browse_archive(&window, &self.state, self.clone(), path.to_path_buf());
            } else {
                open_with_default(&window, path, false);
            }
        }
    }

    /// True if the keyboard focus is in this tab's list.
    fn list_has_focus(&self) -> bool {
        let Some(window) = self.window() else { return false };
        gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|f| f == *self.view.upcast_ref::<gtk::Widget>() || f.is_ancestor(&self.view))
    }

    /// All names shown, in display order, without the ".." row.
    fn shown_names(&self) -> Vec<String> {
        (0..self.selection.n_items())
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
            .filter(|info| !is_parent_row(info))
            .map(|info| info.name().to_string_lossy().into_owned())
            .collect()
    }

    /// True if nothing has the keyboard focus, or only a widget that is no longer in the window
    /// (for a moment GTK still names the removed row).
    fn focus_is_lost(&self) -> bool {
        self.window().is_some_and(|w| gtk::prelude::GtkWindowExt::focus(&w).is_none_or(|f| !f.is_ancestor(&w)))
    }

    /// Name of the row that has the keyboard focus (also "..").
    fn focused_row_widget_name(&self) -> Option<String> {
        let focus = self.window().and_then(|w| gtk::prelude::GtkWindowExt::focus(&w)).filter(|f| f.is_ancestor(&self.view));
        // Not the inner list itself (it holds all rows).
        focus.filter(|f| f.type_().name() != "GtkColumnListView").and_then(|f| row_name_below(&f))
    }

    /// Name of the row with the keyboard focus; without one, of the only selected row.
    pub fn focused_row(&self) -> Option<String> {
        if let Some(name) = self.focused_row_widget_name() {
            return Some(name).filter(|n| n != PARENT_ROW);
        }
        let selected = self.selected_names();
        if selected.len() == 1 { selected.into_iter().next() } else { None }
    }

    /// Shows the row `name`, optionally selecting only it and giving it the keyboard focus.
    pub fn focus_row(self: &Rc<Self>, name: &str, select: bool, grab: bool) {
        let position = (0..self.selection.n_items()).find(|&i| {
            self.selection.item(i).and_downcast::<gio::FileInfo>().is_some_and(|info| info.name().to_string_lossy() == name)
        });
        let Some(position) = position else { return };
        if select {
            self.selection.select_item(position, true);
        }
        let grab = grab && self.view.root().is_some() && self.view.is_mapped();
        let flags = if grab { gtk::ListScrollFlags::FOCUS } else { gtk::ListScrollFlags::NONE };
        self.view.scroll_to(position, None, flags, None);
        if grab && self.focused_row_widget_name().as_deref() != Some(name) {
            if let Some(window) = self.window().filter(|_| self.focus_is_lost()) {
                // Hold the focus in the list: GTK would soon give it to some button.
                gtk::prelude::GtkWindowExt::set_focus(&window, Some(&self.view));
            }
            self.retry_focus(name.to_owned(), 25);
        }
    }

    /// A row outside the visible part has no widget to focus until the list has scrolled to it:
    /// tries again for a moment, unless the user has moved on.
    fn retry_focus(self: &Rc<Self>, name: String, tries: u32) {
        let weak = Rc::downgrade(self);
        let (place, selected, before) = (self.place(), self.selected_names(), self.focused_row_widget_name());
        glib::timeout_add_local_once(Duration::from_millis(20), move || {
            let Some(tab) = weak.upgrade() else { return };
            let now = tab.focused_row_widget_name();
            let elsewhere = !tab.list_has_focus() && !tab.focus_is_lost();
            if now.as_deref() == Some(name.as_str()) || elsewhere || now != before || tab.place() != place || tab.selected_names() != selected {
                return;
            }
            let position = (0..tab.selection.n_items()).find(|&i| tab.selection_item_name(i).as_deref() == Some(name.as_str()));
            let Some(position) = position else { return };
            tab.view.scroll_to(position, None, gtk::ListScrollFlags::FOCUS, None);
            if tries > 0 && tab.focused_row_widget_name().as_deref() != Some(name.as_str()) {
                tab.retry_focus(name, tries - 1);
            }
        });
    }

    /// The place shown now.
    fn place(&self) -> Location {
        match &*self.virtual_uri.borrow() {
            Some(uri) => Location::Server(uri.clone()),
            None => Location::Path(self.cwd.borrow().clone()),
        }
    }

    /// Before another place is shown: remembers the focused row of this one.
    fn leave_place(&self) {
        self.pending_row.take();
        self.deletion.take();
        if self.in_search() {
            return;
        }
        if let Some(name) = self.focused_row() {
            let mut rows = self.left_rows.borrow_mut();
            if rows.len() >= 2 * core_app::history::HISTORY_KEPT {
                rows.clear();
            }
            rows.insert(self.place(), name);
        }
    }

    /// Call when the selected items are about to be deleted; the result is to be called when that
    /// job is over. The focus then goes to the row before them (see `focus_after_delete`).
    pub fn begin_deletion(self: &Rc<Self>) -> impl FnOnce() + 'static {
        let mut deleted = self.selected_names();
        if let Some(earlier) = self.deletion.take() {
            // Still waiting for an earlier deletion: its rows are no place for the focus either.
            deleted.extend(earlier.deleted.iter().cloned());
        }
        let deletion = Rc::new(Deletion { rows: self.shown_names(), deleted, finished: Cell::new(false) });
        *self.deletion.borrow_mut() = Some(deletion.clone());
        let weak = Rc::downgrade(self);
        move || {
            deletion.finished.set(true);
            let Some(tab) = weak.upgrade() else { return };
            let current = move |tab: &Tab| tab.deletion.borrow().as_ref().is_some_and(|d| Rc::ptr_eq(d, &deletion));
            if !current(&tab) {
                return;
            }
            tab.follow_deletion(false);
            // Folders without change reports (network) are compared with the disk every 2 seconds.
            glib::timeout_add_local_once(Duration::from_secs(6), move || {
                if let Some(tab) = weak.upgrade().filter(|t| current(t)) {
                    tab.follow_deletion(true);
                }
            });
        }
    }

    /// Rows disappeared while a deletion is followed. Looking at all rows for each of thousands
    /// would be slow, so that happens only when the focus was lost, or once in a while at the end.
    fn rows_removed(self: &Rc<Self>) {
        let finished = self.deletion.borrow().as_ref().is_some_and(|d| d.finished.get());
        if finished && !self.focus_is_lost() {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(50), move || {
                if let Some(tab) = weak.upgrade() {
                    tab.deletion_queued.set(false);
                    tab.follow_deletion(false);
                }
            });
            return;
        }
        self.deletion_queued.set(false);
        if self.focus_is_lost() {
            self.follow_deletion(false);
        }
    }

    /// Moves the focus away from rows that a deletion removed. Ends when the job is over and all
    /// its rows are gone, or with `last` (some could not be deleted).
    fn follow_deletion(self: &Rc<Self>, last: bool) {
        let Some(deletion) = self.deletion.borrow().clone() else { return };
        let selected = self.selected_names();
        if selected.iter().any(|n| !deletion.deleted.contains(n)) {
            self.deletion.take(); // the user has picked another row
            return;
        }
        let present: HashSet<String> = self.shown_names().into_iter().collect();
        let done = last || (deletion.finished.get() && deletion.deleted.is_disjoint(&present));
        if done {
            self.deletion.take();
        }
        if let Some(row) = core_app::listing::focus_after_delete(&deletion.rows, &deletion.deleted, &present) {
            // Not if the user went to another pane or a text field meanwhile.
            let free = self.focus_is_lost();
            self.focus_row(row, done && selected.is_empty(), free || self.list_has_focus());
        }
    }

    /// Remembers that the focus has to return to the list when the new listing is there.
    fn keep_focus_for_new_listing(self: &Rc<Self>, had_focus: bool) {
        if !had_focus {
            return;
        }
        self.refocus.set(true);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(tab) = weak.upgrade() {
                tab.refocus.set(false);
            }
        });
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(tab) = weak.upgrade() {
                tab.focus_list_if_in_window();
            }
        });
    }

    /// Compares the list with the folder on disk. The folder monitor of GTK reports a changed
    /// file only once its writer has closed it, so the size of a download in progress stays old;
    /// this updates sizes and times in place and reloads the folder if names differ (twice in
    /// a row, so a change the monitor is still handling does not count).
    fn sync_listing(self: &Rc<Self>) {
        if self.syncing.get() || self.in_search() || self.is_virtual() || self.list.is_loading() || self.list.error().is_some() || !self.root.is_mapped() {
            return;
        }
        self.syncing.set(true);
        let dir = self.cwd.borrow().clone();
        let weak = Rc::downgrade(self);
        let job = gio::spawn_blocking({
            let dir = dir.clone();
            move || disk_listing(&dir)
        });
        glib::spawn_future_local(async move {
            let disk = job.await.ok().flatten();
            let Some(tab) = weak.upgrade() else { return };
            tab.syncing.set(false);
            if let Some(disk) = disk {
                if *tab.cwd.borrow() == dir && !tab.is_virtual() && !tab.list.is_loading() {
                    tab.apply_disk_listing(disk);
                }
            }
        });
    }

    /// Compares with the disk soon, once for any number of calls.
    fn queue_sync(self: &Rc<Self>, delay: Duration) {
        if self.sync_queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(delay, move || {
            if let Some(tab) = weak.upgrade() {
                tab.sync_queued.set(false);
                tab.sync_listing();
            }
        });
    }

    /// Watches the shown folder ourselves. GTK's list takes renames as nothing (a copy is
    /// written under a temporary name and renamed), so any change here triggers the comparison
    /// with the disk, which updates the rows.
    fn watch_folder(self: &Rc<Self>) {
        *self.fs_monitor.borrow_mut() = None;
        if self.is_virtual() {
            return;
        }
        let file = gio::File::for_path(core_tools::address::listing_path(&self.cwd.borrow()));
        let Ok(monitor) = file.monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) else { return };
        let weak = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(tab) = weak.upgrade() {
                tab.queue_sync(Duration::from_millis(250));
            }
        });
        *self.fs_monitor.borrow_mut() = Some(monitor);
    }

    fn apply_disk_listing(self: &Rc<Self>, disk: HashMap<String, (bool, i64, i64)>) {
        let model = self.list.upcast_ref::<gio::ListModel>();
        let mut shown = Vec::new();
        for pos in 0..model.n_items() {
            let Some(info) = model.item(pos).and_downcast::<gio::FileInfo>() else { continue };
            let name = info.name().to_string_lossy().into_owned();
            let is_dir = info.file_type() == gio::FileType::Directory;
            let key = if is_dir { (true, 0, 0) } else { (false, info.size(), info.modification_date_time().map_or(0, |t| t.to_unix())) };
            shown.push((pos as usize, name, key));
        }
        let core_app::listing::Diff { same_names, stale } = diff_listing(&shown, &disk);
        if !same_names {
            if self.out_of_sync.replace(true) {
                self.out_of_sync.set(false);
                self.reload_listing();
            } else {
                self.queue_sync(Duration::from_millis(400));
            }
            return;
        }
        self.out_of_sync.set(false);
        if stale.is_empty() {
            return;
        }
        let selected = self.selected_names();
        for (pos, (_, size, modified)) in stale {
            let pos = pos as u32;
            if let Some(info) = model.item(pos).and_downcast::<gio::FileInfo>() {
                info.set_size(size);
                if let Ok(time) = glib::DateTime::from_unix_utc(modified) {
                    info.set_modification_date_time(&time);
                }
            }
            model.items_changed(pos, 1, 1);
        }
        self.select_names(&selected);
    }

    /// The model the view shows (for tests).
    pub fn view_model(&self) -> gtk::MultiSelection {
        self.selection.clone()
    }

    /// Names of the selected rows, to select them again after the list was rebuilt.
    fn selected_names(&self) -> HashSet<String> {
        (0..self.selection.n_items())
            .filter(|&i| self.selection.is_selected(i))
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
            .filter(|info| !is_parent_row(info))
            .map(|info| info.name().to_string_lossy().into_owned())
            .collect()
    }

    fn select_names(&self, names: &HashSet<String>) {
        if names.is_empty() {
            return;
        }
        for i in 0..self.selection.n_items() {
            let Some(info) = self.selection.item(i).and_downcast::<gio::FileInfo>() else { continue };
            if !is_parent_row(&info) && names.contains(info.name().to_string_lossy().as_ref()) {
                self.selection.select_item(i, false);
            }
        }
    }

    /// Lists the folder again and selects what was selected before. Until the new listing is
    /// complete the view shows a copy of the old rows, then it switches over in one step (an
    /// empty list in between would make the pane blink).
    fn reload_listing(self: &Rc<Self>) {
        if self.in_search() {
            return; // the hits are not a folder; a new search is started from the search bar
        }
        let had_focus = self.list_has_focus();
        let focused = self.focused_row().filter(|_| had_focus);
        let selected = self.selected_names();
        let scroll = self.view.vadjustment().map_or(0.0, |a| a.value());
        let snapshot = gio::ListStore::new::<gio::FileInfo>();
        {
            let model = self.list.upcast_ref::<gio::ListModel>();
            let rows: Vec<glib::Object> = (0..model.n_items()).filter_map(|i| model.item(i)).collect();
            snapshot.splice(0, 0, &rows);
        }
        self.filtered.set_model(Some(&snapshot));
        self.select_names(&selected);
        if let Some(row) = &focused {
            self.focus_row(row, false, true);
        }
        if let Some(adjustment) = self.view.vadjustment() {
            adjustment.set_value(scroll);
        }
        let file = gio::File::for_path(core_tools::address::listing_path(&self.cwd.borrow()));
        self.list.set_file(None::<&gio::File>);
        self.list.set_file(Some(&file));
        self.keep_focus_for_new_listing(had_focus);
        let weak = Rc::downgrade(self);
        let id: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
        let id2 = id.clone();
        *id.borrow_mut() = Some(self.list.connect_loading_notify(move |list| {
            if list.is_loading() {
                return;
            }
            if let Some(tab) = weak.upgrade() {
                // Back to the live listing, in one step.
                let focused = tab.focused_row().filter(|_| tab.list_has_focus());
                tab.filtered.set_model(Some(&tab.list));
                tab.select_names(&selected);
                if let Some(row) = &focused {
                    tab.focus_row(row, false, true);
                }
                // The rows exist after the next layout pass.
                let weak = Rc::downgrade(&tab);
                glib::idle_add_local_once(move || {
                    if let Some(adjustment) = weak.upgrade().and_then(|t| t.view.vadjustment()) {
                        adjustment.set_value(scroll);
                    }
                });
            }
            if let Some(id) = id2.borrow_mut().take() {
                list.disconnect(id);
            }
        }));
    }

    /// Shows the ".." row (one level up) unless this is a share list or the root folder.
    fn update_parent_row(&self) {
        let wanted = !self.is_virtual() && self.cwd.borrow().parent().is_some();
        let present = self.parent_row.n_items() > 0;
        if wanted && !present {
            let info = gio::FileInfo::new();
            info.set_name(PARENT_ROW);
            info.set_display_name(PARENT_ROW);
            info.set_file_type(gio::FileType::Directory);
            self.parent_row.append(&info);
        } else if !wanted && present {
            self.parent_row.remove_all();
        }
    }

    // ---- search tab -----------------------------------------------------------------------------

    pub fn in_search(&self) -> bool {
        self.search.borrow().is_some()
    }

    /// Turns this tab into a search tab for the folder it shows: the list shows the hits, the search bar
    /// sits above it. The hits are named by their path below the folder, so the file operations work on
    /// them like on rows of a folder.
    pub fn begin_search(self: &Rc<Self>) {
        if self.in_search() || self.is_virtual() {
            return;
        }
        let store = gio::ListStore::new::<gio::FileInfo>();
        let bar = crate::search_ui::SearchBar::new(self, self.cwd.borrow().clone());
        self.root.insert_child_after(&bar.widget, Some(&self.address));
        self.filtered.set_model(Some(&store));
        *self.search.borrow_mut() = Some(Rc::new(SearchTab { bar: bar.clone(), store, run: Cell::new(SearchRun::Idle) }));
        self.update_title();
        self.update_status();
        bar.focus();
    }

    /// Back to showing the folder (the search is dropped).
    pub fn leave_search(self: &Rc<Self>) {
        let Some(search) = self.search.borrow_mut().take() else { return };
        search.bar.shutdown();
        self.root.remove(&search.bar.widget);
        self.filtered.set_model(Some(&self.list));
        self.update_title();
        self.update_status();
    }

    pub fn search_bar(&self) -> Option<Rc<crate::search_ui::SearchBar>> {
        self.search.borrow().as_ref().map(|s| s.bar.clone())
    }

    /// The names of the hits, relative to the search folder (for tests).
    pub fn search_hit_names(&self) -> Vec<String> {
        let Some(s) = &*self.search.borrow() else { return Vec::new() };
        (0..s.store.n_items()).filter_map(|i| s.store.item(i).and_downcast::<gio::FileInfo>()).map(|i| i.name().to_string_lossy().into_owned()).collect()
    }

    pub fn search_run(&self) -> Option<SearchRun> {
        self.search.borrow().as_ref().map(|s| s.run.get())
    }

    pub fn focus_search(&self) {
        if let Some(s) = &*self.search.borrow() {
            s.bar.focus();
        }
    }

    /// Empties the hit list (a new search starts).
    pub fn search_reset(&self) {
        if let Some(s) = &*self.search.borrow() {
            s.store.remove_all();
        }
        self.update_status();
    }

    pub fn search_set_run(&self, run: SearchRun) {
        if let Some(s) = &*self.search.borrow() {
            s.run.set(run);
        }
        self.update_status();
    }

    /// Adds hits to the list; each is shown with its path below the search folder.
    pub fn search_push(&self, paths: &[PathBuf]) {
        let Some(search) = self.search.borrow().clone() else { return };
        let root = self.cwd.borrow().clone();
        let infos: Vec<glib::Object> = paths
            .iter()
            .filter_map(|p| {
                let info = gio::File::for_path(p).query_info(ATTRIBUTES, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE).ok()?;
                let rel = p.strip_prefix(&root).unwrap_or(p);
                info.set_name(rel);
                info.set_display_name(&rel.to_string_lossy());
                Some(info.upcast())
            })
            .collect();
        search.store.splice(search.store.n_items(), 0, &infos);
        self.update_status();
    }

    pub fn is_virtual(&self) -> bool {
        self.virtual_uri.borrow().is_some()
    }

    /// The address of the shown folder or server, as the address bar shows it.
    fn shown_location(&self) -> String {
        match &*self.virtual_uri.borrow() {
            Some(uri) => uri.clone(),
            None => core_tools::address::display_address(&self.cwd.borrow()),
        }
    }

    /// Sets the tab caption: the folder name, or the whole path (shortened in the middle by the
    /// label) if the setting asks for it. The tooltip always has the full address.
    pub fn update_title(&self) {
        let shown = self.shown_location();
        let caption = tab_caption(&shown, self.state.tab_full_path.get(), cfg!(windows));
        let mark = if self.in_search() {
            Some(("search-tab", "search: "))
        } else if !self.filter_entry.text().is_empty() {
            Some(("filter-tab", "filter: "))
        } else {
            None
        };
        if let Some(label_box) = self.title.parent() {
            for class in ["search-tab", "filter-tab"] {
                label_box.remove_css_class(class);
            }
            if let Some((class, _)) = mark {
                label_box.add_css_class(class);
            }
        }
        *self.caption.borrow_mut() = format!("{}{caption}", mark.map_or("", |(_, prefix)| prefix));
        self.caption_key.set((-1, 0, 0, 0));
        style_caption(&self.title, &self.state);
        self.refit_caption();
        self.title.set_tooltip_text(Some(&shown));
    }

    /// The whole caption before it is shortened to the tab's width (for tests).
    pub fn caption_text(&self) -> String {
        self.caption.borrow().clone()
    }

    /// Breaks the caption into the allowed number of lines for the width the tab gives it, and cuts
    /// a piece out of the whole text if it is still too long (see `caption.rs`). Called when the
    /// text, the settings or the size change.
    pub fn refit_caption(&self) {
        let width = self.title.width();
        let lines = self.state.tab_caption_lines.get().max(1);
        let cut = match (self.state.tab_full_path.get(), self.state.tab_caption_ellipsis.get()) {
            (true, CaptionEllipsis::Start) => core_app::caption::Cut::Start,
            _ => core_app::caption::Cut::Middle,
        };
        let key = (width, self.title.state_flags().bits(), lines, cut as u8);
        if key == self.caption_key.get() {
            return;
        }
        self.caption_key.set(key);
        let caption = self.caption.borrow().clone();
        // Not laid out yet: show the plain text, the label cuts it itself.
        if width <= 1 {
            self.title.set_text(&caption);
            return;
        }
        let layout = self.title.create_pango_layout(None);
        let measure = |text: &str| {
            layout.set_text(text);
            layout.pixel_size().0
        };
        let fitted = core_app::caption::fit(&measure, &caption, width - 1, lines as usize, cut);
        if self.title.text() != fitted {
            self.title.set_text(&fitted);
        }
    }

    /// Compact or comfortable rows.
    pub fn set_compact(&self, compact: bool) {
        self.view.remove_css_class(if compact { "comfortable" } else { "compact" });
        self.view.add_css_class(if compact { "compact" } else { "comfortable" });
    }

    /// The status line and the empty-state text (for tests).
    pub fn status_and_empty_text(&self) -> (String, Option<String>) {
        let empty = self.empty_label.is_visible().then(|| self.empty_label.text().to_string());
        (self.status.text().to_string(), empty)
    }

    /// Items, selection and free space under the list, and the text shown over an empty list.
    /// The size the list shows for the file `name` (for tests).
    pub fn list_size_of(&self, name: &str) -> Option<i64> {
        let model = self.list.upcast_ref::<gio::ListModel>();
        (0..model.n_items()).filter_map(|i| model.item(i).and_downcast::<gio::FileInfo>()).find(|i| i.name().to_string_lossy() == name).map(|i| i.size())
    }

    fn update_status(&self) {
        let total = self.selection.n_items();
        let skip = u32::from(self.parent_row.n_items() > 0 && !self.is_virtual());
        let items = total.saturating_sub(skip);
        let (mut selected, mut bytes) = (0u32, 0u64);
        for i in skip..total {
            if self.selection.is_selected(i) {
                selected += 1;
                if let Some(info) = self.selection.item(i).and_downcast::<gio::FileInfo>() {
                    if info.file_type() != gio::FileType::Directory {
                        bytes += info.size().max(0) as u64;
                    }
                }
            }
        }
        let free = self.free_space.get();
        let search = self.search.borrow().clone();
        self.status.set_text(&match &search {
            Some(s) => match s.run.get() {
                SearchRun::Running => format!("{items} found, searching…"),
                SearchRun::Stopped => format!("{items} found (stopped)"),
                SearchRun::Limit => format!("{items} found (limit reached, refine the search)"),
                SearchRun::Idle => "Type to search".to_owned(),
                SearchRun::Done => format!("{items} found"),
            },
            None => status_text(items, selected, bytes, free),
        });
        let loading = !search.is_some() && self.list.is_loading();
        let error = if search.is_some() { None } else { self.list.error() };
        let text = if items == 0 && !loading {
            if let Some(s) = &search {
                Some(match s.run.get() {
                    SearchRun::Running => "Searching…",
                    SearchRun::Idle => "Type what to look for. Names, contents or both; the options sit at the end of the field.",
                    _ => "Nothing found.",
                })
            } else if error.is_some() {
                Some("This folder cannot be read. Check that it still exists and that you may open it.")
            } else if self.filter_entry.is_visible() && !self.filter_entry.text().is_empty() {
                Some("No names match the filter.")
            } else if self.is_virtual() {
                Some("This server shows no shares.")
            } else {
                Some("This folder is empty. Drop files here to copy or move them.")
            }
        } else {
            None
        };
        self.empty_label.set_visible(text.is_some());
        if let Some(text) = text {
            self.empty_label.set_text(text);
        }
    }

    /// Asks (without blocking) how much space is free on the drive of the shown folder.
    fn refresh_free_space(self: &Rc<Self>) {
        if self.is_virtual() {
            self.free_space.set(None);
            return self.update_status();
        }
        let file = gio::File::for_path(core_tools::address::listing_path(&self.cwd.borrow()));
        let weak = Rc::downgrade(self);
        file.query_filesystem_info_async("filesystem::free", glib::Priority::DEFAULT, gio::Cancellable::NONE, move |result| {
            let Some(tab) = weak.upgrade() else { return };
            tab.free_space.set(result.ok().map(|info| info.attribute_uint64("filesystem::free")));
            tab.update_status();
        });
    }

    /// Lists the shares of an SMB server (`smb://server/`) in this pane, like a folder.
    pub fn show_uri(self: &Rc<Self>, uri: String) {
        self.leave_place();
        // Up from the root of a share: the share just left.
        let left = self.cwd.borrow().clone();
        let share = core_tools::address::smb_server_of_share_root(&left).filter(|server| *server == uri && !self.is_virtual());
        let row = share.map(|_| folder_name_of(&core_tools::address::display_address(&left), cfg!(windows)));
        self.leave_search();
        let had_focus = self.list_has_focus();
        self.list.set_monitored(false);
        *self.fs_monitor.borrow_mut() = None;
        self.filtered.set_model(Some(&self.list));
        self.list.set_file(Some(&gio::File::for_uri(&uri)));
        self.address.set_text(&uri);
        self.address.set_position(-1);
        if self.filter_entry.is_visible() {
            self.filter_entry.set_text("");
        }
        *self.virtual_uri.borrow_mut() = Some(uri.clone());
        self.update_title();
        self.free_space.set(None);
        self.update_status();
        self.update_parent_row();
        self.record(Location::Server(uri));
        self.keep_focus_for_new_listing(had_focus);
        *self.pending_row.borrow_mut() = row;
    }

    /// Adds a place to the history (not while Back/Forward is walking through it).
    fn record(&self, place: Location) {
        if self.walking.get() {
            return;
        }
        self.history.borrow_mut().record(place);
        self.notify_history();
    }

    fn notify_history(&self) {
        if let Some(callback) = &*self.history_changed.borrow() {
            callback();
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.history.borrow().can_go_back()
    }

    pub fn can_go_forward(&self) -> bool {
        self.history.borrow().can_go_forward()
    }

    /// Back (-1) or forward (+1) through the folders this tab has shown.
    pub fn go_history(self: &Rc<Self>, step: isize) {
        let place = self.history.borrow_mut().step(step);
        let Some(place) = place else { return };
        self.walking.set(true);
        let row = self.left_rows.borrow().get(&place).cloned();
        match place {
            Location::Path(path) => self.navigate(path),
            Location::Server(uri) => self.show_uri(uri),
        }
        self.walking.set(false);
        if row.is_some() {
            *self.pending_row.borrow_mut() = row;
        }
        self.notify_history();
    }

    pub fn navigate(self: &Rc<Self>, target: PathBuf) {
        self.leave_place();
        // Upwards: the subfolder of `target` that led to the folder just left.
        let row = if self.is_virtual() { None } else { core_app::listing::child_towards(&target, &self.cwd.borrow()) };
        self.leave_search();
        let had_focus = self.list_has_focus();
        *self.virtual_uri.borrow_mut() = None;
        self.list.set_monitored(true);
        self.filtered.set_model(Some(&self.list));
        self.list.set_file(Some(&gio::File::for_path(core_tools::address::listing_path(&target))));
        self.address.set_text(&core_tools::address::display_address(&target));
        self.address.set_position(-1);
        self.keep_focus_for_new_listing(had_focus);
        self.state.record_recent(&target);
        if self.filter_entry.is_visible() {
            self.filter_entry.set_text("");
        }
        *self.cwd.borrow_mut() = target.clone();
        self.watch_folder();
        self.update_title();
        self.update_parent_row();
        self.refresh_free_space();
        self.record(Location::Path(target));
        *self.pending_row.borrow_mut() = row;
    }

    /// The folder to restore this tab to: inside a browsed archive that is
    /// the folder holding the archive, because the extracted copy is temporary.
    pub fn persistent_dir(&self) -> PathBuf {
        let cwd = self.cwd.borrow().clone();
        match &*self.archive_origin.borrow() {
            Some((root, back)) if cwd.starts_with(root) => back.clone(),
            _ => cwd,
        }
    }

    /// True while this tab shows the temporary, read-only copy of an archive.
    /// Changes made there would only touch that copy and be lost.
    pub fn in_archive_view(&self) -> bool {
        let cwd = self.cwd.borrow();
        self.archive_origin.borrow().as_ref().is_some_and(|(root, _)| cwd.starts_with(root))
    }

    /// Shows an extracted archive; Backspace at its root returns to `back`.
    pub fn enter_archive(self: &Rc<Self>, extracted: PathBuf, back: PathBuf) {
        *self.archive_origin.borrow_mut() = Some((extracted.clone(), back));
        self.navigate(extracted);
    }

    pub fn go_parent(self: &Rc<Self>) {
        if self.is_virtual() {
            return;
        }
        let cwd = self.cwd.borrow().clone();
        // The root of a share goes up to the list of the server's shares.
        if let Some(server) = core_tools::address::smb_server_of_share_root(&cwd) {
            return self.show_uri(server);
        }
        let origin = self.archive_origin.borrow().clone();
        if let Some((root, back)) = origin {
            if cwd == root {
                *self.archive_origin.borrow_mut() = None;
                // The archive file that was opened there.
                let row = self.left_rows.borrow().get(&Location::Path(back.clone())).cloned();
                self.navigate(back);
                *self.pending_row.borrow_mut() = row;
                return;
            }
        }
        if let Some(parent) = cwd.parent() {
            self.navigate(parent.to_path_buf());
        }
    }

    /// Full paths of the selected rows, in display order.
    /// The files a drag that starts on row `position` carries: the selection, or just that row
    /// (which then becomes the selection) if it was not selected. Empty for the ".." row and in a
    /// pane that lists server shares.
    pub fn drag_paths(&self, position: u32) -> Vec<PathBuf> {
        let Some(info) = self.selection.item(position).and_downcast::<gio::FileInfo>() else { return Vec::new() };
        if is_parent_row(&info) || self.is_virtual() {
            return Vec::new();
        }
        if !self.selection.is_selected(position) {
            self.selection.unselect_all();
            self.selection.select_item(position, true);
        }
        self.selected_paths()
    }

    /// The folder files dropped on row `position` (None: the empty area) go into: a folder row
    /// itself, the parent folder for "..", else the folder shown. `None` in a pane that lists shares.
    pub fn drop_destination(&self, position: Option<u32>) -> Option<PathBuf> {
        if self.is_virtual() {
            return None;
        }
        let cwd = self.cwd.borrow().clone();
        let info = position.and_then(|p| self.selection.item(p)).and_downcast::<gio::FileInfo>();
        Some(match info {
            Some(info) if is_parent_row(&info) => cwd.parent().map(Path::to_path_buf).unwrap_or(cwd),
            Some(info) if info.file_type() == gio::FileType::Directory => cwd.join(info.name()),
            _ => cwd,
        })
    }

    pub fn state(&self) -> &Rc<AppState> {
        &self.state
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        if self.is_virtual() {
            return Vec::new();
        }
        let cwd = self.cwd.borrow();
        (0..self.selection.n_items())
            .filter(|&i| self.selection.is_selected(i))
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
            .filter(|info| !is_parent_row(info))
            .map(|info| cwd.join(info.name()))
            .collect()
    }

    pub fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
    }

    pub fn toggle_filter(&self) {
        if self.filter_entry.is_visible() {
            self.close_filter();
        } else {
            self.filter_entry.set_visible(true);
            self.filter_entry.grab_focus();
        }
    }

    /// Sets the quick-filter text (shows the filter bar).
    pub fn set_filter_text(&self, text: &str) {
        self.filter_entry.set_visible(true);
        self.filter_entry.set_text(text);
        if text.is_empty() {
            self.filter_entry.set_visible(false);
        }
    }

    pub fn select_all(&self) {
        self.selection.select_all();
    }

    fn close_filter(&self) {
        self.filter_entry.set_text("");
        self.filter_entry.set_visible(false);
        self.view.grab_focus();
    }
}

/// The cut the label itself falls back to while a caption is not fitted (see `Tab::refit_caption`):
/// the folder name alone is always cut in the middle.
fn style_caption(label: &gtk::Label, state: &AppState) {
    let mode = match (state.tab_full_path.get(), state.tab_caption_ellipsis.get()) {
        (true, CaptionEllipsis::Start) => gtk::pango::EllipsizeMode::Start,
        _ => gtk::pango::EllipsizeMode::Middle,
    };
    label.set_ellipsize(mode);
    label.set_wrap(false);
}

use core_app::listing::{folder_name_of, tab_caption};

fn tab_title_of(shown: &str) -> String {
    folder_name_of(shown, cfg!(windows))
}

/// Name of the click controller of a pane that moves the focus into it (tests look for it).
pub const PANE_FOCUS_CONTROLLER: &str = "mpfm-pane-focus";

fn find_column_view(widget: &gtk::Widget) -> Option<gtk::ColumnView> {
    if let Some(view) = widget.downcast_ref::<gtk::ColumnView>() {
        return Some(view.clone());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        if let Some(view) = find_column_view(&c) {
            return Some(view);
        }
    }
    None
}

/// Right-aligns the header label `title` (the numbers below it are right-aligned).
fn align_header_right(widget: &gtk::Widget, title: &str) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        if label.text() == title {
            label.set_xalign(1.0);
            label.set_halign(gtk::Align::End);
            label.set_hexpand(true);
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        align_header_right(&c, title);
    }
}

fn status_text(items: u32, selected: u32, bytes: u64, free: Option<u64>) -> String {
    core_app::listing::status_text(items, selected, bytes, free, &|n| glib::format_size(n).to_string())
}

/// A pane: a notebook of tabs. Notebook page index == index in `tabs`.
pub struct Pane {
    pub root: gtk::Notebook,
    back_button: gtk::Button,
    forward_button: gtk::Button,
    /// Right end of the tab row: back, forward, favorites.
    end_box: gtk::Box,
    tabs: RefCell<Vec<Rc<Tab>>>,
    /// Recently closed tabs of this pane, newest last (Ctrl+Shift+T brings them back).
    closed: RefCell<core_app::tabs::ClosedTabs<PathBuf>>,
    state: Rc<AppState>,
}

use core_app::tabs::ClosedTab;

/// Notebooks of the same group exchange their tabs by drag and drop.
const TAB_GROUP: &str = "mpfm-tabs";

thread_local! {
    /// The tab that just left a pane, until the pane it moves to takes it. GTK moves a dragged tab
    /// by removing its page from one notebook and adding it to the other within one call.
    static MOVING_TAB: RefCell<Option<Rc<Tab>>> = const { RefCell::new(None) };
}

impl Pane {
    pub fn new(start: PathBuf, state: Rc<AppState>) -> Rc<Self> {
        let root = gtk::Notebook::new();
        root.set_scrollable(true);
        // Always shown, also for a single tab: the two panes of a pair then line up.
        root.set_show_tabs(true);
        root.add_css_class("pane-frame");
        root.set_group_name(Some(TAB_GROUP));
        // A click anywhere in the pane (the empty part of the list, the status line, the tab row)
        // moves the keyboard focus here, if it is in another pane. The click itself goes on.
        {
            let click = gtk::GestureClick::new();
            click.set_button(0);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.set_name(Some(PANE_FOCUS_CONTROLLER));
            let weak_root = root.downgrade();
            click.connect_pressed(move |gesture, _, _, _| {
                // Never claim the sequence: rows, buttons and the address bar still get their click.
                gesture.set_state(gtk::EventSequenceState::None);
                let Some(root) = weak_root.upgrade() else { return };
                let Some(window) = root.root().and_then(|r| r.downcast::<gtk::Window>().ok()) else { return };
                let inside = gtk::prelude::GtkWindowExt::focus(&window)
                    .is_some_and(|f| f == *root.upcast_ref::<gtk::Widget>() || f.is_ancestor(&root));
                if !inside {
                    if let Some(page) = root.current_page().and_then(|p| root.nth_page(Some(p))) {
                        // The tab's list (the first focusable child there is the list view).
                        if let Some(view) = find_column_view(&page) {
                            view.grab_focus();
                        }
                    }
                }
            });
            root.add_controller(click);
        }
        let flat_button = |icon: &str, tip: &str| {
            let b = gtk::Button::from_icon_name(icon);
            b.set_tooltip_text(Some(tip));
            b.set_focusable(false);
            b.set_focus_on_click(false);
            b.add_css_class("flat");
            b
        };
        let back_button = flat_button("go-previous-symbolic", "Back in this tab (Alt+Left)");
        let forward_button = flat_button("go-next-symbolic", "Forward in this tab (Alt+Right)");
        let end_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let pane = Rc::new(Pane { root, back_button, forward_button, end_box, tabs: RefCell::new(Vec::new()), closed: RefCell::default(), state });
        pane.add_tab_with_focus(start, false);
        {
            // Dragging a tab to another place keeps `tabs` in the order of the notebook pages.
            let weak = Rc::downgrade(&pane);
            pane.root.connect_page_reordered(move |_, child, index| {
                let Some(pane) = weak.upgrade() else { return };
                let mut tabs = pane.tabs.borrow_mut();
                if let Some(from) = tabs.iter().position(|t| t.root.upcast_ref::<gtk::Widget>() == child) {
                    let tab = tabs.remove(from);
                    let at = (index as usize).min(tabs.len());
                    tabs.insert(at, tab);
                }
            });
        }
        {
            let weak = Rc::downgrade(&pane);
            pane.root.connect_page_removed(move |_, child, _| {
                let Some(pane) = weak.upgrade() else { return };
                let from = pane.tabs.borrow().iter().position(|t| t.root.upcast_ref::<gtk::Widget>() == child);
                if let Some(from) = from {
                    let tab = pane.tabs.borrow_mut().remove(from);
                    MOVING_TAB.set(Some(tab));
                    pane.update_detachable();
                }
            });
            let weak = Rc::downgrade(&pane);
            pane.root.connect_page_added(move |_, child, index| {
                let Some(pane) = weak.upgrade() else { return };
                // None: a new tab, which add_tab_with_focus handles itself.
                let Some(tab) = MOVING_TAB.take() else { return };
                if tab.root.upcast_ref::<gtk::Widget>() == child {
                    pane.adopt(tab, index as usize);
                }
            });
        }
        crate::dnd::install_pane(&pane);
        pane.install_history_buttons();
        pane.install_favorites_button();
        pane
    }

    /// Rebuilds a pane from a (sanitized) session entry.
    pub fn from_session(session: &PaneSession, state: Rc<AppState>) -> Rc<Self> {
        let mut tabs = session.tabs.iter().map(PathBuf::from);
        let first = tabs.next().unwrap_or_else(|| PathBuf::from("/"));
        let pane = Pane::new(first, state);
        for tab in tabs {
            pane.add_tab_with_focus(tab, false);
        }
        pane.root.set_current_page(Some(session.current as u32));
        for (tab, key) in pane.tabs.borrow().iter().zip(&session.sorts) {
            tab.set_sort_key(key);
        }
        for (i, tab) in pane.tabs.borrow().iter().enumerate() {
            tab.set_thumbs(session.thumbs.get(i).copied().unwrap_or(false));
            tab.set_preview(session.previews.get(i).copied().unwrap_or(false));
        }
        pane
    }

    pub fn snapshot(&self) -> PaneSession {
        PaneSession {
            sorts: self.tabs.borrow().iter().map(|t| t.sort_key()).collect(),
            thumbs: self.tabs.borrow().iter().map(|t| t.thumbs()).collect(),
            previews: self.tabs.borrow().iter().map(|t| t.preview()).collect(),
            tabs: self.tabs.borrow().iter().map(|t| t.persistent_dir().to_string_lossy().into_owned()).collect(),
            current: self.current_index(),
        }
    }

    /// Opens a tab and moves the keyboard focus into it.
    pub fn add_tab(self: &Rc<Self>, path: PathBuf) {
        self.add_tab_with_focus(path, true);
    }

    /// Ctrl+S: a search tab for the folder of the current tab (or the search field of the current search tab).
    pub fn start_search(self: &Rc<Self>) {
        let current = self.current();
        if current.in_search() {
            current.focus_search();
            return;
        }
        if current.is_virtual() {
            return;
        }
        self.add_tab_with_focus(current.cwd.borrow().clone(), false);
        self.current().begin_search();
    }

    /// Building a layout must not move the focus: every pane would queue a
    /// request and the last one built would win.
    fn add_tab_with_focus(self: &Rc<Self>, path: PathBuf, focus: bool) {
        let tab = Tab::new(path, self.state.clone());
        let label = Self::tab_label(&tab);
        let index = self.root.append_page(&tab.root, Some(&label));
        self.tabs.borrow_mut().push(tab.clone());
        self.own(&tab);
        self.root.set_current_page(Some(index));
        if focus {
            Self::focus_later(&tab);
        }
    }

    /// Ties `tab`, whose page is already in the notebook, to this pane.
    fn own(self: &Rc<Self>, tab: &Rc<Tab>) {
        *tab.owner.borrow_mut() = Rc::downgrade(self);
        let weak = Rc::downgrade(self);
        *tab.history_changed.borrow_mut() = Some(Box::new(move || {
            if let Some(pane) = weak.upgrade() {
                pane.update_history_buttons();
            }
        }));
        // The tabs of a pane share its whole width, so the folder names are as readable as possible.
        let page = self.root.page(&tab.root);
        page.set_tab_expand(true);
        page.set_tab_fill(true);
        page.set_reorderable(true);
        self.update_detachable();
    }

    /// The page is only mapped after the current call returns. Weak: the tab may be closed before
    /// the callback runs, and it must not be kept alive (and freed) inside the callback.
    fn focus_later(tab: &Rc<Tab>) {
        let weak = Rc::downgrade(tab);
        glib::idle_add_local_once(move || {
            if let Some(tab) = weak.upgrade() {
                tab.focus_list_if_in_window();
            }
        });
    }

    /// Takes over a tab of another pane; its page was just added to this notebook.
    fn adopt(self: &Rc<Self>, tab: Rc<Tab>, index: usize) {
        {
            let mut tabs = self.tabs.borrow_mut();
            let at = index.min(tabs.len());
            tabs.insert(at, tab.clone());
        }
        self.own(&tab);
        self.show_new_tab(&tab);
    }

    /// Shows `tab`, and this pane if it is hidden, and moves the focus there.
    fn show_new_tab(self: &Rc<Self>, tab: &Rc<Tab>) {
        self.root.set_current_page(self.root.page_num(&tab.root));
        if let Some((layout, index)) = self.place() {
            layout.show_pane(index);
        }
        Self::focus_later(tab);
    }

    /// The last tab of a pane stays there, so it cannot be dragged away.
    fn update_detachable(&self) {
        let many = self.tabs.borrow().len() > 1;
        for tab in self.tabs.borrow().iter() {
            self.root.set_tab_detachable(&tab.root, many);
        }
    }

    /// Whether tab `index` can be dragged to another pane (for tests).
    pub fn is_tab_detachable(&self, index: usize) -> bool {
        self.tab_at(index).is_some_and(|t| self.root.tab_is_detachable(&t.root))
    }

    /// The layout and the position of this pane in it.
    fn place(self: &Rc<Self>) -> Option<(Rc<Layout>, usize)> {
        let layout = self.state.layout.borrow().upgrade()?;
        let index = layout.panes().iter().position(|p| Rc::ptr_eq(p, self))?;
        Some((layout, index))
    }

    /// The other pane of the same pair.
    fn other_pane(self: &Rc<Self>) -> Option<Rc<Pane>> {
        let (layout, index) = self.place()?;
        layout.panes().get(index ^ 1).cloned()
    }

    /// Whether tab `index` may move to `dest`.
    pub fn can_move_tab_to(self: &Rc<Self>, index: usize, dest: &Rc<Pane>) -> bool {
        !Rc::ptr_eq(self, dest) && core_app::tabs::can_move_tab(self.tab_count(), index, dest.tab_count(), core_config::MAX_TABS)
    }

    /// Moves tab `index` with its whole state to the end of `dest`. False if that is not possible.
    pub fn move_tab_to(self: &Rc<Self>, index: usize, dest: &Rc<Pane>) -> bool {
        if !self.can_move_tab_to(index, dest) {
            return false;
        }
        let Some(tab) = self.tab_at(index) else { return false };
        let label = self.root.tab_label(&tab.root);
        // The signals of the two notebooks hand the tab over (see MOVING_TAB).
        self.root.detach_tab(&tab.root);
        dest.root.append_page(&tab.root, label.as_ref());
        true
    }

    /// Opens a tab like tab `index` in `dest`: next to the original in the same pane, otherwise last.
    pub fn duplicate_tab_to(self: &Rc<Self>, index: usize, dest: &Rc<Pane>) -> bool {
        if !core_app::tabs::can_add_tab(dest.tab_count(), core_config::MAX_TABS) {
            return false;
        }
        let Some(tab) = self.tab_at(index) else { return false };
        let at = if Rc::ptr_eq(self, dest) { index + 1 } else { dest.tab_count() };
        let copy = dest.open_like(ClosedTab { dir: tab.persistent_dir(), index: at, sort: tab.sort_key(), thumbs: tab.thumbs(), preview: tab.preview() });
        dest.show_new_tab(&copy);
        true
    }

    /// The pane and tab index of the notebook page `page`, in any pane of the window.
    pub fn find_page(&self, page: &gtk::Widget) -> Option<(Rc<Pane>, usize)> {
        let layout = self.state.layout.borrow().upgrade()?;
        layout.panes().into_iter().find_map(|pane| {
            let index = pane.tabs.borrow().iter().position(|t| t.root.upcast_ref::<gtk::Widget>() == page)?;
            Some((pane, index))
        })
    }

    /// The widget in the tab row for `tab`: middle click closes the tab, right click opens its menu.
    fn tab_label(tab: &Rc<Tab>) -> gtk::Box {
        // The label moves with the tab, so the pane is looked up at every click.
        fn owned(tab: &Weak<Tab>) -> Option<(Rc<Pane>, Rc<Tab>)> {
            let tab = tab.upgrade()?;
            let pane = tab.owner.borrow().upgrade()?;
            Some((pane, tab))
        }
        let label = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        label.add_css_class("tab-label");
        label.set_hexpand(true);
        label.append(&tab.title);
        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("tab-close");
        close.set_focusable(false);
        close.set_focus_on_click(false);
        close.set_tooltip_text(Some("Close tab (Ctrl+W)"));
        {
            let weak_tab = Rc::downgrade(tab);
            close.connect_clicked(move |_| {
                let weak_tab = weak_tab.clone();
                // Not inside the handler: closing destroys the button that is handling the click.
                glib::idle_add_local_once(move || {
                    if let Some((pane, tab)) = owned(&weak_tab) {
                        if let Some(index) = pane.index_of(&tab) {
                            pane.close_tab_at(index);
                        }
                    }
                });
            });
        }
        label.append(&close);
        let weak_tab = Rc::downgrade(tab);
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.connect_pressed(move |gesture, _, x, y| {
            let Some((pane, tab)) = owned(&weak_tab) else { return };
            let Some(index) = pane.index_of(&tab) else { return };
            match gesture.current_button() {
                gdk::BUTTON_MIDDLE => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    // Not inside the handler: closing destroys the label that is handling the click.
                    let weak = Rc::downgrade(&pane);
                    glib::idle_add_local_once(move || {
                        if let Some(pane) = weak.upgrade() {
                            pane.close_tab_at(index);
                        }
                    });
                }
                gdk::BUTTON_SECONDARY => {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(widget) = gesture.widget() {
                        // Position relative to the notebook (the menu must not inherit the
                        // dimmed look of an unselected tab).
                        let at = widget.compute_point(&pane.root, &gtk::graphene::Point::new(x as f32, y as f32));
                        let at = at.map_or((x, y), |p| (f64::from(p.x()), f64::from(p.y())));
                        pane.tab_menu(pane.root.upcast_ref(), index, at.0, at.1);
                    }
                }
                _ => {}
            }
        });
        label.add_controller(click);
        crate::dnd::install_tab(label.upcast_ref(), Rc::downgrade(tab));
        label
    }

    /// "<" and ">" at the right end of the tab row, left of the favorites star: back and forward in the
    /// current tab only.
    fn install_history_buttons(self: &Rc<Self>) {
        self.end_box.append(&self.back_button);
        self.end_box.append(&self.forward_button);
        self.root.set_action_widget(&self.end_box, gtk::PackType::End);
        for (button, step) in [(&self.back_button, -1), (&self.forward_button, 1)] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.current().go_history(step);
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.root.connect_switch_page(move |_, _, _| {
            // The current page is only updated after this signal.
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(pane) = weak.upgrade() {
                    pane.update_history_buttons();
                    pane.leave_address_editing();
                }
            });
        });
        self.update_history_buttons();
    }

    /// After a tab switch no address bar stays in edit mode: GTK moves the focus to the first
    /// widget of the new page, which is the address bar; the file list gets it instead, and
    /// half-typed addresses of the tabs that are not shown are dropped.
    fn leave_address_editing(&self) {
        let current = self.current();
        for tab in self.tabs.borrow().iter() {
            if !Rc::ptr_eq(tab, &current) && tab.address.text() != tab.shown_address() {
                tab.address.set_text(&tab.shown_address());
            }
        }
        if current.address.is_focus() || current.address.focus_child().is_some() {
            current.cancel_address();
        }
    }

    fn update_history_buttons(&self) {
        if self.tabs.borrow().is_empty() {
            return;
        }
        let tab = self.current();
        self.back_button.set_sensitive(tab.can_go_back());
        self.forward_button.set_sensitive(tab.can_go_forward());
    }

    fn index_of(&self, tab: &Rc<Tab>) -> Option<usize> {
        self.tabs.borrow().iter().position(|t| Rc::ptr_eq(t, tab))
    }

    /// Right-click menu of a tab.
    pub fn tab_menu(self: &Rc<Self>, anchor: &gtk::Widget, index: usize, x: f64, y: f64) {
        let popover = gtk::Popover::new();
        popover.set_parent(anchor);
        popover.set_has_arrow(false);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let many = self.tabs.borrow().len() > 1;
        let other = self.other_pane();
        let room = |pane: &Rc<Pane>| core_app::tabs::can_add_tab(pane.tab_count(), core_config::MAX_TABS);
        let entries: [(&str, bool, fn(&Rc<Pane>, usize)); 7] = [
            ("New tab here", true, |p, i| {
                if let Some(tab) = p.tabs.borrow().get(i).cloned() {
                    p.add_tab(tab.persistent_dir());
                }
            }),
            ("Move tab to other pane", other.as_ref().is_some_and(|o| self.can_move_tab_to(index, o)), |p, i| {
                if let Some(other) = p.other_pane() {
                    p.move_tab_to(i, &other);
                }
            }),
            ("Duplicate tab to other pane", other.as_ref().is_some_and(room), |p, i| {
                if let Some(other) = p.other_pane() {
                    p.duplicate_tab_to(i, &other);
                }
            }),
            ("Duplicate tab to this pane", room(self), |p, i| {
                p.duplicate_tab_to(i, p);
            }),
            ("Close tab", many, |p, i| p.close_tab_at(i)),
            ("Close other tabs", many, |p, i| p.close_other_tabs(i)),
            ("Reopen closed tab (Ctrl+Shift+T)", self.can_reopen_tab(), |p, _| {
                p.reopen_closed_tab();
            }),
        ];
        for (title, enabled, action) in entries {
            let item = gtk::Button::with_label(title);
            item.add_css_class("flat");
            item.set_sensitive(enabled);
            if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
            }
            let (weak, popover) = (Rc::downgrade(self), popover.clone());
            item.connect_clicked(move |_| {
                popover.popdown();
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(pane) = weak.upgrade() {
                        action(&pane, index);
                    }
                });
            });
            menu.append(&item);
        }
        popover.set_child(Some(&menu));
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    /// The menu of the favorites button: the bookmarks, and a way to add the current folder.
    pub fn favorites_popover(self: &Rc<Self>) -> gtk::Popover {
        let popover = gtk::Popover::new();
        {
            let weak = Rc::downgrade(self);
            popover.connect_closed(move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(pane) = weak.upgrade() {
                        let in_pane = pane.root.root().and_then(|r| r.downcast::<gtk::Window>().ok()).and_then(|w| gtk::prelude::GtkWindowExt::focus(&w));
                        // Only if the focus is not in a dialog the menu opened.
                        if in_pane.is_none_or(|f| f.root().is_some_and(|r| pane.root.root().is_some_and(|mine| mine == r))) {
                            pane.current().view.grab_focus();
                        }
                    }
                });
            });
        }
        self.fill_favorites(&popover);
        popover
    }

    /// (Re)builds the content of the favorites menu: the favorites, and entries to add the current
    /// folder and to open the favorites manager window (where they can be reordered).
    fn fill_favorites(self: &Rc<Self>, popover: &gtk::Popover) {
        let pane = self.clone();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let add_item = |title: &str, tooltip: Option<&str>, action: Box<dyn Fn()>| {
            let item = gtk::Button::with_label(title);
            item.add_css_class("flat");
            item.set_tooltip_text(tooltip);
            if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
                child.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                child.set_max_width_chars(48);
            }
            let popover = popover.clone();
            item.connect_clicked(move |_| {
                popover.popdown();
                action();
            });
            list.append(&item);
        };
        let bookmarks = pane.state.bookmarks.borrow().bookmarks.clone();
        for folder in bookmarks {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let item = gtk::Button::with_label(&core_tools::address::display_address(Path::new(&folder)));
            item.add_css_class("flat");
            item.set_hexpand(true);
            item.set_tooltip_text(Some(&format!("{folder}\nClick: open here. Ctrl+click: open in a new tab.")));
            if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
                child.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                child.set_max_width_chars(44);
            }
            {
                let (weak, popover, target) = (Rc::downgrade(&pane), popover.clone(), folder.clone());
                item.connect_clicked(move |button| {
                    popover.popdown();
                    // Ctrl+click: in a new tab.
                    let ctrl = button
                        .display()
                        .default_seat()
                        .and_then(|seat| seat.keyboard())
                        .is_some_and(|k| k.modifier_state().contains(gdk::ModifierType::CONTROL_MASK));
                    let (weak, target) = (weak.clone(), target.clone());
                    glib::idle_add_local_once(move || {
                        if let Some(pane) = weak.upgrade() {
                            if ctrl {
                                pane.add_tab(PathBuf::from(&target));
                            } else {
                                pane.current().open_text(&target);
                            }
                        }
                    });
                });
            }
            row.append(&item);
            list.append(&row);
        }
        if list.first_child().is_none() {
            let none = gtk::Label::new(Some("No favorites yet"));
            none.add_css_class("dim-label");
            none.set_margin_top(6);
            none.set_margin_bottom(6);
            none.set_margin_start(10);
            none.set_margin_end(10);
            list.append(&none);
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let weak = Rc::downgrade(&pane);
        add_item("Add this folder to the favorites", None, Box::new(move || {
            if let Some(pane) = weak.upgrade() {
                let folder = pane.current().persistent_dir().to_string_lossy().into_owned();
                if pane.state.bookmarks.borrow_mut().add(&folder) {
                    pane.state.save_bookmarks();
                }
            }
        }));
        let weak = Rc::downgrade(&pane);
        add_item("Manage favorites...", None, Box::new(move || {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(window) = weak.upgrade().and_then(|p| p.current().window()) {
                    gio::prelude::ActionGroupExt::activate_action(&window, "bookmarks", None);
                }
            });
        }));
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(380)
            .min_content_width(260)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        popover.set_child(Some(&scroll));
    }

    /// The star at the right end of the tab row: a menu of the favorites (bookmarks).
    fn install_favorites_button(self: &Rc<Self>) {
        let button = gtk::MenuButton::new();
        button.set_icon_name("starred-symbolic");
        button.set_tooltip_text(Some("Favorites"));
        button.set_focusable(false);
        button.set_focus_on_click(false);
        button.add_css_class("flat");
        let weak = Rc::downgrade(self);
        button.set_create_popup_func(move |button| {
            if let Some(pane) = weak.upgrade() {
                button.set_popover(Some(&pane.favorites_popover()));
            }
        });
        self.end_box.append(&button);
    }

    /// After the setting for tab captions changed.
    pub fn refresh_titles(&self) {
        self.tabs.borrow().iter().for_each(|t| t.update_title());
    }

    /// After the setting for compact rows changed.
    pub fn set_compact(&self, compact: bool) {
        self.tabs.borrow().iter().for_each(|t| t.set_compact(compact));
    }

    pub fn debug_state(&self) -> String {
        let tabs: Vec<String> = self.tabs.borrow().iter().map(|t| t.debug_state()).collect();
        format!("tabs={} current={} {}", tabs.len(), self.current_index(), tabs.join(" "))
    }

    /// Removes every page from the notebook (for tearing a pane down).
    pub fn empty(&self) {
        while self.root.n_pages() > 0 {
            self.root.remove_page(Some(0));
            drop(MOVING_TAB.take());
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.borrow().len()
    }

    pub fn current_tab_index(&self) -> usize {
        self.current_index()
    }

    fn current_index(&self) -> usize {
        let last = self.tabs.borrow().len().saturating_sub(1);
        (self.root.current_page().unwrap_or(0) as usize).min(last)
    }

    pub fn tab_at(&self, index: usize) -> Option<Rc<Tab>> {
        self.tabs.borrow().get(index).cloned()
    }

    pub fn current(&self) -> Rc<Tab> {
        self.tabs.borrow()[self.current_index()].clone()
    }

    /// Closes the current tab; the last remaining tab is never closed.
    pub fn close_tab(&self) {
        self.close_tab_at(self.current_index());
    }

    /// Closes tab `index` (the last remaining tab is never closed).
    pub fn close_tab_at(&self, index: usize) {
        if !core_app::tabs::can_close_tab(self.tabs.borrow().len(), index) {
            return;
        }
        let had_focus = self.root.focus_child().is_some();
        {
            let tab = self.tabs.borrow()[index].clone();
            self.closed.borrow_mut().push(ClosedTab {
                dir: tab.persistent_dir(),
                index,
                sort: tab.sort_key(),
                thumbs: tab.thumbs(),
                preview: tab.preview(),
            });
        }
        // The page-removed handler takes the tab out of `tabs`; it does not move to another pane.
        self.root.remove_page(Some(index as u32));
        drop(MOVING_TAB.take());
        if had_focus {
            self.current().view.grab_focus();
        }
    }

    /// Whether a closed tab can be brought back.
    pub fn can_reopen_tab(&self) -> bool {
        !self.closed.borrow().is_empty()
    }

    /// Brings back the most recently closed tab of this pane, at its old place, with its
    /// sort order and view options. Returns false if there is none.
    pub fn reopen_closed_tab(self: &Rc<Self>) -> bool {
        let Some(closed) = self.closed.borrow_mut().pop() else { return false };
        self.open_like(closed);
        true
    }

    /// Opens a tab with the given folder, place, sort order and view options.
    fn open_like(self: &Rc<Self>, closed: ClosedTab<PathBuf>) -> Rc<Tab> {
        self.add_tab(closed.dir);
        let tab = self.current();
        let last = self.tabs.borrow().len() - 1;
        let at = closed.index.min(last);
        if at != last {
            // Emits page-reordered, which moves the tab in `tabs` too.
            self.root.reorder_child(&tab.root, Some(at as u32));
            self.root.set_current_page(Some(at as u32));
        }
        tab.set_sort_key(&closed.sort);
        tab.set_thumbs(closed.thumbs);
        tab.set_preview(closed.preview);
        tab
    }

    /// Closes every tab except `keep`.
    pub fn close_other_tabs(&self, keep: usize) {
        let count = self.tabs.borrow().len();
        for index in (0..count).rev().filter(|&i| i != keep) {
            self.close_tab_at(index);
        }
    }

    /// Switches tab by `step` (wraps around).
    pub fn cycle_tab(&self, step: isize) {
        let next = core_app::tabs::cycle_index(self.current_index(), step, self.tabs.borrow().len());
        self.root.set_current_page(Some(next as u32));
        self.current().view.grab_focus();
    }

    pub fn refilter(&self) {
        self.tabs.borrow().iter().for_each(|t| t.refilter());
    }

    pub fn set_active(&self, active: bool) {
        if active {
            self.root.add_css_class("pane-active");
        } else {
            self.root.remove_css_class("pane-active");
        }
        self.tabs.borrow().iter().for_each(|t| t.set_active(active));
    }
}


/// One row: left and right pane next to each other.
struct Pair {
    /// What goes into the layout: `row` with the button strip over its sash.
    outer: gtk::Overlay,
    row: gtk::Paned,
    queue_button: gtk::Button,
    /// The star that opens the pane pair bookmarks.
    bookmarks_button: gtk::MenuButton,
    /// Background tasks (copy, move, delete, archives) of this pair, one after another.
    queue: Rc<TaskQueue>,
    left: Rc<Pane>,
    right: Rc<Pane>,
}

/// Ways to open the two folders of a pane pair bookmark.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PairOpen {
    /// In the tabs that are open now.
    CurrentTabs,
    NewTabs,
    Above,
    Below,
    NewInstance,
}

impl PairOpen {
    /// Plain click: current tabs; Ctrl: new tabs; Shift: new program instance.
    pub fn from_modifiers(state: gdk::ModifierType) -> Self {
        if state.contains(gdk::ModifierType::SHIFT_MASK) {
            PairOpen::NewInstance
        } else if state.contains(gdk::ModifierType::CONTROL_MASK) {
            PairOpen::NewTabs
        } else {
            PairOpen::CurrentTabs
        }
    }
}

/// An entry of a right-click menu on the sash strip.
#[derive(Clone)]
enum MenuEntry {
    /// Runs on the pair of the strip.
    Action(&'static str, fn(&Rc<Layout>, usize)),
    /// "Close this pair of panes", unavailable for the last pair.
    ClosePair,
    /// A check box for a yes/no setting (by its key in settings.toml).
    Setting(&'static str, &'static str),
    /// Marks a separator line of the strip (never shown in a menu).
    Separator,
}

/// Fits the button strip of a pair into the height of its row: what does not fit goes into a
/// "more" menu, the least used buttons first (see `pair_strip`).
struct StripFit {
    /// The strip's buttons and lines, the order of folding (lines: 0, fold with the first) and
    /// their entry in the "more" menu.
    items: Vec<(gtk::Widget, u8, MenuEntry)>,
    more: gtk::Button,
    /// Natural height of each item, measured while it was shown.
    heights: RefCell<Vec<i32>>,
    /// The row height the strip was last fitted for.
    height: Cell<i32>,
    spacing: i32,
}

impl StripFit {
    /// Called on every allocation of the row: refits after it if the height changed.
    fn request(self: &Rc<Self>, overlay: &gtk::Overlay) {
        let height = overlay.height();
        if height <= 1 || self.height.replace(height) == height {
            return;
        }
        // Default priority: an idle callback can wait a long time while frames keep coming.
        let (fit, overlay) = (self.clone(), overlay.downgrade());
        glib::timeout_add_local_once(Duration::ZERO, move || {
            if fit.height.get() == height {
                fit.apply(height);
                if let Some(overlay) = overlay.upgrade() {
                    overlay.queue_allocate();
                }
            }
        });
    }

    fn natural(widget: &gtk::Widget) -> i32 {
        widget.measure(gtk::Orientation::Vertical, -1).1
    }

    /// Shows the items that fit into `available` pixels, and "more" if any had to go.
    fn apply(&self, available: i32) {
        {
            let mut heights = self.heights.borrow_mut();
            heights.resize(self.items.len(), 0);
            for (i, (widget, _, _)) in self.items.iter().enumerate() {
                if widget.is_visible() {
                    heights[i] = heights[i].max(Self::natural(widget));
                }
            }
        }
        let heights = self.heights.borrow();
        let folds: Vec<u8> = self.items.iter().map(|item| item.1).collect();
        let (folding, limit) = core_app::layout::fit_strip(&heights, &folds, self.spacing, available);
        for (widget, fold, _) in &self.items {
            widget.set_visible(!folding || *fold > limit);
        }
        self.more.set_visible(folding);
    }
}

const PAIR_ABOVE: &str = "New pair above (copies these folders)";
const PAIR_BELOW: &str = "New pair below (copies these folders)";
const PAIR_CLOSE: &str = "Close this pair of panes";

use core_app::layout::{drag_sash, half_position, is_double_press, sash_hit};
pub use core_app::layout::{Side, PAIR_SASH};

/// Which rows get their left/right split reset to 50:50.
#[derive(Clone, Copy)]
enum Split {
    None,
    All,
    One(usize),
}

/// All pairs, stacked vertically with draggable dividers.
pub struct Layout {
    pub root: gtk::Box,
    rows: RefCell<Vec<Pair>>,
    /// Vertical dividers, outermost first (rows are nested: row 0 over (row 1 over (...))).
    dividers: RefCell<Vec<gtk::Paned>>,
    state: Rc<AppState>,
    /// Index of the pane that last had the focus (menus take the focus away).
    last_active: Cell<usize>,
}

/// The first of `names` that the theme defines (as `@name`), else `fallback`.
#[allow(deprecated)]
fn named_color(widget: &gtk::Widget, names: &[&str], fallback: &str) -> String {
    let context = widget.style_context();
    names
        .iter()
        .find(|name| context.lookup_color(name).is_some())
        .map_or_else(|| fallback.to_owned(), |name| format!("@{name}"))
}

struct Palette {
    accent_bg: String,
    accent_fg: String,
    view_bg: String,
    view_fg: String,
    /// Colours that mean "copy" and "move" (drop highlight, menu entries, task rows).
    copy: &'static str,
    mv: &'static str,
}

/// True if the theme's list background is dark.
#[allow(deprecated)]
fn is_dark(widget: &gtk::Widget) -> bool {
    let context = widget.style_context();
    context
        .lookup_color("view_bg_color")
        .or_else(|| context.lookup_color("theme_base_color"))
        .is_some_and(|c| 0.2126 * c.red() + 0.7152 * c.green() + 0.0722 * c.blue() < 0.5)
}

fn palette(widget: &gtk::Widget) -> Palette {
    let dark = is_dark(widget);
    Palette {
        copy: if dark { "#78aeed" } else { "#1c71d8" },
        mv: if dark { "#dc8add" } else { "#813d9c" },
        accent_bg: named_color(widget, &["accent_bg_color", "theme_selected_bg_color"], "#3584e4"),
        accent_fg: named_color(widget, &["accent_fg_color", "theme_selected_fg_color"], "#ffffff"),
        view_bg: named_color(widget, &["view_bg_color", "theme_base_color"], "#ffffff"),
        view_fg: named_color(widget, &["view_fg_color", "theme_text_color"], "#000000"),
    }
}

fn pane_css(p: &Palette) -> String {
    let (accent_bg, accent_fg, view_bg, view_fg) = (&p.accent_bg, &p.accent_fg, &p.view_bg, &p.view_fg);
    let (copy, mv) = (p.copy, p.mv);
    format!(
        "
        /* The pane with the keyboard focus: thick accent frame and a filled path bar. */
        .pane-frame {{ border: 4px solid transparent; }}
        .pane-frame.pane-active {{ border-color: {accent_bg}; }}
        /* The inactive pane keeps its selection, but grey: only the active pane is coloured. */
        .pane-frame:not(.pane-active) columnview > listview > row:selected {{
            background-color: alpha(currentColor, 0.16);
            color: inherit;
        }}
        /* Status line under the list; tinted in the active pane. */
        .pane-status {{
            padding: 3px 8px;
            font-size: 90%;
            color: alpha(currentColor, 0.7);
            border-top: 1px solid alpha(currentColor, 0.15);
            font-feature-settings: \"tnum\";
        }}
        .pane-frame.pane-active .pane-status {{ background-color: alpha({accent_bg}, 0.18); color: currentColor; }}
        .empty-state {{ font-size: 110%; }}
        /* The folder (row) or pane that files being dragged would go into; blue = copy, purple = move. */
        .pane-tab-drop {{ outline: 4px solid alpha({accent_bg}, 0.8); outline-offset: -4px; }}
        .drop-target {{ background-color: alpha({accent_bg}, 0.3); }}
        .drop-copy {{ background-color: alpha({copy}, 0.32); }}
        .drop-move {{ background-color: alpha({mv}, 0.32); }}
        .op-copy {{ color: {copy}; }}
        .op-move {{ color: {mv}; }}
        .task-copy {{ border-left: 3px solid {copy}; padding-left: 6px; }}
        .task-move {{ border-left: 3px solid {mv}; padding-left: 6px; }}
        /* File list: numbers line up, secondary columns are quieter, density follows the setting. */
        .size-cell, .modified-cell {{ color: alpha(currentColor, 0.7); font-feature-settings: \"tnum\"; }}
        columnview.compact > listview > row > cell {{ padding-top: 0; padding-bottom: 0; min-height: 0; }}
        columnview.comfortable > listview > row > cell {{ padding-top: 3px; padding-bottom: 3px; }}
        /* Keyboard focus is always visible. */
        .pair-strip button:focus-visible, .pane-frame button:focus-visible {{ outline: 2px solid {accent_bg}; outline-offset: -2px; }}
        /* The close button of a tab appears on hover and on the current tab. */
        .tab-close {{ min-width: 0; min-height: 0; padding: 1px; margin-left: 4px; opacity: 0; }}
        .pane-frame > header.top > tabs > tab:hover .tab-close,
        .pane-frame > header.top > tabs > tab:checked .tab-close {{ opacity: 1; }}
        .pane-path {{ padding: 4px 6px; color: alpha(currentColor, 0.75); }}
        .pane-path.pane-active {{ background-color: {accent_bg}; color: {accent_fg}; font-weight: bold; }}
        /* The path bar is a text entry: flat like a label until it has the focus. */
        entry.pane-path {{
            min-height: 0;
            border-radius: 0;
            border: none;
            box-shadow: none;
            outline: none;
            background-color: transparent;
        }}
        entry.pane-path.pane-active {{ background-color: {accent_bg}; color: {accent_fg}; }}
        entry.pane-path:focus-within {{
            background-color: {view_bg};
            color: {view_fg};
            font-weight: normal;
            box-shadow: inset 0 0 0 2px {accent_bg};
        }}

        /* The sash between the panes of a pair is as wide as the button strip that sits on it. */
        paned.pair-row > separator {{ min-width: {PAIR_SASH}px; background-color: alpha(currentColor, 0.06); }}
        .tab-label {{ padding: 3px 12px; }}
        /* A search tab is blue and a filtered one green, so that neither is mistaken for the whole
           folder. The colours are opaque: the accent colour under the selected tab (orange on
           Ubuntu) must not shine through. */
        .tab-label.search-tab, .tab-label.filter-tab {{ border-radius: 5px 5px 0 0; font-weight: bold; }}
        .tab-label.search-tab {{ background-color: #d3e4f9; color: #15508f; }}
        .tab-label.filter-tab {{ background-color: #d2efdc; color: #155c36; }}
        .pane-frame > header.top > tabs > tab:checked .tab-label.search-tab {{ background-color: #9cc2f0; color: #0b2e54; }}
        .pane-frame > header.top > tabs > tab:checked .tab-label.filter-tab {{ background-color: #99d9b1; color: #0a3a20; }}
        .pane-frame.pane-active > header.top > tabs > tab:checked .tab-label.search-tab {{ background-color: #1c71d8; color: #ffffff; }}
        .pane-frame.pane-active > header.top > tabs > tab:checked .tab-label.filter-tab {{ background-color: #1f7f4c; color: #ffffff; }}
        .tab-label.search-tab label, .tab-label.filter-tab label,
        .tab-label.search-tab button, .tab-label.filter-tab button {{ color: inherit; }}
        .search-bar {{ padding: 4px 6px; border-bottom: 1px solid alpha(currentColor, 0.15); }}
        .pair-strip button, .pair-strip menubutton > button {{ min-height: 0; min-width: 0; padding: 4px 2px; margin: 0; }}
        .pair-strip separator {{ margin: 3px 4px; }}

        /* Tabs as separate, bordered shapes. */
        .pane-frame > header.top {{
            padding: 3px 4px 0 4px;
            background-color: alpha(currentColor, 0.07);
            border-bottom: 1px solid alpha(currentColor, 0.35);
        }}
        .pane-frame > header.top > tabs > tab {{
            min-height: 0;
            padding: 0;
            margin: 0 3px 0 0;
            border: 1px solid alpha(currentColor, 0.30);
            border-bottom: none;
            border-radius: 6px 6px 0 0;
            background-color: alpha(currentColor, 0.06);
            box-shadow: none;
            outline: none;
        }}
        .pane-frame > header.top > tabs > tab:hover {{ background-color: alpha(currentColor, 0.14); }}
        .pane-frame > header.top > tabs > tab:checked {{
            background-color: @window_bg_color;
            border-color: alpha(currentColor, 0.55);
            font-weight: bold;
            box-shadow: none;
        }}
        .pane-frame.pane-active > header.top > tabs > tab:checked {{
            background-color: {accent_bg};
            color: {accent_fg};
            border-color: {accent_bg};
        }}
        ",
        PAIR_SASH = PAIR_SASH
    )
}

/// Styles shared by all panes; installed once per process.
fn install_css(widget: &gtk::Widget) {
    thread_local! {
        static DONE: Cell<bool> = const { Cell::new(false) };
    }
    if DONE.with(|done| done.replace(true)) {
        return;
    }
    let Some(display) = gdk::Display::default() else { return };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&pane_css(&palette(widget)));
    #[allow(deprecated)]
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// The handle of `paned` (GTK has no getter for it).
fn sash_widget(paned: &gtk::Paned) -> Option<gtk::Widget> {
    let mut child = paned.first_child();
    while let Some(c) = child {
        if c.css_name() == "separator" {
            return Some(c);
        }
        child = c.next_sibling();
    }
    None
}

/// Where the handle of `paned` is, in the coordinates of `target`. The bounds of the panes would not
/// do: a hidden pane keeps its old ones.
pub fn sash_bounds(paned: &gtk::Paned, target: &impl IsA<gtk::Widget>) -> Option<gtk::graphene::Rect> {
    sash_widget(paned)?.compute_bounds(target)
}

fn is_on_sash(paned: &gtk::Paned, x: f64, y: f64) -> bool {
    let Some(sash) = sash_bounds(paned, paned) else { return false };
    if paned.orientation() == gtk::Orientation::Horizontal {
        sash_hit(sash.x() as f64, (sash.x() + sash.width()) as f64, x)
    } else {
        sash_hit(sash.y() as f64, (sash.y() + sash.height()) as f64, y)
    }
}

/// The pane that is hidden because the sash of the pair `row` is at the edge. GTK may only shrink a
/// pane below its smallest width while it is hidden, so that flag is the state.
pub fn hidden_side(row: &gtk::Paned) -> Option<Side> {
    if row.shrinks_start_child() {
        Some(Side::Left)
    } else if row.shrinks_end_child() {
        Some(Side::Right)
    } else {
        None
    }
}

/// Puts the sash of `row` at `position`, with the pane on side `hidden` (if any) not shown.
fn place_sash(row: &gtk::Paned, position: i32, hidden: Option<Side>) {
    row.set_shrink_start_child(hidden == Some(Side::Left));
    row.set_shrink_end_child(hidden == Some(Side::Right));
    row.set_position(position);
}

/// Both panes of `row` equally wide (and both visible).
fn halve_row(row: &gtk::Paned) {
    place_sash(row, half_position(row.width()), None);
}

/// The pointer has dragged the sash of `row` to `wanted`. Returns the position it gets.
pub fn drag_row_sash(row: &gtk::Paned, wanted: i32) -> i32 {
    let min_width = |w: Option<gtk::Widget>| w.map_or(0, |w| w.measure(gtk::Orientation::Horizontal, row.height()).0);
    let total = row.width() - min_width(sash_widget(row));
    let (position, hidden) = drag_sash(wanted, total, min_width(row.start_child()), min_width(row.end_child()));
    place_sash(row, position, hidden);
    position
}

/// Lets the sash of the pair `row` be dragged to the edges.
///
/// GTK's own drag stops at the smallest width of a pane, so the pointer is followed here as well, on
/// the raw events (GTK's gesture claims the sequence). `paused`: a double click has just placed the sash.
fn add_sash_to_edge(row: &gtk::Paned, paused: impl Fn() -> bool + 'static) {
    // Distance between pointer and sash position, while the button is down on the sash.
    let grip: Cell<Option<f64>> = Cell::new(None);
    // GTK's drag moves the sash to its own idea of the position: ours wins.
    let held: Rc<Cell<Option<i32>>> = Rc::new(Cell::new(None));
    {
        let held = held.clone();
        row.connect_position_notify(move |row| {
            if let Some(position) = held.get().filter(|p| *p != row.position()) {
                row.set_position(position);
            }
        });
    }
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    events.connect_event(move |controller, event| {
        use gdk::EventType as E;
        let Some(row) = controller.widget().and_then(|w| w.downcast::<gtk::Paned>().ok()) else { return glib::Propagation::Proceed };
        match event.event_type() {
            E::ButtonPress | E::TouchBegin => {
                let primary = event.downcast_ref::<gdk::ButtonEvent>().is_none_or(|b| b.button() == gdk::BUTTON_PRIMARY);
                let at = event_point(&row, event).filter(|(x, y)| primary && is_on_sash(&row, *x, *y));
                grip.set(at.map(|(x, _)| x - f64::from(row.position())));
            }
            E::MotionNotify | E::TouchUpdate => {
                if let (Some(grip), Some((x, _)), false) = (grip.get(), event_point(&row, event), paused()) {
                    held.set(None);
                    held.set(Some(drag_row_sash(&row, (x - grip).round() as i32)));
                }
            }
            E::ButtonRelease | E::TouchEnd | E::TouchCancel | E::GrabBroken => {
                grip.set(None);
                held.set(None);
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    row.add_controller(events);
}

/// The position of `event` in the coordinates of `widget`.
fn event_point(widget: &gtk::Paned, event: &gdk::Event) -> Option<(f64, f64)> {
    let (x, y) = event.position()?;
    let native = widget.native()?;
    let (dx, dy) = native.surface_transform();
    let point = native.compute_point(widget, &gtk::graphene::Point::new((x - dx) as f32, (y - dy) as f32))?;
    Some((f64::from(point.x()), f64::from(point.y())))
}

/// Double click on the sash of `paned` calls `reset`.
///
/// GTK's own drag gesture on the paned claims the press as soon as it lands on the handle and
/// cancels other gestures on the sequence, which resets a GestureClick's press counter: it
/// never reports `n_press == 2`. So the double click is detected here from two presses.
fn add_sash_reset(paned: &gtk::Paned, reset: impl Fn(&gtk::Paned) + 'static) {
    paned.set_wide_handle(true);
    let click = gtk::GestureClick::new();
    click.set_button(gdk::BUTTON_PRIMARY);
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = paned.downgrade();
    let last: Cell<Option<(std::time::Instant, f64, f64)>> = Cell::new(None);
    // GTK's own drag gesture on the paned runs first and has already read the old handle
    // position when we get the press; its next update (even a pixel of mouse movement before the
    // button goes up) would put the sash back there. So the new position is held until the button
    // is released (at most 300 ms).
    let pinned: Rc<Cell<Option<(std::time::Instant, i32)>>> = Rc::new(Cell::new(None));
    {
        let pinned = pinned.clone();
        paned.connect_notify_local(Some("position"), move |paned, _| {
            if let Some((until, wanted)) = pinned.get() {
                if std::time::Instant::now() < until && paned.position() != wanted {
                    paned.set_position(wanted);
                }
            }
        });
    }
    // The hold ends with the mouse button. This has to be seen on the raw events: the paned's own
    // gesture has claimed the sequence, so ours is cancelled right after the press and never
    // reports a release.
    {
        let pinned = pinned.clone();
        let legacy = gtk::EventControllerLegacy::new();
        legacy.set_propagation_phase(gtk::PropagationPhase::Capture);
        legacy.connect_event(move |_, event| {
            if event.event_type() == gdk::EventType::ButtonRelease {
                pinned.set(None);
            }
            glib::Propagation::Proceed
        });
        paned.add_controller(legacy);
    }
    if paned.orientation() == gtk::Orientation::Horizontal {
        let pinned = pinned.clone();
        add_sash_to_edge(paned, move || pinned.get().is_some_and(|(until, _)| std::time::Instant::now() < until));
    }
    // MPFM_TRACE_SASH=1 prints what happens to the sash (see make_window).
    let trace = std::env::var_os("MPFM_TRACE_SASH").is_some();
    if trace {
        let t0 = std::time::Instant::now();
        paned.connect_notify_local(Some("position"), move |p, _| eprintln!("TRACE {:>6}ms position -> {} ({:?})", t0.elapsed().as_millis(), p.position(), p.orientation()));
        click.connect_stopped(move |_| eprintln!("TRACE {:>6}ms click stopped", t0.elapsed().as_millis()));
    }
    click.connect_pressed(move |_, n, x, y| {
        if trace {
            eprintln!("TRACE press n={n} at {x:.0},{y:.0}");
        }
        let Some(paned) = weak.upgrade() else { return };
        if !is_on_sash(&paned, x, y) {
            last.set(None);
            return;
        }
        let now = std::time::Instant::now();
        let max_ms = gtk::Settings::default().map_or(400, |s| s.gtk_double_click_time().max(0) as u64);
        if is_double_press(last.get(), now, x, y, max_ms) {
            last.set(None);
            pinned.set(None);
            reset(&paned);
            pinned.set(Some((std::time::Instant::now() + Duration::from_millis(300), paned.position())));
        } else {
            last.set(Some((now, x, y)));
        }
    });
    paned.add_controller(click);
}

impl Layout {
    pub fn new(state: &Rc<AppState>, session: &Session) -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        install_css(root.upcast_ref());
        let layout = Rc::new(Layout {
            root,
            rows: RefCell::new(Vec::new()),
            dividers: RefCell::new(Vec::new()),
            state: state.clone(),
            last_active: Cell::new(0),
        });
        for pair in &session.pairs {
            let left = Pane::from_session(&pair.left, state.clone());
            let right = Pane::from_session(&pair.right, state.clone());
            let pair = layout.make_pair(left, right);
            layout.rows.borrow_mut().push(pair);
        }
        layout.rebuild();
        *state.layout.borrow_mut() = Rc::downgrade(&layout);
        layout.schedule_equalize(Split::All);
        layout
    }

    fn make_pair(self: &Rc<Self>, left: Rc<Pane>, right: Rc<Pane>) -> Pair {
        let row = gtk::Paned::new(gtk::Orientation::Horizontal);
        row.add_css_class("pair-row");
        row.set_start_child(Some(&left.root));
        row.set_end_child(Some(&right.root));
        row.set_resize_start_child(true);
        row.set_resize_end_child(true);
        row.set_shrink_start_child(false);
        row.set_shrink_end_child(false);
        row.set_hexpand(true);
        row.set_vexpand(true);
        // Double click on the sash: back to 50:50.
        add_sash_reset(&row, halve_row);
        self.follow_hidden_pane(&row);
        let (strip, queue_button, bookmarks_button, fit) = self.pair_strip(&row);
        let queue = TaskQueue::new(self.state.clone());
        {
            // The button shows when tasks are active.
            let (button, weak_queue) = (queue_button.clone(), Rc::downgrade(&queue));
            queue.connect_changed(move || {
                let Some(queue) = weak_queue.upgrade() else { return };
                let active = queue.active_count();
                if active > 0 {
                    button.add_css_class("suggested-action");
                    button.set_tooltip_text(Some(&format!("Task queue ({active} active)")));
                } else {
                    button.remove_css_class("suggested-action");
                    button.set_tooltip_text(Some("Task queue"));
                }
            });
        }
        self.add_pair_menu_gesture(&row, row.upcast_ref(), true);
        let outer = gtk::Overlay::new();
        outer.set_child(Some(&row));
        outer.add_overlay(&strip);
        outer.set_hexpand(true);
        outer.set_vexpand(true);
        // Dragging the sash does not reallocate the overlay, so ask for it.
        let weak_outer = outer.downgrade();
        row.connect_notify_local(Some("position"), move |_, _| {
            if let Some(outer) = weak_outer.upgrade() {
                outer.queue_allocate();
            }
        });
        // The strip sits on the sash, in the middle of the row's height.
        let paned = row.clone();
        outer.connect_get_child_position(move |overlay, widget| {
            let sash = sash_bounds(&paned, overlay)?;
            let (gap_x, gap) = (sash.x() as i32, sash.width() as i32);
            // Too low for every button: some fold into the "more" menu (applied after this
            // allocation, which then runs again).
            fit.request(overlay);
            let (_, natural, _, _) = widget.measure(gtk::Orientation::Vertical, gap.max(1));
            let height = natural.min(overlay.height()).max(1);
            Some(gdk::Rectangle::new(gap_x, (overlay.height() - height) / 2, gap, height))
        });
        Pair { outer, row, queue_button, bookmarks_button, queue, left, right }
    }

    /// The buttons on the sash of a pair: copy and move in both directions, a new pair above or
    /// below, and closing the pair. They never take the keyboard focus, so Tab keeps cycling panes.
    fn pair_strip(self: &Rc<Self>, row: &gtk::Paned) -> (gtk::Box, gtk::Button, gtk::MenuButton, Rc<StripFit>) {
        let strip = gtk::Box::new(gtk::Orientation::Vertical, 2);
        strip.add_css_class("pair-strip");
        strip.set_valign(gtk::Align::Center);
        let button = |icons: &[&str], tip: &str| {
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            content.set_halign(gtk::Align::Center);
            for name in icons.iter().copied() {
                let image = gtk::Image::from_icon_name(name);
                image.set_pixel_size(14);
                content.append(&image);
            }
            let b = gtk::Button::new();
            b.set_child(Some(&content));
            b.set_tooltip_text(Some(tip));
            b.set_focusable(false);
            b.set_focus_on_click(false);
            b.add_css_class("flat");
            strip.append(&b);
            b
        };
        // Click: the action. Right click: a menu with the action and what belongs to it.
        // `items`: what folds into the "more" menu when the row is too low for the whole strip,
        // with the order of folding (lowest first) and the entry it gets in that menu.
        let items: RefCell<Vec<(gtk::Widget, u8, MenuEntry)>> = RefCell::default();
        let wire = |b: &gtk::Button, f: fn(&Rc<Layout>, usize), menu: Vec<MenuEntry>, fold: u8| {
            self.connect_pair_action(row, b, f);
            if let Some(first) = menu.first() {
                items.borrow_mut().push((b.clone().upcast(), fold, first.clone()));
            }
            self.add_button_menu(row, b.upcast_ref(), menu);
        };
        let separator = || {
            let line = gtk::Separator::new(gtk::Orientation::Horizontal);
            strip.append(&line);
            items.borrow_mut().push((line.upcast(), 0, MenuEntry::Separator));
        };
        let verify = || MenuEntry::Setting("Verify copies (read every copied file again)", "verify_after_copy");
        wire(
            &button(&["edit-copy-symbolic", "go-next-symbolic"], "Copy to the right pane (F5)"),
            |l, i| l.pair_transfer(i, 0, "copy"),
            vec![MenuEntry::Action("Copy to the right pane (F5)", |l, i| l.pair_transfer(i, 0, "copy")), verify()],
            4,
        );
        wire(
            &button(&["go-previous-symbolic", "edit-copy-symbolic"], "Copy to the left pane (F5)"),
            |l, i| l.pair_transfer(i, 1, "copy"),
            vec![MenuEntry::Action("Copy to the left pane (F5)", |l, i| l.pair_transfer(i, 1, "copy")), verify()],
            4,
        );
        wire(
            &button(&["go-jump-symbolic", "go-next-symbolic"], "Move to the right pane (F6)"),
            |l, i| l.pair_transfer(i, 0, "move"),
            vec![MenuEntry::Action("Move to the right pane (F6)", |l, i| l.pair_transfer(i, 0, "move"))],
            3,
        );
        wire(
            &button(&["go-previous-symbolic", "go-jump-symbolic"], "Move to the left pane (F6)"),
            |l, i| l.pair_transfer(i, 1, "move"),
            vec![MenuEntry::Action("Move to the left pane (F6)", |l, i| l.pair_transfer(i, 1, "move"))],
            3,
        );
        // Sections, each ended by a line: copy and move; the pair itself (new above/below, close);
        // queue and bookmarks.
        separator();
        wire(&button(&["list-add-symbolic", "go-up-symbolic"], PAIR_ABOVE), |l, i| l.pair_add(i, true), vec![MenuEntry::Action(PAIR_ABOVE, |l, i| l.pair_add(i, true))], 1);
        wire(&button(&["list-add-symbolic", "go-down-symbolic"], PAIR_BELOW), |l, i| l.pair_add(i, false), vec![MenuEntry::Action(PAIR_BELOW, |l, i| l.pair_add(i, false))], 1);
        wire(&button(&["window-close-symbolic"], PAIR_CLOSE), |l, i| l.pair_close(i), vec![MenuEntry::ClosePair], 1);
        separator();
        let queue_button = button(&["view-list-symbolic"], "Task queue (Ctrl+Shift+Q)");
        wire(
            &queue_button,
            |l, i| l.pair_queue(i),
            vec![
                MenuEntry::Action("Show the task queue (Ctrl+Shift+Q)", |l, i| l.pair_queue(i)),
                MenuEntry::Setting("Hide progress windows automatically", "auto_hide_progress"),
                MenuEntry::Setting("Clear finished tasks automatically", "auto_clear_finished"),
            ],
            5,
        );
        let bookmarks_button = self.pair_bookmarks_button(row);
        strip.append(&bookmarks_button);
        let bookmark_entries = vec![
            MenuEntry::Action("Show pane pair bookmarks (Ctrl+Shift+B)", |l, i| l.show_pair_bookmarks(i)),
            MenuEntry::Action("Bookmark these two folders...", |l, i| {
                let row = l.rows.borrow().get(i).map(|p| p.row.clone());
                if let Some(row) = row {
                    l.bookmark_pair(&row);
                }
            }),
            MenuEntry::Action("Manage bookmarks...", |l, i| {
                if let Some(window) = l.window() {
                    crate::bookmarks_ui::manager(&ActionCtx::new(window, l, &l.state, i * 2));
                }
            }),
        ];
        items.borrow_mut().push((bookmarks_button.clone().upcast(), 2, bookmark_entries[0].clone()));
        self.add_button_menu(row, bookmarks_button.upcast_ref(), bookmark_entries);
        // Shown instead of the buttons that do not fit.
        let more = button(&["view-more-symbolic"], "More actions of this pair");
        more.set_visible(false);
        {
            let (weak_layout, weak_row, fold) = (Rc::downgrade(self), row.downgrade(), Rc::new(items.borrow().clone()));
            more.connect_clicked(move |button| {
                let (Some(layout), Some(row)) = (weak_layout.upgrade(), weak_row.upgrade()) else { return };
                let entries: Vec<MenuEntry> = fold.iter().filter(|(w, _, e)| !w.is_visible() && !matches!(e, MenuEntry::Separator)).map(|(_, _, e)| e.clone()).collect();
                let (x, y) = (button.width() as f64 / 2.0, button.height() as f64 / 2.0);
                layout.popup_menu(&row, button.upcast_ref(), x, y, &entries);
            });
        }
        // Right click on the empty part of the strip: the pair menu (the buttons have their own).
        self.add_pair_menu_gesture(row, strip.upcast_ref(), false);
        let fit = Rc::new(StripFit { items: items.into_inner(), more, heights: RefCell::default(), height: Cell::new(-1), spacing: strip.spacing() });
        (strip, queue_button, bookmarks_button, fit)
    }

    /// The star on the sash: a menu of the pane pair bookmarks.
    fn pair_bookmarks_button(self: &Rc<Self>, row: &gtk::Paned) -> gtk::MenuButton {
        let button = gtk::MenuButton::new();
        // Two panes and a star: not the same glyph as the favorites star in the tab row.
        let glyphs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        glyphs.set_halign(gtk::Align::Center);
        for name in ["view-dual-symbolic", "starred-symbolic"] {
            let image = gtk::Image::from_icon_name(name);
            image.set_pixel_size(14);
            glyphs.append(&image);
        }
        button.set_child(Some(&glyphs));
        button.set_tooltip_text(Some("Pane pair bookmarks (Ctrl+Shift+B)"));
        button.set_focusable(false);
        button.set_focus_on_click(false);
        button.add_css_class("flat");
        let (weak_layout, weak_row) = (Rc::downgrade(self), row.downgrade());
        button.set_create_popup_func(move |button| {
            if let (Some(layout), Some(row)) = (weak_layout.upgrade(), weak_row.upgrade()) {
                button.set_popover(Some(&layout.pair_bookmarks_popover(&row)));
            }
        });
        button
    }

    /// The popover of the sash star (for tests).
    pub fn pair_bookmarks_popover_for_test(self: &Rc<Self>, row: &gtk::Paned) -> gtk::Popover {
        self.pair_bookmarks_popover(row)
    }

    /// Entries: click = open in the current tabs (Ctrl: new tabs, Shift: new program instance),
    /// plus one icon button per other way to open it.
    fn pair_bookmarks_popover(self: &Rc<Self>, row: &gtk::Paned) -> gtk::Popover {
        let popover = gtk::Popover::new();
        self.restore_focus_when_closed(&popover);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let pairs = self.state.bookmarks.borrow().pairs.clone();
        let shown = |folder: &str| core_tools::address::display_address(Path::new(folder));
        for bookmark in pairs {
            let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            let item = gtk::Button::with_label(&bookmark.name);
            item.add_css_class("flat");
            item.set_hexpand(true);
            item.set_tooltip_text(Some(&format!(
                "{}  |  {}\nClick: open in the current tabs. Ctrl+click: in new tabs. Shift+click: in a new program instance.",
                shown(&bookmark.left),
                shown(&bookmark.right)
            )));
            if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
                child.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                child.set_max_width_chars(36);
            }
            let open = {
                let (weak_layout, weak_row, popover, bookmark) =
                    (Rc::downgrade(self), row.downgrade(), popover.clone(), bookmark.clone());
                move |mode: PairOpen| {
                    popover.popdown();
                    let (weak_layout, weak_row, bookmark) = (weak_layout.clone(), weak_row.clone(), bookmark.clone());
                    glib::idle_add_local_once(move || {
                        let (Some(layout), Some(row)) = (weak_layout.upgrade(), weak_row.upgrade()) else { return };
                        layout.open_pair_bookmark(&row, mode, &bookmark.left, &bookmark.right);
                    });
                }
            };
            {
                let open = open.clone();
                item.connect_clicked(move |button| {
                    let state = button
                        .display()
                        .default_seat()
                        .and_then(|seat| seat.keyboard())
                        .map(|keyboard| keyboard.modifier_state())
                        .unwrap_or_else(gdk::ModifierType::empty);
                    open(PairOpen::from_modifiers(state));
                });
            }
            line.append(&item);
            for (icons, tip, mode) in [
                (&["tab-new-symbolic"][..], "Open in new tabs of this pair", PairOpen::NewTabs),
                (&["list-add-symbolic", "go-up-symbolic"][..], "Open as a new pair above", PairOpen::Above),
                (&["list-add-symbolic", "go-down-symbolic"][..], "Open as a new pair below", PairOpen::Below),
                (&["window-new-symbolic"][..], "Open in a new program instance", PairOpen::NewInstance),
            ] {
                let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                for name in icons {
                    let image = gtk::Image::from_icon_name(name);
                    image.set_pixel_size(14);
                    content.append(&image);
                }
                let button = gtk::Button::new();
                button.set_child(Some(&content));
                button.add_css_class("flat");
                button.set_focusable(false);
                button.set_tooltip_text(Some(tip));
                let open = open.clone();
                button.connect_clicked(move |_| open(mode));
                line.append(&button);
            }
            list.append(&line);
        }
        if list.first_child().is_none() {
            let none = gtk::Label::new(Some("No pane pair bookmarks yet"));
            none.add_css_class("dim-label");
            none.set_margin_top(6);
            none.set_margin_bottom(6);
            none.set_margin_start(10);
            none.set_margin_end(10);
            list.append(&none);
        }
        list.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let footer = |title: &str, action: Box<dyn Fn()>| {
            let item = gtk::Button::with_label(title);
            item.add_css_class("flat");
            if let Some(child) = item.child().and_downcast::<gtk::Label>() {
                child.set_xalign(0.0);
            }
            let popover = popover.clone();
            item.connect_clicked(move |_| {
                popover.popdown();
                action();
            });
            list.append(&item);
        };
        {
            let (weak_layout, weak_row) = (Rc::downgrade(self), row.downgrade());
            footer("Bookmark this pair of folders", Box::new(move || {
                let (Some(layout), Some(row)) = (weak_layout.upgrade(), weak_row.upgrade()) else { return };
                layout.bookmark_pair(&row);
            }));
        }
        {
            let weak_layout = Rc::downgrade(self);
            footer("Bookmarks manager...", Box::new(move || {
                let weak_layout = weak_layout.clone();
                glib::idle_add_local_once(move || {
                    if let Some(window) = weak_layout.upgrade().and_then(|l| l.window()) {
                        gio::prelude::ActionGroupExt::activate_action(&window, "bookmarks", None);
                    }
                });
            }));
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(380)
            .min_content_width(320)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        popover.set_child(Some(&scroll));
        popover
    }

    fn window(&self) -> Option<gtk::ApplicationWindow> {
        self.root.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok())
    }

    fn pair_index(&self, row: &gtk::Paned) -> Option<usize> {
        self.rows.borrow().iter().position(|p| p.row == *row)
    }

    /// Bookmarks the current folders of the pair of `row`; the name is "left | right" (renamed in
    /// the bookmarks manager).
    fn bookmark_pair(self: &Rc<Self>, row: &gtk::Paned) {
        let Some(index) = self.pair_index(row) else { return };
        let (left, right) = {
            let rows = self.rows.borrow();
            (rows[index].left.current().persistent_dir(), rows[index].right.current().persistent_dir())
        };
        let (left, right) = (left.to_string_lossy().into_owned(), right.to_string_lossy().into_owned());
        let Some(window) = self.window() else { return };
        let name = format!("{} | {}", tab_title_of(&left), tab_title_of(&right));
        let (state, parent) = (self.state.clone(), window.clone());
        ops_ui::ask_text(&window, "Bookmark this pair of folders", "Name of the bookmark:", &name, move |name| {
            if state.bookmarks.borrow_mut().add_pair(&name, &left, &right) {
                state.save_bookmarks();
            } else {
                ops_ui::show_info(&parent, "Not bookmarked", "The name is empty or already used by another pane pair bookmark.");
            }
        });
    }

    /// Opens the folders of a pane pair bookmark relative to the pair of `row`.
    pub fn open_pair_bookmark(self: &Rc<Self>, row: &gtk::Paned, mode: PairOpen, left: &str, right: &str) {
        if let Some(index) = self.pair_index(row) {
            self.open_pair_at(index, mode, left, right);
        }
    }

    /// Like `open_pair_bookmark`, for pair number `index`.
    pub fn open_pair_at(self: &Rc<Self>, index: usize, mode: PairOpen, left: &str, right: &str) {
        if index >= self.rows.borrow().len() {
            return;
        }
        let (left_pane, right_pane) = {
            let rows = self.rows.borrow();
            (rows[index].left.clone(), rows[index].right.clone())
        };
        match mode {
            PairOpen::CurrentTabs => {
                left_pane.current().open_text(left);
                right_pane.current().open_text(right);
                left_pane.current().view.grab_focus();
            }
            PairOpen::NewTabs => {
                if left_pane.tab_count() < core_config::MAX_TABS && right_pane.tab_count() < core_config::MAX_TABS {
                    right_pane.add_tab(PathBuf::from(right));
                    left_pane.add_tab(PathBuf::from(left));
                } else if let Some(window) = self.window() {
                    ops_ui::show_info(&window, "Too many tabs", &format!("At most {} tabs per pane are supported.", core_config::MAX_TABS));
                }
            }
            PairOpen::Above | PairOpen::Below => {
                let at = if mode == PairOpen::Above { index } else { index + 1 };
                if !self.add_pair_at(at, PathBuf::from(left), PathBuf::from(right)) {
                    if let Some(window) = self.window() {
                        ops_ui::show_info(&window, "Maximum number of pairs reached", &format!("At most {} pairs are supported.", MAX_PAIRS));
                    }
                }
            }
            PairOpen::NewInstance => {
                if let Err(e) = self.state.spawn_instance(left, right) {
                    if let Some(window) = self.window() {
                        ops_ui::show_error(&window, &format!("Cannot start another instance: {e}"));
                    }
                }
            }
        }
    }

    /// Makes `button` run `f(layout, index of the pair of `row`)` when clicked, after the click
    /// handler has returned (the pair may be destroyed by it).
    fn connect_pair_action(self: &Rc<Self>, row: &gtk::Paned, button: &gtk::Button, f: fn(&Rc<Layout>, usize)) {
        let (weak_layout, weak_row) = (Rc::downgrade(self), row.downgrade());
        button.connect_clicked(move |_| {
            let (weak_layout, weak_row) = (weak_layout.clone(), weak_row.clone());
            glib::idle_add_local_once(move || {
                let (Some(layout), Some(row)) = (weak_layout.upgrade(), weak_row.upgrade()) else { return };
                let index = layout.rows.borrow().iter().position(|p| p.row == row);
                if let Some(index) = index {
                    f(&layout, index);
                }
            });
        });
    }

    /// Right click on `widget` (the sash of `row`, or the button strip on it) opens the pair menu.
    fn add_pair_menu_gesture(self: &Rc<Self>, row: &gtk::Paned, widget: &gtk::Widget, check_sash: bool) {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (weak_layout, weak_row) = (Rc::downgrade(self), row.downgrade());
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(layout), Some(row), Some(anchor)) = (weak_layout.upgrade(), weak_row.upgrade(), gesture.widget()) else { return };
            if check_sash && !is_on_sash(&row, x, y) {
                return;
            }
            // A button of the strip opens its own menu.
            let on_button = anchor
                .pick(x, y, gtk::PickFlags::DEFAULT)
                .is_some_and(|w| w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() || w.ancestor(gtk::Button::static_type()).is_some_and(|b| b.is_ancestor(&anchor)));
            if !check_sash && on_button {
                return;
            }
            gesture.set_state(gtk::EventSequenceState::Claimed);
            layout.pair_menu(&row, &anchor, x, y);
        });
        widget.add_controller(click);
    }

    /// The menu for the pair of `row`, opened at (x, y) of `anchor`.
    pub fn pair_menu(self: &Rc<Self>, row: &gtk::Paned, anchor: &gtk::Widget, x: f64, y: f64) {
        let entries = vec![MenuEntry::Action(PAIR_ABOVE, |l, i| l.pair_add(i, true)), MenuEntry::Action(PAIR_BELOW, |l, i| l.pair_add(i, false)), MenuEntry::ClosePair];
        self.popup_menu(row, anchor, x, y, &entries);
    }

    /// Right click on `widget` (a button of the strip of `row`) opens a menu of `entries`.
    fn add_button_menu(self: &Rc<Self>, row: &gtk::Paned, widget: &gtk::Widget, entries: Vec<MenuEntry>) {
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        let (weak_layout, weak_row) = (Rc::downgrade(self), row.downgrade());
        click.connect_pressed(move |gesture, _, x, y| {
            let (Some(layout), Some(row), Some(anchor)) = (weak_layout.upgrade(), weak_row.upgrade(), gesture.widget()) else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            layout.popup_menu(&row, &anchor, x, y, &entries);
        });
        widget.add_controller(click);
    }

    /// A menu for the pair of `row` at (x, y) of `anchor`: actions run on that pair, settings are
    /// check boxes that change the setting at once.
    fn popup_menu(self: &Rc<Self>, row: &gtk::Paned, anchor: &gtk::Widget, x: f64, y: f64, entries: &[MenuEntry]) {
        // Parented to the layout, which outlives every pair (a pair may be closed by the menu).
        let popover = gtk::Popover::new();
        popover.set_parent(&self.root);
        popover.set_has_arrow(false);
        let at = anchor.compute_point(&self.root, &gtk::graphene::Point::new(x as f32, y as f32));
        let at = at.map_or((x as i32, y as i32), |p| (p.x() as i32, p.y() as i32));
        popover.set_pointing_to(Some(&gdk::Rectangle::new(at.0, at.1, 1, 1)));
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let mut had_setting = false;
        for entry in entries {
            match *entry {
                MenuEntry::Action(title, action) => menu.append(&self.menu_item(row, &popover, title, true, action)),
                MenuEntry::ClosePair => {
                    let enabled = self.rows.borrow().len() > 1;
                    menu.append(&self.menu_item(row, &popover, PAIR_CLOSE, enabled, |l, i| l.pair_close(i)));
                }
                MenuEntry::Setting(title, key) => {
                    if !had_setting {
                        menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
                        had_setting = true;
                    }
                    let check = gtk::CheckButton::with_label(title);
                    check.set_active(self.state.setting(key));
                    check.set_margin_start(6);
                    check.set_margin_end(6);
                    let (state, weak) = (self.state.clone(), Rc::downgrade(self));
                    check.connect_toggled(move |check| {
                        if let Err(message) = state.set_setting(key, check.is_active()) {
                            if let Some(window) = weak.upgrade().and_then(|l| l.window()) {
                                ops_ui::show_error(&window, &message);
                            }
                        }
                    });
                    menu.append(&check);
                }
                MenuEntry::Separator => {}
            }
        }
        popover.set_child(Some(&menu));
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        self.restore_focus_when_closed(&popover);
        popover.popup();
    }

    fn menu_item(self: &Rc<Self>, row: &gtk::Paned, popover: &gtk::Popover, title: &str, enabled: bool, action: fn(&Rc<Layout>, usize)) -> gtk::Button {
        let item = gtk::Button::with_label(title);
        item.add_css_class("flat");
        item.set_sensitive(enabled);
        if let Some(label) = item.child().and_downcast::<gtk::Label>() {
            label.set_xalign(0.0);
        }
        self.connect_pair_action(row, &item, action);
        let popover = popover.clone();
        item.connect_clicked(move |_| popover.popdown());
        item
    }

    /// Strip button: the task queue of pair `index`.
    fn pair_queue(self: &Rc<Self>, index: usize) {
        let (queue, button) = {
            let rows = self.rows.borrow();
            let Some(pair) = rows.get(index) else { return };
            (pair.queue.clone(), pair.queue_button.clone())
        };
        let popover = queue.show_popover(self.root.upcast_ref(), button.upcast_ref());
        self.restore_focus_when_closed(&popover);
    }

    /// Opens the task queue of pair `index` (keyboard shortcut).
    pub fn show_queue(self: &Rc<Self>, index: usize) {
        self.pair_queue(index);
    }

    /// Opens the pane pair bookmarks of pair `index` (keyboard shortcut).
    pub fn show_pair_bookmarks(self: &Rc<Self>, index: usize) {
        let button = self.rows.borrow().get(index).map(|p| p.bookmarks_button.clone());
        if let Some(button) = button {
            button.popup();
        }
    }

    /// When `popover` closes the keyboard focus goes back to the pane that had it (GTK would pick
    /// the first pane).
    fn restore_focus_when_closed(self: &Rc<Self>, popover: &gtk::Popover) {
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(layout) = weak.upgrade() {
                    // A dialog opened by the menu entry is another window with the focus: leave it.
                    let main_window = layout.window();
                    let in_main_window = main_window.as_ref().is_some_and(|w| w.is_active());
                    if in_main_window || main_window.is_none() {
                        let panes = layout.panes();
                        panes[layout.last_active().min(panes.len() - 1)].current().view.grab_focus();
                    }
                }
            });
        });
    }

    /// The task queue of the pair that pane `pane_index` belongs to.
    pub fn queue_for_pane(&self, pane_index: usize) -> Rc<TaskQueue> {
        let rows = self.rows.borrow();
        rows[(pane_index / 2).min(rows.len() - 1)].queue.clone()
    }

    /// Waiting and running tasks of all pairs.
    pub fn active_task_count(&self) -> usize {
        self.rows.borrow().iter().map(|p| p.queue.active_count()).sum()
    }

    /// Strip button: copy or move from the pane on `side` (0 = left) to the other one.
    fn pair_transfer(&self, index: usize, side: usize, action: &str) {
        let panes = self.panes();
        let Some(source) = panes.get(index * 2 + side) else { return };
        if self.is_hidden(index * 2 + side) {
            // Its selection cannot be seen: show it first, the user can then click again.
            return self.show_pane(index * 2 + side);
        }
        source.current().view.grab_focus();
        if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok()) {
            gio::prelude::ActionGroupExt::activate_action(&window, action, None);
        }
    }

    /// Strip button: a new pair above or below pair `index`, opened in the same folders.
    fn pair_add(self: &Rc<Self>, index: usize, above: bool) {
        let (left_dir, right_dir) = {
            let rows = self.rows.borrow();
            let Some(pair) = rows.get(index) else { return };
            (pair.left.current().persistent_dir(), pair.right.current().persistent_dir())
        };
        let at = if above { index } else { index + 1 };
        if !self.add_pair_at(at, left_dir, right_dir) {
            if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok()) {
                ops_ui::show_info(&window, "Maximum number of pairs reached", &format!("At most {} pairs are supported.", MAX_PAIRS));
            }
        }
    }

    /// Strip button: close pair `index`; the focus goes to the pair that took its place.
    fn pair_close(self: &Rc<Self>, index: usize) {
        if self.close_pair(index) {
            let panes = self.panes();
            self.focus_visible(index.min(panes.len() / 2 - 1) * 2);
        }
    }

    /// Re-creates the nested vertical dividers around the current rows.
    fn rebuild(&self) {
        // Detaching children from a paned that holds the focus makes GTK warn
        // ("gtk_paned_set_focus_child ... not child"); callers refocus afterwards.
        if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::Window>().ok()) {
            gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        }
        for divider in self.dividers.borrow().iter() {
            divider.set_start_child(None::<&gtk::Widget>);
            divider.set_end_child(None::<&gtk::Widget>);
        }
        while let Some(child) = self.root.first_child() {
            self.root.remove(&child);
        }
        let rows: Vec<gtk::Widget> = self.rows.borrow().iter().map(|p| p.outer.clone().upcast()).collect();
        let only_one = rows.len() <= 1;
        let _ = only_one;
        let mut dividers = Vec::new();
        let top = chain(&rows, &mut dividers);
        self.root.append(&top);
        *self.dividers.borrow_mut() = dividers;
    }

    /// After files were deleted or moved: every tab whose folder vanished goes
    /// to the nearest folder that still exists. Returns how many tabs moved.
    pub fn repair_missing_folders(&self) -> usize {
        self.panes()
            .iter()
            .flat_map(|pane| pane.tabs.borrow().clone())
            .filter(|tab| tab.repair_if_missing())
            .count()
    }

    /// After a setting that changes how every tab looks.
    pub fn refresh_titles(&self) {
        self.panes().iter().for_each(|p| p.refresh_titles());
    }

    pub fn set_compact(&self, compact: bool) {
        self.panes().iter().for_each(|p| p.set_compact(compact));
    }

    /// Highlights the pane that contains the window's focus widget. If the
    /// focus is elsewhere, the previous highlight stays.
    pub fn update_active(&self, window: &gtk::ApplicationWindow) {
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else { return };
        let panes = self.panes();
        let Some(active) = panes.iter().position(|p| focus.is_ancestor(&p.root) || focus == p.root) else {
            return;
        };
        self.show_pane(active);
        self.last_active.set(active);
        for (i, pane) in panes.iter().enumerate() {
            pane.set_active(i == active);
        }
    }

    /// The pane that most recently had the focus.
    pub fn last_active(&self) -> usize {
        self.last_active.get().min(self.rows.borrow().len() * 2 - 1)
    }

    /// Address bars that lost the keyboard focus drop text that was typed but
    /// never opened, so no bar shows a folder the pane is not in.
    pub fn revert_unfocused_addresses(&self, window: &gtk::ApplicationWindow) {
        let focus = gtk::prelude::GtkWindowExt::focus(window);
        for pane in self.panes() {
            for tab in pane.tabs.borrow().iter() {
                let editing = focus.as_ref().is_some_and(|f| f.is_ancestor(&tab.address) || *f == tab.address);
                if !editing {
                    tab.revert_address_text();
                }
            }
        }
    }

    /// All panes in Tab order.
    pub fn panes(&self) -> Vec<Rc<Pane>> {
        self.rows.borrow().iter().flat_map(|p| [p.left.clone(), p.right.clone()]).collect()
    }

    /// True if pane `index` is not shown because the sash is at its edge.
    pub fn is_hidden(&self, index: usize) -> bool {
        let side = if index % 2 == 0 { Side::Left } else { Side::Right };
        self.rows.borrow().get(index / 2).is_some_and(|p| hidden_side(&p.row) == Some(side))
    }

    /// Shows pane `index` again if it is hidden.
    pub fn show_pane(&self, index: usize) {
        if self.is_hidden(index) {
            if let Some(row) = self.row_paned(index / 2) {
                halve_row(&row);
            }
        }
    }

    /// Focuses pane `index`, or the other one of its pair if that one is hidden.
    pub fn focus_visible(&self, index: usize) {
        let index = if self.is_hidden(index) { index ^ 1 } else { index };
        if let Some(pane) = self.panes().get(index) {
            pane.current().view.grab_focus();
        }
    }

    /// The next visible pane after `from`, `step` = 1 forward or -1 backward (wraps around).
    pub fn next_visible(&self, from: usize, step: isize) -> usize {
        let count = self.rows.borrow().len() * 2;
        (1..count as isize)
            .map(|i| (from as isize + i * step).rem_euclid(count as isize) as usize)
            .find(|i| !self.is_hidden(*i))
            .unwrap_or(from)
    }

    /// When a pane of `row` gets hidden while it has the focus, the other one takes it.
    fn follow_hidden_pane(self: &Rc<Self>, row: &gtk::Paned) {
        for property in ["shrink-start-child", "shrink-end-child"] {
            let weak = Rc::downgrade(self);
            row.connect_notify_local(Some(property), move |row, _| {
                let Some(layout) = weak.upgrade() else { return };
                let active = layout.last_active();
                if layout.pair_index(row) == Some(active / 2) && layout.is_hidden(active) {
                    layout.focus_visible(active);
                }
            });
        }
    }

    /// The left/right divider of pair `index` (for tests).
    pub fn row_paned(&self, index: usize) -> Option<gtk::Paned> {
        self.rows.borrow().get(index).map(|p| p.row.clone())
    }

    /// The vertical divider `index`, outermost first (for tests).
    pub fn divider_paned(&self, index: usize) -> Option<gtk::Paned> {
        self.dividers.borrow().get(index).cloned()
    }

    /// Positions of the vertical dividers (outermost first).
    pub fn divider_positions(&self) -> Vec<i32> {
        self.dividers.borrow().iter().map(|d| d.position()).collect()
    }

    /// Position of the left/right divider of every pair.
    pub fn split_positions(&self) -> Vec<i32> {
        self.rows.borrow().iter().map(|p| p.row.position()).collect()
    }

    pub fn pair_count(&self) -> usize {
        self.rows.borrow().len()
    }

    pub fn snapshot(&self) -> Session {
        Session {
            pairs: self
                .rows
                .borrow()
                .iter()
                .map(|p| PairSession { left: p.left.snapshot(), right: p.right.snapshot() })
                .collect(),
        }
    }

    /// Inserts a new pair below pair `after`. False if the limit is reached.
    pub fn add_pair_below(self: &Rc<Self>, after: usize, left_dir: PathBuf, right_dir: PathBuf) -> bool {
        self.add_pair_at(after + 1, left_dir, right_dir)
    }

    /// Inserts a new pair at position `at` (0 = on top). False if the limit is reached.
    pub fn add_pair_at(self: &Rc<Self>, at: usize, left_dir: PathBuf, right_dir: PathBuf) -> bool {
        let count = self.rows.borrow().len();
        if count >= MAX_PAIRS {
            return false;
        }
        let left = Pane::new(left_dir, self.state.clone());
        let right = Pane::new(right_dir, self.state.clone());
        let pair = self.make_pair(left.clone(), right);
        let at = at.min(count);
        self.rows.borrow_mut().insert(at, pair);
        self.rebuild();
        self.schedule_equalize(Split::One(at));
        // Queued after the panes' own focus requests, so the new left pane wins.
        // Weak: if the pair is closed again before this runs (Ctrl+N, Ctrl+Shift+W
        // in quick succession), the closed pane must not be touched, and must not
        // be freed inside this callback.
        let weak = Rc::downgrade(&left);
        glib::idle_add_local_once(move || {
            if let Some(pane) = weak.upgrade() {
                pane.current().focus_list_if_in_window();
            }
        });
        true
    }

    /// Replaces all pairs by those of `session` (already sanitized). Refused (false) while tasks run.
    pub fn replace_session(self: &Rc<Self>, session: &Session) -> bool {
        if self.active_task_count() > 0 || session.pairs.is_empty() {
            return false;
        }
        if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::Window>().ok()) {
            gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        }
        for pair in self.rows.borrow().iter() {
            pair.left.empty();
            pair.right.empty();
        }
        let old: Vec<Pair> = self.rows.borrow_mut().drain(..).collect();
        for pair in &session.pairs {
            let left = Pane::from_session(&pair.left, self.state.clone());
            let right = Pane::from_session(&pair.right, self.state.clone());
            let pair = self.make_pair(left, right);
            self.rows.borrow_mut().push(pair);
        }
        self.rebuild();
        for pair in old {
            pair.outer.set_child(None::<&gtk::Widget>);
            pair.row.set_start_child(None::<&gtk::Widget>);
            pair.row.set_end_child(None::<&gtk::Widget>);
        }
        self.schedule_equalize(Split::All);
        let first = self.panes()[0].clone();
        glib::idle_add_local_once(move || first.current().focus_list_if_in_window());
        true
    }

    /// Removes pair `index`. The last pair cannot be removed.
    pub fn close_pair(self: &Rc<Self>, index: usize) -> bool {
        if self.rows.borrow().len() <= 1 || index >= self.rows.borrow().len() {
            return false;
        }
        if self.rows.borrow()[index].queue.active_count() > 0 {
            if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::ApplicationWindow>().ok()) {
                ops_ui::show_info(&window, "Tasks are still running", "Wait for the tasks of this pair or cancel them (button on the sash), then close it.");
            }
            return false;
        }
        // Tear the closed pair down while it is still part of the window: take the
        // focus away and empty its notebooks, so that GTK updates its focus
        // bookkeeping with a valid root. Freeing a notebook that was detached
        // with pages (and stale focus pointers) inside makes GTK assert.
        if let Some(window) = self.root.root().and_then(|r| r.downcast::<gtk::Window>().ok()) {
            gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        }
        {
            let rows = self.rows.borrow();
            for pane in [&rows[index].left, &rows[index].right] {
                pane.empty();
            }
        }
        let closed = self.rows.borrow_mut().remove(index);
        self.rebuild();
        closed.outer.set_child(None::<&gtk::Widget>);
        closed.row.set_start_child(None::<&gtk::Widget>);
        closed.row.set_end_child(None::<&gtk::Widget>);
        self.schedule_equalize(Split::None);
        true
    }

    /// Applies the equal heights and 50:50 splits right now (needs a known size).
    pub fn equalize_now(&self) {
        self.equalize(Split::All);
    }

    /// Gives every row the same height (and new rows a 50:50 split) once the
    /// widgets have a size; retries for about 2.4 s.
    fn schedule_equalize(self: &Rc<Self>, split: Split) {
        let weak = Rc::downgrade(self);
        let mut tries = 0;
        glib::timeout_add_local(Duration::from_millis(60), move || {
            let Some(layout) = weak.upgrade() else { return glib::ControlFlow::Break };
            tries += 1;
            if layout.root.height() > 0 && layout.root.width() > 0 {
                layout.equalize(split);
                glib::ControlFlow::Break
            } else if tries > 40 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    fn equalize(&self, split: Split) {
        let rows = self.rows.borrow();
        let count = rows.len() as i32;
        if count > 1 {
            let row_height = self.root.height() / count;
            for divider in self.dividers.borrow().iter() {
                divider.set_position(row_height);
            }
        }
        for (i, pair) in rows.iter().enumerate() {
            let reset = match split {
                Split::None => false,
                Split::All => true,
                Split::One(index) => index == i,
            };
            // A row is as wide as the layout; the row itself may not be laid out yet.
            if reset && self.root.width() > 0 {
                place_sash(&pair.row, half_position(self.root.width()), None);
            }
        }
    }
}

/// The next vertical divider inside `widget`, if it is one (rows are nested:
/// divider i has row i as start child and either row i+1 or divider i+1 as end child).
fn nested_divider(widget: Option<gtk::Widget>) -> Option<gtk::Paned> {
    widget?.downcast::<gtk::Paned>().ok().filter(|p| p.orientation() == gtk::Orientation::Vertical)
}

/// Makes the pair above and the pair below a vertical sash equally tall,
/// leaving all other rows as they are.
///
/// A paned rescales its stored position in proportion whenever its own size
/// changes. Shrinking or growing the area below this sash therefore moves
/// every divider below it. To end up with the intended sizes, each of those
/// dividers gets the position that the rescaling turns into the wanted one.
fn halve_around_sash(divider: &gtk::Paned) {
    let (Some(start), Some(end)) = (divider.start_child(), divider.end_child()) else { return };
    let next = nested_divider(Some(end.clone()));
    let above = start.height();
    let below = match &next {
        Some(next) => next.start_child().map_or(0, |c| c.height()),
        None => end.height(),
    };
    let (Some(a), Some(b)) = (start.compute_bounds(divider), end.compute_bounds(divider)) else { return };
    let sash = ((b.y() - (a.y() + a.height())).round() as i32).max(0);
    if above <= 0 || below <= 0 {
        return;
    }
    let half = (above + below) / 2;

    // Dividers below this one, with the size and position they have now.
    let mut below_dividers = Vec::new();
    let mut cursor = next;
    while let Some(p) = cursor {
        cursor = nested_divider(p.end_child());
        below_dividers.push((p.height(), p.position(), p));
    }

    divider.set_position(half);
    // Size that the first divider below will have after this change.
    let mut new_total = divider.height() - half - sash;
    for (i, (old_total, old_position, paned)) in below_dividers.iter().enumerate() {
        // The first one must end up at `half`, the others where they are.
        let wanted = if i == 0 { half } else { *old_position };
        let to_set = if *old_total > 0 && new_total > 0 {
            (wanted as f64 * *old_total as f64 / new_total as f64).round() as i32
        } else {
            wanted
        };
        paned.set_position(to_set);
        new_total = new_total - wanted - sash;
    }
}

/// `row0 / (row1 / (row2 ...))` as nested vertical paned widgets.
fn chain(rows: &[gtk::Widget], dividers: &mut Vec<gtk::Paned>) -> gtk::Widget {
    match rows {
        [] => gtk::Box::new(gtk::Orientation::Vertical, 0).upcast(),
        [only] => only.clone(),
        [first, rest @ ..] => {
            let divider = gtk::Paned::new(gtk::Orientation::Vertical);
            divider.set_resize_start_child(true);
            divider.set_resize_end_child(true);
            divider.set_shrink_start_child(false);
            divider.set_shrink_end_child(false);
            divider.set_vexpand(true);
            // Double click: the two panes next to the sash get equal heights.
            add_sash_reset(&divider, halve_around_sash);
            divider.set_start_child(Some(first));
            dividers.push(divider.clone());
            let inner = chain(rest, dividers);
            divider.set_end_child(Some(&inner));
            divider.upcast()
        }
    }
}

/// Typing letters in the list jumps to the first name that starts with them.
fn add_type_ahead(view: &gtk::ColumnView, selection: &gtk::MultiSelection) {
    let typed = Rc::new(RefCell::new((String::new(), Instant::now())));
    let selection = selection.clone();
    let view_weak = view.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| {
        let modifiers = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
        if state.intersects(modifiers) {
            return glib::Propagation::Proceed;
        }
        let Some(ch) = key.to_unicode() else { return glib::Propagation::Proceed };
        let mut typed = typed.borrow_mut();
        if typed.1.elapsed() > Duration::from_millis(1000) {
            typed.0.clear();
        }
        // Space still toggles selection unless it continues a word.
        if ch.is_control() || (ch.is_whitespace() && typed.0.is_empty()) {
            return glib::Propagation::Proceed;
        }
        typed.0.extend(ch.to_lowercase());
        typed.1 = Instant::now();
        let needle = typed.0.clone();
        drop(typed);

        let hit = (0..selection.n_items()).find(|&i| {
            selection
                .item(i)
                .and_downcast::<gio::FileInfo>()
                .is_some_and(|info| info.display_name().to_lowercase().starts_with(&needle))
        });
        if let (Some(i), Some(view)) = (hit, view_weak.upgrade()) {
            selection.select_item(i, true);
            view.scroll_to(i, None, gtk::ListScrollFlags::FOCUS | gtk::ListScrollFlags::SELECT, None);
        }
        glib::Propagation::Stop
    });
    view.add_controller(keys);
}

/// Directories first, then case-insensitive by display name.
/// Orders two rows by column 0 (name), 1 (size) or 2 (modified). Folders stay before files in
/// both directions; ties fall back to the name, ascending.
fn compare_by(a: &glib::Object, b: &glib::Object, column: usize, descending: bool) -> gtk::Ordering {
    let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>())
    else {
        return gtk::Ordering::Equal;
    };
    let row = |info: &gio::FileInfo| core_app::listing::Row {
        folder: is_folder_like(info),
        name: info.display_name().to_string(),
        size: info.size(),
        modified: info.modification_date_time().map(|t| t.to_unix()),
    };
    core_app::listing::compare_rows(&row(a), &row(b), column, descending).into()
}

/// A folder, or an entry that opens like one (a share in the list of a server).
fn is_folder_like(info: &gio::FileInfo) -> bool {
    matches!(info.file_type(), gio::FileType::Directory | gio::FileType::Mountable | gio::FileType::Shortcut)
}

fn size_text(info: &gio::FileInfo) -> String {
    if is_folder_like(info) {
        String::new()
    } else {
        glib::format_size(info.size() as u64).to_string()
    }
}

fn modified_text(info: &gio::FileInfo) -> String {
    info.modification_date_time()
        .and_then(|dt| dt.format("%Y-%m-%d %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Name of the row that goes one level up.
const PARENT_ROW: &str = "..";

use core_app::listing::{diff_listing, disk_listing};

/// The file name of a list row: the name cell carries it as its widget name (see `text_column`).
fn row_name_below(widget: &gtk::Widget) -> Option<String> {
    if let Some(name) = widget.widget_name().strip_prefix(ROW_NAME_PREFIX) {
        return Some(name.to_owned());
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if let Some(name) = row_name_below(&c) {
            return Some(name);
        }
        child = c.next_sibling();
    }
    None
}

const ROW_NAME_PREFIX: &str = "mpfm-row:";

fn is_parent_row(info: &gio::FileInfo) -> bool {
    info.name().as_os_str() == PARENT_ROW
}

/// Edge of a thumbnail in the list and of the picture loaded for the preview.
const THUMB_SIZE: i32 = 64;
const PREVIEW_SIZE: i32 = 1600;

fn info_mtime(info: &gio::FileInfo) -> i64 {
    info.modification_date_time().map_or(0, |t| t.to_unix())
}

/// Full path of `info` when it is a picture the preview/thumbnails can load.
fn image_path(tab: &Tab, info: &gio::FileInfo) -> Option<PathBuf> {
    if tab.is_virtual() || is_parent_row(info) || is_folder_like(info) {
        return None;
    }
    let content_type = info.attribute_string("standard::fast-content-type")?;
    content_type.starts_with("image/").then(|| tab.cwd.borrow().join(info.name()))
}

type TextureKey = (PathBuf, i32, i64);

/// Decodes `path` scaled to fit `size` in a worker thread and hands the texture to `done` (None if
/// it cannot be decoded). Recent results are kept.
fn load_texture(path: PathBuf, size: i32, mtime: i64, done: impl FnOnce(Option<gdk::Texture>) + 'static) {
    thread_local! {
        static CACHE: RefCell<HashMap<TextureKey, gdk::Texture>> = RefCell::default();
    }
    let key = (path.clone(), size, mtime);
    if let Some(texture) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        done(Some(texture));
        return;
    }
    glib::spawn_future_local(async move {
        let decoded = gio::spawn_blocking(move || {
            let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, size, size, true).ok()?;
            let pixbuf = pixbuf.apply_embedded_orientation().unwrap_or(pixbuf);
            Some((pixbuf.width(), pixbuf.height(), pixbuf.rowstride() as usize, pixbuf.has_alpha(), pixbuf.read_pixel_bytes().to_vec()))
        })
        .await
        .ok()
        .flatten();
        let texture = decoded.map(|(w, h, stride, alpha, bytes)| {
            let format = if alpha { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
            gdk::MemoryTexture::new(w, h, format, &glib::Bytes::from_owned(bytes), stride).upcast::<gdk::Texture>()
        });
        if let Some(texture) = &texture {
            CACHE.with(|c| {
                let mut c = c.borrow_mut();
                if c.len() >= 300 {
                    c.clear();
                }
                c.insert(key, texture.clone());
            });
        }
        done(texture);
    });
}

/// The icon of a file: a folder, or the icon of its type (by file name; cached per type).
fn icon_for(info: &gio::FileInfo) -> gio::Icon {
    thread_local! {
        static ICONS: RefCell<std::collections::HashMap<String, gio::Icon>> = RefCell::default();
    }
    if is_parent_row(info) {
        return gio::ThemedIcon::new("go-up-symbolic").upcast();
    }
    if is_folder_like(info) {
        return gio::ThemedIcon::new("folder").upcast();
    }
    let Some(content_type) = info.attribute_string("standard::fast-content-type") else {
        return gio::ThemedIcon::new("text-x-generic").upcast();
    };
    ICONS.with(|cache| {
        cache.borrow_mut().entry(content_type.to_string()).or_insert_with(|| gio::content_type_get_icon(&content_type)).clone()
    })
}

fn text_column(
    title: &str,
    expand: bool,
    with_icon: bool,
    class: Option<&'static str>,
    align_end: bool,
    text: impl Fn(&gio::FileInfo) -> String + 'static,
    on_context: Rc<dyn Fn(Option<u32>, &gtk::Widget, f64, f64)>,
    tab: Rc<RefCell<Weak<Tab>>>,
    thumbs: Rc<Cell<bool>>,
) -> gtk::ColumnViewColumn {
    let tab_for_bind = tab.clone();
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let label = gtk::Label::new(None);
        label.set_xalign(if align_end { 1.0 } else { 0.0 });
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_hexpand(true);
        if let Some(class) = class {
            label.add_css_class(class);
        }
        let cell: gtk::Widget = if with_icon {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let image = gtk::Image::new();
            image.set_pixel_size(16);
            row.append(&image);
            row.append(&label);
            row.upcast()
        } else {
            label.upcast()
        };
        // Right click (on release, so that a right-button drag can start on the row): the list item
        // is only referenced weakly (the cell belongs to it).
        let weak_item = item.downgrade();
        let on_context = on_context.clone();
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_SECONDARY);
        click.connect_released(move |gesture, _, x, y| {
            if let (Some(item), Some(widget)) = (weak_item.upgrade(), gesture.widget()) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                on_context(Some(item.position()), &widget, x, y);
            }
        });
        cell.add_controller(click);
        crate::dnd::install_row(&cell, item.downgrade(), tab.clone());
        item.set_child(Some(&cell));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let (Some(info), Some(cell)) = (item.item().and_downcast::<gio::FileInfo>(), item.child()) else { return };
        let label = if with_icon {
            cell.set_widget_name(&format!("{ROW_NAME_PREFIX}{}", info.name().to_string_lossy()));
            if let Some(image) = cell.first_child().and_downcast::<gtk::Image>() {
                image.set_from_gicon(&icon_for(&info));
                let tab = tab_for_bind.borrow().upgrade();
                let photo = if thumbs.get() { tab.as_ref().and_then(|t| image_path(t, &info)) } else { None };
                image.set_pixel_size(if thumbs.get() { THUMB_SIZE } else { 16 });
                if let Some(path) = photo {
                    let (weak_item, name) = (item.downgrade(), info.name());
                    let weak_image = image.downgrade();
                    load_texture(path, THUMB_SIZE, info_mtime(&info), move |texture| {
                        let (Some(item), Some(image), Some(texture)) = (weak_item.upgrade(), weak_image.upgrade(), texture) else { return };
                        // The row may have been bound to another file meanwhile.
                        if item.item().and_downcast::<gio::FileInfo>().is_some_and(|i| i.name() == name) {
                            image.set_paintable(Some(&texture));
                        }
                    });
                }
            }
            cell.last_child().and_downcast::<gtk::Label>()
        } else {
            cell.downcast::<gtk::Label>().ok()
        };
        if let Some(label) = label {
            label.set_text(&text(&info));
        }
    });
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    column.set_expand(expand);
    column
}

#[cfg(test)]
mod tests {
    #[test]
    fn pair_bookmark_modifiers_pick_the_way_to_open() {
        use super::PairOpen;
        use gtk::gdk;
        let none = gdk::ModifierType::empty();
        assert_eq!(PairOpen::from_modifiers(none), PairOpen::CurrentTabs);
        assert_eq!(PairOpen::from_modifiers(gdk::ModifierType::CONTROL_MASK), PairOpen::NewTabs);
        assert_eq!(PairOpen::from_modifiers(gdk::ModifierType::SHIFT_MASK), PairOpen::NewInstance);
    }

    #[test]
    fn tab_captions_follow_the_setting_and_the_platform() {
        use super::{folder_name_of, status_text, tab_caption};
        assert_eq!(tab_caption("/home/me/docs", false, false), "docs");
        assert_eq!(tab_caption("/home/me/docs", true, false), "/home/me/docs");
        assert_eq!(folder_name_of(r"C:\Users\me\docs", true), "docs");
        assert_eq!(folder_name_of(r"C:\Users\me\docs\", true), "docs");
        assert_eq!(folder_name_of(r"C:\", true), r"C:\");
        assert_eq!(folder_name_of(r"\\srv\share\dir", true), "dir");
        assert_eq!(folder_name_of("D:/data/x", true), "x");
        // On Linux a backslash is part of a name.
        assert_eq!(folder_name_of(r"/tmp/a\b", false), r"a\b");
        assert_eq!(status_text(42, 0, 0, None), "42 items");
        assert_eq!(status_text(1, 0, 0, None), "1 item");
        assert!(status_text(42, 3, 0, Some(2_000_000_000)).starts_with("3 of 42 selected, "));
    }

    #[test]
    fn tab_titles_use_the_last_folder_name() {
        use super::tab_title_of;
        assert_eq!(tab_title_of("/home/me/docs"), "docs");
        assert_eq!(tab_title_of("/"), "/");
        assert_eq!(tab_title_of("smb://srv/share"), "share");
        assert_eq!(tab_title_of("smb://srv/"), "srv");
    }
}
