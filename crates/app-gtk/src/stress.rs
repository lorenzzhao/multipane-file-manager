//! `MPFM_STRESS=<iterations>[:<seed>] mpfm`: a randomized "monkey" test.
//!
//! Fires random but valid actions at the real window (pane and tab
//! commands, pairs, address bar, filter, sashes, key events through the real
//! shortcut handler) and checks invariants after every step. At the end it
//! closes everything and checks that no file descriptors or threads leaked.
//! The seed is printed, so a failing run can be repeated exactly. Uses a
//! temporary folder and an isolated config; exit code 0 = no violation.

use crate::pane::{ActionCtx, AppState, Layout};
use crate::{active_pane, perform, Action, SHORTCUTS_CONTROLLER};
use core_config::MAX_PAIRS;
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// xorshift64*: small, seedable, good enough for choosing actions.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn open_fds() -> usize {
    fs::read_dir("/proc/self/fd").map(|rd| rd.count()).unwrap_or(0)
}

/// What the open file descriptors point to, grouped (for leak reports).
fn fd_kinds() -> String {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    if let Ok(rd) = fs::read_dir("/proc/self/fd") {
        for entry in rd.flatten() {
            let target = fs::read_link(entry.path()).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
            let kind = if target.starts_with("/tmp/mpfm") { "monkey folder".to_owned() } else if let Some(rest) = target.strip_prefix("anon_inode:") { format!("anon_inode:{rest}") } else if target.starts_with("pipe:") { "pipe".to_owned() } else if target.starts_with("socket:") { "socket".to_owned() } else { target.chars().take(40).collect() };
            *counts.entry(kind).or_default() += 1;
        }
    }
    counts.iter().map(|(k, v)| format!("{k} x{v}")).collect::<Vec<_>>().join(", ")
}

fn threads() -> usize {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("Threads:").map(|v| v.trim().parse().unwrap_or(0))))
        .unwrap_or(0)
}

