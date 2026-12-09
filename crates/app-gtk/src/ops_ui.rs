//! Dialogs and background execution for long-running work.
//!
//! Jobs run on a worker thread; the GTK main thread polls a channel to
//! update the progress window, so the UI never blocks.

use core_ops::{Conflict, OpError, Options, Progress, Summary};
use gtk::prelude::*;
use gtk::glib;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;
use std::sync::{mpsc, Arc};

use crate::queue::TaskQueue;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    Delete,
    Trash,
}

impl OpKind {
    fn title(self) -> &'static str {
        match self {
            OpKind::Copy => "Copying",
            OpKind::Move => "Moving",
            OpKind::Delete => "Deleting",
            OpKind::Trash => "Moving to trash",
        }
    }
}

/// Work for the worker thread: gets the cancel flag and a progress callback.
pub type Job = Box<dyn FnOnce(&AtomicBool, &mut dyn FnMut(&Progress)) -> Result<Summary, OpError> + Send>;

thread_local! {
    /// Runs on the main thread after every finished job (the app uses it to
    /// move panes away from folders that the job deleted or moved).
    static AFTER_JOB: std::cell::RefCell<Option<std::rc::Rc<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

pub fn set_after_job_hook(hook: impl Fn() + 'static) {
    AFTER_JOB.with(|h| *h.borrow_mut() = Some(std::rc::Rc::new(hook)));
}

pub(crate) fn run_after_job_hook() {
    let hook = AFTER_JOB.with(|h| h.borrow().clone());
    if let Some(hook) = hook {
        hook();
    }
}

pub(crate) enum Msg {
    Progress(Progress),
    Done(Result<Summary, OpError>),
}

/// Runs `job` on a worker thread; its (throttled) progress and its result arrive on the channel.
pub(crate) fn spawn_worker(job: Job, cancel: Arc<AtomicBool>) -> mpsc::Receiver<Msg> {
    let (tx, rx) = mpsc::channel::<Msg>();
    std::thread::spawn(move || {
        let mut last_sent = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
        let mut report = |p: &Progress| {
            // Throttle: at most ~20 updates per second.
            if last_sent.elapsed() >= Duration::from_millis(50) {
                last_sent = Instant::now();
                let _ = tx.send(Msg::Progress(p.clone()));
            }
        };
        let result = job(&cancel, &mut report);
        let _ = tx.send(Msg::Done(result));
    });
    rx
}

/// Copy, move, trash or delete `sources`. `dest` is ignored for trash/delete.
/// `verify` re-reads copied files and compares checksums.
pub fn run(
    window: &gtk::ApplicationWindow,
    queue: &Rc<TaskQueue>,
    kind: OpKind,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    conflict: Conflict,
    verify: bool,
) {
    let (sources_for_title, dest_for_title) = (sources.clone(), dest.clone());
    let job: Job = Box::new(move |cancel, report| {
        let opts = Options { conflict, verify };
        match kind {
            OpKind::Copy => core_ops::copy_with(&sources, &dest, opts, cancel, report),
            OpKind::Move => core_ops::move_with(&sources, &dest, opts, cancel, report),
            OpKind::Delete => core_ops::delete(&sources, cancel, report),
            OpKind::Trash => core_ops::trash_items(&sources, cancel, report),
        }
    });
    let parent = window.clone();
    queue.submit(window, &task_title(kind, &sources_for_title, &dest_for_title), job, move |result| report_failure(&parent, &result));
}

/// "Copying 3 items to docs", "Moving report.txt to docs", "Moving to trash 2 items".
fn task_title(kind: OpKind, sources: &[PathBuf], dest: &std::path::Path) -> String {
    let what = match sources {
        [one] => one.file_name().map_or_else(|| one.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned()),
        many => format!("{} items", many.len()),
    };
    match kind {
        OpKind::Copy | OpKind::Move => {
            let to = dest.file_name().map_or_else(|| dest.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
            format!("{} {what} to {to}", kind.title())
        }
        _ => format!("{} {what}", kind.title()),
    }
}

/// Runs `job` in the queue of a pair (one task after another, progress window with Hide).
pub fn run_queued(
    window: &gtk::ApplicationWindow,
    queue: &Rc<TaskQueue>,
    title: &str,
    job: Job,
    on_done: impl FnOnce(Result<Summary, OpError>) + 'static,
) {
    queue.submit(window, title, job, on_done);
}

/// Shows an error dialog unless the job succeeded or was cancelled.
pub fn report_failure(window: &gtk::ApplicationWindow, result: &Result<Summary, OpError>) {
    match result {
        Ok(_) | Err(OpError::Cancelled) => {}
        Err(e) => show_error(window, &e.to_string()),
    }
}

/// Runs `job` on a worker thread behind a progress window with Cancel.
/// `on_done` runs on the main thread when the job has finished.
pub fn run_job(
    window: &gtk::ApplicationWindow,
    title: &str,
    job: Job,
    on_done: impl FnOnce(Result<Summary, OpError>) + 'static,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    let rx = spawn_worker(job, cancel.clone());

    let dialog = dialog_window(window, title, 440, 0, true);
    dialog.set_resizable(false);
    let vbox = padded_box(10);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let bar = gtk::ProgressBar::new();
    bar.set_show_text(true);
    let cancel_button = gtk::Button::with_label("Cancel");
    cancel_button.set_halign(gtk::Align::End);
    vbox.append(&label);
    vbox.append(&bar);
    vbox.append(&cancel_button);
    dialog.set_child(Some(&vbox));

    {
        let cancel = cancel.clone();
        cancel_button.connect_clicked(move |button| {
            cancel.store(true, Ordering::Relaxed);
            button.set_sensitive(false);
        });
    }
    {
        // Closing the window means cancel; it stays open until the worker stops.
        let cancel = cancel.clone();
        dialog.connect_close_request(move |_| {
            cancel.store(true, Ordering::Relaxed);
            glib::Propagation::Stop
        });
    }
    dialog.present();

    let mut on_done = Some(on_done);
    glib::timeout_add_local(Duration::from_millis(50), move || loop {
        match rx.try_recv() {
            Ok(Msg::Progress(p)) => {
                if p.bytes_total > 0 {
                    bar.set_fraction((p.bytes_done as f64 / p.bytes_total as f64).clamp(0.0, 1.0));
                } else if p.items_total > 0 {
                    bar.set_fraction((p.items_done as f64 / p.items_total as f64).clamp(0.0, 1.0));
                } else {
                    bar.pulse();
                }
                if p.items_total > 0 {
                    bar.set_text(Some(&format!("{} / {} items", p.items_done, p.items_total)));
                } else if p.items_done > 0 {
                    bar.set_text(Some(&format!("{} items", p.items_done)));
                }
                if !p.current.as_os_str().is_empty() {
                    label.set_text(&p.current.to_string_lossy());
                }
            }
            Ok(Msg::Done(result)) => {
                dialog.destroy();
                if let Some(done) = on_done.take() {
                    done(result);
                }
                run_after_job_hook();
                return glib::ControlFlow::Break;
            }
            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                dialog.destroy();
                if let Some(done) = on_done.take() {
                    done(Err(OpError::Invalid("The operation stopped unexpectedly.".into())));
                }
                return glib::ControlFlow::Break;
            }
        }
    });
}

pub fn padded_box(spacing: i32) -> gtk::Box {
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    vbox.set_margin_top(12);
    vbox.set_margin_bottom(12);
    vbox.set_margin_start(12);
    vbox.set_margin_end(12);
    vbox
}

pub fn dialog_window(parent: &gtk::ApplicationWindow, title: &str, width: i32, height: i32, modal: bool) -> gtk::Window {
    gtk::Window::builder()
        .transient_for(parent)
        .modal(modal)
        .title(title)
        .default_width(width)
        .default_height(height)
        .build()
}

/// Escape closes the window.
pub fn close_on_escape(window: &gtk::Window) {
    let weak = window.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.destroy();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
}

/// A message with buttons; its text can be selected and copied (Ctrl+C or the right-click menu).
/// `on_answer` gets the index of the button that was clicked, or `None` if the window was closed
/// (Escape, the close button). The window title is `message`.
pub fn message_dialog(
    window: &gtk::ApplicationWindow,
    message: &str,
    detail: &str,
    buttons: &[&str],
    default: usize,
    on_answer: impl FnOnce(Option<usize>) + 'static,
) {
    let dialog = dialog_window(window, message, 420, 0, true);
    dialog.set_resizable(false);
    let vbox = padded_box(10);
    let heading = gtk::Label::new(Some(message));
    heading.add_css_class("title-4");
    heading.set_wrap(true);
    heading.set_max_width_chars(60);
    heading.set_xalign(0.0);
    heading.set_selectable(true);
    vbox.append(&heading);
    if !detail.is_empty() {
        let body = gtk::Label::new(Some(detail));
        body.set_wrap(true);
        body.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body.set_max_width_chars(60);
        body.set_xalign(0.0);
        body.set_selectable(true);
        vbox.append(&body);
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_top(6);
    row.set_halign(gtk::Align::End);
    let answer: Rc<std::cell::RefCell<Option<Box<dyn FnOnce(Option<usize>)>>>> = Rc::new(std::cell::RefCell::new(Some(Box::new(on_answer))));
    let mut default_button = None;
    for (index, title) in buttons.iter().enumerate() {
        let button = gtk::Button::with_label(title);
        if index == default {
            default_button = Some(button.clone());
        }
        let (dialog, answer) = (dialog.clone(), answer.clone());
        button.connect_clicked(move |_| {
            let callback = answer.borrow_mut().take();
            dialog.destroy();
            if let Some(callback) = callback {
                callback(Some(index));
            }
        });
        row.append(&button);
    }
    vbox.append(&row);
    dialog.set_child(Some(&vbox));
    {
        // Closed without a button (Escape, window close, parent gone): no answer.
        let answer = answer.clone();
        dialog.connect_destroy(move |_| {
            let callback = answer.borrow_mut().take();
            if let Some(callback) = callback {
                callback(None);
            }
        });
    }
    close_on_escape(&dialog);
    dialog.set_default_widget(default_button.as_ref());
    dialog.present();
    // The focus starts on a button, not in a text (which would select all of it).
    if let Some(button) = default_button {
        button.grab_focus();
    }
}

pub fn show_error(window: &gtk::ApplicationWindow, detail: &str) {
    message_dialog(window, "Operation failed", detail, &["Close"], 0, |_| {});
}

pub fn show_info(window: &gtk::ApplicationWindow, message: &str, detail: &str) {
    message_dialog(window, message, detail, &["Close"], 0, |_| {});
}

/// Asks for confirmation; `on_ok` runs only if the user picks `ok_label`.
pub fn confirm(
    window: &gtk::ApplicationWindow,
    message: &str,
    detail: &str,
    ok_label: &str,
    on_ok: impl FnOnce() + 'static,
) {
    message_dialog(window, message, detail, &["Cancel", ok_label], 0, move |answer| {
        if answer == Some(1) {
            on_ok();
        }
    });
}

/// Asks what to do about names that already exist in the destination.
pub fn choose_conflict(
    window: &gtk::ApplicationWindow,
    names: &[String],
    on_choice: impl FnOnce(Conflict) + 'static,
) {
    let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
    let mut detail = shown.join("\n");
    if names.len() > shown.len() {
        detail.push_str(&format!("\n... and {} more", names.len() - shown.len()));
    }
    let message = format!("{} item(s) already exist in the destination", names.len());
    message_dialog(window, &message, &detail, &["Cancel", "Skip", "Keep both", "Overwrite"], 1, move |answer| match answer {
        Some(1) => on_choice(Conflict::Skip),
        Some(2) => on_choice(Conflict::KeepBoth),
        Some(3) => on_choice(Conflict::Overwrite),
        _ => {}
    });
}

/// Small modal dialog with one text entry.
pub fn ask_text(
    window: &gtk::ApplicationWindow,
    title: &str,
    prompt: &str,
    initial: &str,
    on_ok: impl Fn(String) + 'static,
) {
    let dialog = dialog_window(window, title, 380, 0, true);
    dialog.set_resizable(false);
    let vbox = padded_box(10);
    let label = gtk::Label::new(Some(prompt));
    label.set_xalign(0.0);
    label.set_wrap(true);
    let entry = gtk::Entry::builder().text(initial).hexpand(true).activates_default(true).build();
    let ok = gtk::Button::with_label("OK");
    ok.add_css_class("suggested-action");
    let cancel = gtk::Button::with_label("Cancel");
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&cancel);
    buttons.append(&ok);
    vbox.append(&label);
    vbox.append(&entry);
    vbox.append(&buttons);
    dialog.set_child(Some(&vbox));
    dialog.set_default_widget(Some(&ok));

    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| dialog.destroy());
    }
    {
        let dialog = dialog.clone();
        let entry = entry.clone();
        ok.connect_clicked(move |_| {
            let text = entry.text().to_string();
            dialog.destroy();
            on_ok(text);
        });
    }
    close_on_escape(&dialog);

    dialog.present();
    entry.grab_focus();
    entry.select_region(0, -1);
}
