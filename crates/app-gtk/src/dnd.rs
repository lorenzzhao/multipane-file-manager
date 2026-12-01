//! Drag and drop of files between panes, and from or to other programs.
//!
//! Rows are drag sources (a `gdk::FileList`, which other programs read as `text/uri-list`); every
//! row and the empty area of a list are drop targets. What a drop does depends on the keys held
//! when it is released (see `decide`).

use crate::ops_ui::{self, OpKind};
use crate::pane::Tab;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropAction {
    Copy,
    Move,
    /// Ask: a menu with Copy / Move opens.
    Menu,
}

/// Ctrl on release: ask. Shift: move. Alt: copy. No key: move inside one drive, copy across drives.
pub fn decide(modifiers: gdk::ModifierType, same_device: bool) -> DropAction {
    if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
        DropAction::Menu
    } else if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
        DropAction::Move
    } else if modifiers.contains(gdk::ModifierType::ALT_MASK) {
        DropAction::Copy
    } else if same_device {
        DropAction::Move
    } else {
        DropAction::Copy
    }
}

/// True if `dest` is `source` or lies inside it (a folder cannot be put into itself).
pub fn is_inside(dest: &Path, source: &Path) -> bool {
    dest.starts_with(source)
}

/// Which drive or share a Windows path is on ("c:", "unc:server\\share"), lower case; None for a
/// relative path. Pure text, so it can be tested everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn volume_key(path: &str) -> Option<String> {
    let path = path.replace('/', "\\");
    let path = path.strip_prefix("\\\\?\\").map(|rest| rest.strip_prefix("UNC\\").map_or(rest.to_owned(), |r| format!("\\\\{r}"))).unwrap_or(path);
    if let Some(unc) = path.strip_prefix("\\\\") {
        let mut parts = unc.split('\\').filter(|p| !p.is_empty());
        let (server, share) = (parts.next()?, parts.next()?);
        return Some(format!("unc:{server}\\{share}").to_lowercase());
    }
    let bytes = path.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':').then(|| path[..2].to_lowercase())
}

