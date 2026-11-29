//! The bookmarks manager: folder bookmarks, pane pair bookmarks (two folders at once) and the
//! recent folders. Bookmarks can be added, modified, deleted and reordered; changes are saved at once.

use crate::ops_ui;
use crate::pane::{ActionCtx, PairOpen};
use gtk::prelude::*;
use gtk::glib;
use std::cell::Cell;
use std::rc::Rc;

/// Called after an add/edit dialog changed the data, to redraw the list.
type Done = Rc<dyn Fn()>;

/// What one page of the manager shows and does. Buttons whose callback is `None` are left out.
struct Page {
    /// (text, tooltip) of every row, read again after each change.
    items: Box<dyn Fn() -> Vec<(String, String)>>,
    empty_hint: &'static str,
    add: Option<Box<dyn Fn(Done)>>,
    edit: Option<Box<dyn Fn(usize, Done)>>,
    delete: Option<Box<dyn Fn(usize)>>,
    /// Moves the row at the index by -1 or +1.
    shift: Option<Box<dyn Fn(usize, isize)>>,
    open: Option<Box<dyn Fn(usize)>>,
}

fn icon_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icon);
    b.set_tooltip_text(Some(tip));
    b.set_focus_on_click(false);
    b
}

fn build_page(page: Page, window: &gtk::Window) -> gtk::Box {
    let page = Rc::new(page);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let count = Rc::new(Cell::new(0usize));
    let refresh: Rc<dyn Fn(Option<usize>)> = {
        let (list, page, count) = (list.clone(), page.clone(), count.clone());
        Rc::new(move |select: Option<usize>| {
            let keep = select.or_else(|| list.selected_row().map(|r| r.index() as usize));
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let items = (page.items)();
            count.set(items.len());
            if items.is_empty() {
                let row = gtk::ListBoxRow::new();
                let hint = gtk::Label::new(Some(page.empty_hint));
                hint.add_css_class("dim-label");
                hint.set_margin_top(8);
                hint.set_margin_bottom(8);
                row.set_child(Some(&hint));
                row.set_selectable(false);
                row.set_activatable(false);
                list.append(&row);
                return;
            }
            for (text, tip) in &items {
                let label = gtk::Label::new(Some(text));
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                label.set_margin_top(5);
                label.set_margin_bottom(5);
                label.set_margin_start(8);
                label.set_margin_end(8);
                label.set_tooltip_text(Some(tip));
                list.append(&label);
            }
            if let Some(row) = keep.and_then(|i| list.row_at_index(i.min(items.len() - 1) as i32)) {
                list.select_row(Some(&row));
            }
        })
    };
    refresh(None);

    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    toolbar.set_margin_top(6);
    toolbar.set_margin_bottom(6);
    toolbar.set_margin_start(6);
    toolbar.set_margin_end(6);
    let selected = {
        let list = list.clone();
        move || list.selected_row().map(|r| r.index() as usize)
    };
    if let Some(open) = &page.open {
        let b = gtk::Button::with_label("Open");
        let (selected, page, window) = (selected.clone(), page.clone(), window.clone());
        let _ = open;
        b.connect_clicked(move |_| {
            if let (Some(i), Some(open)) = (selected(), &page.open) {
                open(i);
                window.destroy();
            }
        });
        toolbar.append(&b);
    }
    if page.add.is_some() {
        let b = gtk::Button::with_label("Add...");
        let (page, refresh) = (page.clone(), refresh.clone());
        b.connect_clicked(move |_| {
            if let Some(add) = &page.add {
                let refresh = refresh.clone();
                add(Rc::new(move || refresh(None)));
            }
        });
        toolbar.append(&b);
    }
    if page.edit.is_some() {
        let b = gtk::Button::with_label("Modify...");
        let (page, refresh, selected) = (page.clone(), refresh.clone(), selected.clone());
        b.connect_clicked(move |_| {
            if let (Some(i), Some(edit)) = (selected(), &page.edit) {
                let refresh = refresh.clone();
                edit(i, Rc::new(move || refresh(None)));
            }
        });
        toolbar.append(&b);
    }
    if page.delete.is_some() {
        let b = gtk::Button::with_label("Delete");
        let (page, refresh, selected) = (page.clone(), refresh.clone(), selected.clone());
        b.connect_clicked(move |_| {
            if let (Some(i), Some(delete)) = (selected(), &page.delete) {
                delete(i);
                refresh(Some(i));
            }
        });
        toolbar.append(&b);
    }
    if page.shift.is_some() {
        for (icon, tip, delta) in [("go-up-symbolic", "Move up", -1isize), ("go-down-symbolic", "Move down", 1)] {
            let b = icon_button(icon, tip);
            let (page, refresh, selected, count) = (page.clone(), refresh.clone(), selected.clone(), count.clone());
            b.connect_clicked(move |_| {
                let Some(i) = selected() else { return };
                let to = i as isize + delta;
                if to < 0 || to as usize >= count.get() {
                    return;
                }
                if let Some(shift) = &page.shift {
                    shift(i, delta);
                    refresh(Some(to as usize));
                }
            });
            toolbar.append(&b);
        }
    }
    {
        // Double click / Enter opens, if the page can.
        let (page, window) = (page.clone(), window.clone());
        list.connect_row_activated(move |_, row| {
            if let Some(open) = &page.open {
                open(row.index() as usize);
                window.destroy();
            }
        });
    }
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    vbox.append(&toolbar);
    vbox
}

