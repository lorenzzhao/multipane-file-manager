//! The task queue of a pair of panes.
//!
//! Copy, move, delete, trash and archive tasks of one pair run one after another; the others wait.
//! A running task has a progress window (not modal, with Hide and a "Hide automatically" check box);
//! with the setting on, no window opens. The button on the sash opens the queue: all tasks of the
//! pair with progress, Cancel and Show.

use crate::ops_ui::{self, Job};
use crate::pane::AppState;
use core_app::tasks::{Cancel, Msg, TaskList};
pub use core_app::tasks::{TaskState, TaskView};
use core_ops::{OpError, Summary};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

struct ProgressWindow {
    win: gtk::Window,
    label: gtk::Label,
    bar: gtk::ProgressBar,
}

/// What the queue keeps next to each task of the shared task list.
struct Extra {
    on_done: Option<Box<dyn FnOnce(Result<Summary, OpError>)>>,
    parent: gtk::ApplicationWindow,
    progress: Option<ProgressWindow>,
}

pub struct TaskQueue {
    state: Rc<AppState>,
    tasks: RefCell<TaskList<Extra>>,
    changed: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl TaskQueue {
    pub fn new(state: Rc<AppState>) -> Rc<Self> {
        Rc::new(TaskQueue { state, tasks: RefCell::default(), changed: RefCell::default() })
    }

    /// Called when a task is added, starts, ends or is removed (not for every progress step).
    pub fn connect_changed(&self, f: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Rc::new(f));
    }

    fn notify(&self) {
        let callbacks: Vec<Rc<dyn Fn()>> = self.changed.borrow().clone();
        for callback in callbacks {
            callback();
        }
    }

    /// Waiting and running tasks.
    pub fn active_count(&self) -> usize {
        self.tasks.borrow().active_count()
    }

    pub fn views(&self) -> Vec<TaskView> {
        self.tasks.borrow().views()
    }

    /// Adds a task: it starts at once when nothing else of this pair runs, otherwise it waits.
    /// `on_done` runs on the main thread when it has run (not when it was cancelled while waiting).
    pub fn submit(
        self: &Rc<Self>,
        parent: &gtk::ApplicationWindow,
        title: &str,
        job: Job,
        on_done: impl FnOnce(Result<Summary, OpError>) + 'static,
    ) -> u64 {
        let id = self.tasks.borrow_mut().submit(title, job, Extra { on_done: Some(Box::new(on_done)), parent: parent.clone(), progress: None });
        self.notify();
        self.start_next();
        id
    }

    /// Cancels a task: a waiting one is dropped, a running one is asked to stop.
    pub fn cancel(self: &Rc<Self>, id: u64) {
        let outcome = self.tasks.borrow_mut().cancel(id);
        if outcome == Cancel::Dropped {
            if let Some(task) = self.tasks.borrow_mut().get_mut(id) {
                task.payload.on_done = None;
            }
            self.notify();
        }
    }

    /// Opens the progress window of a running task again.
    pub fn show_progress(self: &Rc<Self>, id: u64) {
        let shown = self.tasks.borrow().get(id).map(|t| t.state == TaskState::Running && t.payload.progress.is_none());
        if shown == Some(true) {
            self.open_progress(id);
        }
    }

    /// Removes the tasks that finished successfully (failed and cancelled ones stay).
    fn clear_done(&self) {
        self.tasks.borrow_mut().clear_done();
        self.notify();
    }

    /// Removes finished tasks from the list.
    pub fn clear_finished(&self) {
        self.tasks.borrow_mut().clear_finished();
        self.notify();
    }

