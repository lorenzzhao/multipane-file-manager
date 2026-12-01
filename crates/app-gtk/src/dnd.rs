//! Drag and drop of files between panes, and from or to other programs.
//!
//! Rows are drag sources (a `gdk::FileList`, which other programs read as `text/uri-list`); every
//! row and the empty area of a list are drop targets. What a drop does depends on the keys held
//! when it is released (see `decide`).

use crate::ops_ui::{self, OpKind};
use crate::pane::Tab;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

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

/// True if the first of `sources` lives on the same drive as the folder `dest` (unix only; elsewhere
/// false, so a plain drop copies).
pub fn same_device(sources: &[PathBuf], dest: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let parent = sources.first().and_then(|s| s.parent());
        match (parent.and_then(|p| std::fs::metadata(p).ok()), std::fs::metadata(dest).ok()) {
            (Some(a), Some(b)) => a.dev() == b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (sources, dest);
        false
    }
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
    source.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
    {
        let (item, tab) = (item.clone(), tab.clone());
        source.connect_prepare(move |_, _, _| {
            let (item, tab) = (item.upgrade()?, tab.borrow().upgrade()?);
            let paths = tab.drag_paths(item.position());
            if paths.is_empty() {
                return None;
            }
            let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
            Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
        });
    }
    {
        let cell = cell.downgrade();
        source.connect_drag_begin(move |_, drag| {
            if let Some(cell) = cell.upgrade() {
                let paintable = gtk::WidgetPaintable::new(Some(&cell));
                gtk::DragIcon::set_from_paintable(drag, &paintable, 0, 0);
            }
        });
    }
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

/// `resolve` names the pane and destination folder for a drop on `widget` (None: not a target).
fn install_target(
    widget: &gtk::Widget,
    resolve: impl Fn(&gtk::Widget) -> Option<(Rc<Tab>, PathBuf, u32)> + 'static,
    highlight_row: bool,
) {
    // ASK as well: with Alt held GTK would otherwise refuse the drop.
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::ASK);
    let resolve = Rc::new(resolve);
    // Load the dragged files already while the pointer is over the target: the highlight depends on them.
    target.set_preload(true);
    {
        let (resolve, widget) = (resolve.clone(), widget.downgrade());
        target.connect_enter(move |target, _, _| {
            if let Some(widget) = widget.upgrade() {
                mark(&widget, target, &*resolve, highlight_row);
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let (resolve, widget) = (resolve.clone(), widget.downgrade());
        target.connect_motion(move |target, _, _| {
            if let Some(widget) = widget.upgrade() {
                mark(&widget, target, &*resolve, highlight_row);
            }
            gdk::DragAction::MOVE
        });
    }
    {
        let widget = widget.downgrade();
        target.connect_leave(move |_| {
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
            let Some((tab, dest, _)) = resolve(&widget) else { return false };
            let mut modifiers = modifiers_of(&widget);
            // Inside this program GTK also reports the action it negotiated: copy means Ctrl.
            let selected = target.current_drop().and_then(|d| d.drag()).map(|d| d.selected_action());
            if modifiers.is_empty() && selected == Some(gdk::DragAction::COPY) {
                modifiers = gdk::ModifierType::CONTROL_MASK;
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
    fn a_folder_is_inside_itself_and_its_children_only() {
        assert!(is_inside(Path::new("/a/b"), Path::new("/a/b")));
        assert!(is_inside(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a/bc"), Path::new("/a/b")));
        assert!(!is_inside(Path::new("/a"), Path::new("/a/b")));
    }
}
