//! GTK4 front end: two panes with tabs, keyboard driven.
//!
//! Directory listing currently uses GTK's own `DirectoryList`; file
//! operations go through `core-ops`.

mod ops_ui;

use core_config::Config;
use core_ops::Conflict;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use ops_ui::OpKind;

const APP_ID: &str = "org.multipane.FileManager";
const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::size,standard::is-hidden,time::modified";

/// One folder view (a tab inside a pane).
struct Tab {
    root: gtk::Box,
    title: gtk::Label,
    view: gtk::ColumnView,
    label: gtk::Label,
    list: gtk::DirectoryList,
    filter: gtk::CustomFilter,
    selection: gtk::MultiSelection,
    cwd: RefCell<PathBuf>,
}

impl Tab {
    fn new(start: PathBuf, show_hidden: Rc<Cell<bool>>) -> Rc<Self> {
        let list = gtk::DirectoryList::new(Some(ATTRIBUTES), Some(&gio::File::for_path(&start)));
        // Pick up changes made by file operations and other programs.
        list.set_monitored(true);

        let filter = gtk::CustomFilter::new(move |obj| {
            show_hidden.get()
                || !obj
                    .downcast_ref::<gio::FileInfo>()
                    .map(|info| info.is_hidden())
                    .unwrap_or(false)
        });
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

        let label = gtk::Label::new(None);
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        label.set_margin_start(6);
        label.set_margin_end(6);
        label.set_margin_top(4);
        label.set_margin_bottom(4);

        let scrolled = gtk::ScrolledWindow::builder().child(&view).vexpand(true).build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&label);
        root.append(&scrolled);

        let title = gtk::Label::new(Some(&tab_title(&start)));
        title.set_max_width_chars(20);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let pane = Rc::new(Tab {
            root,
            title,
            view,
            label,
            list,
            filter,
            selection,
            cwd: RefCell::new(start.clone()),
        });
        pane.label.set_text(&start.to_string_lossy());

        // Enter / double click on a directory opens it.
        let weak = Rc::downgrade(&pane);
        pane.view.connect_activate(move |view, position| {
            let Some(pane) = weak.upgrade() else { return };
            let info = view
                .model()
                .and_then(|m| m.item(position))
                .and_downcast::<gio::FileInfo>();
            if let Some(info) = info {
                if info.file_type() == gio::FileType::Directory {
                    let target = pane.cwd.borrow().join(info.name());
                    pane.navigate(target);
                }
            }
        });

        pane
    }

    fn navigate(&self, target: PathBuf) {
        self.list.set_file(Some(&gio::File::for_path(&target)));
        self.label.set_text(&target.to_string_lossy());
        self.title.set_text(&tab_title(&target));
        *self.cwd.borrow_mut() = target;
    }

    fn go_parent(&self) {
        let parent = self.cwd.borrow().parent().map(|p| p.to_path_buf());
        if let Some(parent) = parent {
            self.navigate(parent);
        }
    }

    /// Full paths of the selected rows, in display order.
    fn selected_paths(&self) -> Vec<PathBuf> {
        let cwd = self.cwd.borrow();
        (0..self.selection.n_items())
            .filter(|&i| self.selection.is_selected(i))
            .filter_map(|i| self.selection.item(i).and_downcast::<gio::FileInfo>())
            .map(|info| cwd.join(info.name()))
            .collect()
    }

    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
    }
}

fn tab_title(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".to_owned())
}

/// A pane: a notebook of tabs. Notebook page index == index in `tabs`.
struct Pane {
    root: gtk::Notebook,
    tabs: RefCell<Vec<Rc<Tab>>>,
    show_hidden: Rc<Cell<bool>>,
}

impl Pane {
    fn new(start: PathBuf, show_hidden: Rc<Cell<bool>>) -> Rc<Self> {
        let root = gtk::Notebook::new();
        root.set_scrollable(true);
        root.set_show_tabs(false);
        let pane = Rc::new(Pane { root, tabs: RefCell::new(Vec::new()), show_hidden });
        pane.add_tab(start);
        pane
    }

