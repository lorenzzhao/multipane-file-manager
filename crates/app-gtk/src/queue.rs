//! The task queue of a pair of panes.
//!
//! Copy, move, delete, trash and archive tasks of one pair run one after another; the others wait.
//! A running task has a progress window (not modal, with Hide and a "Hide automatically" check box);
//! with the setting on, no window opens. The button on the sash opens the queue: all tasks of the
//! pair with progress, Cancel and Show.

use crate::ops_ui::{self, Job, Msg};
use crate::pane::AppState;
use core_ops::{OpError, Summary};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Finished tasks stay in the list (newest last) up to this many.
const KEEP_FINISHED: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskState {
    Waiting,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_active(self) -> bool {
        matches!(self, TaskState::Waiting | TaskState::Running)
    }

    fn label(self) -> &'static str {
        match self {
            TaskState::Waiting => "Waiting",
            TaskState::Running => "Running",
            TaskState::Done => "Done",
            TaskState::Failed => "Failed",
            TaskState::Cancelled => "Cancelled",
        }
    }
}

/// What the queue view shows about a task.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskView {
    pub id: u64,
    pub title: String,
    pub state: TaskState,
    pub fraction: f64,
    pub text: String,
}

struct ProgressWindow {
    win: gtk::Window,
    label: gtk::Label,
    bar: gtk::ProgressBar,
}

struct Task {
    id: u64,
    title: String,
    state: Cell<TaskState>,
    fraction: Cell<f64>,
    text: RefCell<String>,
    current: RefCell<String>,
    cancel: Arc<AtomicBool>,
    job: RefCell<Option<Job>>,
    on_done: RefCell<Option<Box<dyn FnOnce(Result<Summary, OpError>)>>>,
    parent: gtk::ApplicationWindow,
    progress: RefCell<Option<ProgressWindow>>,
}

pub struct TaskQueue {
    state: Rc<AppState>,
    tasks: RefCell<Vec<Rc<Task>>>,
    next_id: Cell<u64>,
    changed: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl TaskQueue {
    pub fn new(state: Rc<AppState>) -> Rc<Self> {
        Rc::new(TaskQueue { state, tasks: RefCell::default(), next_id: Cell::new(1), changed: RefCell::default() })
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
        self.tasks.borrow().iter().filter(|t| t.state.get().is_active()).count()
    }

    pub fn views(&self) -> Vec<TaskView> {
        self.tasks
            .borrow()
            .iter()
            .map(|t| TaskView { id: t.id, title: t.title.clone(), state: t.state.get(), fraction: t.fraction.get(), text: t.text.borrow().clone() })
            .collect()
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
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let task = Rc::new(Task {
            id,
            title: title.to_owned(),
            state: Cell::new(TaskState::Waiting),
            fraction: Cell::new(0.0),
            text: RefCell::default(),
            current: RefCell::default(),
            cancel: Arc::new(AtomicBool::new(false)),
            job: RefCell::new(Some(job)),
            on_done: RefCell::new(Some(Box::new(on_done))),
            parent: parent.clone(),
            progress: RefCell::new(None),
        });
        self.tasks.borrow_mut().push(task);
        self.notify();
        self.start_next();
        id
    }

    /// Cancels a task: a waiting one is dropped, a running one is asked to stop.
    pub fn cancel(self: &Rc<Self>, id: u64) {
        let task = self.tasks.borrow().iter().find(|t| t.id == id).cloned();
        let Some(task) = task else { return };
        match task.state.get() {
            TaskState::Waiting => {
                task.state.set(TaskState::Cancelled);
                task.job.borrow_mut().take();
                task.on_done.borrow_mut().take();
                self.notify();
            }
            TaskState::Running => task.cancel.store(true, Ordering::Relaxed),
            _ => {}
        }
    }

    /// Opens the progress window of a running task again.
    pub fn show_progress(self: &Rc<Self>, id: u64) {
        let task = self.tasks.borrow().iter().find(|t| t.id == id).cloned();
        if let Some(task) = task {
            if task.state.get() == TaskState::Running && task.progress.borrow().is_none() {
                self.open_progress(&task);
            }
        }
    }

    /// Removes the tasks that finished successfully (failed and cancelled ones stay).
    fn clear_done(&self) {
        self.tasks.borrow_mut().retain(|t| t.state.get() != TaskState::Done);
        self.notify();
    }

    /// Removes finished tasks from the list.
    pub fn clear_finished(&self) {
        self.tasks.borrow_mut().retain(|t| t.state.get().is_active());
        self.notify();
    }

    fn start_next(self: &Rc<Self>) {
        if self.tasks.borrow().iter().any(|t| t.state.get() == TaskState::Running) {
            return;
        }
        let next = self.tasks.borrow().iter().find(|t| t.state.get() == TaskState::Waiting).cloned();
        let Some(task) = next else { return };
        let Some(job) = task.job.borrow_mut().take() else { return };
        task.state.set(TaskState::Running);
        if !self.state.auto_hide_progress.get() {
            self.open_progress(&task);
        }
        let rx = ops_ui::spawn_worker(job, task.cancel.clone());
        let queue = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || loop {
            match rx.try_recv() {
                Ok(Msg::Progress(p)) => {
                    if p.bytes_total > 0 {
                        task.fraction.set((p.bytes_done as f64 / p.bytes_total as f64).clamp(0.0, 1.0));
                    } else if p.items_total > 0 {
                        task.fraction.set((p.items_done as f64 / p.items_total as f64).clamp(0.0, 1.0));
                    }
                    if p.items_total > 0 {
                        *task.text.borrow_mut() = format!("{} / {} items", p.items_done, p.items_total);
                    } else if p.items_done > 0 {
                        *task.text.borrow_mut() = format!("{} items", p.items_done);
                    }
                    if !p.current.as_os_str().is_empty() {
                        *task.current.borrow_mut() = p.current.to_string_lossy().into_owned();
                    }
                    queue.update_progress_window(&task);
                }
                Ok(Msg::Done(result)) => {
                    queue.finish(&task, result);
                    return glib::ControlFlow::Break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    queue.finish(&task, Err(OpError::Invalid("The operation stopped unexpectedly.".into())));
                    return glib::ControlFlow::Break;
                }
            }
        });
        self.notify();
    }

