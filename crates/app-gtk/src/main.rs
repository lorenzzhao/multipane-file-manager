//! GTK4 front end: pairs of panes (left/right) stacked vertically, each pane
//! with tabs, keyboard driven.
//!
//! Folder listing uses GTK's `DirectoryList`; long-running work goes
//! through `core-ops` / `core-tools` on a worker thread.

mod ops_ui;
mod pane;
mod places_ui;
mod screenshot;
mod selftest;
mod tools_ui;

use core_config::Config;
use core_ops::Conflict;
use gtk::prelude::*;
use gtk::{gdk, glib};
use ops_ui::OpKind;
use pane::{ActionCtx, AppState, Layout, Pane, Tab};
use std::path::PathBuf;
use std::rc::Rc;

const APP_ID: &str = "org.multipane.FileManager";

#[derive(Clone, Copy)]
enum Action {
    ToggleHidden,
    ParentDir,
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
    /// Index into `Config::actions`.
    User(usize),
}

/// Action -> name used in the `[keybindings]` config table.
const ACTIONS: [(Action, &str); 31] = [
    (Action::ToggleHidden, "toggle_hidden"),
    (Action::ParentDir, "parent_dir"),
    (Action::NextPane, "switch_pane"),
    (Action::PrevPane, "prev_pane"),
    (Action::NewPair, "new_pair"),
    (Action::ClosePair, "close_pair"),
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
    (Action::Filter, "filter"),
    (Action::View, "view"),
    (Action::Find, "find"),
    (Action::MultiRename, "multi_rename"),
    (Action::Compare, "compare"),
    (Action::Checksum, "checksum"),
    (Action::BookmarkAdd, "bookmark_add"),
    (Action::Bookmarks, "bookmarks"),
    (Action::Mounts, "mounts"),
    (Action::Connect, "connect"),
    (Action::OpenWith, "open_with"),
    (Action::UserActions, "user_actions"),
    (Action::Pack, "pack"),
    (Action::Extract, "extract"),
    (Action::AddToArchive, "add_to_archive"),
];

fn accelerator(binding: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    gtk::accelerator_parse(binding)
}

/// Index of the pane that currently holds keyboard focus.
fn active_pane(window: &gtk::ApplicationWindow, panes: &[Rc<Pane>]) -> Option<usize> {
    let focus = gtk::prelude::GtkWindowExt::focus(window)?;
    panes.iter().position(|p| focus.is_ancestor(&p.root) || focus == p.root)
}

fn valid_name(name: &str) -> bool {
    core_tools::rename::is_valid_file_name(name)
}

fn perform(action: Action, ctx: &ActionCtx) {
    let window = &ctx.window;
    let src = ctx.src();
    let dst = ctx.dst();

    match action {
        Action::ToggleHidden => {
            ctx.state.show_hidden.set(!ctx.state.show_hidden.get());
            ctx.panes.iter().for_each(|p| p.refilter());
        }
        Action::ParentDir => src.go_parent(),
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
        Action::Copy => transfer(ctx, OpKind::Copy, &src, &dst),
        Action::Move => transfer(ctx, OpKind::Move, &src, &dst),
        Action::NewTab => ctx.panes[ctx.active].add_tab(src.cwd.borrow().clone()),
        Action::CloseTab => ctx.panes[ctx.active].close_tab(),
        Action::NextTab => ctx.panes[ctx.active].cycle_tab(1),
        Action::PrevTab => ctx.panes[ctx.active].cycle_tab(-1),
        Action::Filter => src.toggle_filter(),
        Action::View => tools_ui::view_file(ctx),
        Action::Find => tools_ui::find_dialog(ctx),
        Action::MultiRename => tools_ui::multi_rename(ctx),
        Action::Compare => tools_ui::compare_panes(ctx),
        Action::Checksum => tools_ui::checksums(ctx),
        Action::BookmarkAdd => places_ui::add_bookmark(ctx),
        Action::Bookmarks => places_ui::bookmarks_dialog(ctx),
        Action::Mounts => places_ui::mounts_dialog(ctx),
        Action::Connect => places_ui::connect_dialog(ctx),
        Action::OpenWith => tools_ui::open_with(ctx),
        Action::UserActions => tools_ui::user_actions_menu(ctx),
        Action::Pack => tools_ui::pack(ctx),
        Action::Extract => tools_ui::extract(ctx),
        Action::AddToArchive => tools_ui::add_to_archive(ctx),
        Action::User(index) => {
            if let Some(user_action) = ctx.state.config.actions.get(index) {
                tools_ui::run_user_action(ctx, user_action);
            }
        }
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
            ops_ui::run(window, OpKind::Trash, sources, cwd, Conflict::Skip, false);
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
                move || ops_ui::run(&win, OpKind::Delete, sources, cwd, Conflict::Skip, false),
            );
        }
    }
}

/// Copy or move the selection of `src` into the folder shown in `dst`.
fn transfer(ctx: &ActionCtx, kind: OpKind, src: &Tab, dst: &Tab) {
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
    let win = ctx.window.clone();
    let verify = ctx.state.config.verify_after_copy;
    let start = move |conflict: Conflict| ops_ui::run(&win, kind, sources, dest, conflict, verify);
    if conflicts.is_empty() {
        start(Conflict::Skip);
    } else {
        ops_ui::choose_conflict(&ctx.window, &conflicts, start);
    }
}

fn make_window(app: &gtk::Application, layout: &Rc<Layout>) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("multipane-file-manager")
        .default_width(1100)
        .default_height(800)
        .child(&layout.root)
        .build();
    // Highlight the path bar of the pane that has the focus.
    let weak = Rc::downgrade(layout);
    window.connect_focus_widget_notify(move |window| {
        if let Some(layout) = weak.upgrade() {
            layout.update_active(window);
        }
    });
    window
}

fn build_ui(app: &gtk::Application, state: &Rc<AppState>) {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    let layout = Layout::new(state, &state.initial_session(&home));
    let window = make_window(app, &layout);

    // Built-in actions first, then user-defined ones that have a key.
    let mut bindings: Vec<(Action, gdk::Key, gdk::ModifierType)> = ACTIONS
        .iter()
        .filter_map(|(action, name)| {
            let binding = state.config.keybindings.get(*name)?;
            accelerator(binding).map(|(k, m)| (*action, k, m))
        })
        .collect();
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
            (Some(action), Some(window)) => {
                let active = active_pane(&window, &layout_for_keys.panes()).unwrap_or(0);
                let ctx = ActionCtx::new(window, &layout_for_keys, &state, active);
                perform(action, &ctx);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    window.add_controller(keys);
    window.present();
    // After the window is mapped; also shows the active-pane highlight.
    let first = layout.panes()[0].current();
    glib::idle_add_local_once(move || {
        first.view.grab_focus();
    });
}

fn main() -> glib::ExitCode {
    let selftest = std::env::var_os("MPFM_SELFTEST").is_some();
    let screenshot_dir = std::env::var_os("MPFM_SCREENSHOT").map(PathBuf::from);
    if selftest || screenshot_dir.is_some() {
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

    let app = gtk::Application::builder().application_id(APP_ID).build();
    {
        let state = state.clone();
        app.connect_activate(move |app| {
            if selftest {
                selftest::start(app, &state)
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
