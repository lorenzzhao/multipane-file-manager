//! Dialogs and background execution for file operations.
//!
//! Operations run on a worker thread; the GTK main thread polls a channel
//! to update the progress window, so the UI never blocks.

use core_ops::{Conflict, OpError, Progress, Summary};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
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

enum Msg {
    Progress(Progress),
    Done(Result<Summary, OpError>),
}

/// Starts `kind` on a worker thread and shows a progress window with Cancel.
/// For `Delete` and `Trash`, `dest` is ignored.
pub fn run(window: &gtk::ApplicationWindow, kind: OpKind, sources: Vec<PathBuf>, dest: PathBuf, conflict: Conflict) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Msg>();

    {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let mut last_sent = Instant::now() - Duration::from_secs(1);
            let mut report = |p: &Progress| {
                // Throttle: at most ~20 updates per second.
                if last_sent.elapsed() >= Duration::from_millis(50) {
                    last_sent = Instant::now();
                    let _ = tx.send(Msg::Progress(p.clone()));
                }
            };
            let result = match kind {
                OpKind::Copy => core_ops::copy(&sources, &dest, conflict, &cancel, &mut report),
                OpKind::Move => core_ops::move_items(&sources, &dest, conflict, &cancel, &mut report),
                OpKind::Delete => core_ops::delete(&sources, &cancel, &mut report),
                OpKind::Trash => core_ops::trash_items(&sources, &cancel, &mut report),
            };
            let _ = tx.send(Msg::Done(result));
        });
    }

    let dialog = gtk::Window::builder()
        .transient_for(window)
        .modal(true)
        .title(kind.title())
        .default_width(440)
        .resizable(false)
        .build();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
    vbox.set_margin_top(14);
    vbox.set_margin_bottom(14);
    vbox.set_margin_start(14);
    vbox.set_margin_end(14);
    let label = gtk::Label::new(Some(kind.title()));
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

    let parent = window.clone();
    glib::timeout_add_local(Duration::from_millis(50), move || loop {
        match rx.try_recv() {
            Ok(Msg::Progress(p)) => {
                let fraction = if p.bytes_total > 0 && matches!(kind, OpKind::Copy | OpKind::Move) {
                    p.bytes_done as f64 / p.bytes_total as f64
                } else if p.items_total > 0 {
                    p.items_done as f64 / p.items_total as f64
                } else {
                    0.0
                };
                bar.set_fraction(fraction.clamp(0.0, 1.0));
                bar.set_text(Some(&format!("{} / {} items", p.items_done, p.items_total)));
                label.set_text(&p.current.to_string_lossy());
            }
            Ok(Msg::Done(result)) => {
                dialog.destroy();
                match result {
                    Ok(_) | Err(OpError::Cancelled) => {}
                    Err(e) => show_error(&parent, &e.to_string()),
                }
                return glib::ControlFlow::Break;
            }
            Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                dialog.destroy();
                show_error(&parent, "The operation stopped unexpectedly.");
                return glib::ControlFlow::Break;
            }
        }
    });
}

pub fn show_error(window: &gtk::ApplicationWindow, detail: &str) {
    let dialog = gtk::AlertDialog::builder().message("Operation failed").detail(detail).build();
    dialog.show(Some(window));
}

/// Asks for confirmation; `on_ok` runs only if the user picks `ok_label`.
pub fn confirm(
    window: &gtk::ApplicationWindow,
    message: &str,
    detail: &str,
    ok_label: &str,
    on_ok: impl FnOnce() + 'static,
) {
    let dialog = gtk::AlertDialog::builder().message(message).detail(detail).build();
    dialog.set_buttons(&["Cancel", ok_label]);
    dialog.set_cancel_button(0);
    dialog.set_default_button(0);
    dialog.choose(Some(window), gio::Cancellable::NONE, move |answer| {
        if let Ok(1) = answer {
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
    let dialog = gtk::AlertDialog::builder()
        .message(format!("{} item(s) already exist in the destination", names.len()))
        .detail(detail)
        .build();
    dialog.set_buttons(&["Cancel", "Skip", "Keep both", "Overwrite"]);
    dialog.set_cancel_button(0);
    dialog.set_default_button(1);
    dialog.choose(Some(window), gio::Cancellable::NONE, move |answer| match answer {
        Ok(1) => on_choice(Conflict::Skip),
        Ok(2) => on_choice(Conflict::KeepBoth),
        Ok(3) => on_choice(Conflict::Overwrite),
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
    let dialog = gtk::Window::builder()
        .transient_for(window)
        .modal(true)
        .title(title)
        .default_width(380)
        .resizable(false)
        .build();
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
    vbox.set_margin_top(14);
    vbox.set_margin_bottom(14);
    vbox.set_margin_start(14);
    vbox.set_margin_end(14);
    let label = gtk::Label::new(Some(prompt));
    label.set_xalign(0.0);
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
    // Escape cancels.
    let keys = gtk::EventControllerKey::new();
    {
        let dialog = dialog.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                dialog.destroy();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    dialog.add_controller(keys);

    dialog.present();
    entry.grab_focus();
    entry.select_region(0, -1);
}
