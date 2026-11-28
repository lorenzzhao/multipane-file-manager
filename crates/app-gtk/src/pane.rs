//! Panes, tabs and the shared application state.

use crate::{ops_ui, tools_ui};
use core_config::{Bookmarks, Config};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::size,standard::is-hidden,time::modified";

/// State shared by all panes and dialogs.
pub struct AppState {
    pub config: Config,
    pub show_hidden: Cell<bool>,
    pub bookmarks: RefCell<Bookmarks>,
    bookmarks_path: Option<PathBuf>,
    archive_root: PathBuf,
    archive_counter: Cell<u32>,
}

impl AppState {
    pub fn new(config: Config) -> Rc<Self> {
        let bookmarks_path = Bookmarks::default_path();
        let bookmarks = bookmarks_path.as_deref().map(Bookmarks::load).unwrap_or_default();
        let cache_base = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
            .unwrap_or_else(std::env::temp_dir);
        let archives = cache_base.join(core_config::APP_DIR).join("archives");
        remove_stale_archive_dirs(&archives);
        Rc::new(AppState {
            show_hidden: Cell::new(config.show_hidden),
            config,
            bookmarks: RefCell::new(bookmarks),
            bookmarks_path,
            archive_root: archives.join(std::process::id().to_string()),
            archive_counter: Cell::new(0),
        })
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

    /// Fresh folder (named like the archive) to extract an archive into for browsing.
    pub fn new_archive_dir(&self, archive: &Path) -> std::io::Result<PathBuf> {
        let n = self.archive_counter.get() + 1;
        self.archive_counter.set(n);
        let dir = self.archive_root.join(n.to_string()).join(archive.file_name().unwrap_or_default());
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    pub fn shutdown(&self) {
        self.save_bookmarks();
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
    pub panes: Vec<Rc<Pane>>,
    pub state: Rc<AppState>,
    pub active: usize,
}

impl ActionCtx {
    pub fn src(&self) -> Rc<Tab> {
        self.panes[self.active].current()
    }

    pub fn dst(&self) -> Rc<Tab> {
        self.panes[(self.active + 1) % self.panes.len()].current()
    }
}

/// Opens a file with the default application (or asks which one).
pub fn open_with_default(window: &gtk::ApplicationWindow, path: &Path, always_ask: bool) {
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

/// One folder view (a tab inside a pane).
pub struct Tab {
    pub root: gtk::Box,
    pub title: gtk::Label,
    pub view: gtk::ColumnView,
    label: gtk::Label,
    list: gtk::DirectoryList,
    filter: gtk::CustomFilter,
    filter_entry: gtk::SearchEntry,
    selection: gtk::MultiSelection,
    pub cwd: RefCell<PathBuf>,
    state: Rc<AppState>,
    /// While browsing an extracted archive: (extracted root, folder to return to).
    archive_origin: RefCell<Option<(PathBuf, PathBuf)>>,
}

impl Tab {
    fn new(start: PathBuf, state: Rc<AppState>) -> Rc<Self> {
        let list = gtk::DirectoryList::new(Some(ATTRIBUTES), Some(&gio::File::for_path(&start)));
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
        let sorted = gtk::SortListModel::new(Some(filtered), Some(gtk::CustomSorter::new(compare)));
        let selection = gtk::MultiSelection::new(Some(sorted));

        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.set_hexpand(true);
        view.set_vexpand(true);
        view.set_show_row_separators(false);
        view.append_column(&text_column("Name", true, |i| i.display_name().to_string()));
        view.append_column(&text_column("Size", false, size_text));
        view.append_column(&text_column("Modified", false, modified_text));
        add_type_ahead(&view, &selection);

        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        label.set_margin_start(6);
        label.set_margin_end(6);
        label.set_margin_top(4);
        label.set_margin_bottom(4);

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
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&label);
        root.append(&filter_entry);
        root.append(&scrolled);

        let title = gtk::Label::new(Some(&tab_title(&start)));
        title.set_max_width_chars(20);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let tab = Rc::new(Tab {
            root,
            title,
            view,
            label,
            list,
            filter,
            filter_entry,
            selection,
            cwd: RefCell::new(start.clone()),
            state,
            archive_origin: RefCell::new(None),
        });
        tab.label.set_text(&start.to_string_lossy());

        // Enter / double click opens a folder, an archive or a file.
        let weak = Rc::downgrade(&tab);
        tab.view.connect_activate(move |view, position| {
            let Some(tab) = weak.upgrade() else { return };
            let info = view.model().and_then(|m| m.item(position)).and_downcast::<gio::FileInfo>();
            if let Some(info) = info {
                let path = tab.cwd.borrow().join(info.name());
                tab.activate_path(&path, info.file_type() == gio::FileType::Directory);
            }
        });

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

        tab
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

    pub fn navigate(&self, target: PathBuf) {
        self.list.set_file(Some(&gio::File::for_path(&target)));
        self.label.set_text(&target.to_string_lossy());
        self.title.set_text(&tab_title(&target));
        self.state.record_recent(&target);
        if self.filter_entry.is_visible() {
            self.filter_entry.set_text("");
        }
        *self.cwd.borrow_mut() = target;
    }

    /// Shows an extracted archive; Backspace at its root returns to `back`.
    pub fn enter_archive(&self, extracted: PathBuf, back: PathBuf) {
        *self.archive_origin.borrow_mut() = Some((extracted.clone(), back));
        self.navigate(extracted);
    }

    pub fn go_parent(&self) {
        let cwd = self.cwd.borrow().clone();
        let origin = self.archive_origin.borrow().clone();
        if let Some((root, back)) = origin {
            if cwd == root {
                *self.archive_origin.borrow_mut() = None;
                self.navigate(back);
                return;
            }
        }
        if let Some(parent) = cwd.parent() {
            self.navigate(parent.to_path_buf());
        }
    }

    /// Full paths of the selected rows, in display order.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let cwd = self.cwd.borrow();
        (0..self.selection.n_items())
            .filter(|&i| self.selection.is_selected(i))
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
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

fn tab_title(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".to_owned())
}

/// A pane: a notebook of tabs. Notebook page index == index in `tabs`.
pub struct Pane {
    pub root: gtk::Notebook,
    tabs: RefCell<Vec<Rc<Tab>>>,
    state: Rc<AppState>,
}

impl Pane {
    pub fn new(start: PathBuf, state: Rc<AppState>) -> Rc<Self> {
        let root = gtk::Notebook::new();
        root.set_scrollable(true);
        root.set_show_tabs(false);
        let pane = Rc::new(Pane { root, tabs: RefCell::new(Vec::new()), state });
        pane.add_tab(start);
        pane
    }

    pub fn add_tab(&self, path: PathBuf) {
        let tab = Tab::new(path, self.state.clone());
        let index = self.root.append_page(&tab.root, Some(&tab.title));
        self.tabs.borrow_mut().push(tab.clone());
        self.root.set_show_tabs(self.tabs.borrow().len() > 1);
        self.root.set_current_page(Some(index));
        // The page is only mapped after this call returns.
        glib::idle_add_local_once(move || {
            tab.view.grab_focus();
        });
    }

    fn current_index(&self) -> usize {
        let last = self.tabs.borrow().len().saturating_sub(1);
        (self.root.current_page().unwrap_or(0) as usize).min(last)
    }

    pub fn current(&self) -> Rc<Tab> {
        self.tabs.borrow()[self.current_index()].clone()
    }

    /// Closes the current tab; the last remaining tab is never closed.
    pub fn close_tab(&self) {
        if self.tabs.borrow().len() <= 1 {
            return;
        }
        let index = self.current_index();
        self.root.remove_page(Some(index as u32));
        self.tabs.borrow_mut().remove(index);
        self.root.set_show_tabs(self.tabs.borrow().len() > 1);
        self.current().view.grab_focus();
    }

    /// Switches tab by `step` (wraps around).
    pub fn cycle_tab(&self, step: isize) {
        let len = self.tabs.borrow().len() as isize;
        let next = (self.current_index() as isize + step).rem_euclid(len);
        self.root.set_current_page(Some(next as u32));
        self.current().view.grab_focus();
    }

    pub fn refilter(&self) {
        self.tabs.borrow().iter().for_each(|t| t.refilter());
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
fn compare(a: &glib::Object, b: &glib::Object) -> gtk::Ordering {
    let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>())
    else {
        return gtk::Ordering::Equal;
    };
    let a_dir = a.file_type() == gio::FileType::Directory;
    let b_dir = b.file_type() == gio::FileType::Directory;
    b_dir
        .cmp(&a_dir)
        .then_with(|| a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase()))
        .into()
}

fn size_text(info: &gio::FileInfo) -> String {
    if info.file_type() == gio::FileType::Directory {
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

fn text_column(
    title: &str,
    expand: bool,
    text: impl Fn(&gio::FileInfo) -> String + 'static,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
        if let (Some(info), Some(label)) = (
            item.item().and_downcast::<gio::FileInfo>(),
            item.child().and_downcast::<gtk::Label>(),
        ) {
            label.set_text(&text(&info));
        }
    });
    let column = gtk::ColumnViewColumn::new(Some(title), Some(factory));
    column.set_resizable(true);
    column.set_expand(expand);
    column
}