    fn finish(self: &Rc<Self>, task: &Rc<Task>, result: Result<Summary, OpError>) {
        self.close_progress(task);
        task.state.set(match &result {
            Ok(_) => TaskState::Done,
            Err(OpError::Cancelled) => TaskState::Cancelled,
            Err(_) => TaskState::Failed,
        });
        if matches!(task.state.get(), TaskState::Done) {
            task.fraction.set(1.0);
        }
        let on_done = task.on_done.borrow_mut().take();
        if let Some(done) = on_done {
            done(result);
        }
        ops_ui::run_after_job_hook();
        {
            // Keep only the newest finished tasks.
            let mut tasks = self.tasks.borrow_mut();
            let finished = tasks.iter().filter(|t| !t.state.get().is_active()).count();
            if finished > KEEP_FINISHED {
                let mut drop = finished - KEEP_FINISHED;
                tasks.retain(|t| {
                    if drop > 0 && !t.state.get().is_active() {
                        drop -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
        }
        if self.state.auto_clear_finished.get() && task.state.get() == TaskState::Done {
            self.tasks.borrow_mut().retain(|t| !Rc::ptr_eq(t, task));
        }
        self.notify();
        self.start_next();
    }

    // ------------------------------------------------------------------ progress window

    fn open_progress(self: &Rc<Self>, task: &Rc<Task>) {
        if task.progress.borrow().is_some() {
            return;
        }
        let win = ops_ui::dialog_window(&task.parent, &task.title, 460, 0, false);
        win.set_resizable(false);
        let vbox = ops_ui::padded_box(10);
        let label = gtk::Label::new(Some(&task.title));
        label.set_xalign(0.0);
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let bar = gtk::ProgressBar::new();
        bar.set_show_text(true);
        bar.set_fraction(task.fraction.get());
        bar.set_text(Some(&task.text.borrow()));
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

        let (queue, weak_task) = (Rc::downgrade(self), Rc::downgrade(task));
        hide.connect_clicked({
            let (queue, weak_task) = (queue.clone(), weak_task.clone());
            move |_| {
                if let (Some(queue), Some(task)) = (queue.upgrade(), weak_task.upgrade()) {
                    queue.close_progress(&task);
                }
            }
        });
        cancel.connect_clicked({
            let (queue, weak_task) = (queue.clone(), weak_task.clone());
            move |button| {
                button.set_sensitive(false);
                if let (Some(queue), Some(task)) = (queue.upgrade(), weak_task.upgrade()) {
                    queue.cancel(task.id);
                }
            }
        });
        auto.connect_toggled({
            let (queue, weak_task) = (queue.clone(), weak_task.clone());
            move |check| {
                let Some(queue) = queue.upgrade() else { return };
                if let Err(message) = queue.state.set_setting("auto_hide_progress", check.is_active()) {
                    eprintln!("mpfm: {message}");
                }
                if check.is_active() {
                    if let Some(task) = weak_task.upgrade() {
                        queue.close_progress(&task);
                    }
                }
            }
        });
        // The close button means Hide: the task goes on, and the queue can show the window again.
        win.connect_close_request({
            let (queue, weak_task) = (queue.clone(), weak_task.clone());
            move |_| {
                if let (Some(queue), Some(task)) = (queue.upgrade(), weak_task.upgrade()) {
                    let queue2 = queue.clone();
                    glib::idle_add_local_once(move || queue2.close_progress(&task));
                }
                glib::Propagation::Stop
            }
        });
        win.present();
        *task.progress.borrow_mut() = Some(ProgressWindow { win, label, bar });
    }

    fn close_progress(&self, task: &Rc<Task>) {
        let window = task.progress.borrow_mut().take();
        if let Some(window) = window {
            window.win.destroy();
        }
    }

    fn update_progress_window(&self, task: &Rc<Task>) {
        if let Some(window) = &*task.progress.borrow() {
            if task.fraction.get() > 0.0 || !task.text.borrow().is_empty() {
                window.bar.set_fraction(task.fraction.get());
            } else {
                window.bar.pulse();
            }
            window.bar.set_text(Some(&task.text.borrow()));
            let current = task.current.borrow();
            if !current.is_empty() {
                window.label.set_text(&current);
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
