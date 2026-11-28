//! `MPFM_SELFTEST=1 mpfm`: drives the real GTK panes without user input and
//! prints one line per check. Uses a temporary folder and an isolated
//! config/cache, so nothing of the user's is touched. Exit code 0 = all passed.

use crate::ops_ui::{self, OpKind};
use crate::pane::{ActionCtx, AppState, Pane};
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
    let panes = vec![Pane::new(dir.clone(), state.clone()), Pane::new(dir.join("dest"), state.clone())];
    let window = crate::make_window(app, &panes);
    window.present();
    let ctx = ActionCtx { window, panes, state: state.clone(), active: 0 };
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