/// A small modal dialog with one labelled text entry per field; `on_ok` gets the texts.
pub fn fields_dialog(
    parent: &gtk::ApplicationWindow,
    title: &str,
    fields: &[(&str, String)],
    on_ok: impl Fn(Vec<String>) + 'static,
) {
    let dialog = ops_ui::dialog_window(parent, title, 480, 0, true);
    dialog.set_resizable(false);
    let vbox = ops_ui::padded_box(8);
    let mut entries = Vec::new();
    for (label, initial) in fields {
        let l = gtk::Label::new(Some(label));
        l.set_xalign(0.0);
        let entry = gtk::Entry::builder().text(initial.as_str()).hexpand(true).activates_default(true).build();
        vbox.append(&l);
        vbox.append(&entry);
        entries.push(entry);
    }
    let ok = gtk::Button::with_label("OK");
    ok.add_css_class("suggested-action");
    let cancel = gtk::Button::with_label("Cancel");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_margin_top(6);
    buttons.append(&cancel);
    buttons.append(&ok);
    vbox.append(&buttons);
    dialog.set_child(Some(&vbox));
    dialog.set_default_widget(Some(&ok));
    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| dialog.destroy());
    }
    {
        let (dialog, entries) = (dialog.clone(), entries.clone());
        ok.connect_clicked(move |_| {
            let texts = entries.iter().map(|e| e.text().trim().to_owned()).collect();
            dialog.destroy();
            on_ok(texts);
        });
    }
    ops_ui::close_on_escape(&dialog);
    dialog.present();
    if let Some(first) = entries.first() {
        first.grab_focus();
    }
}