    fn start_next(self: &Rc<Self>) {
        let next = self.tasks.borrow_mut().take_next();
        let Some((id, job, cancel)) = next else { return };
        if !self.state.auto_hide_progress.get() {
            self.open_progress(id);
        }
        let rx = core_app::tasks::spawn_worker(job, cancel);
        let queue = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || loop {
            match rx.try_recv() {
                Ok(Msg::Progress(p)) => {
                    queue.tasks.borrow_mut().apply_progress(id, &p);
                    queue.update_progress_window(id);
                }
                Ok(Msg::Done(result)) => {
                    queue.finish(id, result);
                    return glib::ControlFlow::Break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    queue.finish(id, Err(OpError::Invalid("The operation stopped unexpectedly.".into())));
                    return glib::ControlFlow::Break;
                }
            }
        });
        self.notify();
    }

    fn finish(self: &Rc<Self>, id: u64, result: Result<Summary, OpError>) {
        self.close_progress(id);
        let on_done = self.tasks.borrow_mut().get_mut(id).and_then(|t| t.payload.on_done.take());
        let auto_clear = self.state.auto_clear_finished.get();
        self.tasks.borrow_mut().finish(id, &result, auto_clear);
        if let Some(done) = on_done {
            done(result);
        }
        ops_ui::run_after_job_hook();
        self.notify();
        self.start_next();
    }

    // ------------------------------------------------------------------ progress window

    fn open_progress(self: &Rc<Self>, id: u64) {
        let (parent, title, fraction, text) = {
            let tasks = self.tasks.borrow();
            let Some(task) = tasks.get(id) else { return };
            if task.payload.progress.is_some() {
                return;
            }
            (task.payload.parent.clone(), task.title.clone(), task.fraction, task.text.clone())
        };
        let win = ops_ui::dialog_window(&parent, &title, 460, 0, false);
        win.set_resizable(false);
        let vbox = ops_ui::padded_box(10);
        let label = gtk::Label::new(Some(&title));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(true);
        bar.set_fraction(fraction);
        bar.set_text(Some(&text));
        let auto = gtk::CheckButton::with_label("Hide progress windows automatically");
        auto.set_active(self.state.auto_hide_progress.get());
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::End);
        let hide = gtk::Button::with_label("Hide");
        let cancel = gtk::Button::with_label("Cancel");
        buttons.append(&hide);
        buttons.append(&cancel);
        vbox.append(&label);
        vbox.append(&bar);
        vbox.append(&auto);
        vbox.append(&buttons);
        win.set_child(Some(&vbox));

        let queue = Rc::downgrade(self);
        hide.connect_clicked({
            let queue = queue.clone();
            move |_| {
                if let Some(queue) = queue.upgrade() {
                    queue.close_progress(id);
                }
            }
        });
        cancel.connect_clicked({
            let queue = queue.clone();
            // The window closes at once, even if the task needs a moment to stop (the queue still lists it).
            move |_| {
                if let Some(queue) = queue.upgrade() {
                    queue.cancel(id);
                    queue.close_progress(id);
                }
            }
        });
        auto.connect_toggled({
            let queue = queue.clone();
            move |check| {
                let Some(queue) = queue.upgrade() else { return };
                if let Err(message) = queue.state.set_setting("auto_hide_progress", check.is_active()) {
                    eprintln!("mpfm: {message}");
                }
                if check.is_active() {
                    queue.close_progress(id);
                }
            }
        });
        // The close button means Hide: the task goes on, and the queue can show the window again.
        win.connect_close_request({
            let queue = queue.clone();
            move |_| {
                if let Some(queue) = queue.upgrade() {
                    glib::idle_add_local_once(move || queue.close_progress(id));
                }
                glib::Propagation::Stop
            }
        });
        win.present();
        if let Some(task) = self.tasks.borrow_mut().get_mut(id) {
            task.payload.progress = Some(ProgressWindow { win, label, bar });
        }
    }

    fn close_progress(&self, id: u64) {
        let window = self.tasks.borrow_mut().get_mut(id).and_then(|t| t.payload.progress.take());
        if let Some(window) = window {
            window.win.destroy();
        }
    }

    fn update_progress_window(&self, id: u64) {
        let tasks = self.tasks.borrow();
        let Some(task) = tasks.get(id) else { return };
        if let Some(window) = &task.payload.progress {
            if task.fraction > 0.0 || !task.text.is_empty() {
                window.bar.set_fraction(task.fraction);
            } else {
                window.bar.pulse();
            }
            window.bar.set_text(Some(&task.text));
            if !task.current.is_empty() {
                window.label.set_text(&task.current);
            }
        }
    }

    // ------------------------------------------------------------------ queue view

    /// Opens the queue of this pair as a popover below `anchor` (a widget inside `parent`, which
    /// must outlive the popover).
    pub fn show_popover(self: &Rc<Self>, parent: &gtk::Widget, anchor: &gtk::Widget) -> gtk::Popover {
        let popover = gtk::Popover::new();
        popover.set_parent(parent);
        let bounds = anchor.compute_bounds(parent);
        if let Some(b) = bounds {
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, b.height() as i32)));
        }
        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        content.set_margin_top(8);
        content.set_margin_bottom(8);
        content.set_margin_start(8);
        content.set_margin_end(8);
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&rows)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(360)
            .min_content_width(380)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let clear = gtk::Button::with_label("Clear finished");
        clear.add_css_class("flat");
        clear.set_halign(gtk::Align::End);
        {
            let queue = self.clone();
            clear.connect_clicked(move |_| queue.clear_finished());
        }
        let auto_clear = gtk::CheckButton::with_label("Clear finished tasks automatically");
        auto_clear.set_active(self.state.auto_clear_finished.get());
        {
            let queue = self.clone();
            auto_clear.connect_toggled(move |check| {
                if let Err(message) = queue.state.set_setting("auto_clear_finished", check.is_active()) {
                    eprintln!("mpfm: {message}");
                }
                if check.is_active() {
                    queue.clear_done();
                }
            });
        }
        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        auto_clear.set_hexpand(true);
        footer.append(&auto_clear);
        footer.append(&clear);
        content.append(&scroll);
        content.append(&footer);
        popover.set_child(Some(&content));

        // Rows are rebuilt when the set of tasks or a state changes, and only updated in place while
        // progress moves (a rebuild under the mouse would swallow clicks).
        struct Row {
            view: TaskView,
            bar: gtk::ProgressBar,
        }
        let shown: Rc<RefCell<Vec<Row>>> = Rc::default();
        let render = {
            let (queue, rows, shown) = (self.clone(), rows.clone(), shown.clone());
            move || {
                let views = queue.views();
                let same_shape = {
                    let shown = shown.borrow();
                    shown.len() == views.len() && shown.iter().zip(&views).all(|(r, v)| r.view.id == v.id && r.view.state == v.state)
                };
                if same_shape {
                    for (row, view) in shown.borrow_mut().iter_mut().zip(&views) {
                        row.bar.set_fraction(view.fraction);
                        row.bar.set_text(Some(&view.text));
                        row.view = view.clone();
                    }
                    return;
                }
                while let Some(child) = rows.first_child() {
                    rows.remove(&child);
                }
                let mut fresh = Vec::new();
                if views.is_empty() {
                    let none = gtk::Label::new(Some("No tasks. Copy, move and delete tasks of this pair are listed here."));
                    none.set_wrap(true);
                    none.set_max_width_chars(40);
                    none.add_css_class("dim-label");
                    rows.append(&none);
                }
                for view in views {
                    let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    text.set_hexpand(true);
                    let title = gtk::Label::new(Some(&view.title));
                    // Blue edge for copying, purple for moving (the colours of the drop highlight).
                    if view.title.starts_with("Copying") {
                        line.add_css_class("task-copy");
                    } else if view.title.starts_with("Moving") && !view.title.starts_with("Moving to trash") {
                        line.add_css_class("task-move");
                    }
                    title.set_xalign(0.0);
                    title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                    title.set_max_width_chars(48);
                    let status = gtk::Label::new(Some(view.state.label()));
                    status.set_xalign(0.0);
                    status.add_css_class("dim-label");
                    status.add_css_class("caption");
                    let bar = gtk::ProgressBar::new();
                    bar.set_show_text(true);
                    bar.set_fraction(view.fraction);
                    bar.set_text(Some(&view.text));
                    bar.set_visible(view.state == TaskState::Running);
                    text.append(&title);
                    text.append(&status);
                    text.append(&bar);
                    line.append(&text);
                    if view.state == TaskState::Running {
                        let show = gtk::Button::with_label("Show");
                        show.add_css_class("flat");
                        let (queue, id) = (queue.clone(), view.id);
                        show.connect_clicked(move |_| queue.show_progress(id));
                        line.append(&show);
                    }
                    if view.state.is_active() {
                        let cancel = gtk::Button::from_icon_name("process-stop-symbolic");
                        cancel.add_css_class("flat");
                        cancel.set_tooltip_text(Some("Cancel"));
                        let (queue, id) = (queue.clone(), view.id);
                        cancel.connect_clicked(move |_| queue.cancel(id));
                        line.append(&cancel);
                    }
                    rows.append(&line);
                    fresh.push(Row { view, bar });
                }
                *shown.borrow_mut() = fresh;
            }
        };
        render();
        // Keep it current while it is open.
        let weak_popover = popover.downgrade();
        glib::timeout_add_local(Duration::from_millis(250), move || {
            if weak_popover.upgrade().is_some_and(|p| p.is_visible()) {
                render();
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        popover
    }
}
