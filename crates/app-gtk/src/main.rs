//! GTK4 front end: two panes, keyboard driven.
//!
//! Phase 1 skeleton. Directory listing currently uses GTK's own
//! `DirectoryList`; it moves onto `core-vfs` once copy/move/delete land.

use core_config::Config;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const APP_ID: &str = "org.multipane.FileManager";
const ATTRIBUTES: &str = "standard::name,standard::display-name,standard::type,\
standard::size,standard::is-hidden,time::modified";

struct Pane {
    root: gtk::Box,
    view: gtk::ColumnView,
    label: gtk::Label,
    list: gtk::DirectoryList,
    filter: gtk::CustomFilter,
    cwd: RefCell<PathBuf>,
}

impl Pane {
    fn new(start: PathBuf, show_hidden: Rc<Cell<bool>>) -> Rc<Self> {
        let list = gtk::DirectoryList::new(Some(ATTRIBUTES), Some(&gio::File::for_path(&start)));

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

        let view = gtk::ColumnView::new(Some(selection));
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

        let pane = Rc::new(Pane {
            root,
            view,
            label,
            list,
            filter,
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
        *self.cwd.borrow_mut() = target;
    }

    fn go_parent(&self) {
        let parent = self.cwd.borrow().parent().map(|p| p.to_path_buf());
        if let Some(parent) = parent {
            self.navigate(parent);
        }
    }

    fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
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
    let toggle_hidden = accelerator(&config, "toggle_hidden");
    let parent_dir = accelerator(&config, "parent_dir");
    let switch_pane = accelerator(&config, "switch_pane");
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let panes_for_keys = panes.clone();
    keys.connect_key_pressed(move |_, key, _, state| {
        let state = state & gtk::accelerator_get_default_mod_mask();
        let matches = |binding: Option<(gdk::Key, gdk::ModifierType)>| {
            binding.is_some_and(|(k, m)| k == key.to_lower() && m == state)
        };
        let active = panes_for_keys.iter().position(|p| p.view.has_focus());

        if matches(toggle_hidden) {
            show_hidden.set(!show_hidden.get());
            panes_for_keys.iter().for_each(|p| p.refilter());
            glib::Propagation::Stop
        } else if matches(parent_dir) {
            if let Some(i) = active {
                panes_for_keys[i].go_parent();
            }
            glib::Propagation::Stop
        } else if matches(switch_pane) {
            let next = active.map_or(0, |i| (i + 1) % panes_for_keys.len());
            panes_for_keys[next].view.grab_focus();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);

    window.present();
    panes[0].view.grab_focus();
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}