/// True if the first of `sources` lives on the same drive as the folder `dest`: then a plain drop
/// moves, else it copies.
pub fn same_device(sources: &[PathBuf], dest: &Path) -> bool {
    let parent = sources.first().and_then(|s| s.parent());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (parent.and_then(|p| std::fs::metadata(p).ok()), std::fs::metadata(dest).ok()) {
            (Some(a), Some(b)) => a.dev() == b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (parent.and_then(|p| volume_key(&p.to_string_lossy())), volume_key(&dest.to_string_lossy())) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

thread_local! {
    /// A drag started inside this program with another button than the left one: ask on drop.
    static RIGHT_DRAG: Cell<bool> = const { Cell::new(false) };
    /// When a drag from another program was last seen with the right button down (the button is
    /// already up when the drop arrives).
    static RIGHT_SEEN: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Auto-scroll while a drag hovers at the top or bottom edge of a list: (list, pixels per step).
    static SCROLL: RefCell<Option<(glib::WeakRef<gtk::ScrolledWindow>, f64)>> = const { RefCell::new(None) };
    static SCROLL_TIMER: Cell<bool> = const { Cell::new(false) };
}

#[cfg(windows)]
thread_local! {
    /// A native drag (see `winole::start_file_drag`) is running.
    static NATIVE_DRAG: Cell<bool> = const { Cell::new(false) };
}

/// Windows: starts the drag of `paths` through the shell instead of GTK. True if that is done
/// (GTK must then not start its own drag); false: use GTK's drag (also if `MPFM_GTK_DRAG` is set).
#[cfg(windows)]
fn native_drag(source: &gtk::DragSource, paths: &[PathBuf]) -> bool {
    if std::env::var_os("MPFM_GTK_DRAG").is_some() {
        return false;
    }
    // GTK asks again on every motion until it gets a drag: one is enough.
    if NATIVE_DRAG.with(Cell::get) {
        return true;
    }
    RIGHT_DRAG.with(|c| c.set(source.current_button() != gdk::BUTTON_PRIMARY));
    let done = || {
        glib::MainContext::default().invoke(|| {
            NATIVE_DRAG.with(|c| c.set(false));
            RIGHT_DRAG.with(|c| c.set(false));
        })
    };
    if !crate::winole::start_file_drag(paths.to_vec(), done) {
        RIGHT_DRAG.with(|c| c.set(false));
        return false;
    }
    NATIVE_DRAG.with(|c| c.set(true));
    // The button release now goes to the shell: GTK's gesture must not wait for it.
    source.set_state(gtk::EventSequenceState::Denied);
    true
}

/// The files a drop offers an action for: prefer move, as the keys decide later.
fn preferred_action(target: &gtk::DropTarget) -> gdk::DragAction {
    let offered = target.current_drop().map(|d| d.actions()).unwrap_or_else(gdk::DragAction::all);
    [gdk::DragAction::MOVE, gdk::DragAction::COPY, gdk::DragAction::LINK, gdk::DragAction::ASK]
        .into_iter()
        .find(|a| offered.contains(*a))
        .unwrap_or(gdk::DragAction::COPY)
}

fn note_right_button(widget: &gtk::Widget) {
    let pointer = widget.display().default_seat().and_then(|s| s.pointer());
    if pointer.is_some_and(|p| p.modifier_state().contains(gdk::ModifierType::BUTTON3_MASK)) {
        RIGHT_SEEN.with(|c| c.set(Some(Instant::now())));
    }
}

/// True if the drop was made with the right (or middle) button: inside this program, from the
/// drag source; from other programs, from the pointer state seen while hovering, or the "ask"
/// action that file managers such as Nautilus request.
fn asked_by_button(selected: Option<gdk::DragAction>) -> bool {
    let seen = RIGHT_SEEN.with(|c| c.take()).is_some_and(|t| t.elapsed() < Duration::from_secs(5));
    RIGHT_DRAG.with(Cell::get) || seen || selected == Some(gdk::DragAction::ASK)
}

/// Scrolls the list under the drag when the pointer is near its top or bottom edge.
fn autoscroll(widget: &gtk::Widget, x: f64, y: f64) {
    let Some(window) = widget.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
    let Some(point) = widget.compute_point(&window, &gtk::graphene::Point::new(x as f32, y as f32)) else { return };
    let (edge, height, y) = (36.0, f64::from(window.height()), f64::from(point.y()));
    let step = if y < edge {
        -(edge - y).min(edge) / edge * 22.0
    } else if y > height - edge {
        (y - (height - edge)).min(edge) / edge * 22.0
    } else {
        0.0
    };
    if step == 0.0 {
        return stop_autoscroll();
    }
    SCROLL.with(|s| *s.borrow_mut() = Some((window.downgrade(), step)));
    if !SCROLL_TIMER.with(|t| t.replace(true)) {
        glib::timeout_add_local(Duration::from_millis(30), || {
            let state = SCROLL.with(|s| s.borrow().clone());
            let Some((Some(window), step)) = state.map(|(w, s)| (w.upgrade(), s)) else {
                SCROLL_TIMER.with(|t| t.set(false));
                return glib::ControlFlow::Break;
            };
            let adjustment = window.vadjustment();
            let top = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
            adjustment.set_value((adjustment.value() + step).clamp(adjustment.lower(), top));
            glib::ControlFlow::Continue
        });
    }
}

fn stop_autoscroll() {
    SCROLL.with(|s| *s.borrow_mut() = None);
}

fn modifiers_of(widget: &impl IsA<gtk::Widget>) -> gdk::ModifierType {
    widget
        .display()
        .default_seat()
        .and_then(|seat| seat.keyboard())
        .map(|keyboard| keyboard.modifier_state())
        .unwrap_or_else(gdk::ModifierType::empty)
}

fn files_of(value: &glib::Value) -> Vec<PathBuf> {
    value.get::<gdk::FileList>().map(|list| list.files().iter().filter_map(|f| f.path()).collect()).unwrap_or_default()
}

/// Drag source and drop target on one cell of a row. The row is found through the weak `item`.
pub fn install_row(cell: &gtk::Widget, item: glib::WeakRef<gtk::ListItem>, tab: Rc<RefCell<Weak<Tab>>>) {
    let source = gtk::DragSource::new();
    // Any button drags: the right one asks on drop. LINK: with Alt held Windows asks for it.
    source.set_button(0);
    source.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK);
    {
        let (item, tab) = (item.clone(), tab.clone());
        source.connect_prepare(move |source, _, _| {
            let (item, tab) = (item.upgrade()?, tab.borrow().upgrade()?);
            let paths = tab.drag_paths(item.position());
            if paths.is_empty() {
                return None;
            }
            // Windows: the shell starts the drag, so that browsers and Explorer can take the files.
            #[cfg(windows)]
            if native_drag(source, &paths) {
                return None;
            }
            #[cfg(not(windows))]
            let _ = source;
            let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
            Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
        });
    }
    {
        let cell = cell.downgrade();
        source.connect_drag_begin(move |source, drag| {
            RIGHT_DRAG.with(|c| c.set(source.current_button() != gdk::BUTTON_PRIMARY));
            if let Some(cell) = cell.upgrade() {
                let paintable = gtk::WidgetPaintable::new(Some(&cell));
                gtk::DragIcon::set_from_paintable(drag, &paintable, 0, 0);
            }
        });
    }
    source.connect_drag_end(|_, _, _| RIGHT_DRAG.with(|c| c.set(false)));
    cell.add_controller(source);
    install_target(cell, move |_| {
        let (item, tab) = (item.upgrade()?, tab.borrow().upgrade()?);
        Some((tab.clone(), tab.drop_destination(Some(item.position()))?, item.position()))
    }, true);
}

/// The empty area below the rows: files go into the folder the pane shows.
pub fn install_view(view: &gtk::ColumnView, tab: Rc<RefCell<Weak<Tab>>>) {
    install_target(view.upcast_ref(), move |_| {
        let tab = tab.borrow().upgrade()?;
        Some((tab.clone(), tab.drop_destination(None)?, u32::MAX))
    }, false);
}

/// A tab in the tab row: files dropped on it go into the folder it shows.
pub fn install_tab(label: &gtk::Widget, tab: Weak<Tab>) {
    install_target(label, move |_| {
        let tab = tab.upgrade()?;
        Some((tab.clone(), tab.drop_destination(None)?, u32::MAX))
    }, false);
}

/// `resolve` names the pane and destination folder for a drop on `widget` (None: not a target).
fn install_target(
    widget: &gtk::Widget,
    resolve: impl Fn(&gtk::Widget) -> Option<(Rc<Tab>, PathBuf, u32)> + 'static,
    highlight_row: bool,
) {
    // ASK as well: with Alt held GTK would otherwise refuse the drop.
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK | gdk::DragAction::ASK);
    let resolve = Rc::new(resolve);
    // Load the dragged files already while the pointer is over the target: the highlight depends on them.
    target.set_preload(true);
    {
        let (resolve, widget) = (resolve.clone(), widget.downgrade());
        target.connect_enter(move |target, x, y| {
            if let Some(widget) = widget.upgrade() {
                mark(&widget, target, &*resolve, highlight_row);
                autoscroll(&widget, x, y);
            }
            preferred_action(target)
        });
    }
    {
        let (resolve, widget) = (resolve.clone(), widget.downgrade());
        target.connect_motion(move |target, x, y| {
            if let Some(widget) = widget.upgrade() {
                mark(&widget, target, &*resolve, highlight_row);
                autoscroll(&widget, x, y);
            }
            preferred_action(target)
        });
    }
    {
        let widget = widget.downgrade();
        target.connect_leave(move |_| {
            stop_autoscroll();
            if let Some(widget) = widget.upgrade() {
                clear_marks(&widget);
            }
        });
    }
    {
        let widget = widget.downgrade();
        target.connect_drop(move |target, value, x, y| {
            let Some(widget) = widget.upgrade() else { return false };
            clear_marks(&widget);
            stop_autoscroll();
            let Some((tab, dest, _)) = resolve(&widget) else { return false };
            let mut modifiers = modifiers_of(&widget);
            // Inside this program GTK also reports the action it negotiated: copy means Ctrl.
            let selected = target.current_drop().and_then(|d| d.drag()).map(|d| d.selected_action());
            if modifiers.is_empty() && selected == Some(gdk::DragAction::COPY) {
                modifiers = gdk::ModifierType::CONTROL_MASK;
            }
            // Alt asks for "link" on Windows: for us it means copy.
            if modifiers.is_empty() && selected == Some(gdk::DragAction::LINK) {
                modifiers = gdk::ModifierType::ALT_MASK;
            }
            if asked_by_button(selected) {
                modifiers |= gdk::ModifierType::CONTROL_MASK;
            }
            handle_drop(&tab, &widget, x, y, files_of(value), dest, modifiers);
            true
        });
    }
    widget.add_controller(target);
}

