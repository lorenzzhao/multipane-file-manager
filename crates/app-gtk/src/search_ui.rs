//! The bar of a search tab: text field with the case / whole word / regular expression toggles, the
//! scope (names, contents, both) and the size range. It runs the search on a worker thread and feeds
//! the hits into the tab (see `Tab::begin_search`).

use crate::pane::{SearchRun, Tab};
use core_ops::OpError;
use core_tools::find::{self, Query, Scope};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// The most hits one search collects.
pub const RESULT_LIMIT: usize = 5000;

enum Msg {
    Hit(PathBuf),
    Done(Result<(), OpError>),
}

pub struct SearchBar {
    pub widget: gtk::Box,
    entry: gtk::Entry,
    case: gtk::ToggleButton,
    word: gtk::ToggleButton,
    regex: gtk::ToggleButton,
    scope: gtk::DropDown,
    stop: gtk::Button,
    min: gtk::Entry,
    max: gtk::Entry,
    hidden: gtk::CheckButton,
    error: gtk::Label,
    root: PathBuf,
    tab: Weak<Tab>,
    cancel: RefCell<Option<Arc<AtomicBool>>>,
    /// Counts input changes and started searches, so that late timers and old searches see they are outdated.
    generation: Cell<u64>,
}

fn toggle(label: &str, tooltip: &str) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::with_label(label);
    button.add_css_class("flat");
    button.add_css_class("monospace");
    button.set_tooltip_text(Some(tooltip));
    button.set_focus_on_click(false);
    button
}

impl SearchBar {
    pub fn new(tab: &Rc<Tab>, root: PathBuf) -> Rc<SearchBar> {
        let entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text(format!("Search in {}", root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned())))
            .primary_icon_name("system-search-symbolic")
            .build();
        entry.set_tooltip_text(Some("Plain text: part of a name (* and ? are wildcards in names). Ctrl+S: back to this field"));
        let case = toggle("Aa", "Match case");
        let word = toggle("ab", "Whole word");
        let regex = toggle(".*", "Regular expression");
        if let Some(label) = word.child().and_downcast::<gtk::Label>() {
            let attrs = gtk::pango::AttrList::new();
            attrs.insert(gtk::pango::AttrInt::new_underline(gtk::pango::Underline::Single));
            label.set_attributes(Some(&attrs));
        }
        let scope = gtk::DropDown::from_strings(&["Names", "Contents", "Both"]);
        scope.set_tooltip_text(Some("What the text is compared with"));
        let more = gtk::ToggleButton::with_label("Size…");
        more.add_css_class("flat");
        more.set_tooltip_text(Some("Only files within a size range; hidden files"));
        let stop = gtk::Button::with_label("Stop");
        stop.add_css_class("flat");
        stop.set_visible(false); // only while a search runs

        let first = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        for w in [entry.upcast_ref::<gtk::Widget>(), case.upcast_ref(), word.upcast_ref(), regex.upcast_ref(), scope.upcast_ref(), more.upcast_ref(), stop.upcast_ref()] {
            first.append(w);
        }
        let min = gtk::Entry::builder().placeholder_text("Min KiB").width_chars(8).build();
        let max = gtk::Entry::builder().placeholder_text("Max KiB").width_chars(8).build();
        let hidden = gtk::CheckButton::with_label("Hidden files");
        let sizes = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for w in [min.upcast_ref::<gtk::Widget>(), max.upcast_ref(), hidden.upcast_ref()] {
            sizes.append(w);
        }
        sizes.set_visible(false);
        let error = gtk::Label::new(None);
        error.set_xalign(0.0);
        error.add_css_class("error");
        error.set_visible(false);

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        widget.add_css_class("search-bar");
        for w in [first.upcast_ref::<gtk::Widget>(), sizes.upcast_ref(), error.upcast_ref()] {
            widget.append(w);
        }
        {
            let sizes = sizes.clone();
            more.connect_toggled(move |b| sizes.set_visible(b.is_active()));
        }

        let bar = Rc::new(SearchBar {
            widget,
            entry,
            case,
            word,
            regex,
            scope,
            stop: stop.clone(),
            min,
            max,
            hidden,
            error,
            root,
            tab: Rc::downgrade(tab),
            cancel: RefCell::new(None),
            generation: Cell::new(0),
        });
        bar.hidden.set_active(tab.state().show_hidden.get());

