//! `MPFM_SELFTEST=1 mpfm`: drives the real GTK panes without user input and
//! prints one line per check. Uses a temporary folder and an isolated
//! config/cache, so nothing of the user's is touched. Exit code 0 = all passed.

use crate::ops_ui::{self, OpKind};
use crate::pane::{ActionCtx, AppState, Layout};
use crate::{active_pane, perform, Action};
use core_config::{PairSession, PaneSession, Session};
use core_ops::Conflict;
use gtk::glib;
use gtk::prelude::*;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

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

fn setup_tree() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mpfm-selftest-{}", std::process::id()));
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
    let dir = setup_tree();
    let to_str = |p: &Path| p.to_string_lossy().into_owned();
    let layout = Layout::new(state, &Session::single_pair(&to_str(&dir), &to_str(&dir.join("dest"))));
    let window = crate::make_window(app, &layout);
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
            true
        }));
    }
    {
        let (window, dir) = (ctx.window.clone(), dir.clone());
        let mut started = false;
        steps.push_back(step("copy with verify", 80, move |r| {
            let target = dir.join("dest/A.txt");
            if !started {
                started = true;
                ops_ui::run(&window, OpKind::Copy, vec![dir.join("A.txt")], dir.join("dest"), Conflict::Skip, true);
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
            r.check("left/right divider starts in the middle", (splits[0] - width / 2).abs() <= 2, || format!("{} of {width}", splits[0]));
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
            r.check("the new pair's divider starts in the middle", (splits[1] - width / 2).abs() <= 2, || format!("{} of {width}", splits[1]));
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
    {
        let (state, dir) = (ctx.state.clone(), dir.clone());
        steps.push_back(step("session restore", 1, move |r| {
            let s = |p: PathBuf| p.to_string_lossy().into_owned();
            let session = Session {
                pairs: vec![
                    PairSession {
                        left: PaneSession { tabs: vec![s(dir.clone()), s(dir.join("sub"))], current: 1 },
                        right: PaneSession { tabs: vec![s(dir.join("dest"))], current: 0 },
                    },
                    PairSession {
                        left: PaneSession { tabs: vec![s(dir.join("dest"))], current: 0 },
                        right: PaneSession { tabs: vec![s(dir.clone())], current: 0 },
                    },
                ],
            };
            let restored = Layout::new(&state, &session);
            let snapshot = restored.snapshot();
            r.check("a saved layout (pairs, tabs, current tab) is rebuilt exactly", snapshot == session, || format!("{snapshot:?}"));
            true
        }));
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
