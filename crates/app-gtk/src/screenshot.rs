//! `MPFM_SCREENSHOT=<folder> mpfm`: renders the main window and a few dialogs
//! to PNG files using GTK's own renderer, then exits.
//!
//! The widget tree is laid out by hand and drawn without the compositor, so
//! it works even when the window is hidden behind others (where Wayland sends
//! no frame callbacks). It uses a demo folder and an isolated config; nothing
//! of the user's is shown or touched. Window decorations are not included.

use crate::pane::{ActionCtx, AppState, Layout};
use crate::{perform, Action};
use core_config::{PairSession, PaneSession, Session};
use gtk::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// Lays `widget` out at `width` x `height` and saves what it draws as PNG.
fn render(widget: &gtk::Widget, width: i32, height: i32, path: &Path) -> Result<(), String> {
    // Two passes: list rows are created during the first allocation.
    for _ in 0..2 {
        widget.allocate(width, height, -1, None);
    }
    let snapshot = gtk::Snapshot::new();
    // Draw through the parent, as GTK does for children; this does not need
    // a frame from the compositor, unlike WidgetPaintable.
    match widget.parent() {
        Some(parent) => parent.snapshot_child(widget, &snapshot),
        None => return Err("the widget has no parent to draw it".into()),
    }
    let node = snapshot.to_node().ok_or("nothing was drawn")?;
    let renderer = widget
        .native()
        .and_then(|native| native.renderer())
        .ok_or("the widget has no renderer (not realized)")?;
    let texture = renderer.render_texture(node, None);
    texture.save_to_png(path).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(())
}

fn toplevel_titled(prefix: &str) -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.title().is_some_and(|t| t.starts_with(prefix)))
}

/// Renders the dialog whose title starts with `prefix`, then closes it.
fn render_dialog(prefix: &str, file: &Path) {
    let Some(window) = toplevel_titled(prefix) else {
        println!("no dialog titled \"{prefix}...\" was found");
        return;
    };
    let (mut w, mut h) = window.default_size();
    if w <= 0 {
        w = 700;
    }
    if h <= 0 {
        h = 400;
    }
    match window.child() {
        Some(child) => {
            if let Err(e) = render(&child, w, h, file) {
                println!("failed: {e}");
            }
        }
        None => println!("dialog \"{prefix}\" has no content"),
    }
    window.destroy();
}