    fn add_tab(&self, path: PathBuf) {
        let tab = Tab::new(path, self.show_hidden.clone());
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

    fn current(&self) -> Rc<Tab> {
        self.tabs.borrow()[self.current_index()].clone()
    }

    /// Closes the current tab; the last remaining tab is never closed.
    fn close_tab(&self) {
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
    fn cycle_tab(&self, step: isize) {
        let len = self.tabs.borrow().len() as isize;
        let next = (self.current_index() as isize + step).rem_euclid(len);
        self.root.set_current_page(Some(next as u32));
        self.current().view.grab_focus();
    }

    fn refilter(&self) {
        self.tabs.borrow().iter().for_each(|t| t.refilter());
    }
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

fn accelerator(config: &Config, action: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    config.keybindings.get(action).and_then(|s| gtk::accelerator_parse(s))
}

#[derive(Clone, Copy)]
enum Action {
    ToggleHidden,
    ParentDir,
    SwitchPane,
    Copy,
    Move,
    MakeDir,
    Trash,
    Delete,
    Rename,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
}

/// Action -> name used in the `[keybindings]` config table.
const ACTIONS: [(Action, &str); 13] = [
    (Action::ToggleHidden, "toggle_hidden"),
    (Action::ParentDir, "parent_dir"),
    (Action::SwitchPane, "switch_pane"),
    (Action::Copy, "copy"),
    (Action::Move, "move"),
    (Action::MakeDir, "make_dir"),
    (Action::Trash, "delete"),
    (Action::Delete, "delete_permanent"),
    (Action::Rename, "rename"),
    (Action::NewTab, "new_tab"),
    (Action::CloseTab, "close_tab"),
    (Action::NextTab, "next_tab"),
    (Action::PrevTab, "prev_tab"),
];

/// Index of the pane that currently holds keyboard focus.
fn active_pane(window: &gtk::ApplicationWindow, panes: &[Rc<Pane>]) -> Option<usize> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    panes.iter().position(|p| focus.is_ancestor(&p.root) || focus == p.root)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/') && !name.contains('\0')
}

fn perform(action: Action, window: &gtk::ApplicationWindow, panes: &[Rc<Pane>], show_hidden: &Cell<bool>) {
    let active = active_pane(window, panes);
    let current = active.unwrap_or(0);
    let src = panes[current].current();
    let dst = panes[(current + 1) % panes.len()].current();

    match action {
        Action::ToggleHidden => {
            show_hidden.set(!show_hidden.get());
            panes.iter().for_each(|p| p.refilter());
        }
        Action::ParentDir => src.go_parent(),
        Action::SwitchPane => {
            panes[active.map_or(0, |i| (i + 1) % panes.len())].current().view.grab_focus();
        }
        Action::Copy => transfer(window, OpKind::Copy, &src, &dst),
        Action::Move => transfer(window, OpKind::Move, &src, &dst),
        Action::NewTab => panes[current].add_tab(src.cwd.borrow().clone()),
        Action::CloseTab => panes[current].close_tab(),
        Action::NextTab => panes[current].cycle_tab(1),
        Action::PrevTab => panes[current].cycle_tab(-1),
        Action::MakeDir => {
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
            let selected = src.selected_paths();
            let [path] = selected.as_slice() else { return };
            let path = path.clone();
            let initial = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let win = window.clone();
            ops_ui::ask_text(window, "Rename", "New name:", &initial, move |name| {
                let target = path.with_file_name(&name);
                if !valid_name(&name) {
                    ops_ui::show_error(&win, "That is not a valid name.");
                } else if target == path {
                    // unchanged
                } else if target.symlink_metadata().is_ok() {
                    ops_ui::show_error(&win, &format!("{name} already exists."));
                } else if let Err(e) = std::fs::rename(&path, &target) {
                    ops_ui::show_error(&win, &e.to_string());
                }
            });
        }
        Action::Trash => {
            let sources = src.selected_paths();
            if sources.is_empty() {
                return;
            }
            let cwd = src.cwd.borrow().clone();
            ops_ui::run(window, OpKind::Trash, sources, cwd, Conflict::Skip);
        }
        Action::Delete => {
            let sources = src.selected_paths();
            if sources.is_empty() {
                return;
            }
            let cwd = src.cwd.borrow().clone();
            let mut detail: Vec<String> = sources
                .iter()
                .take(8)
                .map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                .collect();
            if sources.len() > 8 {
                detail.push(format!("... and {} more", sources.len() - 8));
            }
            let detail = format!("{}\n\nThis cannot be undone.", detail.join("\n"));
            let win = window.clone();
            ops_ui::confirm(
                window,
                &format!("Permanently delete {} item(s)?", sources.len()),
                &detail,
                "Delete",
                move || ops_ui::run(&win, OpKind::Delete, sources, cwd, Conflict::Skip),
            );
        }
    }
}

/// Copy or move the selection of `src` into the folder shown in `dst`.
fn transfer(window: &gtk::ApplicationWindow, kind: OpKind, src: &Tab, dst: &Tab) {
    let sources = src.selected_paths();
    let dest = dst.cwd.borrow().clone();
    if sources.is_empty() || dest == *src.cwd.borrow() {
        return;
    }
    let conflicts: Vec<String> = sources
        .iter()
        .filter_map(|s| s.file_name())
        .filter(|name| dest.join(name).symlink_metadata().is_ok())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    let win = window.clone();
    let start = move |conflict: Conflict| ops_ui::run(&win, kind, sources, dest, conflict);
    if conflicts.is_empty() {
        start(Conflict::Skip);
    } else {
        ops_ui::choose_conflict(window, &conflicts, start);
    }
}

fn build_ui(app: &gtk::Application) {
    let config = match Config::default_path() {
        Some(path) => Config::load(&path).unwrap_or_else(|e| {
            eprintln!("mpfm: {e}; using defaults");
            Config::default()
        }),
        None => Config::default(),
    };

    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let show_hidden = Rc::new(Cell::new(config.show_hidden));
    let panes = [
        Pane::new(home.clone(), show_hidden.clone()),
        Pane::new(home, show_hidden.clone()),
    ];

    let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    paned.set_start_child(Some(&panes[0].root));
    paned.set_end_child(Some(&panes[1].root));
    paned.set_resize_start_child(true);
    paned.set_resize_end_child(true);
    paned.set_shrink_start_child(false);
    paned.set_shrink_end_child(false);

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("multipane-file-manager")
        .default_width(1100)
        .default_height(700)
        .child(&paned)
        .build();

    // Keyboard handling: capture phase so it works regardless of the focused child.
    let bindings: Vec<(Action, gdk::Key, gdk::ModifierType)> = ACTIONS
        .iter()
        .filter_map(|(action, name)| accelerator(&config, name).map(|(k, m)| (*action, k, m)))
        .collect();
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let panes_for_keys = panes.clone();
    let window_weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, state| {
        let state = state & gtk::accelerator_get_default_mod_mask();
        let action = bindings
            .iter()
            .find(|(_, k, m)| *k == key.to_lower() && *m == state)
            .map(|(action, _, _)| *action);
        match (action, window_weak.upgrade()) {
            (Some(action), Some(window)) => {
                perform(action, &window, &panes_for_keys, &show_hidden);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(keys);

    window.present();
    panes[0].current().view.grab_focus();
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}