/// File > Bookmarks manager (Ctrl+B).
pub fn manager(ctx: &ActionCtx) {
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            if window.title().is_some_and(|t| t == "Bookmarks manager") {
                window.present();
                return;
            }
        }
    }
    let win = ops_ui::dialog_window(&ctx.window, "Bookmarks manager", 640, 520, false);
    let notebook = gtk::Notebook::new();
    let parent = ctx.window.clone();

    // Folder bookmarks.
    let folders = {
        let (state, tab, items_state) = (ctx.state.clone(), ctx.src(), ctx.state.clone());
        let (add_state, add_parent, add_default) = (state.clone(), parent.clone(), ctx.src());
        let (edit_state, edit_parent) = (state.clone(), parent.clone());
        let (delete_state, shift_state) = (state.clone(), state.clone());
        Page {
            items: Box::new(move || {
                items_state
                    .bookmarks
                    .borrow()
                    .bookmarks
                    .iter()
                    .map(|f| (core_tools::address::display_address(std::path::Path::new(f)), f.clone()))
                    .collect()
            }),
            empty_hint: "No folder bookmarks yet",
            add: Some(Box::new(move |done| {
                let (state, parent) = (add_state.clone(), add_parent.clone());
                let start = add_default.cwd.borrow().to_string_lossy().into_owned();
                fields_dialog(&add_parent, "Add a folder bookmark", &[("Folder (path or address)", start)], move |t| {
                    if state.bookmarks.borrow_mut().add(&t[0]) && !t[0].is_empty() {
                        state.save_bookmarks();
                        done();
                    } else {
                        ops_ui::show_info(&parent, "Not added", "The folder is empty or already bookmarked.");
                    }
                });
            })),
            edit: Some(Box::new(move |index, done| {
                let Some(old) = edit_state.bookmarks.borrow().bookmarks.get(index).cloned() else { return };
                let (state, parent) = (edit_state.clone(), edit_parent.clone());
                let before = old.clone();
                fields_dialog(&edit_parent, "Modify the folder bookmark", &[("Folder (path or address)", old)], move |t| {
                    if state.bookmarks.borrow_mut().replace(&before, &t[0]) {
                        state.save_bookmarks();
                        done();
                    } else {
                        ops_ui::show_info(&parent, "Not changed", "The folder is empty or already bookmarked.");
                    }
                });
            })),
            delete: Some(Box::new(move |index| {
                let folder = delete_state.bookmarks.borrow().bookmarks.get(index).cloned();
                if let Some(folder) = folder {
                    delete_state.bookmarks.borrow_mut().remove(&folder);
                    delete_state.save_bookmarks();
                }
            })),
            shift: Some(Box::new(move |index, delta| {
                shift_state.bookmarks.borrow_mut().move_bookmark(index, (index as isize + delta).max(0) as usize);
                shift_state.save_bookmarks();
            })),
            open: Some(Box::new(move |index| {
                let folder = state.bookmarks.borrow().bookmarks.get(index).cloned();
                if let Some(folder) = folder {
                    let tab = tab.clone();
                    glib::idle_add_local_once(move || tab.open_text(&folder));
                }
            })),
        }
    };
    notebook.append_page(&build_page(folders, win.upcast_ref()), Some(&gtk::Label::new(Some("Folders"))));

    // Pane pair bookmarks.
    let pairs = {
        let state = ctx.state.clone();
        let (items_state, add_state, edit_state, delete_state, shift_state) =
            (state.clone(), state.clone(), state.clone(), state.clone(), state.clone());
        let (add_parent, edit_parent) = (parent.clone(), parent.clone());
        let current = ctx.pair();
        let (layout, pair_index) = (ctx.layout.clone(), ctx.active / 2);
        let labels = [("Name", String::new()), ("Folder in the left pane", String::new()), ("Folder in the right pane", String::new())];
        let add_labels = labels.clone();
        let edit_labels = labels;
        Page {
            items: Box::new(move || {
                let shown = |f: &str| core_tools::address::display_address(std::path::Path::new(f));
                items_state
                    .bookmarks
                    .borrow()
                    .pairs
                    .iter()
                    .map(|p| (p.name.clone(), format!("{}  |  {}", shown(&p.left), shown(&p.right))))
                    .collect()
            }),
            empty_hint: "No pane pair bookmarks yet",
            add: Some(Box::new(move |done| {
                let (state, parent) = (add_state.clone(), add_parent.clone());
                let (left, right) = (
                    current.0.current().persistent_dir().to_string_lossy().into_owned(),
                    current.1.current().persistent_dir().to_string_lossy().into_owned(),
                );
                let name = format!("{} | {}", last_name(&left), last_name(&right));
                let fields: Vec<(&str, String)> =
                    add_labels.iter().zip([name, left, right]).map(|((l, _), v)| (*l, v)).collect();
                fields_dialog(&add_parent, "Add a pane pair bookmark", &fields, move |t| {
                    if !t[1].is_empty() && !t[2].is_empty() && state.bookmarks.borrow_mut().add_pair(&t[0], &t[1], &t[2]) {
                        state.save_bookmarks();
                        done();
                    } else {
                        ops_ui::show_info(&parent, "Not added", "The name or a folder is empty, or the name is already used.");
                    }
                });
            })),
            edit: Some(Box::new(move |index, done| {
                let Some(old) = edit_state.bookmarks.borrow().pairs.get(index).cloned() else { return };
                let (state, parent) = (edit_state.clone(), edit_parent.clone());
                let fields: Vec<(&str, String)> = edit_labels
                    .iter()
                    .zip([old.name.clone(), old.left.clone(), old.right.clone()])
                    .map(|((l, _), v)| (*l, v))
                    .collect();
                fields_dialog(&edit_parent, "Modify the pane pair bookmark", &fields, move |t| {
                    let taken = state.bookmarks.borrow().pairs.iter().enumerate().any(|(i, p)| i != index && p.name == t[0]);
                    if t[0].is_empty() || t[1].is_empty() || t[2].is_empty() || taken {
                        ops_ui::show_info(&parent, "Not changed", "The name or a folder is empty, or the name is already used.");
                        return;
                    }
                    if let Some(p) = state.bookmarks.borrow_mut().pairs.get_mut(index) {
                        p.name = t[0].clone();
                        p.left = t[1].clone();
                        p.right = t[2].clone();
                    }
                    state.save_bookmarks();
                    done();
                });
            })),
            delete: Some(Box::new(move |index| {
                if index < delete_state.bookmarks.borrow().pairs.len() {
                    delete_state.bookmarks.borrow_mut().pairs.remove(index);
                    delete_state.save_bookmarks();
                }
            })),
            shift: Some(Box::new(move |index, delta| {
                shift_state.bookmarks.borrow_mut().move_pair(index, (index as isize + delta).max(0) as usize);
                shift_state.save_bookmarks();
            })),
            open: Some(Box::new(move |index| {
                let pair = state.bookmarks.borrow().pairs.get(index).cloned();
                if let Some(pair) = pair {
                    let layout = layout.clone();
                    glib::idle_add_local_once(move || layout.open_pair_at(pair_index, PairOpen::CurrentTabs, &pair.left, &pair.right));
                }
            })),
        }
    };
    notebook.append_page(&build_page(pairs, win.upcast_ref()), Some(&gtk::Label::new(Some("Pane pairs"))));

    // Recent folders.
    let recent = {
        let (items_state, delete_state, tab, state) = (ctx.state.clone(), ctx.state.clone(), ctx.src(), ctx.state.clone());
        Page {
            items: Box::new(move || {
                items_state
                    .bookmarks
                    .borrow()
                    .recent
                    .iter()
                    .map(|f| (core_tools::address::display_address(std::path::Path::new(f)), f.clone()))
                    .collect()
            }),
            empty_hint: "No recent folders",
            add: None,
            edit: None,
            delete: Some(Box::new(move |index| {
                if index < delete_state.bookmarks.borrow().recent.len() {
                    delete_state.bookmarks.borrow_mut().recent.remove(index);
                    delete_state.save_bookmarks();
                }
            })),
            shift: None,
            open: Some(Box::new(move |index| {
                let folder = state.bookmarks.borrow().recent.get(index).cloned();
                if let Some(folder) = folder {
                    let tab = tab.clone();
                    glib::idle_add_local_once(move || tab.open_text(&folder));
                }
            })),
        }
    };
    notebook.append_page(&build_page(recent, win.upcast_ref()), Some(&gtk::Label::new(Some("Recent folders"))));

    win.set_child(Some(&notebook));
    ops_ui::close_on_escape(&win);
    win.present();
}

fn last_name(folder: &str) -> String {
    let trimmed = folder.trim_end_matches('/');
    match trimmed.rsplit('/').next() {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => "/".to_owned(),
    }
}