fn clear_marks(widget: &gtk::Widget) {
    for class in ["drop-target", "drop-copy", "drop-move"] {
        widget.remove_css_class(class);
    }
}

/// Highlights the row (or list) the files would go into: purple for a move, blue for a copy, the
/// accent colour if the keys say "ask" or the files are not known yet. A row that is not a folder
/// is not marked: the files would go into the folder the pane shows.
fn mark(
    widget: &gtk::Widget,
    target: &gtk::DropTarget,
    resolve: &dyn Fn(&gtk::Widget) -> Option<(Rc<Tab>, PathBuf, u32)>,
    highlight_row: bool,
) {
    clear_marks(widget);
    note_right_button(widget);
    let Some((tab, dest, _)) = resolve(widget) else { return };
    if highlight_row && dest == *tab.cwd.borrow() {
        return;
    }
    let sources = target.value().map(|v| files_of(&v)).unwrap_or_default();
    let class = if sources.is_empty() {
        "drop-target"
    } else {
        match decide(modifiers_of(widget), same_device(&sources, &dest)) {
            DropAction::Copy => "drop-copy",
            DropAction::Move => "drop-move",
            DropAction::Menu => "drop-target",
        }
    };
    widget.add_css_class(class);
}

/// Checks a drop and does it (or asks, when Ctrl was held). `anchor` and (x, y) say where the menu opens.
pub fn handle_drop(
    tab: &Rc<Tab>,
    anchor: &gtk::Widget,
    x: f64,
    y: f64,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    modifiers: gdk::ModifierType,
) {
    let Some(window) = tab.window() else { return };
    if sources.is_empty() {
        return;
    }
    // Already in that folder: nothing to do.
    if sources.iter().all(|s| s.parent() == Some(dest.as_path())) {
        return;
    }
    if sources.iter().any(|s| s.is_dir() && is_inside(&dest, s)) {
        return ops_ui::show_info(&window, "Cannot drop a folder into itself", "Choose a folder outside of the dragged folder.");
    }
    let Some(handler) = tab.state().drop_handler.borrow().clone() else { return };
    let run = {
        let (tab, sources, dest, handler) = (tab.clone(), sources.clone(), dest.clone(), handler);
        move |kind: OpKind| {
            let (tab, sources, dest, handler) = (tab.clone(), sources.clone(), dest.clone(), handler.clone());
            // After the drop has finished: the handler may open dialogs.
            glib::idle_add_local_once(move || handler(&tab, kind, sources, dest));
        }
    };
    match decide(modifiers, same_device(&sources, &dest)) {
        DropAction::Copy => run(OpKind::Copy),
        DropAction::Move => run(OpKind::Move),
        DropAction::Menu => choice_menu(tab, anchor, x, y, &sources, run),
    }
}