        // Every change of text or option restarts the search after a short pause.
        let again = {
            let weak = Rc::downgrade(&bar);
            Rc::new(move || {
                if let Some(bar) = weak.upgrade() {
                    bar.schedule();
                }
            })
        };
        {
            let again = again.clone();
            bar.entry.connect_changed(move |_| again());
        }
        for t in [&bar.case, &bar.word, &bar.regex] {
            let again = again.clone();
            t.connect_toggled(move |_| again());
        }
        {
            let again = again.clone();
            bar.scope.connect_selected_notify(move |_| again());
        }
        for e in [&bar.min, &bar.max] {
            let again = again.clone();
            e.connect_changed(move |_| again());
        }
        {
            let again = again.clone();
            bar.hidden.connect_toggled(move |_| again());
        }
        {
            let weak = Rc::downgrade(&bar);
            stop.connect_clicked(move |_| {
                if let Some(bar) = weak.upgrade() {
                    bar.stop();
                }
            });
        }
        {
            // Enter or Down: on to the hits.
            let weak = tab_weak(&bar);
            bar.entry.connect_activate(move |_| {
                if let Some(tab) = weak.upgrade() {
                    tab.focus_list_if_in_window();
                }
            });
            let keys = gtk::EventControllerKey::new();
            let weak = tab_weak(&bar);
            keys.connect_key_pressed(move |_, key, _, _| {
                if matches!(key, gtk::gdk::Key::Down | gtk::gdk::Key::Escape) {
                    if let Some(tab) = weak.upgrade() {
                        tab.focus_list_if_in_window();
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            bar.entry.add_controller(keys);
        }
        bar
    }

    // Used by the self-test, which has no keyboard.
    pub fn set_text(&self, text: &str) {
        self.entry.set_text(text);
    }
    pub fn set_scope(&self, index: u32) {
        self.scope.set_selected(index);
    }
    pub fn set_regex(&self, on: bool) {
        self.regex.set_active(on);
    }
    pub fn set_whole_word(&self, on: bool) {
        self.word.set_active(on);
    }
    pub fn shows_error(&self) -> bool {
        self.error.is_visible()
    }

    pub fn focus(&self) {
        self.entry.grab_focus();
    }

    /// Stops a running search and drops pending restarts (the tab is closed or left).
    pub fn shutdown(&self) {
        self.generation.set(self.generation.get() + 1);
        self.stop();
    }

    pub fn stop(&self) {
        if let Some(cancel) = self.cancel.borrow().as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn query(&self) -> Query {
        let kib = |e: &gtk::Entry| e.text().trim().parse::<u64>().ok().map(|k| k.saturating_mul(1024));
        Query {
            text: self.entry.text().to_string(),
            scope: Scope::from_index(self.scope.selected() as usize),
            regex: self.regex.is_active(),
            whole_word: self.word.is_active(),
            case_sensitive: self.case.is_active(),
            min_size: kib(&self.min),
            max_size: kib(&self.max),
            include_hidden: self.hidden.is_active(),
        }
    }

    fn schedule(self: &Rc<Self>) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(350), move || {
            if let Some(bar) = weak.upgrade() {
                if bar.generation.get() == g {
                    bar.run();
                }
            }
        });
    }

    /// (Re)starts the search from the field and the options; a blank text shows no hits.
    fn run(self: &Rc<Self>) {
        let Some(tab) = self.tab.upgrade() else { return };
        self.stop();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        tab.search_reset();
        let query = self.query();
        match find::validate(&query) {
            Err(message) => {
                self.entry.add_css_class("error");
                self.error.set_text(&message);
                self.error.set_visible(true);
                tab.search_set_run(SearchRun::Idle);
                self.stop.set_visible(false);
                return;
            }
            Ok(()) => {
                self.entry.remove_css_class("error");
                self.error.set_visible(false);
            }
        }
        if query.text.is_empty() && query.min_size.is_none() && query.max_size.is_none() {
            tab.search_set_run(SearchRun::Idle);
            self.stop.set_visible(false);
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());
        let (tx, rx) = mpsc::channel::<Msg>();
        {
            let (root, cancel) = (self.root.clone(), cancel.clone());
            std::thread::spawn(move || {
                let result = find::find(&root, &query, &cancel, &mut |p| {
                    let _ = tx.send(Msg::Hit(p.to_path_buf()));
                });
                let _ = tx.send(Msg::Done(result));
            });
        }
        tab.search_set_run(SearchRun::Running);
        self.stop.set_visible(true);
        let weak = Rc::downgrade(self);
        let mut count = 0usize;
        let mut limit = false;
        glib::timeout_add_local(Duration::from_millis(60), move || {
            let Some(bar) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Some(tab) = bar.tab.upgrade() else { return glib::ControlFlow::Break };
            if bar.generation.get() != g {
                cancel.store(true, Ordering::Relaxed); // outdated: a newer search owns the list
                return glib::ControlFlow::Break;
            }
            let mut hits = Vec::new();
            let mut done = None;
            for _ in 0..500 {
                match rx.try_recv() {
                    Ok(Msg::Hit(p)) => {
                        if count >= RESULT_LIMIT {
                            limit = true;
                            cancel.store(true, Ordering::Relaxed);
                        } else {
                            count += 1;
                            hits.push(p);
                        }
                    }
                    Ok(Msg::Done(r)) => {
                        done = Some(r);
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = Some(Ok(()));
                        break;
                    }
                }
            }
            tab.search_push(&hits);
            match done {
                None => glib::ControlFlow::Continue,
                Some(result) => {
                    bar.stop.set_visible(false);
                    tab.search_set_run(match result {
                        Ok(()) if limit => SearchRun::Limit,
                        Ok(()) => SearchRun::Done,
                        Err(OpError::Cancelled) if limit => SearchRun::Limit,
                        Err(OpError::Cancelled) => SearchRun::Stopped,
                        Err(_) => SearchRun::Done,
                    });
                    glib::ControlFlow::Break
                }
            }
        });
    }
}

fn tab_weak(bar: &Rc<SearchBar>) -> Weak<Tab> {
    bar.tab.clone()
}
