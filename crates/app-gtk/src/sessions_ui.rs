//! Named sessions: the layout (pairs, tabs, folders) saved under a name, loaded again later.
//! Used by File > Session (submenu) and File > Session manager.

use crate::ops_ui;
use crate::pane::{ActionCtx, AppState, Layout};
use gtk::prelude::*;
use std::rc::Rc;

/// Replaces the whole layout by the saved session `name`.
pub fn load_named(window: &gtk::ApplicationWindow, layout: &Rc<Layout>, state: &Rc<AppState>, name: &str) {
    let Some(session) = state.sessions.borrow().get(name) else {
        return ops_ui::show_info(window, "Session not found", name);
    };
    let home = core_config::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"));
    let session = session.sanitized(&home.to_string_lossy(), |folder| std::path::Path::new(folder).is_dir());
    if !layout.replace_session(&session) {
        ops_ui::show_info(window, "Tasks are still running", "Wait for the running tasks (button on the sash) or cancel them, then load the session.");
    }
}

/// "2 pairs, 5 tabs".
fn summary(pairs: &[core_config::PairSession]) -> String {
    let tabs: usize = pairs.iter().map(|p| p.left.tabs.len() + p.right.tabs.len()).sum();
    format!("{} pair{}, {} tab{}", pairs.len(), if pairs.len() == 1 { "" } else { "s" }, tabs, if tabs == 1 { "" } else { "s" })
}