/// The menu after a drop with Ctrl held: Copy here, Move here, Cancel.
fn choice_menu(tab: &Rc<Tab>, anchor: &gtk::Widget, x: f64, y: f64, sources: &[PathBuf], run: impl Fn(OpKind) + 'static) {
    let popover = gtk::Popover::new();
    popover.set_parent(&tab.root);
    popover.set_has_arrow(false);
    let at = anchor.compute_point(&tab.root, &gtk::graphene::Point::new(x as f32, y as f32));
    let at = at.map_or((x as i32, y as i32), |p| (p.x() as i32, p.y() as i32));
    popover.set_pointing_to(Some(&gdk::Rectangle::new(at.0, at.1, 1, 1)));
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let count = sources.len();
    let what = if count == 1 { "1 item".to_owned() } else { format!("{count} items") };
    let run = Rc::new(run);
    for (title, kind) in [(format!("Copy {what} here"), Some(OpKind::Copy)), (format!("Move {what} here"), Some(OpKind::Move)), ("Cancel".to_owned(), None)] {
        let item = gtk::Button::with_label(&title);
        item.add_css_class("flat");
        match kind {
            Some(OpKind::Copy) => item.add_css_class("op-copy"),
            Some(OpKind::Move) => item.add_css_class("op-move"),
            _ => {}
        }
        if let Some(label) = item.child().and_downcast::<gtk::Label>() {
            label.set_xalign(0.0);
        }
        let (popover, run) = (popover.clone(), run.clone());
        item.connect_clicked(move |_| {
            popover.popdown();
            if let Some(kind) = kind {
                run(kind);
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gdk;

    #[test]
    fn keys_pick_the_action() {
        let none = gdk::ModifierType::empty();
        assert_eq!(decide(none, true), DropAction::Move);
        assert_eq!(decide(none, false), DropAction::Copy);
        assert_eq!(decide(gdk::ModifierType::CONTROL_MASK, true), DropAction::Menu);
        assert_eq!(decide(gdk::ModifierType::CONTROL_MASK, false), DropAction::Menu);
        assert_eq!(decide(gdk::ModifierType::SHIFT_MASK, false), DropAction::Move);
        assert_eq!(decide(gdk::ModifierType::ALT_MASK, true), DropAction::Copy);
    }

    #[test]
    fn windows_drives_and_shares_are_told_apart() {
        assert_eq!(volume_key(r"C:\Users\a").as_deref(), Some("c:"));
        assert_eq!(volume_key("c:/x"), volume_key(r"C:\y"));
        assert_ne!(volume_key(r"C:\x"), volume_key(r"D:\x"));
        assert_eq!(volume_key(r"\\?\D:\very\long").as_deref(), Some("d:"));
        assert_eq!(volume_key(r"\\Server\Share\a\b").as_deref(), Some(r"unc:server\share"));
        assert_eq!(volume_key(r"\\?\UNC\server\share\a"), volume_key(r"\\SERVER\SHARE"));
        assert_ne!(volume_key(r"\\server\one\a"), volume_key(r"\\server\two\a"));
        assert_eq!(volume_key("relative/path"), None);
        assert_eq!(volume_key("/home/x"), None);
    }

    #[test]
    fn a_folder_is_inside_itself_and_its_children_only() {
        assert!(is_inside(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_inside(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a/bc"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a"), Path::new("/a/b")));
    }
}

// ---------------------------------------------------------------------------------------------
// Windows: files that Explorer shows inside a ZIP archive (virtual files)
// ---------------------------------------------------------------------------------------------

/// Makes the window take "virtual files" (Explorer's ZIP view, mail attachments): they are
/// extracted to a temporary folder and moved into the pane under the pointer. Does nothing on
/// other systems.
pub fn install_virtual_drop(window: &gtk::ApplicationWindow, layout: Weak<crate::pane::Layout>) {
    #[cfg(windows)]
    windows_only::install(window, layout);
    #[cfg(not(windows))]
    let _ = (window, layout);
}

#[cfg(windows)]
mod windows_only {
    use super::*;
    use crate::pane::Layout;

    extern "C" {
        fn gdk_win32_surface_get_handle(surface: *mut gdk::ffi::GdkSurface) -> *mut std::ffi::c_void;
    }

    fn hwnd_of(window: &gtk::ApplicationWindow) -> Option<isize> {
        use glib::translate::ToGlibPtr;
        use gtk::prelude::NativeExt;
        let surface = window.surface()?;
        let handle = unsafe { gdk_win32_surface_get_handle(surface.to_glib_none().0) };
        (!handle.is_null()).then_some(handle as isize)
    }

    struct Host {
        window: glib::WeakRef<gtk::ApplicationWindow>,
        layout: Weak<Layout>,
        marked: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
    }

    impl Host {
        /// The tab of the pane under the window point (device pixels).
        fn tab_at(&self, x: i32, y: i32) -> Option<Rc<Tab>> {
            let window = self.window.upgrade()?;
            let scale = gtk::prelude::NativeExt::surface(&window)?.scale().max(0.1);
            let widget = window.pick(f64::from(x) / scale, f64::from(y) / scale, gtk::PickFlags::DEFAULT)?;
            let layout = self.layout.upgrade()?;
            let pane = layout.panes().into_iter().find(|p| widget == *p.root.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&p.root))?;
            let tab = pane.current();
            tab.drop_destination(None).map(|_| tab)
        }
    }

    impl crate::winole::DropHost for Host {
        fn accepts(&self, x: i32, y: i32) -> bool {
            let tab = self.tab_at(x, y);
            let view: Option<gtk::Widget> = tab.as_ref().map(|t| t.view.clone().upcast());
            let previous = self.marked.borrow_mut().take().and_then(|w| w.upgrade());
            if let Some(previous) = previous {
                if Some(&previous) != view.as_ref() {
                    clear_marks(&previous);
                }
            }
            if let Some(view) = &view {
                view.add_css_class("drop-target");
                *self.marked.borrow_mut() = Some(view.downgrade());
            }
            tab.is_some()
        }

        fn left(&self) {
            if let Some(widget) = self.marked.borrow_mut().take().and_then(|w| w.upgrade()) {
                clear_marks(&widget);
            }
        }

        fn busy(&self, on: bool) {
            if let Some(window) = self.window.upgrade() {
                window.set_sensitive(!on);
            }
        }

        fn pump(&self) {
            let context = glib::MainContext::default();
            for _ in 0..50 {
                if !context.iteration(false) {
                    break;
                }
            }
        }

        fn dropped(&self, x: i32, y: i32, files: Vec<PathBuf>) {
            let Some(tab) = self.tab_at(x, y) else { return };
            let Some(dest) = tab.drop_destination(None) else { return };
            let Some(handler) = tab.state().drop_handler.borrow().clone() else { return };
            // The extracted files are ours: move them. After the drop has finished (dialogs).
            glib::idle_add_local_once(move || handler(&tab, OpKind::Move, files, dest));
        }

        fn failed(&self, message: String) {
            if let Some(window) = self.window.upgrade() {
                glib::idle_add_local_once(move || ops_ui::show_info(&window, "Dropped files", &message));
            }
        }
    }

    pub fn install(window: &gtk::ApplicationWindow, layout: Weak<Layout>) {
        let host = Rc::new(Host { window: window.downgrade(), layout, marked: RefCell::new(None) });
        let window = window.downgrade();
        let mut tries = 0;
        // GDK registers its drop target when the window is shown: wait for it a little.
        glib::timeout_add_local(Duration::from_millis(300), move || {
            tries += 1;
            let Some(window) = window.upgrade() else { return glib::ControlFlow::Break };
            let installed = hwnd_of(&window).is_some_and(|hwnd| crate::winole::install_hook(hwnd, host.clone()));
            if installed || tries >= 20 {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}