/// A folder tree with some depth and width to wander around in.
fn make_tree() -> (PathBuf, Vec<PathBuf>) {
    let root = std::env::temp_dir().join(format!("mpfm-monkey-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let mut dirs = vec![root.clone()];
    for a in 0..6 {
        let da = root.join(format!("dir{a}"));
        for b in 0..4 {
            let db = da.join(format!("sub{b}"));
            fs::create_dir_all(&db).unwrap();
            for f in 0..5 {
                fs::write(db.join(format!("file{f}.txt")), format!("{a}{b}{f}")).unwrap();
            }
            dirs.push(db);
        }
        fs::write(da.join(".hidden"), "h").unwrap();
        dirs.push(da);
    }
    fs::create_dir_all(root.join("empty")).unwrap();
    dirs.push(root.join("empty"));
    (root, dirs)
}

thread_local! {
    /// The action currently running, so that GTK warnings can be attributed to it.
    static CURRENT: RefCell<String> = const { RefCell::new(String::new()) };
}

struct Monkey {
    rng: Rng,
    layout: Rc<Layout>,
    window: gtk::ApplicationWindow,
    state: Rc<AppState>,
    dirs: Vec<PathBuf>,
    log: Vec<String>,
    /// (kind, detail): a kind is reported once with its first example and a count.
    violations: Vec<(&'static str, String)>,
    step: usize,
}

impl Monkey {
    fn ctx(&self, active: usize) -> ActionCtx {
        ActionCtx::new(self.window.clone(), &self.layout, &self.state, active)
    }

    fn press(&self, key: gtk::gdk::Key, mods: gtk::gdk::ModifierType) {
        let controllers = self.window.observe_controllers();
        let ours = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i).and_then(|o| o.downcast::<gtk::EventControllerKey>().ok()))
            .find(|k| k.name().is_some_and(|n| n == SHORTCUTS_CONTROLLER));
        if let Some(ours) = ours {
            let _ = ours.emit_by_name::<bool>("key-pressed", &[&key, &0u32, &mods]);
        }
    }

    /// One random action. Only things that open no dialogs and change no files.
    fn act(&mut self) {
        use gtk::gdk::{Key, ModifierType as M};
        let panes = self.layout.panes();
        let active = active_pane(&self.window, &panes).unwrap_or_else(|| self.layout.last_active());
        let pane_index = self.rng.below(panes.len());
        let tab = panes[pane_index].current();
        let mut choice = self.rng.below(24);
        // Debugging aid: MPFM_STRESS_SKIP=13,14 replaces those actions by "focus list".
        if let Ok(skip) = std::env::var("MPFM_STRESS_SKIP") {
            if skip.split(',').filter_map(|c| c.trim().parse::<usize>().ok()).any(|c| c == choice) {
                choice = 23;
            }
        }
        CURRENT.with(|c| *c.borrow_mut() = format!("step {} choice {choice}", self.step));
        let what = match choice {
            0 => {
                perform(Action::NextPane, &self.ctx(active));
                "next pane"
            }
            1 => {
                perform(Action::PrevPane, &self.ctx(active));
                "prev pane"
            }
            2 => {
                perform(Action::NewPair, &self.ctx(active));
                "new pair"
            }
            3 => {
                let pair = active / 2;
                let described = format!("closing pair {pair} of {}: L {} || R {}", panes.len() / 2, panes[pair * 2].debug_state(), panes[pair * 2 + 1].debug_state());
                CURRENT.with(|c| *c.borrow_mut() = described.clone());
                if std::env::var_os("MPFM_STRESS_DESCRIBE").is_some() {
                    println!("DESCRIBE step {}: {described}", self.step);
                }
                perform(Action::ClosePair, &self.ctx(active));
                "close pair"
            }
            4 => {
                perform(Action::NewTab, &self.ctx(active));
                "new tab"
            }
            5 => {
                perform(Action::CloseTab, &self.ctx(active));
                "close tab"
            }
            6 => {
                perform(Action::NextTab, &self.ctx(active));
                "next tab"
            }
            7 => {
                perform(Action::PrevTab, &self.ctx(active));
                "prev tab"
            }
            8 => {
                tab.go_parent();
                "parent"
            }
            9 => {
                let dir = self.dirs[self.rng.below(self.dirs.len())].clone();
                tab.navigate(dir);
                "navigate"
            }
            10 => {
                // Type a random path (valid, relative, garbage) into the address bar and press Enter.
                let samples = [
                    "..", "~", "/", "/tmp", "dir1", "dir1/sub2", "sub0", "no/such/place", "", "   ", "\u{fffd}x", "dir1/../dir2/./sub1/",
                    "sftp://", "/proc/self/fd", "dir0/s",
                ];
                let text = samples[self.rng.below(samples.len())];
                tab.focus_address(); // a user cannot type into a bar without focusing it
                tab.address.set_text(text);
                tab.address.emit_by_name::<()>("activate", &[]);
                "address enter"
            }
            11 => {
                tab.focus_address();
                let text = format!("{}/d", tab.cwd.borrow().display());
                tab.address.set_text(&text);
                tab.complete_address(self.rng.below(2) == 0);
                tab.complete_address(self.rng.below(2) == 0);
                "address complete"
            }
            12 => {
                tab.focus_address();
                tab.address.set_text("garbage that is never opened");
                tab.cancel_address();
                "address cancel"
            }
            13 => {
                tab.toggle_filter();
                "toggle filter"
            }
            14 => {
                tab.set_filter_text(["f", "file1", ".h", "zzz", "SUB", ""][self.rng.below(6)]);
                "filter text"
            }
            15 => {
                perform(Action::ToggleHidden, &self.ctx(active));
                "toggle hidden"
            }
            16 => {
                tab.select_all();
                let _ = tab.selected_paths();
                "select all"
            }
            17 => {
                // Drag a sash to a random place (clamped by GTK to what is possible).
                if let Some(row) = self.layout.row_paned(self.rng.below(self.layout.pair_count())) {
                    row.set_position(self.rng.below(1200) as i32);
                }
                if let Some(div) = self.layout.divider_paned(self.rng.below(self.layout.pair_count())) {
                    div.set_position(self.rng.below(900) as i32);
                }
                "drag sash"
            }
            18 => {
                self.layout.equalize_now();
                "equalize"
            }
            19 => {
                let keys = [Key::Tab, Key::ISO_Left_Tab, Key::BackSpace, Key::Escape, Key::a, Key::z, Key::space, Key::Return, Key::Delete];
                let key = keys[self.rng.below(keys.len())];
                self.press(key, M::empty());
                "plain key"
            }
            20 => {
                let combos = [
                    (Key::t, M::CONTROL_MASK),
                    (Key::w, M::CONTROL_MASK),
                    (Key::n, M::CONTROL_MASK),
                    (Key::l, M::CONTROL_MASK),
                    (Key::f, M::CONTROL_MASK),
                    (Key::h, M::CONTROL_MASK),
                    (Key::Page_Down, M::CONTROL_MASK),
                    (Key::Page_Up, M::CONTROL_MASK),
                    (Key::w, M::CONTROL_MASK | M::SHIFT_MASK),
                ];
                let (key, mods) = combos[self.rng.below(combos.len())];
                self.press(key, mods);
                "ctrl key"
            }
            21 => {
                // Brief type-ahead into the list.
                panes[pane_index].current().view.grab_focus();
                for _ in 0..self.rng.below(4) {
                    let key = [Key::f, Key::s, Key::d, Key::e][self.rng.below(4)];
                    self.press(key, M::empty());
                }
                "type-ahead"
            }
            22 => {
                let snapshot = self.layout.snapshot();
                let again = snapshot.clone().sanitized("/", |p| std::path::Path::new(p).is_dir() || p == "/");
                let ok = again.pairs.len() == snapshot.pairs.len();
                if !ok {
                    self.violations.push(("session", format!("step {}: sanitizing a live session changed its pair count", self.step)));
                }
                "snapshot"
            }
            _ => {
                panes[pane_index].current().view.grab_focus();
                "focus list"
            }
        };
        self.log.push(what.to_owned());
        CURRENT.with(|c| *c.borrow_mut() = format!("step {}: {} | recent: {}", self.step, what, self.log.join(", ")));
        if self.log.len() > 12 {
            self.log.remove(0);
        }
    }

    fn check_invariants(&mut self) {
        let panes = self.layout.panes();
        let pairs = self.layout.pair_count();
        let mut bad: Vec<(&'static str, String)> = Vec::new();
        if pairs == 0 || pairs > MAX_PAIRS {
            bad.push(("pair-count", format!("pair count {pairs} out of range")));
        }
        if panes.len() != pairs * 2 {
            bad.push(("pane-count", format!("{} panes for {pairs} pairs", panes.len())));
        }
        if self.layout.last_active() >= panes.len().max(1) {
            bad.push(("last-active", format!("last_active {} out of range", self.layout.last_active())));
        }
        let snapshot = self.layout.snapshot();
        if snapshot.pairs.len() != pairs {
            bad.push(("snapshot", "snapshot pair count differs".to_owned()));
        }
        for (i, pair) in snapshot.pairs.iter().enumerate() {
            for (side, pane) in [("left", &pair.left), ("right", &pair.right)] {
                if pane.tabs.is_empty() {
                    bad.push(("no-tab", format!("pair {i} {side} has no tab")));
                } else if pane.current >= pane.tabs.len() {
                    bad.push(("current-tab", format!("pair {i} {side}: current tab {} of {}", pane.current, pane.tabs.len())));
                }
            }
        }
        // The path shown must be the folder the tab is in (unless it is being edited).
        for (i, pane) in panes.iter().enumerate() {
            let tab = pane.current();
            let editing = gtk::prelude::GtkWindowExt::focus(&self.window)
                .is_some_and(|f| f.is_ancestor(&tab.address) || f == tab.address);
            if !editing && tab.address.text().as_str() != tab.cwd.borrow().to_string_lossy() {
                bad.push(("address-mismatch", format!("pane {i}: address '{}' but folder '{}'", tab.address.text(), tab.cwd.borrow().display())));
            }
            if !tab.cwd.borrow().is_dir() {
                bad.push(("folder-missing", format!("pane {i}: folder {} does not exist", tab.cwd.borrow().display())));
            }
        }
        for (kind, message) in bad {
            self.violations.push((kind, format!("step {}: {message}  (last actions: {})", self.step, self.log.join(", "))));
        }
    }
}

pub fn start(app: &gtk::Application, state: &Rc<AppState>, spec: &str) {
    let (iterations, seed) = {
        let mut parts = spec.split(':');
        let iterations = parts.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(2000);
        let seed = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)
        });
        (iterations, seed | 1)
    };
    println!("monkey: {iterations} steps, seed {seed} (repeat with MPFM_STRESS={iterations}:{seed})");

    // Attribute every GTK warning/critical to the action that was running.
    if std::env::var_os("MPFM_STRESS_NOLOG").is_none() {
      glib::log_set_default_handler(|domain, level, message| {
        let action = CURRENT.with(|c| c.borrow().clone());
        println!("GTKLOG [{}] {level:?}: {message}   <- during: {action}", domain.unwrap_or("?"));
        if std::env::var_os("MPFM_STRESS_TRACE").is_some() {
            let trace = std::backtrace::Backtrace::force_capture().to_string();
            let frames: Vec<&str> = trace
                .lines()
                .filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()))
                .take(40)
                .collect();
            println!("GTKTRACE\n{}", frames.join("\n"));
        }
    });
    }

    let (root, dirs) = make_tree();
    let session = core_config::Session::single_pair(&root.to_string_lossy(), &root.join("dir1").to_string_lossy());
    let layout = Layout::new(state, &session);
    let window = crate::make_window(app, &layout, state);
    window.present();

    let monkey = Rc::new(RefCell::new(Monkey {
        rng: Rng(seed),
        layout: layout.clone(),
        window: window.clone(),
        state: state.clone(),
        dirs,
        log: Vec::new(),
        violations: Vec::new(),
        step: 0,
    }));

    let state = state.clone();
    let mut baseline: (usize, usize) = (0, 0);
    let mut phase = 0; // 0 = initial load + baseline, 1 = running, 2 = settling after cleanup
    let mut ticks = 0;
    let mut settle_ticks = 0;
    glib::timeout_add_local(Duration::from_millis(2), move || {
        let mut m = monkey.borrow_mut();
        match phase {
            0 => {
                // One pair, one tab per pane, listings loaded: this is the baseline.
                ticks += 1;
                if ticks >= 100 {
                    baseline = (open_fds(), threads());
                    println!("monkey: baseline open fds {}, threads {}", baseline.0, baseline.1);
                    println!("monkey: baseline fd kinds: {}", fd_kinds());
                    m.step = 0;
                    phase = 1;
                }
            }
            1 => {
                for _ in 0..4 {
                    m.step += 1;
                    m.act();
                    m.check_invariants();
                }
                if m.step >= iterations {
                    // Close everything: one pair, one tab per pane, nothing filtered.
                    while m.layout.pair_count() > 1 {
                        let last = m.layout.pair_count() - 1;
                        m.layout.close_pair(last);
                    }
                    for pane in m.layout.panes() {
                        while pane.tab_count() > 1 {
                            pane.close_tab();
                        }
                    }
                    // The monkey never answers the error dialogs its bad inputs open; each is a window
                    // with its own GPU context. Close them so that only real leaks remain.
                    let extra: Vec<gtk::Window> = gtk::Window::list_toplevels()
                        .into_iter()
                        .filter_map(|w| w.downcast::<gtk::Window>().ok())
                        .filter(|w| *w != m.window.clone().upcast::<gtk::Window>())
                        .collect();
                    println!("monkey: closing {} leftover dialog window(s)", extra.len());
                    for window in extra {
                        window.destroy();
                    }
                    phase = 2;
                }
            }
            _ => {
                settle_ticks += 1;
                if settle_ticks < 150 {
                    return glib::ControlFlow::Continue;
                }
                let (fds, th) = (open_fds(), threads());
                println!("monkey: finished {} steps; open fds {fds} (baseline {}), threads {th} (baseline {})", m.step, baseline.0, baseline.1);
                println!("monkey: final fd kinds: {}", fd_kinds());
                let mut violations = std::mem::take(&mut m.violations);
                if fds > baseline.0 + 12 {
                    violations.push(("fd-leak", format!("open file descriptors grew from {} to {fds}", baseline.0)));
                }
                if th > baseline.1 + 6 {
                    violations.push(("thread-leak", format!("threads grew from {} to {th}", baseline.1)));
                }
                let mut kinds: Vec<&'static str> = violations.iter().map(|(k, _)| *k).collect();
                kinds.sort_unstable();
                kinds.dedup();
                for kind in &kinds {
                    let count = violations.iter().filter(|(k, _)| k == kind).count();
                    let first = violations.iter().find(|(k, _)| k == kind).map(|(_, d)| d.as_str()).unwrap_or("");
                    println!("VIOLATION [{kind}] x{count}: {first}");
                }
                println!("monkey: {} violation(s) of {} kind(s)", violations.len(), kinds.len());
                state.shutdown();
                let _ = fs::remove_dir_all(&root);
                if let Some(sandbox) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).and_then(|p| p.parent().map(std::path::Path::to_path_buf)) {
                    let _ = fs::remove_dir_all(sandbox);
                }
                std::process::exit(if violations.is_empty() { 0 } else { 1 });
            }
        }
        glib::ControlFlow::Continue
    });
}