/// File > Session manager: save the current layout, load, rename and delete saved sessions.
pub fn session_manager(ctx: &ActionCtx) {
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            if window.title().is_some_and(|t| t == "Session manager") {
                window.present();
                return;
            }
        }
    }
    let win = ops_ui::dialog_window(&ctx.window, "Session manager", 520, 460, false);
    let (state, layout, parent) = (ctx.state.clone(), ctx.layout.clone(), ctx.window.clone());
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    let refresh: Rc<dyn Fn()> = {
        let (list, state) = (list.clone(), state.clone());
        Rc::new(move || {
            let keep = list.selected_row().map(|r| r.index());
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let sessions = state.sessions.borrow();
            if sessions.sessions.is_empty() {
                let row = gtk::ListBoxRow::new();
                let hint = gtk::Label::new(Some("No saved sessions yet"));
                hint.add_css_class("dim-label");
                hint.set_margin_top(8);
                hint.set_margin_bottom(8);
                row.set_child(Some(&hint));
                row.set_selectable(false);
                row.set_activatable(false);
                list.append(&row);
                return;
            }
            for session in &sessions.sessions {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                line.set_margin_top(5);
                line.set_margin_bottom(5);
                line.set_margin_start(8);
                line.set_margin_end(8);
                let name = gtk::Label::new(Some(&session.name));
                name.set_xalign(0.0);
                name.set_hexpand(true);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                let info = gtk::Label::new(Some(&summary(&session.pairs)));
                info.add_css_class("dim-label");
                line.append(&name);
                line.append(&info);
                list.append(&line);
            }
            if let Some(row) = keep.and_then(|i| list.row_at_index(i)) {
                list.select_row(Some(&row));
            }
        })
    };
    refresh();
    let selected_name = {
        let (list, state) = (list.clone(), state.clone());
        move || {
            let index = list.selected_row()?.index() as usize;
            state.sessions.borrow().sessions.get(index).map(|s| s.name.clone())
        }
    };

    // Save the current layout under a name.
    let entry = gtk::Entry::builder().placeholder_text("Name for the current layout").hexpand(true).build();
    let save = gtk::Button::with_label("Save current");
    save.add_css_class("suggested-action");
    let do_save: Rc<dyn Fn()> = {
        let (entry, state, layout, parent, refresh) = (entry.clone(), state.clone(), layout.clone(), parent.clone(), refresh.clone());
        Rc::new(move || {
            let name = entry.text().trim().to_owned();
            if name.is_empty() {
                return ops_ui::show_info(&parent, "Name missing", "Type a name for the session first.");
            }
            let write = {
                let (state, layout, refresh, entry, name) = (state.clone(), layout.clone(), refresh.clone(), entry.clone(), name.clone());
                move || {
                    state.sessions.borrow_mut().put(&name, &layout.snapshot());
                    state.save_sessions();
                    entry.set_text("");
                    refresh();
                }
            };
            if state.sessions.borrow().sessions.iter().any(|s| s.name == name) {
                ops_ui::confirm(&parent, &format!("Replace the session \"{name}\"?"), "It is overwritten by the current layout.", "Replace", write);
            } else {
                write();
            }
        })
    };
    {
        let again = do_save.clone();
        save.connect_clicked(move |_| again());
        entry.connect_activate(move |_| do_save());
    }
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.set_margin_top(8);
    top.set_margin_bottom(8);
    top.set_margin_start(8);
    top.set_margin_end(8);
    top.append(&entry);
    top.append(&save);

    // Buttons for the selected session.
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bottom.set_margin_top(8);
    bottom.set_margin_bottom(8);
    bottom.set_margin_start(8);
    bottom.set_margin_end(8);
    let load = gtk::Button::with_label("Load");
    {
        let (selected_name, parent, layout, state, win) = (selected_name.clone(), parent.clone(), layout.clone(), state.clone(), win.clone());
        load.connect_clicked(move |_| {
            if let Some(name) = selected_name() {
                load_named(&parent, &layout, &state, &name);
                win.destroy();
            }
        });
    }
    let overwrite = gtk::Button::with_label("Overwrite with current");
    {
        let (selected_name, parent, layout, state, refresh) = (selected_name.clone(), parent.clone(), layout.clone(), state.clone(), refresh.clone());
        overwrite.connect_clicked(move |_| {
            let Some(name) = selected_name() else { return };
            let (layout, state, refresh, shown) = (layout.clone(), state.clone(), refresh.clone(), name.clone());
            ops_ui::confirm(&parent, &format!("Replace the session \"{shown}\"?"), "It is overwritten by the current layout.", "Replace", move || {
                state.sessions.borrow_mut().put(&name, &layout.snapshot());
                state.save_sessions();
                refresh();
            });
        });
    }
    let rename = gtk::Button::with_label("Rename...");
    {
        let (selected_name, parent, state, refresh) = (selected_name.clone(), parent.clone(), state.clone(), refresh.clone());
        rename.connect_clicked(move |_| {
            let Some(old) = selected_name() else { return };
            let (state, refresh, shown_parent, before) = (state.clone(), refresh.clone(), parent.clone(), old.clone());
            ops_ui::ask_text(&parent, "Rename the session", "New name:", &old, move |new| {
                if state.sessions.borrow_mut().rename(&before, &new) {
                    state.save_sessions();
                    refresh();
                } else {
                    ops_ui::show_info(&shown_parent, "Not renamed", "The name is empty or already used.");
                }
            });
        });
    }
    let delete = gtk::Button::with_label("Delete");
    {
        let (selected_name, state, refresh) = (selected_name.clone(), state.clone(), refresh.clone());
        delete.connect_clicked(move |_| {
            if let Some(name) = selected_name() {
                state.sessions.borrow_mut().remove(&name);
                state.save_sessions();
                refresh();
            }
        });
    }
    for b in [&load, &overwrite, &rename, &delete] {
        bottom.append(b);
    }
    {
        let (selected_name, parent, layout, state, win) = (selected_name, parent.clone(), layout.clone(), state.clone(), win.clone());
        list.connect_row_activated(move |_, _| {
            if let Some(name) = selected_name() {
                load_named(&parent, &layout, &state, &name);
                win.destroy();
            }
        });
    }

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vbox.append(&top);
    vbox.append(&gtk::ScrolledWindow::builder().child(&list).vexpand(true).build());
    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    vbox.append(&bottom);
    win.set_child(Some(&vbox));
    ops_ui::close_on_escape(&win);
    win.present();
    entry.grab_focus();
}
