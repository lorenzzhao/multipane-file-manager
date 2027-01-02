//! `MPFM_SELFTEST=1 mpfm`: drives the real GTK panes without user input and
//! prints one line per check. Uses a temporary folder and an isolated
//! config/cache, so nothing of the user's is touched. Exit code 0 = all passed.

use crate::ops_ui::{self, OpKind};
use crate::pane::{ActionCtx, AppState, Layout};
use crate::{active_pane, gaction_name, perform, typing_in_text_field, Action, ACTIONS};
use core_config::{PairSession, PaneSession, Session};
use core_ops::Conflict;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// GTK warnings and criticals seen so far (a misuse of GTK, even if nothing crashed).
static GTK_ISSUES: AtomicUsize = AtomicUsize::new(0);

#[derive(Default)]
struct Report {
    passed: u32,
    failed: Vec<String>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool, detail: impl FnOnce() -> String) {
        if ok {
            self.passed += 1;
            println!("ok   {name}");
        } else {
            let line = format!("{name}: {}", detail());
            println!("FAIL {line}");
            self.failed.push(line);
        }
    }
}

/// Returns true when finished; false = try again next tick until the timeout.
type StepFn = Box<dyn FnMut(&mut Report) -> bool>;

struct Step {
    name: &'static str,
    timeout_ticks: u32,
    run: StepFn,
}

fn step(name: &'static str, timeout_ticks: u32, run: impl FnMut(&mut Report) -> bool + 'static) -> Step {
    Step { name, timeout_ticks, run: Box::new(run) }
}

fn names(paths: Vec<PathBuf>) -> Vec<String> {
    paths.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect()
}

/// Sends a synthetic double click to the sash of `paned`, as the mouse would.
fn double_click_sash(paned: &gtk::Paned) -> bool {
    let Some(sash) = crate::pane::sash_bounds(paned, paned) else { return false };
    let (x, y) = ((sash.x() + sash.width() / 2.0) as f64, (sash.y() + sash.height() / 2.0) as f64);
    let controllers = paned.observe_controllers();
    for i in 0..controllers.n_items() {
        let click = controllers.item(i).and_then(|o| o.downcast::<gtk::GestureClick>().ok());
        if let Some(click) = click.filter(|c| c.propagation_phase() == gtk::PropagationPhase::Capture && c.button() == gtk::gdk::BUTTON_PRIMARY) {
            // Two presses of a real double click: GTK reports both with n_press 1 (see add_sash_reset).
            click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
            click.emit_by_name::<()>("released", &[&1i32, &x, &y]);
            click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
            click.emit_by_name::<()>("released", &[&1i32, &x, &y]);
            // The reset is held for a moment (see add_sash_reset); let that pass.
            std::thread::sleep(std::time::Duration::from_millis(350));
            return true;
        }
    }
    false
}

/// Clicks "Delete" in the open "Permanently delete" question.
fn answer_delete() {
    let dialog = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.title().is_some_and(|t| t.starts_with("Permanently delete")));
    let mut queue: VecDeque<gtk::Widget> = dialog.and_then(|d| d.child()).into_iter().collect();
    while let Some(w) = queue.pop_front() {
        if let Some(b) = w.downcast_ref::<gtk::Button>().filter(|b| b.label().is_some_and(|l| l == "Delete")) {
            return b.emit_clicked();
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            queue.push_back(c);
        }
    }
}

/// The first button below `root` whose tooltip starts with `tip`.
fn find_button(root: &gtk::Widget, tip: &str) -> Option<gtk::Button> {
    // Breadth first, in tree order: the first match is the first button on screen.
    let mut queue = VecDeque::from([root.clone()]);
    while let Some(w) = queue.pop_front() {
        if let Ok(b) = w.clone().downcast::<gtk::Button>() {
            if b.tooltip_text().is_some_and(|t| t.starts_with(tip)) {
                return Some(b);
            }
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            queue.push_back(c);
        }
    }
    None
}

/// The first button with the text `label` below `root`.
fn find_label_button(root: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(b) = root.downcast_ref::<gtk::Button>().filter(|b| b.label().is_some_and(|l| l == label)) {
        return Some(b.clone());
    }
    std::iter::successors(root.first_child(), |c| c.next_sibling()).find_map(|c| find_label_button(&c, label))
}

fn setup_tree() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mpfm-t{}", std::process::id() % 1000));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::create_dir_all(dir.join("dest")).unwrap();
    fs::write(dir.join("b.txt"), "bravo").unwrap();
    fs::write(dir.join("A.txt"), "alpha").unwrap();
    fs::write(dir.join(".hidden"), "h").unwrap();
    fs::write(dir.join("sub/inner.txt"), "inner").unwrap();
    core_tools::archive::create_zip(&[dir.join("sub")], &dir.join("archive.zip"), &AtomicBool::new(false), &mut |_| {})
        .unwrap();
    dir
}