fn demo_tree() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mpfm-shot-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for sub in ["docs", "photos", "dest/old"] {
        fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let files: [(&str, usize); 11] = [
        ("report_2026.txt", 4_200),
        ("notes.md", 900),
        ("budget.csv", 18_500),
        ("todo.txt", 120),
        ("docs/manual.txt", 52_000),
        ("docs/readme.md", 2_300),
        ("photos/IMG_0001.jpg", 2_400_000),
        ("photos/IMG_0002.jpg", 1_900_000),
        ("dest/backup.txt", 6_000),
        ("dest/old/archive_note.txt", 300),
        ("script.sh", 640),
    ];
    for (name, size) in files {
        let body = format!("{name}\n").repeat(size / (name.len() + 1)).into_bytes();
        fs::write(dir.join(name), body).unwrap();
    }
    core_tools::archive::create_zip(
        &[dir.join("docs")],
        &dir.join("documents.zip"),
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    dir
}

type Step = Box<dyn FnOnce()>;

pub fn start(app: &gtk::Application, state: &Rc<AppState>, out_dir: &Path) {
    fs::create_dir_all(out_dir).expect("cannot create the screenshot folder");
    let dir = demo_tree();
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let pane = |tabs: Vec<PathBuf>, current: usize| PaneSession { tabs: tabs.into_iter().map(s).collect(), current, ..Default::default() };
    let session = Session {
        pairs: vec![
            PairSession {
                left: pane(vec![dir.clone(), dir.join("docs")], 0),
                right: pane(vec![dir.join("dest")], 0),
            },
            PairSession { left: pane(vec![dir.join("photos")], 0), right: pane(vec![dir.clone()], 0) },
        ],
    };
    let layout = Layout::new(state, &session);
    let window = crate::make_window(app, &layout, state);
    window.present();
    // Same startup focus as the real app (see build_ui).
    let first = layout.panes()[0].current();
    glib::idle_add_local_once(move || {
        first.view.grab_focus();
    });
    state.bookmarks.borrow_mut().add(&s(dir.join("docs")));
    state.bookmarks.borrow_mut().add(&s(dir.join("photos")));
    state.bookmarks.borrow_mut().push_recent(&s(dir.clone()));

    let make_ctx = {
        let (window, layout, state) = (window.clone(), layout.clone(), state.clone());
        move |active: usize| ActionCtx::new(window.clone(), &layout, &state, active)
    };
    let out = out_dir.to_path_buf();

    // (ticks of 100 ms to wait first, what to do)
    let mut script: VecDeque<(u32, Step)> = VecDeque::new();
    script.push_back((10, {
        let layout = layout.clone();
        Box::new(move || layout.panes()[0].current().select_all())
    }));
    script.push_back((3, {
        let (window, layout, out) = (window.clone(), layout.clone(), out.clone());
        Box::new(move || {
            let (w, h) = window.default_size();
            // First pass gives the layout its size, so the equal split can be applied.
            let content = window.child().expect("window content");
            for _ in 0..2 {
                content.allocate(w, h, -1, None);
            }
            layout.equalize_now();
            if let Err(e) = render(&content, w, h, &out.join("1-main.png")) {
                println!("failed: {e}");
            }
        })
    }));
    let dialogs: [(&str, Action, &str, &str); 7] = [
        ("Find in", Action::Find, "2-find.png", "find"),
        ("Multi-rename", Action::MultiRename, "3-multi-rename.png", "rename"),
        ("Bookmarks manager", Action::Bookmarks, "4-bookmarks.png", "bookmarks"),
        ("Session manager", Action::SessionManager, "10-sessions.png", "sessions"),
        ("budget.csv", Action::View, "5-viewer.png", "view"),
        ("Keyboard shortcuts", Action::Shortcuts, "7-shortcuts.png", "shortcuts"),
        ("Settings", Action::Settings, "9-settings.png", "settings"),
    ];
    for (title, action, file, _label) in dialogs {
        let make_ctx = make_ctx.clone();
        script.push_back((4, Box::new(move || perform(action, &make_ctx(0)))));
        let out = out.clone();
        script.push_back((6, Box::new(move || render_dialog(title, &out.join(file)))));
    }
    // Address bar in edit mode (Ctrl+L), with a half-typed path.
    script.push_back((3, {
        let (make_ctx, layout) = (make_ctx.clone(), layout.clone());
        Box::new(move || {
            perform(Action::FocusAddress, &make_ctx(0));
            let entry = layout.panes()[0].current().address.clone();
            entry.set_text(&format!("{}/doc", entry.text()));
            entry.set_position(-1);
        })
    }));
    script.push_back((4, {
        let (window, layout, out) = (window.clone(), layout.clone(), out.clone());
        Box::new(move || {
            let (w, h) = window.default_size();
            let content = window.child().expect("window content");
            for _ in 0..2 {
                content.allocate(w, h, -1, None);
            }
            layout.equalize_now();
            if let Err(e) = render(&content, w, h, &out.join("8-address-edit.png")) {
                println!("failed: {e}");
            }
            // Back to the list so the next picture shows the normal state.
            layout.panes()[0].current().cancel_address();
        })
    }));

    // New pair, to show three rows.
    script.push_back((3, {
        let make_ctx = make_ctx.clone();
        Box::new(move || perform(Action::NewPair, &make_ctx(1)))
    }));
    script.push_back((8, {
        let (window, layout, out) = (window.clone(), layout.clone(), out.clone());
        Box::new(move || {
            let (w, h) = window.default_size();
            let content = window.child().expect("window content");
            for _ in 0..2 {
                content.allocate(w, h, -1, None);
            }
            layout.equalize_now();
            if let Err(e) = render(&content, w, h, &out.join("6-three-pairs.png")) {
                println!("failed: {e}");
            }
        })
    }));

    let script = RefCell::new(script);
    let mut waited = 0;
    let (state, dir) = (state.clone(), dir);
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let mut queue = script.borrow_mut();
        let Some((delay, _)) = queue.front() else {
            drop(queue);
            let _ = fs::remove_dir_all(&dir);
            state.shutdown();
            if let Some(sandbox) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).and_then(|p| p.parent().map(Path::to_path_buf)) {
                let _ = fs::remove_dir_all(sandbox);
            }
            std::process::exit(0);
        };
        waited += 1;
        if waited >= *delay {
            waited = 0;
            let (_, step) = queue.pop_front().unwrap();
            drop(queue);
            step();
        }
        glib::ControlFlow::Continue
    });
}