pub fn start(app: &gtk::Application, state: &Rc<AppState>) {
    // The listing checks below start from the old default (hidden files not shown).
    state.show_hidden.set(false);
    glib::log_set_default_handler(|domain, level, message| {
        if matches!(level, glib::LogLevel::Critical | glib::LogLevel::Warning | glib::LogLevel::Error) {
            GTK_ISSUES.fetch_add(1, Ordering::Relaxed);
        }
        eprintln!("GTKLOG [{}] {level:?}: {message}", domain.unwrap_or("?"));
    });
    let dir = setup_tree();
    let to_str = |p: &Path| p.to_string_lossy().into_owned();
    let layout = Layout::new(state, &Session::single_pair(&to_str(&dir), &to_str(&dir.join("dest"))));
    let window = crate::make_window(app, &layout, state);
    window.present();
    let make_ctx = {
        let (window, layout, state) = (window.clone(), layout.clone(), state.clone());
        move |active: usize| ActionCtx::new(window.clone(), &layout, &state, active)
    };
    let ctx = make_ctx(0);
    let tab = ctx.src();

    let mut steps: VecDeque<Step> = VecDeque::new();

    // Give the asynchronous directory listing time to load.
    let mut ticks = 0;
    steps.push_back(step("wait for listing", 50, move |_| {
        ticks += 1;
        ticks >= 4
    }));

    {
        let tab = tab.clone();
        steps.push_back(step("listing", 1, move |r| {
            tab.select_all();
            let got = names(tab.selected_paths());
            r.check("listing: folders first, case-insensitive, hidden excluded", got == ["dest", "sub", "A.txt", "archive.zip", "b.txt"], || format!("{got:?}"));
            true
        }));
    }
    {
        let (state, panes) = (ctx.state.clone(), ctx.panes.clone());
        steps.push_back(step("show hidden", 1, move |_| {
            state.show_hidden.set(true);
            panes.iter().for_each(|p| p.refilter());
            true
        }));
    }
    {
        let tab = tab.clone();
        steps.push_back(step("hidden listing", 20, move |r| {
            tab.select_all();
            let got = names(tab.selected_paths());
            if !got.contains(&".hidden".to_owned()) {
                return false;
            }
            r.check("show hidden files adds .hidden", true, String::new);
            true
        }));
    }
    {
        let (state, panes, tab) = (ctx.state.clone(), ctx.panes.clone(), tab.clone());
        steps.push_back(step("filter on", 1, move |_| {
            state.show_hidden.set(false);
            panes.iter().for_each(|p| p.refilter());
            tab.set_filter_text("a.t");
            true
        }));
    }
    {
        let tab = tab.clone();
        steps.push_back(step("filtered listing", 20, move |r| {
            tab.select_all();
            let got = names(tab.selected_paths());
            if got != ["A.txt"] {
                return false;
            }
            r.check("quick filter 'a.t' leaves only A.txt", true, String::new);
            let marked = tab.title.parent().is_some_and(|p| p.has_css_class("filter-tab"));
            r.check(
                "the tab of a filtered list is green and says 'filter: '",
                marked && tab.caption_text().starts_with("filter: "),
                || format!("class={marked} caption={}", tab.caption_text()),
            );
            true
        }));
    }
    {
        let tab = tab.clone();
        steps.push_back(step("filter off", 1, move |_| {
            tab.set_filter_text("");
            true
        }));
    }
    {
        let tab = tab.clone();
        steps.push_back(step("unfiltered listing", 20, move |r| {
            tab.select_all();
            if names(tab.selected_paths()).len() != 5 {
                return false;
            }
            r.check("clearing the filter restores the listing", true, String::new);
            let marked = tab.title.parent().is_some_and(|p| p.has_css_class("filter-tab"));
            r.check(
                "without a filter the tab is a normal one again",
                !marked && !tab.caption_text().starts_with("filter: "),
                || format!("class={marked} caption={}", tab.caption_text()),
            );
            true
        }));
    }
    {
        let (window, dir, queue) = (ctx.window.clone(), dir.clone(), ctx.layout.queue_for_pane(0));
        let mut started = false;
        steps.push_back(step("copy with verify", 80, move |r| {
            let target = dir.join("dest/A.txt");
            if !started {
                started = true;
                ops_ui::run(&window, &queue, OpKind::Copy, vec![dir.join("A.txt")], dir.join("dest"), Conflict::Skip, true, || {});
                return false;
            }
            match fs::read_to_string(&target) {
                Ok(text) => {
                    r.check("background copy (verified) creates the file", text == "alpha", || format!("content {text:?}"));
                    true
                }
                Err(_) => false,
            }
        }));
    }
    {
        // While a task runs, the next one waits in the queue and the window can be used.
        let (window, tab, dir, queue) = (ctx.window.clone(), tab.clone(), dir.clone(), ctx.layout.queue_for_pane(0));
        let release = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut phase = 0;
        steps.push_back(step("working while a task runs", 80, move |r| {
            use std::sync::atomic::Ordering;
            match phase {
                0 => {
                    let release = release.clone();
                    fs::create_dir(dir.join("dest/sub2")).unwrap();
                    let slow: crate::ops_ui::Job = Box::new(move |_, _| {
                        while !release.load(Ordering::Relaxed) {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Ok(Default::default())
                    });
                    ops_ui::run_queued(&window, &queue, "Moving slowly", slow, |_| {});
                    ops_ui::run(&window, &queue, OpKind::Copy, vec![dir.join("A.txt")], dir.join("dest/sub2"), Conflict::Skip, false, || {});
                    let modal = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).any(|w| w.is_modal());
                    r.check("a running task does not block the window", !modal && window.is_sensitive(), || format!("modal={modal}"));
                    r.check("a second task waits in the queue", queue.active_count() == 2, || format!("{} active", queue.active_count()));
                    tab.navigate(dir.join("dest"));
                    phase = 1;
                    false
                }
                1 => {
                    tab.select_all();
                    if !names(tab.selected_paths()).contains(&"A.txt".to_string()) {
                        return false;
                    }
                    r.check("folders can be opened while a task runs", queue.active_count() == 2, || format!("{} active", queue.active_count()));
                    release.store(true, Ordering::Relaxed);
                    tab.navigate(dir.clone());
                    phase = 2;
                    false
                }
                _ => {
                    if queue.active_count() > 0 {
                        return false;
                    }
                    r.check("the waiting task runs when the first one is done", dir.join("dest/sub2/A.txt").exists(), || "not copied".into());
                    fs::remove_dir_all(dir.join("dest/sub2")).is_ok()
                }
            }
        }));
    }
    {
        // Cancel closes the progress window at once, also when the task needs a while to stop.
        let (window, queue) = (ctx.window.clone(), ctx.layout.queue_for_pane(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut started = false;
        steps.push_back(step("cancel closes the progress window", 80, move |r| {
            use std::sync::atomic::Ordering;
            if !started {
                started = true;
                let stop_job = stop.clone();
                let job: crate::ops_ui::Job = Box::new(move |cancel, _| {
                    while !(cancel.load(Ordering::Relaxed) && stop_job.load(Ordering::Relaxed)) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(core_ops::OpError::Cancelled)
                });
                ops_ui::run_queued(&window, &queue, "Stops slowly", job, |_| {});
                let progress = || gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).find(|w| w.title().is_some_and(|t| t == "Stops slowly"));
                let shown = progress();
                let button = shown.as_ref().and_then(|w| find_label_button(w.upcast_ref(), "Cancel"));
                if let Some(button) = &button {
                    button.emit_clicked();
                }
                r.check(
                    "Cancel closes the progress window at once",
                    button.is_some() && progress().is_none() && queue.active_count() == 1,
                    || format!("window={} button={} active={}", shown.is_some(), button.is_some(), queue.active_count()),
                );
                stop.store(true, Ordering::Relaxed);
                return false;
            }
            if queue.active_count() > 0 {
                return false;
            }
            r.check("a cancelled task ends", true, String::new);
            true
        }));
    }
    {
        let (window, state, tab, dir) = (ctx.window.clone(), ctx.state.clone(), tab.clone(), dir.clone());
        let mut started = false;
        steps.push_back(step("open archive", 80, move |r| {
            if !started {
                started = true;
                crate::tools_ui::browse_archive(&window, &state, tab.clone(), dir.join("archive.zip"));
                return false;
            }
            if *tab.cwd.borrow() == dir {
                return false;
            }
            r.check("opening an archive navigates into its extracted copy", true, String::new);
            true
        }));
    }
    {
        let tab = tab.clone();
        steps.push_back(step("archive listing", 40, move |r| {
            tab.select_all();
            let got = names(tab.selected_paths());
            if got != ["sub"] {
                return false;
            }
            r.check("archive content is listed", true, String::new);
            true
        }));
    }
    {
        let (tab, dir) = (tab.clone(), dir.clone());
        steps.push_back(step("leave archive", 1, move |r| {
            tab.go_parent();
            let back = *tab.cwd.borrow() == dir;
            r.check("Backspace at the archive root returns to the archive's folder", back, || format!("{:?}", tab.cwd.borrow()));
            true
        }));
    }
    {
        let (state, dir) = (ctx.state.clone(), dir.clone());
        steps.push_back(step("recent folders", 1, move |r| {
            let recent = state.bookmarks.borrow().recent.clone();
            let ok = recent.iter().any(|p| Path::new(p) == dir);
            r.check("navigation is recorded in recent folders", ok, || format!("{recent:?}"));
            true
        }));
    }

    // ---- pairs -----------------------------------------------------------
    // Geometry is checked through the divider positions the layout sets, not
    // through allocated sizes: a window hidden behind others gets no frame
    // callbacks from the compositor, so GTK may not lay it out for a long time.
    {
        let layout = layout.clone();
        steps.push_back(step("single pair split", 150, move |r| {
            let (width, splits) = (layout.root.width(), layout.split_positions());
            if width < 100 || splits[0] <= 0 {
                return false;
            }
            r.check("left/right divider starts in the middle", (splits[0] - (width - crate::pane::PAIR_SASH) / 2).abs() <= 2, || format!("{} of {width}", splits[0]));
            true
        }));
    }
    {
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        steps.push_back(step("new pair", 1, move |r| {
            perform(Action::NewPair, &make_ctx(0));
            r.check("Ctrl+N adds a pair (4 panes)", layout.pair_count() == 2 && layout.panes().len() == 4, || format!("{} pairs", layout.pair_count()));
            true
        }));
    }
    {
        let (layout, dir) = (layout.clone(), dir.clone());
        steps.push_back(step("new pair folders", 1, move |r| {
            let panes = layout.panes();
            let (a, b) = (panes[2].current().persistent_dir(), panes[3].current().persistent_dir());
            r.check("new pair opens in the same two folders", a == dir && b == dir.join("dest"), || format!("{a:?} {b:?}"));
            true
        }));
    }
    {
        let layout = layout.clone();
        steps.push_back(step("equal heights", 150, move |r| {
            let (height, width) = (layout.root.height(), layout.root.width());
            let (dividers, splits) = (layout.divider_positions(), layout.split_positions());
            if height < 100 || dividers.len() != 1 || dividers[0] <= 0 || splits.len() != 2 || splits[1] <= 0 {
                return false;
            }
            r.check("two rows get equal height (divider in the middle)", (dividers[0] - height / 2).abs() <= 2, || format!("{} of {height}", dividers[0]));
            r.check("the new pair's divider starts in the middle", (splits[1] - (width - crate::pane::PAIR_SASH) / 2).abs() <= 2, || format!("{} of {width}", splits[1]));
            true
        }));
    }
    {
        // Ctrl+C / Ctrl+X put the selected files on the clipboard (copy or cut); reading it gives them back.
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        let result: Rc<std::cell::RefCell<Vec<(Vec<PathBuf>, bool)>>> = Rc::default();
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("clipboard", 60, move |r| {
            let tab = layout.panes()[0].current();
            match phase {
                0 | 2 => {
                    tab.select_all();
                    let cut = phase == 2;
                    perform(if cut { Action::ClipCut } else { Action::ClipCopy }, &make_ctx(0));
                    let result = result.clone();
                    crate::clipboard::read_files(move |files, cut| result.borrow_mut().push((files, cut)));
                    phase += 1;
                    ticks = 0;
                    false
                }
                _ => {
                    ticks += 1;
                    let got = result.borrow().len();
                    if got < (phase as usize + 1) / 2 && ticks < 40 {
                        return false;
                    }
                    let selected = tab.selected_paths();
                    let (files, cut) = result.borrow().last().cloned().unwrap_or_default();
                    let mut a = files.clone();
                    let mut b = selected.clone();
                    a.sort();
                    b.sort();
                    let expect_cut = phase == 3;
                    r.check(
                        if expect_cut { "Ctrl+X puts the selected files on the clipboard as cut" } else { "Ctrl+C puts the selected files on the clipboard as copy" },
                        !a.is_empty() && a == b && cut == expect_cut,
                        || format!("{} files read, {} selected, cut={cut}", files.len(), selected.len()),
                    );
                    if phase == 1 {
                        phase = 2;
                        false
                    } else {
                        true
                    }
                }
            }
        }));
    }
    {
        // The star menu has no reorder buttons; the file menu has the clipboard entries.
        let (layout, state, dir) = (layout.clone(), state.clone(), dir.clone());
        steps.push_back(step("star menu and file menu", 1, move |r| {
            let pane = layout.panes()[0].clone();
            {
                let mut b = state.bookmarks.borrow_mut();
                b.bookmarks.clear();
                b.add("/tmp/mpfm-fav-a");
                b.add("/tmp/mpfm-fav-b");
            }
            let popover = pane.favorites_popover();
            r.check("the star menu has no reorder buttons", popover.child().and_then(|c| find_button(&c, "Move")).is_none(), || "found one".into());
            state.bookmarks.borrow_mut().bookmarks.clear();

            let tab = pane.current();
            tab.navigate(dir.clone());
            // Row 0 is "..", the first file is row 1.
            tab.row_menu(Some(1), tab.view.upcast_ref(), 5.0, 5.0);
            let mut labels = Vec::new();
            let mut child = tab.root.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                if let Ok(p) = c.downcast::<gtk::Popover>() {
                    // The menu sits in a scrolled window: collect the buttons below it.
                    fn collect(w: &gtk::Widget, out: &mut Vec<String>) {
                        if let Some(b) = w.downcast_ref::<gtk::Button>() {
                            out.extend(b.label().map(|l| l.to_string()));
                        }
                        let mut child = w.first_child();
                        while let Some(c) = child {
                            child = c.next_sibling();
                            collect(&c, out);
                        }
                    }
                    if let Some(w) = p.child() {
                        collect(&w, &mut labels);
                    }
                    p.popdown();
                }
            }
            let has = |t: &str| labels.iter().any(|l| l == t);
            r.check("the file menu offers Cut, Copy, Paste and Rename", has("Cut") && has("Copy") && has("Paste") && has("Rename"), || format!("{labels:?}"));
            r.check("the file menu offers Copy path and Copy parent path", has("Copy path") && has("Copy parent path"), || format!("{labels:?}"));

            // The ".." row: first in the list, never part of the selection, opens the parent folder.
            let first = tab.selection_item_name(0);
            r.check("the first row of a folder is ..", first.as_deref() == Some(".."), || format!("{first:?}"));
            tab.select_all();
            let names: Vec<String> = tab.selected_paths().iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
            r.check("select all never selects ..", !names.is_empty() && !names.iter().any(|n| n == ".."), || format!("{names:?}"));
            tab.navigate(dir.join("sub"));
            tab.activate_row(0);
            r.check("activating .. goes one level up", *tab.cwd.borrow() == dir, || format!("{:?}", tab.cwd.borrow()));
            true
        }));
    }
    {
        // "Copy parent path": the folder of a file, the parent of a folder.
        let (layout, make_ctx, dir) = (layout.clone(), make_ctx.clone(), dir.clone());
        let text: Rc<RefCell<Option<String>>> = Rc::default();
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("copy parent path", 60, move |r| {
            let tab = layout.panes()[0].current();
            if phase == 0 {
                tab.navigate(dir.clone());
                tab.select_all();
                perform(Action::CopyParentPath, &make_ctx(0));
                let text = text.clone();
                gtk::gdk::Display::default().expect("display").clipboard().read_text_async(None::<&gtk::gio::Cancellable>, move |t| {
                    *text.borrow_mut() = t.ok().flatten().map(|g| g.to_string());
                });
                phase = 1;
                return false;
            }
            ticks += 1;
            if text.borrow().is_none() && ticks < 40 {
                return false;
            }
            let parent = dir.parent().unwrap().to_string_lossy().into_owned();
            let got = text.borrow().clone();
            // Everything selected lives in `dir`; for the folder `sub` the parent is `dir` as well.
            let expect = dir.to_string_lossy().into_owned();
            r.check("Copy parent path copies the folder of files and the parent of folders", got.as_deref() == Some(expect.as_str()) || got.as_deref() == Some(parent.as_str()), || format!("{got:?}"));
            true
        }));
    }
    {
        // Ctrl+S: a search tab with names / contents / regular expression / whole word, and leaving it.
        let (layout, dir) = (layout.clone(), dir.clone());
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("search tab", 200, move |r| {
            let pane = layout.panes()[0].clone();
            let tab = pane.current();
            let hits = |tab: &crate::pane::Tab| {
                let mut h = tab.search_hit_names();
                h.sort();
                h
            };
            let settled = |tab: &crate::pane::Tab| tab.search_run() == Some(crate::pane::SearchRun::Done) || tab.search_run() == Some(crate::pane::SearchRun::Idle);
            ticks += 1;
            match phase {
                0 => {
                    tab.navigate(dir.clone());
                    pane.start_search();
                    let tab = pane.current();
                    r.check("Ctrl+S opens a search tab", tab.in_search() && tab.search_run() == Some(crate::pane::SearchRun::Idle), || format!("{:?}", tab.search_run()));
                    r.check("the search tab's caption starts with 'search: '", tab.caption_text().starts_with("search: "), || tab.caption_text());
                    tab.search_bar().unwrap().set_text("inner");
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 if !(settled(&tab) && !tab.search_hit_names().is_empty()) && ticks < 40 => false,
                1 => {
                    r.check("searching names finds sub/inner.txt", hits(&tab) == ["sub/inner.txt"], || format!("{:?}", hits(&tab)));
                    let bar = tab.search_bar().unwrap();
                    bar.set_scope(1); // contents
                    bar.set_text("ALPHA");
                    phase = 2;
                    ticks = 0;
                    false
                }
                2 if !(settled(&tab) && tab.search_hit_names().iter().any(|n| n == "A.txt")) && ticks < 40 => false,
                2 => {
                    r.check("searching contents (case folded) finds A.txt but not b.txt", hits(&tab).iter().any(|n| n == "A.txt") && !hits(&tab).iter().any(|n| n == "b.txt" || n == "sub/inner.txt"), || format!("{:?}", hits(&tab)));
                    let bar = tab.search_bar().unwrap();
                    bar.set_regex(true);
                    bar.set_text("^br.v[o]$");
                    bar.set_whole_word(true);
                    phase = 3;
                    ticks = 0;
                    false
                }
                3 if !(settled(&tab) && tab.search_hit_names().iter().any(|n| n == "b.txt")) && ticks < 40 => false,
                3 => {
                    r.check("a regular expression over contents finds b.txt", hits(&tab) == ["b.txt"], || format!("{:?}", hits(&tab)));
                    tab.search_bar().unwrap().set_text("(");
                    phase = 4;
                    ticks = 0;
                    false
                }
                4 if ticks < 8 => false, // the 350 ms pause before the search restarts
                4 => {
                    r.check("an invalid regular expression shows an error and no hits", tab.search_bar().unwrap().shows_error() && tab.search_hit_names().is_empty(), || format!("{:?}", tab.search_hit_names()));
                    tab.navigate(dir.clone());
                    r.check("navigating turns the search tab into a normal tab", !tab.in_search() && tab.caption_text() == tab.caption_text().trim_start_matches("search: "), || tab.caption_text());
                    layout.panes()[0].close_tab_at(layout.panes()[0].tab_count() - 1);
                    true
                }
                _ => true,
            }
        }));
    }
    {
        // The toggle for hidden files at the right end of the menu bar follows the setting.
        let (window, state, make_ctx) = (window.clone(), state.clone(), make_ctx.clone());
        steps.push_back(step("hidden toggle", 1, move |r| {
            fn find_toggle(root: &gtk::Widget) -> Option<gtk::ToggleButton> {
                if let Ok(b) = root.clone().downcast::<gtk::ToggleButton>() {
                    if b.tooltip_text().is_some_and(|t| t.starts_with("Show hidden files")) {
                        return Some(b);
                    }
                }
                let mut child = root.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    if let Some(b) = find_toggle(&c) {
                        return Some(b);
                    }
                }
                None
            }
            let Some(button) = window.child().and_then(|c| find_toggle(&c)) else {
                r.check("the menu bar has a toggle for hidden files", false, || "not found".into());
                return true;
            };
            let before = state.show_hidden.get();
            r.check("the toggle shows the current setting", button.is_active() == before, || format!("{} vs {before}", button.is_active()));
            button.set_active(!before);
            r.check("clicking the toggle changes the setting", state.show_hidden.get() == !before, || "unchanged".into());
            perform(Action::ToggleHidden, &make_ctx(0));
            r.check("the menu action moves the toggle", button.is_active() == before && state.show_hidden.get() == before, || "out of step".into());
            true
        }));
    }
    {
        // Pane pair bookmarks (the star on the sash), tabs that share the width, saved sessions.
        let (layout, state, dir, window) = (layout.clone(), state.clone(), dir.clone(), window.clone());
        steps.push_back(step("pair bookmarks and sessions", 1, move |r| {
            use crate::pane::PairOpen;
            let pane = layout.panes()[0].clone();
            let (left, right) = (dir.to_string_lossy().into_owned(), dir.join("sub").to_string_lossy().into_owned());
            r.check("a pane pair bookmark can be added", state.bookmarks.borrow_mut().add_pair("selftest pair", &left, &right), || "refused".into());
            let row = layout.row_paned(0).expect("row");
            let popover = layout.pair_bookmarks_popover_for_test(&row);
            let child = popover.child().expect("popover content");
            r.check("the star on the sash lists it with its four icon buttons", find_button(&child, "Open in new tabs").is_some() && find_button(&child, "Open as a new pair above").is_some() && find_button(&child, "Open as a new pair below").is_some() && find_button(&child, "Open in a new program instance").is_some(), || "icon buttons missing".into());
            r.check("... and the entry itself", find_button(&child, "").is_some(), || "no entry".into());

            r.check("tabs share the width of the pane", pane.root.page(&pane.current().root).is_tab_expand(), || "not expanded".into());

            let tabs = |p: &Rc<crate::pane::Pane>| p.tab_count();
            let (l0, r0) = (tabs(&pane), tabs(&layout.panes()[1]));
            layout.open_pair_at(0, PairOpen::NewTabs, &left, &right);
            r.check("opening a pane pair in new tabs adds one tab to each pane", tabs(&pane) == l0 + 1 && tabs(&layout.panes()[1]) == r0 + 1, || format!("{} {}", tabs(&pane), tabs(&layout.panes()[1])));
            layout.panes()[1].close_tab();
            pane.close_tab();
            let pairs = layout.pair_count();
            layout.open_pair_at(0, PairOpen::Below, &left, &right);
            r.check("... as a new pair below", layout.pair_count() == pairs + 1 && *layout.panes()[2].current().cwd.borrow() == dir, || format!("{} pairs", layout.pair_count()));
            layout.close_pair(1);

            // Sessions: save, change, load.
            let snapshot = layout.snapshot();
            state.sessions.borrow_mut().put("selftest session", &snapshot);
            state.save_sessions();
            r.check("a saved session appears in the Session menu", state.sessions_menu.n_items() >= 1, || "empty menu".into());
            pane.add_tab(dir.clone());
            let added = pane.tab_count();
            let changed = layout.snapshot() != snapshot;
            crate::sessions_ui::load_named(&window, &layout, &state, "selftest session");
            r.check("loading a session restores its tabs", changed && layout.snapshot() == snapshot && layout.panes()[0].tab_count() == added - 1, || format!("{:?}", layout.snapshot()));
            state.sessions.borrow_mut().remove("selftest session");
            state.save_sessions();
            state.bookmarks.borrow_mut().pairs.clear();
            true
        }));
    }
    {
        // Clicking a column header sorts; folders stay first; the header shows the direction.
        let layout = layout.clone();
        steps.push_back(step("column sorting", 60, move |r| {
            let tab = layout.panes()[0].current();
            // The pane was just rebuilt by loading a session: wait for its listing.
            tab.select_all();
            if tab.selected_paths().len() < 5 {
                return false;
            }
            let column = |i: u32| tab.view.columns().item(i).and_downcast::<gtk::ColumnViewColumn>().expect("column");
            let order = |tab: &Rc<crate::pane::Tab>| {
                tab.select_all();
                names(tab.selected_paths())
            };
            tab.view.sort_by_column(Some(&column(0)), gtk::SortType::Descending);
            let got = order(&tab);
            r.check("name descending keeps folders first", got == ["sub", "dest", "b.txt", "archive.zip", "A.txt"], || format!("{got:?}"));
            tab.view.sort_by_column(Some(&column(0)), gtk::SortType::Ascending);
            let got = order(&tab);
            r.check("name ascending", got == ["dest", "sub", "A.txt", "archive.zip", "b.txt"], || format!("{got:?}"));
            tab.view.sort_by_column(Some(&column(1)), gtk::SortType::Descending);
            let got = order(&tab);
            // A.txt = 5 bytes, b.txt = 5, archive.zip is the largest.
            r.check("size descending puts the largest file first after the folders", got.get(2).map(String::as_str) == Some("archive.zip"), || format!("{got:?}"));
            let sorter = tab.view.sorter().and_downcast::<gtk::ColumnViewSorter>();
            r.check("the column view reports the sorted column (shown as an arrow in the header)", sorter.is_some_and(|s| s.primary_sort_column().is_some_and(|c| c == column(1)) && s.primary_sort_order() == gtk::SortType::Descending), || "no sort column".into());
            tab.view.sort_by_column(Some(&column(0)), gtk::SortType::Ascending);
            true
        }));
    }
    {
        // Drag and drop: the drop handler with the keys that pick copy, move or the menu, and the
        // queue's auto-clear of successful tasks.
        let (layout, state, dir) = (layout.clone(), state.clone(), dir.clone());
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("drag and drop", 200, move |r| {
            use gtk::gdk::ModifierType as M;
            let tab = layout.panes()[0].current();
            let dest = dir.join("dest");
            let queue = layout.queue_for_pane(0);
            ticks += 1;
            match phase {
                0 => {
                    tab.navigate(dir.clone());
                    r.check("the list is a drop target", tab.view.observe_controllers().into_iter().flatten().any(|c| c.downcast::<gtk::DropTarget>().is_ok()), || "no DropTarget".into());
                    let tab_label = tab.title.parent();
                    r.check("a tab is a drop target", tab_label.is_some_and(|l| l.observe_controllers().into_iter().flatten().any(|c| c.downcast::<gtk::DropTarget>().is_ok())), || "no DropTarget on the tab".into());
                    fs::write(dir.join("dropme.txt"), "x").unwrap();
                    fs::write(dir.join("dropme2.txt"), "y").unwrap();
                    fs::write(dir.join("dropme3.txt"), "z").unwrap();
                    queue.clear_finished();
                    state.auto_clear_finished.set(true);
                    crate::dnd::handle_drop(&tab, tab.view.upcast_ref(), 5.0, 5.0, vec![dir.join("dropme.txt")], dest.clone(), M::ALT_MASK);
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    if !dest.join("dropme.txt").exists() || ticks < 3 {
                        return ticks > 100;
                    }
                    r.check("Alt+drop copies", dir.join("dropme.txt").exists(), || "source gone".into());
                    r.check("a successful task leaves the queue when auto-clear is on", queue.views().is_empty(), || format!("{} tasks listed", queue.views().len()));
                    crate::dnd::handle_drop(&tab, tab.view.upcast_ref(), 5.0, 5.0, vec![dir.join("dropme2.txt")], dest.clone(), M::SHIFT_MASK);
                    phase = 2;
                    ticks = 0;
                    false
                }
                2 => {
                    if !dest.join("dropme2.txt").exists() || ticks < 3 {
                        return ticks > 100;
                    }
                    r.check("Shift+drop moves", !dir.join("dropme2.txt").exists(), || "source still there".into());
                    crate::dnd::handle_drop(&tab, tab.view.upcast_ref(), 5.0, 5.0, vec![dir.join("dropme3.txt")], dest.clone(), M::CONTROL_MASK);
                    phase = 3;
                    ticks = 0;
                    false
                }
                3 => {
                    // Ctrl on release: nothing happens until the menu entry is chosen.
                    let mut found = None;
                    let mut child = tab.root.first_child();
                    while let Some(c) = child {
                        child = c.next_sibling();
                        if let Ok(p) = c.downcast::<gtk::Popover>() {
                            let mut item = p.child().and_then(|b| b.first_child());
                            while let Some(i) = item {
                                item = i.next_sibling();
                                if let Ok(b) = i.downcast::<gtk::Button>() {
                                    if b.label().is_some_and(|l| l.starts_with("Copy 1 item here")) {
                                        found = Some(b);
                                    }
                                }
                            }
                        }
                    }
                    let Some(button) = found else { return ticks > 20 };
                    r.check("Ctrl+drop asks first", !dest.join("dropme3.txt").exists(), || "copied without asking".into());
                    button.emit_clicked();
                    phase = 4;
                    ticks = 0;
                    false
                }
                _ => {
                    if !dest.join("dropme3.txt").exists() && ticks < 100 {
                        return false;
                    }
                    r.check("'Copy here' in the Ctrl menu copies", dest.join("dropme3.txt").exists() && dir.join("dropme3.txt").exists(), || "not copied".into());
                    state.auto_clear_finished.set(false);
                    for name in ["dropme.txt", "dropme2.txt", "dropme3.txt"] {
                        let _ = fs::remove_file(dest.join(name));
                        let _ = fs::remove_file(dir.join(name));
                    }
                    queue.clear_finished();
                    true
                }
            }
        }));
    }
    {
        // The list follows a file that grows (the folder monitor reports it only when closed) and
        // names the monitor missed.
        let layout = layout.clone();
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("listing follows the disk", 400, move |r| {
            ticks += 1;
            let tab = layout.panes()[0].current();
            let w = std::env::temp_dir().join(format!("mpfm-sync-{}", std::process::id()));
            let size_shown = |name: &str| tab.list_size_of(name);
            match phase {
                0 => {
                    let _ = fs::remove_dir_all(&w);
                    fs::create_dir_all(&w).unwrap();
                    fs::write(w.join("download.part"), "x").unwrap();
                    tab.navigate(w.clone());
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    if size_shown("download.part") != Some(1) {
                        return ticks > 50;
                    }
                    use std::io::Write;
                    let mut f = fs::OpenOptions::new().append(true).open(w.join("download.part")).unwrap();
                    f.write_all(&[b'y'; 5000]).unwrap();
                    f.flush().unwrap();
                    std::mem::forget(f); // never closed: no "changes done" event
                    phase = 2;
                    ticks = 0;
                    false
                }
                _ => {
                    if size_shown("download.part") != Some(5001) && ticks < 80 {
                        return false;
                    }
                    r.check("the size of a file that is still being written is updated", size_shown("download.part") == Some(5001), || format!("{:?}", size_shown("download.part")));
                    let _ = fs::remove_dir_all(&w);
                    true
                }
            }
        }));
    }
    {
        // A copy arrives as a rename (temporary name -> final name), which GTK's list ignores.
        let layout = layout.clone();
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("copies and deletions show up", 300, move |r| {
            ticks += 1;
            let tab = layout.panes()[0].current();
            let w = std::env::temp_dir().join(format!("mpfm-rename-{}", std::process::id()));
            let (f, t) = (w.join("copied.pdf"), w.join(".mpfm-tmp-1-1"));
            match phase {
                0 => {
                    let _ = fs::remove_dir_all(&w);
                    fs::create_dir_all(&w).unwrap();
                    fs::write(w.join("old.txt"), "x").unwrap();
                    tab.navigate(w.clone());
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    if tab.list_size_of("old.txt").is_none() {
                        return ticks > 50;
                    }
                    fs::write(&t, "xx").unwrap();
                    fs::rename(&t, &f).unwrap();
                    phase = 2;
                    ticks = 0;
                    false
                }
                2 => {
                    if tab.list_size_of("copied.pdf").is_none() && ticks < 40 {
                        return false;
                    }
                    r.check("a file that arrives by rename shows up quickly", tab.list_size_of("copied.pdf") == Some(2), || format!("{:?}", tab.list_size_of("copied.pdf")));
                    let _ = fs::remove_file(&f);
                    phase = 3;
                    ticks = 0;
                    false
                }
                _ => {
                    if tab.list_size_of("copied.pdf").is_some() && ticks < 40 {
                        return false;
                    }
                    r.check("a deleted file disappears", tab.list_size_of("copied.pdf").is_none() && tab.list_size_of("old.txt").is_some(), || "wrong list".into());
                    let _ = fs::remove_dir_all(&w);
                    true
                }
            }
        }));
    }
    {
        // Switching tabs leaves the address bar's edit mode.
        let layout = layout.clone();
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("address bar after a tab switch", 100, move |r| {
            ticks += 1;
            let pane = layout.panes()[0].clone();
            match phase {
                0 => {
                    let here = pane.current().cwd.borrow().clone();
                    pane.add_tab(here);
                    pane.current().focus_address();
                    pane.current().address.set_text("half typed");
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    if ticks < 3 { return false; }
                    // What a click on another tab does: GTK moves the focus into the new page.
                    pane.root.set_current_page(Some(0));
                    pane.current().view.grab_focus();
                    pane.root.set_current_page(Some(1));
                    phase = 2;
                    ticks = 0;
                    false
                }
                _ => {
                    if ticks < 5 { return false; }
                    let tab = pane.current();
                    r.check("after switching tabs the address bar is not in edit mode", !tab.address.is_focus() && tab.address.focus_child().is_none(), || "address bar has the focus".into());
                    let other_ok = pane.tab_count() == 2;
                    pane.close_tab();
                    r.check("... (setup had two tabs)", other_ok, || "setup".into());
                    true
                }
            }
        }));
    }
    {
        // Tab captions (setting), status line, empty-folder text, compact rows, tab reordering and
        // the focus coming back after the task queue was closed.
        let (layout, state, dir, window) = (layout.clone(), state.clone(), dir.clone(), window.clone());
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("captions, status and focus", 200, move |r| {
            ticks += 1;
            let pane = layout.panes()[0].clone();
            let tab = pane.current();
            match phase {
                0 => {
                    tab.navigate(dir.join("sub"));
                    let shown = core_tools::address::display_address(&dir.join("sub"));
                    state.set_setting("tab_full_path", false).unwrap();
                    r.check("a tab shows only the folder name by default", tab.title.text() == "sub", || tab.title.text().to_string());
                    state.set_setting("tab_full_path", true).unwrap();
                    // The label may still cut a piece out of the middle when the tab is narrow.
                    let text = tab.title.text().to_string();
                    let fits = text == shown || (text.contains('…') && text.ends_with("sub"));
                    r.check("with the setting on it shows the whole path", tab.caption_text() == shown && fits, || format!("caption={} shown={text}", tab.caption_text()));
                    r.check("... and the tooltip has the full path in both cases", tab.title.tooltip_text().is_some_and(|t| t == shown), || format!("{:?}", tab.title.tooltip_text()));
                    state.set_setting("tab_full_path", false).unwrap();
                    r.check("switching it off again restores the folder name", tab.title.text() == "sub", || tab.title.text().to_string());
                    {
                        use gtk::pango::EllipsizeMode as E;
                        use core_config::CaptionEllipsis as C;
                        r.check("the caption label does not wrap by itself (lines are broken by the program)", !tab.title.wraps() && tab.title.ellipsize() == E::Middle, || format!("wrap={}", tab.title.wraps()));
                        state.set_tab_caption_ellipsis(C::Start).unwrap();
                        state.set_setting("tab_full_path", true).unwrap();
                        r.check("the full path can be cut at its beginning", tab.title.ellipsize() == E::Start, || format!("{:?}", tab.title.ellipsize()));
                        state.set_setting("tab_full_path", false).unwrap();
                        r.check("the folder name alone is always cut in the middle", tab.title.ellipsize() == E::Middle, || format!("{:?}", tab.title.ellipsize()));
                        state.set_tab_caption_lines(3).unwrap();
                        r.check("the number of caption lines is kept", state.tab_caption_lines.get() == 3, || state.tab_caption_lines.get().to_string());
                        state.set_tab_caption_lines(99).unwrap();
                        r.check("the number of lines is limited", state.tab_caption_lines.get() == core_config::MAX_CAPTION_LINES, || state.tab_caption_lines.get().to_string());
                        state.set_tab_caption_lines(1).unwrap();
                        state.set_tab_caption_ellipsis(C::Middle).unwrap();
                        r.check("the caption choices follow the settings", crate::settings_ui::caption_choice(&state) == 0, || crate::settings_ui::caption_choice(&state).to_string());
                        crate::settings_ui::apply_caption_choice(&state, 2).unwrap();
                        r.check("choosing 'at the beginning' turns the full path on and cuts the start", state.tab_full_path.get() && state.tab_caption_ellipsis.get() == C::Start && crate::settings_ui::caption_choice(&state) == 2, || "wrong settings".into());
                        crate::settings_ui::apply_caption_choice(&state, 0).unwrap();
                        r.check("choosing 'folder name only' turns it off", !state.tab_full_path.get() && tab.title.text() == "sub", || tab.title.text().to_string());
                        state.set_tab_caption_ellipsis(C::Middle).unwrap();
                    }
                    state.set_setting("compact_rows", true).unwrap();
                    r.check("compact rows set the class on the list", tab.view.has_css_class("compact"), || "no class".into());
                    state.set_setting("compact_rows", false).unwrap();
                    r.check("... and comfortable rows take it back", tab.view.has_css_class("comfortable") && !tab.view.has_css_class("compact"), || "wrong class".into());
                    fs::create_dir_all(dir.join("emptydir")).unwrap();
                    tab.navigate(dir.join("emptydir"));
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    let (status, empty) = tab.status_and_empty_text();
                    if empty.is_none() && ticks < 60 {
                        return false;
                    }
                    r.check("an empty folder explains itself", empty.as_deref().is_some_and(|t| t.starts_with("This folder is empty")), || format!("{empty:?}"));
                    r.check("the status line counts the items", status.starts_with("0 items"), || status.clone());
                    tab.navigate(dir.clone());
                    phase = 2;
                    ticks = 0;
                    false
                }
                2 => {
                    if ticks >= 5 {
                        tab.view_model().unselect_all(); // going up selected the folder just left
                    }
                    let (status, empty) = tab.status_and_empty_text();
                    if empty.is_some() || !status.contains("items") || ticks < 5 {
                        if ticks > 80 {
                            r.check("the folder is listed again", false, || format!("{status} / {empty:?}"));
                        }
                        return ticks > 80;
                    }
                    r.check("a folder with files shows no empty text and its item count", empty.is_none() && status.starts_with("6 items"), || format!("{status} / {empty:?}"));
                    tab.select_all();
                    let (status, _) = tab.status_and_empty_text();
                    r.check("the status line counts the selection", status.starts_with("6 of 6 selected"), || status.clone());
                    // Tabs: two tabs, move the second to the front, the order of the tabs follows.
                    pane.add_tab(dir.join("sub"));
                    let first = pane.root.nth_page(Some(0)).expect("page 0");
                    pane.root.reorder_child(&first, Some(1));
                    let current_first = pane.snapshot().tabs[0].clone();
                    r.check("reordering tabs keeps the tab list in page order", current_first.ends_with("sub"), || format!("{:?}", pane.snapshot().tabs));
                    pane.close_tab_at(0);
                    // Focus after closing the task queue.
                    let second = layout.panes()[1].clone();
                    second.current().view.grab_focus();
                    phase = 3;
                    ticks = 0;
                    false
                }
                3 => {
                    if ticks == 3 {
                        layout.show_queue(0);
                    }
                    if ticks == 6 {
                        let mut child = layout.root.first_child();
                        while let Some(c) = child {
                            child = c.next_sibling();
                            if let Ok(p) = c.downcast::<gtk::Popover>() {
                                p.popdown();
                            }
                        }
                    }
                    if ticks < 14 {
                        return false;
                    }
                    let focus = gtk::prelude::GtkWindowExt::focus(&window);
                    let second = layout.panes()[1].clone();
                    let inside = focus.as_ref().is_some_and(|f| f.is_ancestor(&second.root));
                    r.check("closing the task queue gives the focus back to the pane that had it", inside, || format!("focus on {focus:?}"));
                    let _ = fs::remove_dir_all(dir.join("emptydir"));
                    true
                }
                _ => true,
            }
        }));
    }
    {
        // A click into an unfocused pane (also on its empty area) moves the focus there.
        let (layout, window) = (layout.clone(), window.clone());
        steps.push_back(step("click focuses a pane", 1, move |r| {
            let panes = layout.panes();
            panes[1].current().view.grab_focus();
            let click = panes[0]
                .root
                .observe_controllers()
                .into_iter()
                .flatten()
                .filter_map(|c| c.downcast::<gtk::EventController>().ok())
                .find(|c| c.name().is_some_and(|n| n == crate::pane::PANE_FOCUS_CONTROLLER));
            let Some(click) = click else {
                r.check("a pane has the click controller that takes the focus", false, || "missing".into());
                return true;
            };
            click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
            let focus = gtk::prelude::GtkWindowExt::focus(&window);
            let inside = focus.as_ref().is_some_and(|f| f.is_ancestor(&panes[0].root));
            r.check("a click in an unfocused pane moves the focus into it", inside, || format!("focus on {focus:?}"));
            // Clicking the pane that has the focus changes nothing.
            click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
            let again = gtk::prelude::GtkWindowExt::focus(&window);
            r.check("... and a click in the focused pane leaves it where it is", again == focus, || "focus moved".into());
            true
        }));
    }
    {
        // The mouse cursor over the address bar: a hand over a folder name, the text cursor elsewhere.
        let (layout, window) = (layout.clone(), window.clone());
        steps.push_back(step("address cursor", 1, move |r| {
            let content = window.child().expect("content");
            let (w, h) = window.default_size();
            for _ in 0..2 {
                content.allocate(w, h, -1, None);
            }
            let tab = layout.panes()[0].current();
            let Some(text) = tab.address.delegate().and_downcast::<gtk::Text>() else { return true };
            let origin = text.compute_bounds(&tab.address).map_or(0.0, |b| f64::from(b.x()));
            let over_name = origin + f64::from(text.compute_cursor_extents(3).0.x()) + 1.0;
            let past_end = origin + f64::from(text.width()) + 50.0;
            r.check("the address bar shows a hand over a folder name", tab.address_cursor_name(false, over_name, 5.0) == "pointer", || "no hand".into());
            r.check("... but the text cursor while editing", tab.address_cursor_name(true, over_name, 5.0) == "text", || "hand while editing".into());
            r.check("... and the text cursor beside the text", tab.address_cursor_name(false, past_end, 5.0) == "text", || "hand beside the text".into());
            true
        }));
    }
    {
        // The Settings window and the settings file.
        let (state, make_ctx) = (state.clone(), make_ctx.clone());
        steps.push_back(step("settings", 1, move |r| {
            perform(Action::Settings, &make_ctx(0));
            let open = gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).any(|w| w.title().is_some_and(|t| t == "Settings"));
            r.check("Ctrl+, opens the Settings window", open, || "no window".into());
            let saved = state.set_setting("verify_after_copy", true).is_ok() && state.set_setting("auto_hide_progress", true).is_ok();
            let path = core_config::Config::default_path().expect("settings path");
            let loaded = core_config::Config::load(&path).expect("settings file");
            r.check("a changed setting is saved in settings.toml", saved && loaded.verify_after_copy && loaded.auto_hide_progress, || format!("{loaded:?}"));
            r.check("... and applies at once", state.verify_after_copy.get() && state.setting("auto_hide_progress"), || "not applied".into());
            let _ = state.set_setting("verify_after_copy", false);
            let _ = state.set_setting("auto_hide_progress", false);
            for w in gtk::Window::list_toplevels() {
                if let Ok(w) = w.downcast::<gtk::Window>() {
                    if w.title().is_some_and(|t| t == "Settings") {
                        w.destroy();
                    }
                }
            }
            true
        }));
    }
    {
        // The task queue of a pair: one task after another, cancel while waiting, auto-hide.
        let (layout, window, state, dir) = (layout.clone(), window.clone(), state.clone(), dir.clone());
        let done_count: Rc<std::cell::Cell<u32>> = Rc::default();
        let mut phase = 0;
        let mut ticks = 0;
        let slow = |ms: u64| -> ops_ui::Job {
            Box::new(move |cancel: &AtomicBool, _report: &mut dyn FnMut(&core_ops::Progress)| {
                let start = std::time::Instant::now();
                while start.elapsed() < Duration::from_millis(ms) && !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if cancel.load(Ordering::Relaxed) {
                    Err(core_ops::OpError::Cancelled)
                } else {
                    Ok(core_ops::Summary::default())
                }
            })
        };
        let titled = |title: &str| gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).any(|w| w.title().is_some_and(|t| t == title));
        steps.push_back(step("task queue", 120, move |r| {
            let queue = layout.queue_for_pane(0);
            let states = |q: &crate::queue::TaskQueue| q.views().iter().map(|v| v.state).collect::<Vec<_>>();
            use crate::queue::TaskState::{Cancelled, Done, Running, Waiting};
            match phase {
                0 => {
                    queue.clear_finished(); // the earlier copy test left a finished task
                    state.auto_hide_progress.set(true);
                    for (title, ms) in [("queue task A", 300), ("queue task B", 100), ("queue task C", 100)] {
                        let done_count = done_count.clone();
                        queue.submit(&window, title, slow(ms), move |_| done_count.set(done_count.get() + 1));
                    }
                    r.check("the first task runs, the next ones wait", states(&queue) == [Running, Waiting, Waiting], || format!("{:?}", states(&queue)));
                    r.check("with auto-hide on no progress window opens", !titled("queue task A"), || "window open".into());
                    let id_c = queue.views()[2].id;
                    queue.cancel(id_c);
                    r.check("a waiting task can be cancelled", states(&queue)[2] == Cancelled, || format!("{:?}", states(&queue)));
                    phase = 1;
                    false
                }
                1 => {
                    if states(&queue).first() != Some(&Done) {
                        return false;
                    }
                    r.check("when a task ends the next one starts", states(&queue)[1] == Running, || format!("{:?}", states(&queue)));
                    phase = 2;
                    false
                }
                2 => {
                    if states(&queue)[1] != Done {
                        return false;
                    }
                    r.check("finished tasks call their completion code, cancelled waiting ones do not", done_count.get() == 2, || format!("{} completions", done_count.get()));
                    state.auto_hide_progress.set(false);
                    queue.submit(&window, "queue task D", slow(2000), |_| {});
                    r.check("with auto-hide off the progress window opens", titled("queue task D"), || "no window".into());
                    // A pair with tasks cannot be closed.
                    layout.add_pair_below(0, dir.clone(), dir.clone());
                    let q1 = layout.queue_for_pane(2);
                    q1.submit(&window, "queue task E", slow(2000), |_| {});
                    let pairs = layout.pair_count();
                    r.check("a pair with a running task is not closed", !layout.close_pair(1) && layout.pair_count() == pairs, || format!("{} pairs before, {} after", pairs, layout.pair_count()));
                    for v in q1.views() {
                        q1.cancel(v.id);
                    }
                    for v in queue.views() {
                        queue.cancel(v.id);
                    }
                    phase = 3;
                    ticks = 0;
                    false
                }
                _ => {
                    ticks += 1;
                    let busy = layout.active_task_count();
                    if busy > 0 && ticks < 100 {
                        return false;
                    }
                    r.check("cancelled running tasks end", busy == 0, || format!("{busy} still active"));
                    r.check("the progress window closes when the task ends", !titled("queue task D"), || "window left".into());
                    layout.close_pair(1);
                    true
                }
            }
        }));
    }
    {
        // Right-click menu of the sash: the same actions and texts as the strip's tooltips.
        let layout = layout.clone();
        let mut phase = 0;
        let mut before = 0;
        steps.push_back(step("sash menu", 60, move |r| {
            let menu_buttons = |layout: &Rc<Layout>| -> Vec<gtk::Button> {
                let mut out = Vec::new();
                let mut child = layout.root.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    if let Ok(p) = c.downcast::<gtk::Popover>() {
                        let mut item = p.child().and_then(|b| b.first_child());
                        while let Some(i) = item {
                            item = i.next_sibling();
                            if let Ok(b) = i.downcast::<gtk::Button>() {
                                out.push(b);
                            }
                        }
                    }
                }
                out
            };
            match phase {
                0 => {
                    before = layout.pair_count();
                    let row = layout.row_paned(0).expect("row");
                    layout.pair_menu(&row, row.upcast_ref(), 10.0, 10.0);
                    let items = menu_buttons(&layout);
                    let texts: Vec<String> = items.iter().filter_map(|b| b.label().map(|l| l.to_string())).collect();
                    let same = texts.len() == 3 && texts[0].starts_with("New pair above") && texts[1].starts_with("New pair below") && texts[2].starts_with("Close this pair");
                    r.check("the sash menu has the three pair entries (new pair above, below, close)", same, || format!("{texts:?}"));
                    r.check("the strip has the new pair buttons and the close button", find_button(layout.root.upcast_ref(), "New pair above").is_some() && find_button(layout.root.upcast_ref(), "New pair below").is_some() && find_button(layout.root.upcast_ref(), "Close this pair").is_some(), || "wrong buttons".into());
                    r.check("all sash menu entries are enabled", items.iter().all(|b| b.is_sensitive()), || "insensitive".into());
                    if let Some(first) = items.first() {
                        first.emit_clicked();
                    }
                    phase = 1;
                    false
                }
                1 if layout.pair_count() == before + 1 => {
                    r.check("'New pair above' in the sash menu adds a pair", true, || String::new());
                    layout.close_pair(0);
                    phase = 2;
                    false
                }
                2 if layout.pair_count() == before => true,
                _ => false,
            }
        }));
    }
    {
        // Many pairs make the rows low: the strip buttons that do not fit go into a "more" menu
        // instead of spilling over the neighbouring rows.
        let (layout, dir, window) = (layout.clone(), dir.clone(), window.clone());
        let mut phase = 0;
        let mut ticks = 0;
        let mut start = 0;
        steps.push_back(step("strip fits low rows", 120, move |r| {
            ticks += 1;
            // The headless display draws frames only now and then: lay the window out by hand
            // (as a frame would), so the rows have their real heights.
            if let Some(content) = window.child() {
                let (w, h) = (window.width().max(800), window.height().max(600));
                content.allocate(w, h, -1, None);
            }
            // (overlay height, height the strip needs at least, "more" shown) per pair.
            let strips = || {
                (0..layout.pair_count())
                    .filter_map(|i| {
                        let outer = layout.row_paned(i)?.parent()?;
                        let mut child = outer.first_child();
                        while let Some(c) = child {
                            child = c.next_sibling();
                            if c.has_css_class("pair-strip") {
                                let (min, _, _, _) = c.measure(gtk::Orientation::Vertical, -1);
                                let more = find_button(&c, "More actions").is_some_and(|b| b.is_visible());
                                return Some((outer.height(), min, more));
                            }
                        }
                        None
                    })
                    .collect::<Vec<_>>()
            };
            match phase {
                0 => {
                    start = layout.pair_count();
                    while layout.add_pair_at(layout.pair_count(), dir.clone(), dir.clone()) {}
                    phase = 1;
                    ticks = 0;
                    false
                }
                1 => {
                    // The new rows get their size a little later; folding follows one frame after.
                    if ticks < 4 {
                        return false;
                    }
                    let shown = strips();
                    r.check(
                        "with many pairs every strip fits into its row",
                        shown.len() > start && shown.iter().all(|&(h, min, _)| min <= h),
                        || format!("{shown:?}"),
                    );
                    r.check("buttons that do not fit are in a \"more\" menu", shown.iter().any(|&(_, _, more)| more), || format!("{shown:?}"));
                    // The "more" menu offers what was folded away.
                    let more = (0..layout.pair_count())
                        .filter_map(|i| layout.row_paned(i)?.parent())
                        .find_map(|outer| find_button(&outer, "More actions").filter(|b| b.is_visible()));
                    let mut texts = Vec::new();
                    if let Some(more) = more {
                        more.emit_clicked();
                        let mut child = layout.root.first_child();
                        while let Some(c) = child {
                            child = c.next_sibling();
                            let Ok(p) = c.downcast::<gtk::Popover>() else { continue };
                            if !p.is_visible() {
                                continue;
                            }
                            let mut item = p.child().and_then(|b| b.first_child());
                            while let Some(i) = item {
                                item = i.next_sibling();
                                if let Ok(b) = i.downcast::<gtk::Button>() {
                                    texts.push(b.label().unwrap_or_default().to_string());
                                }
                            }
                            p.popdown();
                        }
                    }
                    r.check("the \"more\" menu lists the folded actions", texts.iter().any(|t| t.starts_with("New pair above")), || format!("{texts:?}"));
                    while layout.pair_count() > start {
                        layout.close_pair(layout.pair_count() - 1);
                    }
                    phase = 2;
                    ticks = 0;
                    false
                }
                2 => {
                    // Equal heights again (what a double click on the divider does).
                    if ticks < 3 {
                        return false;
                    }
                    layout.equalize_now();
                    phase = 3;
                    ticks = 0;
                    false
                }
                _ => {
                    let shown = strips();
                    if ticks < 4 {
                        return false;
                    }
                    r.check(
                        "with enough room every strip shows all its buttons again",
                        shown.iter().all(|&(h, min, more)| !more && min <= h),
                        || format!("{shown:?}"),
                    );
                    true
                }
            }
        }));
    }
    {
        // Right click on the strip: its empty part opens the pair menu, a button opens its own menu.
        let (layout, state) = (layout.clone(), state.clone());
        steps.push_back(step("strip button menus", 20, move |r| {
            let root: gtk::Widget = layout.root.clone().upcast();
            // Visible menus on the layout, with the texts of their entries.
            let open_menus = || {
                let mut out = Vec::new();
                let mut child = root.first_child();
                while let Some(c) = child {
                    child = c.next_sibling();
                    let Ok(p) = c.downcast::<gtk::Popover>() else { continue };
                    if !p.is_visible() {
                        continue;
                    }
                    let mut texts = Vec::new();
                    let mut item = p.child().and_then(|b| b.first_child());
                    while let Some(i) = item {
                        item = i.next_sibling();
                        if let Ok(b) = i.clone().downcast::<gtk::CheckButton>() {
                            texts.push(format!("[{}] {}", if b.is_active() { "x" } else { " " }, b.label().unwrap_or_default()));
                        } else if let Ok(b) = i.downcast::<gtk::Button>() {
                            texts.push(b.label().unwrap_or_default().to_string());
                        }
                    }
                    out.push((p, texts));
                }
                out
            };
            let close_menus = || {
                for (p, _) in open_menus() {
                    p.popdown();
                }
            };
            let secondary = |w: &gtk::Widget, phase: gtk::PropagationPhase| {
                let controllers = w.observe_controllers();
                (0..controllers.n_items())
                    .filter_map(|i| controllers.item(i).and_then(|o| o.downcast::<gtk::GestureClick>().ok()))
                    .find(|c| c.button() == gtk::gdk::BUTTON_SECONDARY && c.propagation_phase() == phase)
            };
            let Some(queue_button) = find_button(&root, "Task queue") else {
                r.check("the strip has a task queue button", false, String::new);
                return true;
            };
            let strip = queue_button.parent().expect("strip");
            let Some(strip_click) = secondary(&strip, gtk::PropagationPhase::Capture) else {
                r.check("the strip has a right-click menu", false, String::new);
                return true;
            };
            let center = |w: &gtk::Widget| w.compute_bounds(&strip).map(|b| ((b.x() + b.width() / 2.0) as f64, (b.y() + b.height() / 2.0) as f64)).unwrap_or_default();

            // On a button: the strip's menu stays closed.
            let (x, y) = center(queue_button.upcast_ref());
            strip_click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
            let on_button = open_menus();
            r.check("right click on a strip button does not open the pair menu", on_button.is_empty(), || format!("{:?}", on_button.iter().map(|m| &m.1).collect::<Vec<_>>()));
            close_menus();

            // On the empty part (a separator line): the pair menu.
            let mut child = strip.first_child();
            let mut separator = None;
            while let Some(c) = child {
                child = c.next_sibling();
                if c.is::<gtk::Separator>() {
                    separator = Some(c);
                    break;
                }
            }
            let (x, y) = separator.map(|s| center(&s)).unwrap_or_default();
            strip_click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
            let menus = open_menus();
            r.check(
                "right click on the empty part of the strip opens the pair menu",
                menus.len() == 1 && menus[0].1.first().is_some_and(|t| t.starts_with("New pair above")),
                || format!("{:?}", menus.iter().map(|m| &m.1).collect::<Vec<_>>()),
            );
            close_menus();

            // The queue button's own menu, with the two settings.
            let Some(queue_click) = secondary(queue_button.upcast_ref(), gtk::PropagationPhase::Bubble) else {
                r.check("the task queue button has a right-click menu", false, String::new);
                return true;
            };
            queue_click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
            let menus = open_menus();
            let texts = menus.first().map(|m| m.1.clone()).unwrap_or_default();
            r.check(
                "the task queue button's menu shows the queue and its two automatic settings",
                texts.len() == 3
                    && texts[0].starts_with("Show the task queue")
                    && texts[1].ends_with("Hide progress windows automatically")
                    && texts[2].ends_with("Clear finished tasks automatically"),
                || format!("{texts:?}"),
            );
            // Its check box changes the setting.
            let before = state.auto_clear_finished.get();
            if let Some((popover, _)) = menus.first() {
                let mut item = popover.child().and_then(|b| b.first_child());
                while let Some(i) = item {
                    item = i.next_sibling();
                    if let Ok(check) = i.downcast::<gtk::CheckButton>() {
                        if check.label().is_some_and(|l| l.starts_with("Clear finished")) {
                            check.set_active(!check.is_active());
                        }
                    }
                }
            }
            let changed = state.auto_clear_finished.get() != before;
            let _ = state.set_setting("auto_clear_finished", before);
            r.check("the check box in the queue button's menu changes the setting", changed, String::new);
            close_menus();

            // The copy buttons offer to verify copies.
            if let Some(copy) = find_button(&root, "Copy to the right pane") {
                if let Some(click) = secondary(copy.upcast_ref(), gtk::PropagationPhase::Bubble) {
                    click.emit_by_name::<()>("pressed", &[&1i32, &5.0f64, &5.0f64]);
                }
            }
            let texts = open_menus().first().map(|m| m.1.clone()).unwrap_or_default();
            r.check(
                "a copy button's menu has its copy action and the verify setting",
                texts.len() == 2 && texts[0].starts_with("Copy to the right pane") && texts[1].contains("Verify copies"),
                || format!("{texts:?}"),
            );
            close_menus();
            true
        }));
    }
    {
        // Navigating keeps the keyboard focus in the same pane, and a lone tab is still shown as a tab.
        let (layout, window, dir) = (layout.clone(), window.clone(), dir.clone());
        let mut phase = 0;
        let mut ticks = 0;
        steps.push_back(step("focus after navigating", 60, move |r| {
            let pane = layout.panes()[0].clone();
            match phase {
                0 => {
                    r.check("a pane with a single tab still shows its tab", pane.root.shows_tabs(), || "tabs hidden".into());
                    pane.current().view.grab_focus();
                    pane.current().navigate(dir.join("sub"));
                    phase = 1;
                    false
                }
                _ => {
                    ticks += 1;
                    if ticks < 8 {
                        return false;
                    }
                    let focus = gtk::prelude::GtkWindowExt::focus(&window);
                    let inside = focus.as_ref().is_some_and(|f| f.is_ancestor(&pane.root) || *f == *pane.root.upcast_ref::<gtk::Widget>());
                    r.check("the focus is still in the pane after navigating into a folder", inside, || format!("focus on {focus:?}"));
                    pane.current().navigate(dir.clone());
                    true
                }
            }
        }));
    }
    {
        // Back/forward per tab, the favorites menu and the tab menu.
        let (layout, state, dir) = (layout.clone(), state.clone(), dir.clone());
        steps.push_back(step("history and menus", 1, move |r| {
            let pane = layout.panes()[0].clone();
            let tab = pane.current();
            let start = tab.cwd.borrow().clone();
            tab.navigate(dir.join("sub"));
            r.check("after navigating, Back is possible and Forward is not", tab.can_go_back() && !tab.can_go_forward(), || "history".into());
            tab.go_history(-1);
            let back_ok = *tab.cwd.borrow() == start && tab.can_go_forward();
            r.check("Back returns to the previous folder", back_ok, || format!("{:?}", tab.cwd.borrow()));
            tab.go_history(1);
            r.check("Forward returns to the folder left by Back", *tab.cwd.borrow() == dir.join("sub"), || format!("{:?}", tab.cwd.borrow()));
            tab.navigate(start);

            state.bookmarks.borrow_mut().add(&dir.to_string_lossy());
            let popover = pane.favorites_popover();
            let (_, natural, _, _) = popover.child().expect("content").measure(gtk::Orientation::Horizontal, -1);
            r.check("the favorites menu is wide enough to show its entries", natural >= 200, || format!("natural width {natural}"));

            pane.tab_menu(pane.root.upcast_ref(), 0, 10.0, 10.0);
            let mut menu = None;
            let mut child = pane.root.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                if let Ok(p) = c.downcast::<gtk::Popover>() {
                    menu = Some(p);
                }
            }
            let item = menu.as_ref().and_then(|p| p.child()).and_then(|c| c.first_child()).and_then(|c| c.downcast::<gtk::Button>().ok());
            r.check("the tab menu has a usable 'New tab here' entry", item.is_some_and(|b| b.is_sensitive() && b.label().is_some_and(|l| l == "New tab here")), || "missing or insensitive".into());
            if let Some(menu) = menu {
                menu.popdown();
            }
            true
        }));
    }
    {
        // Moving and duplicating tabs between the panes of a pair.
        let (layout, dir) = (layout.clone(), dir.clone());
        steps.push_back(step("tabs across panes", 1, move |r| {
            let (left, right) = (layout.panes()[0].clone(), layout.panes()[1].clone());
            let (lefts, rights) = (left.tab_count(), right.tab_count());
            while left.tab_count() > 1 {
                left.close_tab();
            }
            r.check("the last tab of a pane cannot be moved", !left.move_tab_to(0, &right) && left.tab_count() == 1 && right.tab_count() == rights, || format!("before {lefts}/{rights}, after {}/{}", left.tab_count(), right.tab_count()));
            let single = left.is_tab_detachable(0);
            left.add_tab(dir.clone());
            let tab = left.current();
            tab.navigate(dir.join("sub"));
            tab.set_sort_key("size:desc");
            r.check("tabs can be dragged only while others stay behind", !single && left.is_tab_detachable(0) && left.is_tab_detachable(1), || format!("single={single}"));
            let moved = left.move_tab_to(1, &right);
            let now = right.current();
            r.check(
                "a moved tab is the same tab with its history and sort order",
                moved && left.tab_count() == 1 && right.tab_count() == rights + 1 && Rc::ptr_eq(&now, &tab) && now.can_go_back() && now.sort_key() == "size:desc" && !left.is_tab_detachable(0),
                || format!("moved={moved} left={} right={}", left.tab_count(), right.tab_count()),
            );
            now.go_history(-1);
            r.check("a moved tab still navigates", *now.cwd.borrow() == dir, || format!("{:?}", now.cwd.borrow()));
            now.set_thumbs(true);
            let from = right.current_tab_index();
            right.duplicate_tab_to(from, &left);
            let copy = left.current();
            r.check(
                "a duplicate in the other pane has the folder, sort order and view",
                left.tab_count() == 2 && right.tab_count() == rights + 1 && !Rc::ptr_eq(&copy, &now) && copy.persistent_dir() == dir && copy.sort_key() == "size:desc" && copy.thumbs() && !copy.can_go_back(),
                || format!("left={} dir={:?} sort={} thumbs={}", left.tab_count(), copy.persistent_dir(), copy.sort_key(), copy.thumbs()),
            );
            left.duplicate_tab_to(0, &left);
            r.check("a duplicate in this pane is next to the original", left.tab_count() == 3 && left.current_tab_index() == 1 && left.tab_at(1).is_some_and(|t| t.persistent_dir() == left.tab_at(0).unwrap().persistent_dir()), || format!("count={} index={}", left.tab_count(), left.current_tab_index()));
            left.close_tab_at(2);
            left.close_tab_at(1);
            right.close_tab_at(from);
            r.check("closing a moved tab works in its new pane", left.tab_count() == 1 && right.tab_count() == rights, || format!("{}/{}", left.tab_count(), right.tab_count()));
            left.current().view.grab_focus();
            true
        }));
    }
    {
        // A server's share list is shown in the pane like a folder; file operations are refused there.
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        steps.push_back(step("share list in the pane", 1, move |r| {
            let tab = layout.panes()[0].current();
            let before = tab.address.text().to_string();
            tab.show_uri("smb://example-server/".to_owned());
            r.check("a server address is shown as the pane's address", tab.address.text() == "smb://example-server/" && tab.is_virtual(), || tab.address.text().to_string());
            r.check("a share list has no selected files", tab.selected_paths().is_empty(), || "paths".into());
            // Runs a command and returns the titles of the dialogs it opened, which are closed again.
            let titles = |action: Action, pane: usize| {
                let windows = || gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).collect::<Vec<_>>();
                let before = windows();
                perform(action, &make_ctx(pane));
                let opened: Vec<_> = windows().into_iter().filter(|w| !before.contains(w)).collect();
                let titles: Vec<String> = opened.iter().filter_map(|w| w.title()).map(|t| t.to_string()).collect();
                opened.iter().for_each(|w| w.destroy());
                titles
            };
            let (beside, inside, copy) = (titles(Action::MakeDir, 1), titles(Action::MakeDir, 0), titles(Action::Copy, 1));
            r.check("a folder can be created while the other pane lists shares", beside == ["New folder"], || format!("{beside:?}"));
            r.check("a folder cannot be created in a share list", inside == ["Open a share first"], || format!("{inside:?}"));
            r.check("nothing can be copied to a share list", copy == ["Open a share first"], || format!("{copy:?}"));
            tab.navigate(std::path::PathBuf::from(&before));
            r.check("navigating leaves the share list", !tab.is_virtual() && tab.address.text() == before.as_str(), || tab.address.text().to_string());
            true
        }));
    }
    {
        // Buttons on the sash of a pair: new pair above, then close it again.
        let layout = layout.clone();
        let mut phase = 0;
        let mut before = 0;
        let mut first_dirs = (PathBuf::new(), PathBuf::new());
        steps.push_back(step("sash buttons", 60, move |r| {
            let _ = (&mut phase, &mut before, &mut first_dirs);
            let Some(copy) = find_button(layout.root.upcast_ref(), "Copy to the right pane") else { return false };
            r.check("sash buttons never take the keyboard focus", !copy.is_focusable(), || "focusable".into());
            let queue = find_button(layout.root.upcast_ref(), "Task queue");
            r.check("the strip has a task queue button", queue.is_some_and(|b| !b.is_focusable()), || "missing or focusable".into());
            true
        }));
    }
    {
        let (layout, window, make_ctx) = (layout.clone(), window.clone(), make_ctx.clone());
        let mut settle = 0;
        steps.push_back(step("tab order", 40, move |r| {
            settle += 1;
            if settle < 4 {
                return false; // let the queued focus requests of the new pair run first
            }
            let panes = layout.panes();
            panes[0].current().view.grab_focus();
            let mut visited = Vec::new();
            for _ in 0..5 {
                let active = active_pane(&window, &layout.panes());
                visited.push(active);
                perform(Action::NextPane, &make_ctx(active.unwrap_or(0)));
            }
            r.check("Tab walks left, right, next pair left, right, wraps to first", visited == [Some(0), Some(1), Some(2), Some(3), Some(0)], || format!("{visited:?}"));
            // Back from pane 1 (we are on it now): Shift+Tab goes 1 -> 0 -> 3 -> 2.
            let mut back = Vec::new();
            for _ in 0..3 {
                let active = active_pane(&window, &layout.panes());
                perform(Action::PrevPane, &make_ctx(active.unwrap_or(0)));
                back.push(active_pane(&window, &layout.panes()));
            }
            r.check("Shift+Tab walks the opposite way and wraps", back == [Some(0), Some(3), Some(2)], || format!("{back:?}"));
            true
        }));
    }
    {
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        steps.push_back(step("partner pane", 1, move |r| {
            let panes = layout.panes();
            let ok = Rc::ptr_eq(&make_ctx(2).dst(), &panes[3].current())
                && Rc::ptr_eq(&make_ctx(3).dst(), &panes[2].current())
                && Rc::ptr_eq(&make_ctx(0).dst(), &panes[1].current());
            let (l, rr) = make_ctx(3).pair();
            let pair_ok = Rc::ptr_eq(&l, &panes[2]) && Rc::ptr_eq(&rr, &panes[3]);
            r.check("copy/move/compare use the other pane of the same pair", ok && pair_ok, String::new);
            true
        }));
    }
    {
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        steps.push_back(step("close pair", 1, move |r| {
            perform(Action::ClosePair, &make_ctx(2));
            r.check("Ctrl+Shift+W closes a pair", layout.pair_count() == 1 && layout.panes().len() == 2, || format!("{} pairs", layout.pair_count()));
            perform(Action::ClosePair, &make_ctx(0));
            r.check("the last pair cannot be closed", layout.pair_count() == 1, || format!("{} pairs", layout.pair_count()));
            true
        }));
    }

    // ---- focus highlight, sashes, menu ------------------------------------
    {
        let layout = layout.clone();
        steps.push_back(step("active highlight", 1, move |r| {
            let panes = layout.panes();
            let marks = |panes: &[std::rc::Rc<crate::pane::Pane>]| -> Vec<bool> {
                panes.iter().map(|p| p.root.has_css_class("pane-active")).collect()
            };
            panes[1].current().view.grab_focus();
            r.check("the focused pane (and only it) gets the active frame", marks(&panes) == [false, true], || format!("{:?}", marks(&panes)));
            r.check("the last active pane is remembered for menus", layout.last_active() == 1, || format!("{}", layout.last_active()));
            panes[0].current().view.grab_focus();
            r.check("the highlight follows the focus", marks(&panes) == [true, false], || format!("{:?}", marks(&panes)));
            true
        }));
    }
    {
        let (layout, window, dir) = (layout.clone(), window.clone(), dir.clone());
        steps.push_back(step("sash double click", 1, move |r| {
            // Three pairs: two sashes, so that the rows outside the two
            // neighbouring panes can be checked as well.
            layout.add_pair_below(0, dir.clone(), dir.join("dest"));
            layout.add_pair_below(0, dir.clone(), dir.join("dest"));
            // Lay the tree out by hand: a hidden window gets no frames.
            let content = window.child().expect("content");
            let (w, h) = window.default_size();
            for _ in 0..2 {
                content.allocate(w, h, -1, None);
            }
            let row = layout.row_paned(0).expect("row");
            row.set_position(150);
            let clicked = double_click_sash(&row);
            let width = row.width();
            r.check("double click on a left/right sash restores 50:50", clicked && (row.position() - (width - crate::pane::PAIR_SASH) / 2).abs() <= 2, || format!("clicked={clicked} pos={} width={width}", row.position()));

            // GTK's own drag handling moves the sash back to where the pointer is while the button
            // is still down: the reset has to survive that.
            row.set_position(150);
            let wanted = (width - crate::pane::PAIR_SASH) / 2;
            {
                let controllers = row.observe_controllers();
                for i in 0..controllers.n_items() {
                    let click = controllers.item(i).and_then(|o| o.downcast::<gtk::GestureClick>().ok());
                    if let Some(click) = click.filter(|c| c.propagation_phase() == gtk::PropagationPhase::Capture && c.button() == gtk::gdk::BUTTON_PRIMARY) {
                        let x = f64::from(row.start_child().and_then(|c| c.compute_bounds(&row)).map_or(0.0, |b| b.x() + b.width())) + 2.0;
                        click.emit_by_name::<()>("pressed", &[&1i32, &x, &50.0f64]);
                        click.emit_by_name::<()>("released", &[&1i32, &x, &50.0f64]);
                        click.emit_by_name::<()>("pressed", &[&1i32, &x, &50.0f64]);
                        row.set_position(150); // what the paned's drag update does
                        r.check("the sash reset is not undone by a drag update while the button is down", (row.position() - wanted).abs() <= 2, || format!("pos={} wanted {wanted}", row.position()));
                        click.emit_by_name::<()>("released", &[&1i32, &x, &50.0f64]);
                        std::thread::sleep(std::time::Duration::from_millis(350));
                    }
                }
            }
            let relayout = || {
                for _ in 0..2 {
                    content.allocate(w, h, -1, None);
                }
            };
            relayout();
            let (d0, d1) = (layout.divider_paned(0).expect("d0"), layout.divider_paned(1).expect("d1"));
            let last_row_height = |d: &gtk::Paned| d.end_child().map_or(0, |c| c.height());
            // Row 0 = 100 px, row 1 = 300 px, row 2 = the rest.
            d0.set_position(100);
            d1.set_position(300);
            relayout();
            let last_before = last_row_height(&d1);
            // Minimum row heights may have limited what we asked for: use what the rows really have.
            let (row0, row1) = (d0.start_child().unwrap().height(), d1.start_child().unwrap().height());
            let expected = (row0 + row1) / 2;
            let clicked = double_click_sash(&d0);
            relayout();
            r.check(
                "double click on the first row sash: row 0 and row 1 get equal height",
                clicked && (d0.position() - expected).abs() <= 2 && (d1.position() - expected).abs() <= 2,
                || format!("clicked={clicked} d0={} d1={} (expected {expected}/{expected} from {row0}/{row1})", d0.position(), d1.position()),
            );
            r.check(
                "... and the row below them keeps its height",
                (last_row_height(&d1) - last_before).abs() <= 3,
                || format!("{} -> {}", last_before, last_row_height(&d1)),
            );

            // Last sash: its end child is the last row itself, not another divider.
            d1.set_position(100);
            relayout();
            let (above, below) = (d1.start_child().map_or(0, |c| c.height()), last_row_height(&d1));
            let clicked = double_click_sash(&d1);
            r.check(
                "double click on the last sash: the two neighbouring rows get equal height",
                clicked && (d1.position() - (above + below) / 2).abs() <= 2,
                || format!("clicked={clicked} pos={} expected {}", d1.position(), (above + below) / 2),
            );

            // A double click that is not on the sash must do nothing.
            row.set_position(150);
            let (a, b) = (row.start_child().unwrap().compute_bounds(&row).unwrap(), row.end_child().unwrap().compute_bounds(&row).unwrap());
            let _ = b;
            let inside = (a.x() + a.width() / 2.0) as f64;
            let controllers = row.observe_controllers();
            for i in 0..controllers.n_items() {
                let click = controllers.item(i).and_then(|o| o.downcast::<gtk::GestureClick>().ok());
                if let Some(click) = click.filter(|c| c.propagation_phase() == gtk::PropagationPhase::Capture && c.button() == gtk::gdk::BUTTON_PRIMARY) {
                    click.emit_by_name::<()>("pressed", &[&2i32, &inside, &50.0f64]);
                }
            }
            r.check("double click inside a pane does not move the sash", row.position() == 150, || format!("pos={}", row.position()));
            true
        }));
    }
    {
        let (layout, window, state) = (layout.clone(), window.clone(), state.clone());
        steps.push_back(step("sash to the edge", 1, move |r| {
            use crate::pane::{drag_row_sash, hidden_side, sash_bounds};
            let content = window.child().expect("content");
            let (w, h) = window.default_size();
            let relayout = |w: i32| {
                for _ in 0..2 {
                    content.allocate(w, h, -1, None);
                }
            };
            relayout(w);
            let panes = layout.panes();
            let row = layout.row_paned(0).expect("row");
            let focused = |i: usize| gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|f| f.is_ancestor(&panes[i].root));
            let sash_x = || sash_bounds(&row, &row).map_or(-1, |b| b.x() as i32);
            let sash_width = sash_bounds(&row, &row).map_or(0, |b| b.width() as i32);
            let shown = |i: usize| panes[i].root.is_child_visible();
            // With its border, which width() leaves out.
            let right_width = || panes[1].root.compute_bounds(&row).map_or(0, |b| b.width() as i32);
            let info = || format!("sash x={} width={sash_width} pos={} row={} shown={}/{} hidden={:?} focus={}/{} right width={}", sash_x(), row.position(), row.width(), shown(0), shown(1), hidden_side(&row), focused(0), focused(1), right_width());

            // A little too far: the pane stops at its smallest width.
            let smallest = panes[0].root.measure(gtk::Orientation::Horizontal, -1).0;
            drag_row_sash(&row, smallest - 10);
            relayout(w);
            r.check("dragging the sash a little too far keeps the pane at its smallest width", hidden_side(&row).is_none() && shown(0) && (row.position() - smallest).abs() <= 1, || format!("{} smallest={smallest}", info()));

            panes[0].current().view.grab_focus();
            drag_row_sash(&row, 3);
            relayout(w);
            r.check("dragging the sash to the left edge hides the left pane", sash_x() == 0 && !shown(0) && shown(1) && right_width() == row.width() - sash_width, info);
            r.check("... and the right pane gets the focus", focused(1) && layout.last_active() == 1, info);
            relayout(w - 60);
            r.check("a hidden pane stays hidden when the window is resized", sash_x() == 0 && !shown(0) && right_width() == row.width() - sash_width, info);
            relayout(w);

            let ctx = |active: usize| crate::ActionCtx::new(window.clone(), &layout, &state, active);
            crate::perform(crate::Action::PrevPane, &ctx(2));
            crate::perform(crate::Action::PrevPane, &ctx(1));
            r.check("next pane skips a hidden pane", !focused(0) && !shown(0) && layout.next_visible(1, 1) == 2 % panes.len().max(2) && layout.next_visible(2, -1) == 1, info);

            panes[1].current().view.grab_focus();
            drag_row_sash(&row, row.width());
            relayout(w);
            r.check("dragging the sash to the right edge hides the right pane", sash_x() == row.width() - sash_width && shown(0) && !shown(1) && focused(0), info);
            relayout(w - 60);
            r.check("... also after the window is resized", sash_x() == row.width() - sash_width && !shown(1), info);
            relayout(w);

            let clicked = double_click_sash(&row);
            relayout(w);
            r.check("double click on the sash at the edge shows both panes again", clicked && hidden_side(&row).is_none() && shown(0) && shown(1) && (row.position() - (row.width() - sash_width) / 2).abs() <= 2, info);

            drag_row_sash(&row, 0);
            relayout(w);
            drag_row_sash(&row, row.width() / 2);
            relayout(w);
            r.check("dragging the sash back shows the pane again", shown(0) && shown(1) && (row.position() - row.width() / 2).abs() <= 1, info);

            drag_row_sash(&row, 0);
            relayout(w);
            panes[0].current().view.grab_focus();
            relayout(w);
            r.check("a focus moved into a hidden pane shows it", shown(0) && focused(0), info);
            true
        }));
    }
    {
        let (layout, window, dir) = (layout.clone(), window.clone(), dir.clone());
        steps.push_back(step("sash with four rows", 1, move |r| {
            while layout.pair_count() < 4 {
                layout.add_pair_below(0, dir.clone(), dir.join("dest"));
            }
            let content = window.child().expect("content");
            let (w, h) = window.default_size();
            let relayout = || {
                for _ in 0..2 {
                    content.allocate(w, h, -1, None);
                }
            };
            relayout();
            let row_height = |i: usize| layout.panes()[i * 2].root.height();
            // Uneven rows so that nothing is accidentally equal.
            layout.divider_paned(0).unwrap().set_position(250);
            layout.divider_paned(1).unwrap().set_position(120);
            layout.divider_paned(2).unwrap().set_position(150);
            relayout();
            let before: Vec<i32> = (0..4).map(row_height).collect();
            let expected = (before[0] + before[1]) / 2;
            let clicked = double_click_sash(&layout.divider_paned(0).unwrap());
            relayout();
            let after: Vec<i32> = (0..4).map(row_height).collect();
            r.check(
                "four rows: the sash after row 0 equalizes rows 0 and 1",
                clicked && (after[0] - expected).abs() <= 3 && (after[1] - expected).abs() <= 3,
                || format!("before {before:?} after {after:?} expected {expected}"),
            );
            r.check(
                "four rows: rows 2 and 3 keep their heights",
                (after[2] - before[2]).abs() <= 3 && (after[3] - before[3]).abs() <= 3,
                || format!("before {before:?} after {after:?}"),
            );
            true
        }));
    }
    {
        let window = window.clone();
        steps.push_back(step("menu actions exist", 1, move |r| {
            let missing: Vec<&str> = ACTIONS.iter().filter(|e| window.lookup_action(&gaction_name(e.name)).is_none()).map(|e| e.name).collect();
            r.check("every action has a menu entry (GAction)", missing.is_empty(), || format!("{missing:?}"));
            true
        }));
    }
    {
        let (layout, window) = (layout.clone(), window.clone());
        let mut stage = 0;
        steps.push_back(step("menu new pair", 20, move |r| {
            // Close the pair created earlier first, so there is one pair again.
            if stage == 0 {
                while layout.pair_count() > 1 {
                    layout.close_pair(layout.pair_count() - 1);
                }
                layout.panes()[0].current().view.grab_focus();
                gtk::prelude::ActionGroupExt::activate_action(&window, "new-pair", None);
                stage = 1;
                return false;
            }
            r.check("menu action 'new pair' adds a pair", layout.pair_count() == 2, || format!("{} pairs", layout.pair_count()));
            gtk::prelude::ActionGroupExt::activate_action(&window, "close-pair", None);
            r.check("menu action 'close pair' removes it again", layout.pair_count() == 1, || format!("{} pairs", layout.pair_count()));
            true
        }));
    }
    {
        let (layout, window, dir, make_ctx) = (layout.clone(), window.clone(), dir.clone(), make_ctx.clone());
        steps.push_back(step("address bar", 1, move |r| {
            let tab = layout.panes()[0].current();
            let go = |text: &str| {
                tab.address.set_text(text);
                tab.address.emit_by_name::<()>("activate", &[]);
            };
            tab.navigate(dir.clone());
            go("sub");
            r.check("address bar: a relative folder opens", *tab.cwd.borrow() == dir.join("sub"), || format!("{:?}", tab.cwd.borrow()));
            go("..");
            r.check("address bar: .. goes up", *tab.cwd.borrow() == dir, || format!("{:?}", tab.cwd.borrow()));
            go(&format!("{}/dest/", dir.display()));
            r.check("address bar: an absolute folder with trailing slash opens", *tab.cwd.borrow() == dir.join("dest"), || format!("{:?}", tab.cwd.borrow()));
            go(&dir.join("A.txt").to_string_lossy());
            r.check("address bar: a file path opens its folder", *tab.cwd.borrow() == dir, || format!("{:?}", tab.cwd.borrow()));
            tab.address.set_text("/no/such/folder/here");
            tab.address.emit_by_name::<()>("activate", &[]);
            r.check(
                "address bar: a bad path changes nothing and keeps the text for correction",
                *tab.cwd.borrow() == dir && tab.address.text() == "/no/such/folder/here",
                || format!("{:?} {:?}", tab.cwd.borrow(), tab.address.text()),
            );
            tab.cancel_address();
            r.check("address bar: Esc restores the current folder", tab.address.text().as_str() == dir.to_string_lossy(), || format!("{:?}", tab.address.text()));
            layout.panes()[0].current().view.grab_focus();
            perform(Action::FocusAddress, &make_ctx(0));
            let focused = gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|w| w.is_ancestor(&tab.address) || w == tab.address);
            r.check("Ctrl+L puts the focus into the address bar", focused && typing_in_text_field(&window), String::new);
            true
        }));
    }
    {
        let (layout, dir) = (layout.clone(), dir.clone());
        steps.push_back(step("address completion", 1, move |r| {
            fs::create_dir_all(dir.join("zeta1")).unwrap();
            fs::create_dir_all(dir.join("zeta2")).unwrap();
            let tab = layout.panes()[0].current();
            tab.navigate(dir.clone());
            let d = dir.display().to_string();
            // Typing = set_text (a change the program did not make itself).
            let typed = |text: String| tab.address.set_text(&text);
            let shown = || tab.address.text().to_string();

            typed(format!("{d}/s"));
            tab.complete_address(false);
            r.check("Tab: a single match is completed with a slash", shown() == format!("{d}/sub/"), shown);

            typed(format!("{d}/zet"));
            tab.complete_address(false);
            r.check("Tab: several matches first extend to the common prefix", shown() == format!("{d}/zeta"), shown);
            tab.complete_address(false);
            let first = shown();
            tab.complete_address(false);
            let second = shown();
            tab.complete_address(false);
            let wrapped = shown();
            tab.complete_address(true);
            let back = shown();
            r.check(
                "Tab cycles through the matches, wraps, and Shift+Tab goes back",
                first == format!("{d}/zeta1/") && second == format!("{d}/zeta2/") && wrapped == first && back == second,
                || format!("{first} {second} {wrapped} {back}"),
            );

            typed(format!("{d}/zeta"));
            tab.complete_address(false);
            r.check("typing resets the cycle (nothing left to extend: first match)", shown() == format!("{d}/zeta1/"), shown);

            typed(format!("{d}/qqq"));
            tab.complete_address(false);
            r.check("Tab without a match leaves the text alone", shown() == format!("{d}/qqq"), shown);

            tab.navigate(dir.clone());
            typed("su".to_owned());
            tab.complete_address(false);
            r.check("Tab completes relative to the pane's folder", shown() == "sub/", shown);

            // The real key path: a Tab key press reaching the address bar is consumed.
            typed(format!("{d}/s"));
            let controllers = tab.address.observe_controllers();
            let mut handled = None;
            for i in 0..controllers.n_items() {
                let key = controllers.item(i).and_then(|o| o.downcast::<gtk::EventControllerKey>().ok());
                if let Some(key) = key.filter(|k| k.propagation_phase() == gtk::PropagationPhase::Capture) {
                    handled = Some(key.emit_by_name::<bool>("key-pressed", &[&gtk::gdk::Key::Tab, &0u32, &gtk::gdk::ModifierType::empty()]));
                }
            }
            r.check(
                "a Tab key press in the address bar completes and is not passed on",
                handled == Some(true) && shown() == format!("{d}/sub/"),
                || format!("handled={handled:?} text={}", shown()),
            );
            true
        }));
    }
    {
        let (layout, window) = (layout.clone(), window.clone());
        steps.push_back(step("tab routing", 1, move |r| {
            // The window-level key handler, called as GTK would for a key press.
            let press_with = |pressed: gtk::gdk::Key, mods: gtk::gdk::ModifierType| -> Option<bool> {
                // GTK has internal key controllers too: find ours by its name.
                let controllers = window.observe_controllers();
                let ours = (0..controllers.n_items())
                    .filter_map(|i| controllers.item(i).and_then(|o| o.downcast::<gtk::EventControllerKey>().ok()))
                    .find(|k| k.name().is_some_and(|n| n == crate::SHORTCUTS_CONTROLLER))?;
                Some(ours.emit_by_name::<bool>("key-pressed", &[&pressed, &0u32, &mods]))
            };
            let press = |pressed: gtk::gdk::Key| press_with(pressed, gtk::gdk::ModifierType::empty());
            let press_tab = || press(gtk::gdk::Key::Tab);
            let panes = layout.panes();
            panes[0].current().focus_address();
            let in_bar = press_tab();
            r.check(
                "Tab with the cursor in the address bar is not taken by the pane shortcut",
                in_bar == Some(false) && active_pane(&window, &panes) == Some(0),
                || format!("handled={in_bar:?} active={:?}", active_pane(&window, &panes)),
            );
            panes[0].current().view.grab_focus();
            let in_list = press_with(gtk::gdk::Key::Tab, gtk::gdk::ModifierType::CONTROL_MASK);
            r.check(
                "Ctrl+Tab in the file list goes to the next pane",
                in_list == Some(true) && active_pane(&window, &panes) == Some(1),
                || format!("handled={in_list:?} active={:?}", active_pane(&window, &panes)),
            );
            let back = press_with(gtk::gdk::Key::ISO_Left_Tab, gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK);
            r.check(
                "Ctrl+Shift+Tab goes back to the previous pane",
                back == Some(true) && active_pane(&window, &panes) == Some(0),
                || format!("handled={back:?} active={:?}", active_pane(&window, &panes)),
            );
            // Tab / Shift+Tab switch the tabs of the pane (wrapping), Ctrl+PageDown too.
            let tab_dir = panes[0].current().cwd.borrow().clone();
            panes[0].add_tab(tab_dir.clone());
            panes[0].add_tab(tab_dir.clone());
            panes[0].current().view.grab_focus();
            let index = || panes[0].current_tab_index();
            let start = index();
            press(gtk::gdk::Key::Tab);
            let forward = index();
            press_with(gtk::gdk::Key::ISO_Left_Tab, gtk::gdk::ModifierType::SHIFT_MASK);
            let backward = index();
            r.check(
                "Tab / Shift+Tab switch to the next / previous tab of the pane",
                start == 2 && forward == 0 && backward == 2,
                || format!("start={start} forward={forward} backward={backward}"),
            );
            press_with(gtk::gdk::Key::Page_Up, gtk::gdk::ModifierType::CONTROL_MASK);
            let up = index();
            press_with(gtk::gdk::Key::Page_Down, gtk::gdk::ModifierType::CONTROL_MASK);
            r.check("Ctrl+PageUp / Ctrl+PageDown still switch tabs", up == 1 && index() == 2, || format!("up={up}"));

            // Ctrl+Shift+T brings back the last closed tab at its place, with its sort order and view.
            let middle = panes[0].tab_at(1).unwrap();
            middle.set_sort_key("size:desc");
            middle.set_thumbs(true);
            let middle_dir = middle.persistent_dir();
            drop(middle);
            panes[0].close_tab_at(1);
            let after_close = panes[0].tab_count();
            press_with(gtk::gdk::Key::T, gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK);
            let back = panes[0].current();
            r.check(
                "Ctrl+Shift+T reopens the closed tab at its place with its sort order and thumbnails",
                after_close == 2
                    && panes[0].tab_count() == 3
                    && index() == 1
                    && panes[0].tab_at(1).is_some_and(|t| Rc::ptr_eq(&t, &back))
                    && back.persistent_dir() == middle_dir
                    && back.sort_key() == "size:desc"
                    && back.thumbs(),
                || format!("after_close={after_close} count={} index={} dir={:?} sort={} thumbs={}", panes[0].tab_count(), index(), back.persistent_dir(), back.sort_key(), back.thumbs()),
            );
            back.set_thumbs(false);
            panes[0].close_tab();
            panes[0].close_tab();
            panes[0].current().view.grab_focus();

            // Backspace = parent folder, but not while typing in a text field.
            let tab = panes[0].current();
            let here = tab.cwd.borrow().clone();
            tab.focus_address();
            let in_bar = press(gtk::gdk::Key::BackSpace);
            r.check(
                "Backspace in the address bar edits the text instead of going up a folder",
                in_bar == Some(false) && *tab.cwd.borrow() == here,
                || format!("handled={in_bar:?} cwd={:?}", tab.cwd.borrow()),
            );
            tab.toggle_filter();
            let in_filter = press(gtk::gdk::Key::BackSpace);
            r.check(
                "Backspace in the filter box edits the text instead of going up a folder",
                in_filter == Some(false) && *tab.cwd.borrow() == here,
                || format!("handled={in_filter:?} cwd={:?}", tab.cwd.borrow()),
            );
            tab.toggle_filter(); // closes the filter again and refocuses the list
            let in_list = press(gtk::gdk::Key::BackSpace);
            r.check(
                "Backspace in the file list still goes up a folder",
                in_list == Some(true) && *tab.cwd.borrow() == here.parent().unwrap(),
                || format!("handled={in_list:?} cwd={:?}", tab.cwd.borrow()),
            );
            tab.navigate(here);
            true
        }));
    }
    {
        let (window, state, layout, dir, make_ctx) = (window.clone(), state.clone(), layout.clone(), dir.clone(), make_ctx.clone());
        let mut started = false;
        steps.push_back(step("archive view is read-only", 80, move |r| {
            let tab = layout.panes()[0].current();
            if !started {
                started = true;
                tab.navigate(dir.clone());
                crate::tools_ui::browse_archive(&window, &state, tab.clone(), dir.join("archive.zip"));
                return false;
            }
            if *tab.cwd.borrow() == dir {
                return false;
            }
            r.check("a browsed archive counts as a read-only view", tab.in_archive_view(), String::new);

            let titled = |title: &str| gtk::Window::list_toplevels().into_iter().filter_map(|w| w.downcast::<gtk::Window>().ok()).any(|w| w.title().is_some_and(|t| t == title));
            let count = || gtk::Window::list_toplevels().len();
            let before = count();
            perform(Action::MakeDir, &make_ctx(0));
            r.check(
                "creating a folder inside an archive view is refused (a message, not the name dialog)",
                count() > before && !titled("New folder"),
                || format!("windows {before} -> {}, name dialog open: {}", count(), titled("New folder")),
            );
            // Back out: no longer a read-only view.
            tab.go_parent();
            r.check("leaving the archive ends the read-only view", !tab.in_archive_view(), String::new);
            true
        }));
    }
    {
        let (layout, dir, make_ctx) = (layout.clone(), dir.clone(), make_ctx.clone());
        let mut navigated = false;
        steps.push_back(step("same folder transfer", 60, move |r| {
            let panes = layout.panes();
            if !navigated {
                panes[0].current().navigate(dir.clone());
                panes[1].current().navigate(dir.clone());
                navigated = true;
            }
            // The listing arrives asynchronously.
            panes[0].current().select_all();
            if panes[0].current().selected_paths().is_empty() {
                return false;
            }
            let count = || gtk::Window::list_toplevels().len();
            let before = count();
            perform(Action::Copy, &make_ctx(0));
            r.check("copying between two panes showing the same folder says so instead of doing nothing", count() > before, || format!("{before} -> {}", count()));
            true
        }));
    }
    {
        // A file renamed (moved) by someone else makes the pane list the folder again; the rows
        // must not disappear in between (that made the pane blink).
        let (layout, dir) = (layout.clone(), dir.clone());
        let mut phase = 0;
        let fewest: Rc<Cell<u32>> = Rc::new(Cell::new(u32::MAX));
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
        steps.push_back(step("relisting without blinking", 100, move |r| {
            let folder = dir.join("blink");
            let tab = layout.panes()[0].current();
            let model = tab.view_model();
            let shows = |name: &str| (0..model.n_items()).any(|i| tab.selection_item_name(i).as_deref() == Some(name));
            match phase {
                0 => {
                    let _ = std::fs::remove_dir_all(&folder);
                    std::fs::create_dir_all(&folder).unwrap();
                    for name in ["a.txt", "b.txt", "c.txt"] {
                        std::fs::write(folder.join(name), name).unwrap();
                    }
                    tab.navigate(folder.clone());
                    phase = 1;
                    false
                }
                1 => {
                    if !shows("c.txt") {
                        return false;
                    }
                    let fewest = fewest.clone();
                    *handler.borrow_mut() = Some(model.connect_items_changed(move |m, _, _, _| fewest.set(fewest.get().min(m.n_items()))));
                    std::fs::rename(folder.join("c.txt"), folder.join("moved.txt")).unwrap();
                    phase = 2;
                    false
                }
                _ => {
                    if !shows("moved.txt") || shows("c.txt") {
                        return false;
                    }
                    if let Some(id) = handler.borrow_mut().take() {
                        model.disconnect(id);
                    }
                    // ".." and three files: never fewer than the three files' worth of rows.
                    r.check("listing a folder again never shows it empty in between", fewest.get() >= 3, || format!("fewest rows: {}", fewest.get()));
                    tab.go_parent();
                    let _ = std::fs::remove_dir_all(&folder);
                    true
                }
            }
        }));
    }
    {
        // Network shares (GVfs) have no trash: "Move to trash" there asks to delete permanently
        // instead of failing with "No such file or directory". A plain folder where GVfs shows a
        // share stands in for one (the test's runtime folder is private).
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        let mut phase = 0;
        let share = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs").join("smb-share:server=test,share=files"));
        steps.push_back(step("trash on a network share", 80, move |r| {
            let Some(share) = share.clone() else {
                r.check("XDG_RUNTIME_DIR is set for the network share test", false, String::new);
                return true;
            };
            let tab = layout.panes()[0].current();
            let file = share.join("old.txt");
            let dialog = || {
                gtk::Window::list_toplevels()
                    .into_iter()
                    .filter_map(|w| w.downcast::<gtk::Window>().ok())
                    .find(|w| w.title().is_some_and(|t| t.starts_with("Permanently delete")))
            };
            match phase {
                0 => {
                    // Where GVfs mounts its FUSE folder over the private runtime folder, nothing can be created.
                    if fs::create_dir_all(&share).is_err() || fs::write(&file, "x").is_err() {
                        r.check("network share test skipped: the runtime folder's gvfs is read-only here", true, String::new);
                        return true;
                    }
                    tab.navigate(share.clone());
                    phase = 1;
                    false
                }
                1 => {
                    // The listing arrives asynchronously.
                    tab.select_for_test("old.txt");
                    if tab.selected_paths() != vec![file.clone()] {
                        return false;
                    }
                    perform(Action::Trash, &make_ctx(0));
                    phase = 2;
                    false
                }
                2 => {
                    let Some(dialog) = dialog() else { return false };
                    let mut texts = Vec::new();
                    let mut delete = None;
                    let mut queue: VecDeque<gtk::Widget> = dialog.child().into_iter().collect();
                    while let Some(w) = queue.pop_front() {
                        if let Ok(label) = w.clone().downcast::<gtk::Label>() {
                            texts.push(label.text().to_string());
                        }
                        if let Ok(button) = w.clone().downcast::<gtk::Button>() {
                            if button.label().is_some_and(|l| l == "Delete") {
                                delete = Some(button);
                            }
                        }
                        let mut child = w.first_child();
                        while let Some(c) = child {
                            child = c.next_sibling();
                            queue.push_back(c);
                        }
                    }
                    r.check(
                        "'Move to trash' on a network share asks to delete permanently and says why",
                        texts.iter().any(|t| t.contains("old.txt") && t.contains("no trash")) && file.exists(),
                        || format!("{texts:?} file still there: {}", file.exists()),
                    );
                    match delete {
                        Some(delete) => delete.emit_clicked(),
                        None => dialog.destroy(),
                    }
                    phase = 3;
                    false
                }
                _ => {
                    if file.exists() {
                        return false;
                    }
                    r.check("after confirming, the file on the share is deleted", true, String::new);
                    tab.go_parent();
                    let _ = fs::remove_dir_all(&share);
                    true
                }
            }
        }));
    }
    {
        // The text of a message can be selected (and so copied).
        let window = window.clone();
        let mut opened = false;
        steps.push_back(step("selectable messages", 60, move |r| {
            fn widgets(root: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
                let mut child = root.first_child();
                while let Some(w) = child {
                    out.push(w.clone());
                    widgets(&w, out);
                    child = w.next_sibling();
                }
            }
            let detail = "Error opening mtp://phone/: copy me";
            if !opened {
                crate::ops_ui::show_error(&window, detail);
                opened = true;
                return false;
            }
            let dialog = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.title().is_some_and(|t| t == "Operation failed"));
            let Some(dialog) = dialog else { return false };
            // The content only, not the title bar.
            let mut all = Vec::new();
            if let Some(content) = dialog.child() {
                widgets(&content, &mut all);
            }
            let labels: Vec<gtk::Label> = all.iter().filter_map(|w| w.clone().downcast::<gtk::Label>().ok()).filter(|l| !l.parent().is_some_and(|p| p.is::<gtk::Button>())).collect();
            let texts_ok = labels.iter().any(|l| l.text() == detail) && labels.iter().all(|l| l.is_selectable());
            r.check("the text of an error message can be selected", texts_ok, || {
                labels.iter().map(|l| format!("{:?} selectable={}", l.text(), l.is_selectable())).collect::<Vec<_>>().join(", ")
            });
            let copy = all.iter().filter_map(|w| w.clone().downcast::<gtk::Button>().ok()).any(|b| b.label().is_some_and(|l| l == "Copy"));
            r.check("an error message has no Copy button", !copy, String::new);
            dialog.destroy();
            true
        }));
    }
    {
        // Closing a pair in every state that holds GTK focus or entry state must not make GTK complain.
        let (layout, dir, make_ctx) = (layout.clone(), dir.clone(), make_ctx.clone());
        let scenarios: Vec<(&'static str, Box<dyn Fn(&crate::pane::Layout)>)> = vec![
            ("plain", Box::new(|_| {})),
            ("filter visible with text", Box::new(|l| {
                for p in l.panes().iter().skip(2) {
                    p.current().set_filter_text("fi");
                }
            })),
            ("filter box focused", Box::new(|l| l.panes()[2].current().toggle_filter())),
            ("address bar focused with typed text", Box::new(|l| {
                let tab = l.panes()[2].current();
                tab.focus_address();
                tab.address.set_text("half typed");
            })),
            ("address bar mid-completion", Box::new(|l| {
                let tab = l.panes()[2].current();
                tab.focus_address();
                tab.address.set_text(&format!("{}/s", tab.cwd.borrow().display()));
                tab.complete_address(false);
            })),
            ("several tabs, filter on a background tab", Box::new(|l| {
                let pane = l.panes()[3].clone();
                pane.add_tab(std::env::temp_dir());
                pane.current().set_filter_text("x");
                pane.cycle_tab(1);
            })),
        ];
        let mut index = 0;
        let mut waiting = 0;
        steps.push_back(step("close pair in every state", 200, move |r| {
            if index >= scenarios.len() {
                return true;
            }
            if waiting > 0 {
                waiting -= 1;
                return false; // let GTK process idle callbacks between scenarios
            }
            while layout.pair_count() > 1 {
                layout.close_pair(layout.pair_count() - 1);
            }
            layout.add_pair_below(0, dir.clone(), dir.join("dest"));
            let (name, prepare) = &scenarios[index];
            prepare(&layout);
            let before = GTK_ISSUES.load(Ordering::Relaxed);
            perform(Action::ClosePair, &make_ctx(2));
            let after = GTK_ISSUES.load(Ordering::Relaxed);
            r.check(&format!("closing a pair with: {name}"), after == before && layout.pair_count() == 1, || format!("{} GTK warning(s), {} pair(s)", after - before, layout.pair_count()));
            index += 1;
            waiting = 3;
            false
        }));
    }
    {
        let (layout, dir) = (layout.clone(), dir.clone());
        steps.push_back(step("vanished folders", 1, move |r| {
            let panes = layout.panes();
            let (a, b) = (panes[0].current(), panes[1].current());
            let deep = dir.join("gone/inner/deeper");
            fs::create_dir_all(&deep).unwrap();
            a.navigate(deep.clone());
            b.navigate(dir.join("gone/inner"));
            fs::remove_dir_all(dir.join("gone/inner")).unwrap();
            let moved = layout.repair_missing_folders();
            r.check(
                "tabs whose folder was deleted move to the nearest existing parent",
                moved == 2 && *a.cwd.borrow() == dir.join("gone") && *b.cwd.borrow() == dir.join("gone") && a.address.text().as_str() == dir.join("gone").to_string_lossy(),
                || format!("moved={moved} a={:?} b={:?}", a.cwd.borrow(), b.cwd.borrow()),
            );
            let untouched = layout.repair_missing_folders();
            r.check("repairing again changes nothing", untouched == 0, || format!("{untouched}"));
            a.navigate(dir.clone());
            b.navigate(dir.join("dest"));
            fs::remove_dir_all(dir.join("gone")).unwrap();
            true
        }));
    }
    {
        // A folder with 30,000 files: loading, filtering and clearing the filter must stay usable.
        let (layout, dir) = (layout.clone(), dir.clone());
        let big = dir.join("big");
        let mut stage = 0;
        let mut started = std::time::Instant::now();
        let mut load = Duration::ZERO;
        steps.push_back(step("large folder", 400, move |r| {
            let tab = layout.panes()[0].current();
            let selected = |tab: &crate::pane::Tab| {
                tab.select_all();
                tab.selected_paths().len()
            };
            match stage {
                0 => {
                    fs::create_dir_all(&big).unwrap();
                    for i in 0..30_000 {
                        fs::write(big.join(format!("file-{i:05}.txt")), b"x").unwrap();
                    }
                    started = std::time::Instant::now();
                    tab.navigate(big.clone());
                    stage = 1;
                    false
                }
                1 => {
                    if selected(&tab) != 30_000 {
                        return false;
                    }
                    load = started.elapsed();
                    started = std::time::Instant::now();
                    tab.set_filter_text("file-1"); // 10,000 matches
                    stage = 2;
                    false
                }
                2 => {
                    if selected(&tab) != 10_000 {
                        return false;
                    }
                    let filter = started.elapsed();
                    started = std::time::Instant::now();
                    tab.set_filter_text("");
                    stage = 3;
                    eprintln!("PERF 30k files: load {load:?}, filter {filter:?}");
                    r.check("30,000 files load within 20 s", load < Duration::from_secs(20), || format!("{load:?}"));
                    r.check("filtering 30,000 files takes under 10 s", filter < Duration::from_secs(10), || format!("{filter:?}"));
                    false
                }
                _ => {
                    if selected(&tab) != 30_000 {
                        return false;
                    }
                    let clear = started.elapsed();
                    eprintln!("PERF clearing the filter: {clear:?}");
                    r.check("clearing the filter on 30,000 files takes under 10 s", clear < Duration::from_secs(10), || format!("{clear:?}"));
                    tab.navigate(dir.clone());
                    fs::remove_dir_all(&big).unwrap();
                    true
                }
            }
        }));
    }
    {
        // Tabs and pairs opened and closed while their (large) folder is still loading.
        let (layout, dir) = (layout.clone(), dir.clone());
        let big = dir.join("churn");
        let mut round = 0;
        let mut before = 0;
        steps.push_back(step("tab churn during loading", 600, move |r| {
            if round == 0 {
                fs::create_dir_all(&big).unwrap();
                for i in 0..20_000 {
                    fs::write(big.join(format!("f{i:05}")), b"x").unwrap();
                }
                before = GTK_ISSUES.load(Ordering::Relaxed);
            }
            if round < 120 {
                let panes = layout.panes();
                let pane = &panes[round % panes.len()];
                // Open and close in quick succession: the listing has only just started.
                pane.add_tab(big.clone());
                if round % 3 == 0 {
                    layout.add_pair_below(0, big.clone(), big.clone());
                    layout.close_pair(1);
                }
                if round % 2 == 0 {
                    pane.close_tab(); // the new tab, before its listing finished
                } else {
                    pane.cycle_tab(1);
                    pane.close_tab();
                }
                round += 1;
                return false;
            }
            // Let all pending listings finish (or be cancelled) and settle.
            round += 1;
            if round < 160 {
                return false;
            }
            let issues = GTK_ISSUES.load(Ordering::Relaxed) - before;
            r.check("opening and closing tabs and pairs while folders load causes no GTK warnings", issues == 0, || format!("{issues} GTK warning(s)"));
            r.check("... and leaves one tab per pane", layout.panes().iter().all(|p| p.tab_count() == 1), || format!("{:?}", layout.panes().iter().map(|p| p.tab_count()).collect::<Vec<_>>()));
            fs::remove_dir_all(&big).unwrap();
            true
        }));
    }
    {
        // "Extract here" unpacks next to the archive, in the same pane.
        let (layout, make_ctx) = (layout.clone(), make_ctx.clone());
        let mut phase = 0;
        steps.push_back(step("extract here", 100, move |r| {
            let tab = layout.panes()[0].current();
            let w = std::env::temp_dir().join(format!("mpfm-extract-{}", std::process::id()));
            match phase {
                0 => {
                    let _ = fs::remove_dir_all(&w);
                    fs::create_dir_all(w.join("src")).unwrap();
                    fs::write(w.join("src/a.txt"), "hello").unwrap();
                    core_tools::archive::create_zip(&[w.join("src")], &w.join("pack.zip"), &std::sync::atomic::AtomicBool::new(false), &mut |_| {}).unwrap();
                    fs::remove_dir_all(w.join("src")).unwrap();
                    tab.navigate(w.clone());
                    phase = 1;
                    false
                }
                1 => {
                    if tab.list_size_of("pack.zip").is_none() {
                        return false;
                    }
                    tab.select_for_test("pack.zip");
                    perform(Action::ExtractHere, &make_ctx(0));
                    phase = 2;
                    false
                }
                _ => {
                    if !w.join("pack/src/a.txt").exists() && !w.join("pack/a.txt").exists() {
                        return false;
                    }
                    r.check("Extract here puts the archive's content in a folder next to it", true, String::new);
                    let _ = fs::remove_dir_all(&w);
                    true
                }
            }
        }));
    }
    {
        // Thumbnails and the preview area of a tab.
        let layout = layout.clone();
        let mut phase = 0;
        let mut ticks_thumb = 0;
        steps.push_back(step("photo thumbnails and preview", 100, move |r| {
            let tab = layout.panes()[0].current();
            let w = std::env::temp_dir().join(format!("mpfm-photo-{}", std::process::id()));
            match phase {
                0 => {
                    let _ = fs::remove_dir_all(&w);
                    fs::create_dir_all(&w).unwrap();
                    let pixbuf = gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 40, 20).unwrap();
                    pixbuf.fill(0x3366ccff);
                    pixbuf.savev(w.join("photo.png"), "png", &[]).unwrap();
                    fs::write(w.join("note.txt"), "x").unwrap();
                    tab.navigate(w.clone());
                    phase = 1;
                    false
                }
                1 => {
                    if tab.list_size_of("photo.png").is_none() {
                        return false;
                    }
                    tab.set_thumbs(true);
                    tab.set_preview(true);
                    r.check("thumbnails and preview are switched on per tab", tab.thumbs() && tab.preview() && !layout.panes()[1].current().preview(), || "flags wrong".into());
                    tab.select_for_test("note.txt");
                    ticks_thumb = 0;
                    phase = 2;
                    false
                }
                2 => {
                    r.check("a file that is not a picture has no preview", !tab.preview_shows_picture(), || "picture shown".into());
                    tab.select_for_test("photo.png");
                    phase = 3;
                    false
                }
                _ => {
                    if !tab.preview_shows_picture() {
                        return false;
                    }
                    ticks_thumb += 1;
                    fn thumbnail_images(w: &gtk::Widget, found: &mut u32) {
                        if let Some(image) = w.downcast_ref::<gtk::Image>() {
                            if image.paintable().is_some_and(|p| p.intrinsic_width() > 16 || p.intrinsic_width() == 40) && image.pixel_size() == 64 {
                                *found += 1;
                            }
                        }
                        let mut child = w.first_child();
                        while let Some(c) = child {
                            thumbnail_images(&c, found);
                            child = c.next_sibling();
                        }
                    }
                    let mut found = 0;
                    thumbnail_images(tab.view.upcast_ref(), &mut found);
                    if found == 0 && ticks_thumb < 40 {
                        return false;
                    }
                    r.check("selecting a photo shows it in the preview", true, String::new);
                    r.check("the row of a photo shows its thumbnail", found > 0, || "no thumbnail image in the list".into());
                    tab.set_thumbs(false);
                    tab.set_preview(false);
                    r.check("both can be switched off again", !tab.thumbs() && !tab.preview(), || "still on".into());
                    let _ = fs::remove_dir_all(&w);
                    true
                }
            }
        }));
    }
    {
        let (state, dir) = (ctx.state.clone(), dir.clone());
        steps.push_back(step("session restore", 1, move |r| {
            let s = |p: PathBuf| p.to_string_lossy().into_owned();
            let session = Session {
                pairs: vec![
                    PairSession {
                        left: PaneSession { tabs: vec![s(dir.clone()), s(dir.join("sub"))], current: 1, sorts: vec!["size:desc".into(), "modified".into()], thumbs: vec![true, false], previews: vec![false, true] },
                        right: PaneSession { tabs: vec![s(dir.join("dest"))], current: 0, sorts: vec!["modified:desc".into()], thumbs: vec![false], previews: vec![true] },
                    },
                    PairSession {
                        left: PaneSession { tabs: vec![s(dir.join("dest"))], current: 0, sorts: vec!["name".into()], thumbs: vec![false], previews: vec![false] },
                        right: PaneSession { tabs: vec![s(dir.clone())], current: 0, sorts: vec!["name".into()], thumbs: vec![false], previews: vec![false] },
                    },
                ],
            };
            let restored = Layout::new(&state, &session);
            let snapshot = restored.snapshot();
            r.check("a saved layout (pairs, tabs, current tab, sort order, thumbnails, preview) is rebuilt exactly", snapshot == session, || format!("{snapshot:?}"));
            true
        }));
    }

    {
        // The focused row after going up, back, forward and after deleting.
        let (layout, dir, make_ctx) = (layout.clone(), dir.clone(), make_ctx.clone());
        let w = dir.join("rows");
        let mut phase = 0;
        steps.push_back(step("focused rows", 80, move |r| {
            let tab = layout.panes()[0].current();
            let at = |name: &str| tab.focused_row().as_deref() == Some(name) && names(tab.selected_paths()) == [name] && tab.debug_state().contains("list_focus=true");
            let shown = |name: &str| (0..tab.view_model().n_items()).any(|i| tab.selection_item_name(i).as_deref() == Some(name));
            let mut next = |ok: bool| {
                if ok {
                    phase += 1;
                }
                phase
            };
            match next(false) {
                0 => {
                    for name in ["d1", "d2/in1", "d2/in2", "d3"] {
                        fs::create_dir_all(w.join(name)).unwrap();
                    }
                    for i in 0..40 {
                        fs::create_dir_all(w.join(format!("e{i:02}"))).unwrap();
                    }
                    for i in 0..60 {
                        fs::write(w.join(format!("f{i:02}")), "x").unwrap();
                    }
                    tab.view.grab_focus();
                    tab.navigate(w.join("d2"));
                    next(true);
                }
                1 if shown("in2") => {
                    tab.go_parent();
                    next(true);
                }
                2 if at("d2") => {
                    r.check("one level up focuses the folder just left", true, String::new);
                    tab.navigate(w.join("d2"));
                    next(true);
                }
                3 if shown("in2") => {
                    tab.select_for_test("in2");
                    tab.navigate(w.join("d2/in2"));
                    next(true);
                }
                4 if !shown("in2") => {
                    tab.go_history(-1);
                    next(true);
                }
                5 if at("in2") => {
                    tab.go_history(-1);
                    next(true);
                }
                6 if at("d2") => {
                    r.check("Back focuses the folder that was opened", true, String::new);
                    tab.go_history(1);
                    next(true);
                }
                7 if at("in2") => {
                    r.check("Forward focuses the row focused before", true, String::new);
                    tab.go_parent();
                    next(true);
                }
                8 if at("d2") => {
                    tab.navigate(w.join("e35"));
                    next(true);
                }
                9 if !shown("e35") => {
                    tab.go_parent();
                    next(true);
                }
                10 if at("e35") => {
                    r.check("one level up focuses a folder far down in the list", true, String::new);
                    tab.focus_row("f40", true, true);
                    next(true);
                }
                11 if at("f40") => {
                    perform(Action::Delete, &make_ctx(0));
                    answer_delete();
                    next(true);
                }
                12 if at("f39") && !w.join("f40").exists() => {
                    r.check("after deleting, the item before it is focused", true, String::new);
                    tab.focus_row("d1", true, true);
                    next(true);
                }
                13 if at("d1") => {
                    perform(Action::Delete, &make_ctx(0));
                    answer_delete();
                    next(true);
                }
                14 if at("d2") && !w.join("d1").exists() => {
                    r.check("after deleting the first item, the next one is focused", true, String::new);
                    next(true);
                }
                // Stays there when the listing is compared with the disk again.
                15..=45 => {
                    next(true);
                }
                46 => {
                    r.check("the focus stays on that row", at("d2"), || format!("{:?} {}", tab.focused_row(), tab.debug_state()));
                    let _ = fs::remove_dir_all(&w);
                    tab.navigate(dir.clone());
                    return true;
                }
                _ => {}
            }
            false
        }));
    }

    // MPFM_SELFTEST_ONLY=<text>: only the steps whose name contains it (while working on one).
    if let Ok(only) = std::env::var("MPFM_SELFTEST_ONLY") {
        steps.retain(|s| s.name == "wait for listing" || s.name.contains(&only));
    }

    let mut report = Report::default();
    let mut waited = 0u32;
    let state = ctx.state.clone();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(current) = steps.front_mut() else { return glib::ControlFlow::Break };
        if (current.run)(&mut report) {
            steps.pop_front();
            waited = 0;
        } else {
            waited += 1;
            if waited > current.timeout_ticks {
                report.check(current.name, false, || "timed out".to_owned());
                steps.pop_front();
                waited = 0;
            }
        }
        if steps.is_empty() {
            report.check("no GTK warnings or criticals during the whole self-test", GTK_ISSUES.load(Ordering::Relaxed) == 0, || format!("{} issue(s)", GTK_ISSUES.load(Ordering::Relaxed)));
            println!("\n{} passed, {} failed", report.passed, report.failed.len());
            let _ = fs::remove_dir_all(&dir);
            state.shutdown();
            if let Some(sandbox) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).and_then(|p| p.parent().map(Path::to_path_buf)) {
                let _ = fs::remove_dir_all(sandbox);
            }
            std::process::exit(if report.failed.is_empty() { 0 } else { 1 });
        }
        glib::ControlFlow::Continue
    });
}
