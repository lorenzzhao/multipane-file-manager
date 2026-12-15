//! Dialogs for the tools: viewer, find, compare/sync,
//! checksums, archives and user-defined actions.

use crate::ops_ui::{self, Job};
use crate::pane::{open_with_default, ActionCtx, AppState, Tab};
use core_config::{expand_command, UserAction};
use core_ops::{OpError, Progress, Summary};
use core_tools::{archive, checksum, compare, preview, rename};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use std::sync::{Arc, Mutex};

use core_app::dialogs::file_name_of;

// ---------------------------------------------------------------- viewer

/// F3: text, hex or image view of the first selected file.
/// F4: opens the selected file in the text editor.
pub fn edit_file(ctx: &ActionCtx) {
    let Some(path) = ctx.src().selected_paths().into_iter().find(|p| p.is_file()) else { return };
    crate::pane::open_in_text_editor(&ctx.window, &path);
}

pub fn view_file(ctx: &ActionCtx) {
    let Some(path) = ctx.src().selected_paths().into_iter().find(|p| p.is_file()) else { return };
    let title = file_name_of(&path);
    let win = ops_ui::dialog_window(&ctx.window, &title, 820, 620, false);

    let content: gtk::Widget = if preview::is_image(&path) {
        let picture = gtk::Picture::for_filename(&path);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.upcast()
    } else {
        match preview::read_preview(&path, 1 << 20) {
            Ok(data) => {
                let text = match data.preview {
                    preview::Preview::Text(t) => t,
                    preview::Preview::Hex(h) => h,
                };
                if data.truncated {
                    win.set_title(Some(&format!("{title} (truncated)")));
                }
                let view = gtk::TextView::builder().editable(false).cursor_visible(false).monospace(true).build();
                view.buffer().set_text(&text);
                view.upcast()
            }
            Err(e) => {
                ops_ui::show_error(&ctx.window, &format!("{}: {e}", path.display()));
                return;
            }
        }
    };
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&content).build()));

    let weak = win.downgrade();
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if matches!(key, gdk::Key::Escape | gdk::Key::q | gdk::Key::F3) {
            if let Some(win) = weak.upgrade() {
                win.destroy();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(keys);
    win.present();
}

/// Ctrl+O: choose the program to open the selected file with.
pub fn open_with(ctx: &ActionCtx) {
    if let Some(path) = ctx.src().selected_paths().into_iter().find(|p| p.is_file()) {
        open_with_default(&ctx.window, &path, true);
    }
}

// ------------------------------------------------------------------ find

// --------------------------------------------------------------- compare

use core_app::dialogs::kind_text;

/// Ctrl+Shift+D: compare the folders of the active pair, then optionally sync.
pub fn compare_panes(ctx: &ActionCtx) {
    let (left_pane, right_pane) = ctx.pair();
    let left = left_pane.current().cwd.borrow().clone();
    let right = right_pane.current().cwd.borrow().clone();
    let window = ctx.window.clone();

    let detail = format!("Left:  {}\nRight: {}", left.display(), right.display());
    ops_ui::message_dialog(&ctx.window, "Compare folders", &detail, &["Cancel", "Size and date", "Content (slow)"], 1, move |answer| {
        let by_content = match answer {
            Some(1) => false,
            Some(2) => true,
            _ => return,
        };
        let found: Arc<Mutex<Vec<compare::Diff>>> = Arc::default();
        let job: Job = {
            let (l, r, found) = (left.clone(), right.clone(), found.clone());
            Box::new(move |cancel, _| {
                let diffs = compare::compare_dirs(&l, &r, by_content, cancel)?;
                *found.lock().unwrap() = diffs;
                Ok(Summary::default())
            })
        };
        let win = window.clone();
        ops_ui::run_job(&window, "Comparing folders", job, move |result| match result {
            Ok(_) => {
                let diffs = std::mem::take(&mut *found.lock().unwrap());
                show_diffs(&win, left, right, diffs);
            }
            other => ops_ui::report_failure(&win, &other),
        });
    });
}

fn show_diffs(window: &gtk::ApplicationWindow, left: PathBuf, right: PathBuf, diffs: Vec<compare::Diff>) {
    if diffs.is_empty() {
        ops_ui::show_info(window, "The folders are identical", "");
        return;
    }
    let win = ops_ui::dialog_window(window, "Compare result", 780, 560, false);
    let vbox = ops_ui::padded_box(8);
    let header = gtk::Label::new(Some(&format!("{} differences\nLeft:  {}\nRight: {}", diffs.len(), left.display(), right.display())));
    header.set_xalign(0.0);
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::None);
    for d in &diffs {
        let suffix = if d.is_dir { "/" } else { "" };
        let label = gtk::Label::new(Some(&format!("{:<12} {}{}", kind_text(d.kind), d.rel.display(), suffix)));
        label.set_xalign(0.0);
        label.add_css_class("monospace");
        list.append(&label);
    }
    let scrolled = gtk::ScrolledWindow::builder().child(&list).vexpand(true).build();

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let diffs = Rc::new(diffs);
    for (direction, text) in [
        (compare::Direction::LeftToRight, "Sync left -> right"),
        (compare::Direction::RightToLeft, "Sync right -> left"),
    ] {
        let plan = compare::plan_sync(&left, &right, &diffs, direction);
        let button = gtk::Button::with_label(&format!("{text} ({})", plan.len()));
        button.set_sensitive(!plan.is_empty());
        let (window, win_weak) = (window.clone(), win.downgrade());
        button.connect_clicked(move |_| {
            let (window, win_weak, plan) = (window.clone(), win_weak.clone(), plan.clone());
            let detail = format!(
                "Copies {} item(s). Older files are overwritten. Nothing is deleted.",
                plan.len()
            );
            let parent = window.clone();
            ops_ui::confirm(&parent, "Synchronize?", &detail, "Sync", move || {
                let job: Job = Box::new(move |cancel, report| compare::execute_sync(&plan, cancel, report));
                let done_window = window.clone();
                ops_ui::run_job(&window, "Synchronizing", job, move |result| {
                    ops_ui::report_failure(&done_window, &result);
                    if let Some(win) = win_weak.upgrade() {
                        win.destroy();
                    }
                });
            });
        });
        buttons.append(&button);
    }
    let close = gtk::Button::with_label("Close");
    {
        let weak = win.downgrade();
        close.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.destroy();
            }
        });
    }
    buttons.append(&close);
    for w in [header.upcast_ref::<gtk::Widget>(), scrolled.upcast_ref(), buttons.upcast_ref()] {
        vbox.append(w);
    }
    win.set_child(Some(&vbox));
    ops_ui::close_on_escape(&win);
    win.present();
}

// -------------------------------------------------------------- checksum

/// A read-only text window with Copy and optional extra buttons.
fn text_window(window: &gtk::ApplicationWindow, title: &str, text: &str) -> (gtk::Window, gtk::Box) {
    let win = ops_ui::dialog_window(window, title, 780, 460, false);
    let vbox = ops_ui::padded_box(8);
    let view = gtk::TextView::builder().editable(false).monospace(true).build();
    view.buffer().set_text(text);
    let scrolled = gtk::ScrolledWindow::builder().child(&view).vexpand(true).build();
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let copy = gtk::Button::with_label("Copy");
    {
        let (text, window) = (text.to_owned(), window.clone());
        copy.connect_clicked(move |_| window.clipboard().set_text(&text));
    }
    buttons.append(&copy);
    vbox.append(&scrolled);
    vbox.append(&buttons);
    win.set_child(Some(&vbox));
    ops_ui::close_on_escape(&win);
    win.present();
    (win, buttons)
}

type HashRows = Vec<(PathBuf, Result<String, String>)>;

/// Ctrl+G: SHA-256 of the selected files, or verification of a `.sha256` file.
pub fn checksums(ctx: &ActionCtx) {
    let tab = ctx.src();
    let selected = tab.selected_paths();
    if let [one] = selected.as_slice() {
        if checksum::looks_like_sums_file(one) && one.is_file() {
            return verify_sums(ctx, one.clone());
        }
    }
    let files: Vec<PathBuf> = selected.into_iter().filter(|p| p.is_file()).collect();
    if files.is_empty() {
        return;
    }
    let cwd = tab.cwd.borrow().clone();
    let rows: Arc<Mutex<HashRows>> = Arc::default();
    let job: Job = {
        let rows = rows.clone();
        Box::new(move |cancel, report| {
            let total = files.len() as u64;
            let mut done = 0;
            let out = checksum::checksum_files(&files, cancel, &mut |p| {
                report(&Progress { items_total: total, items_done: done, current: p.to_path_buf(), ..Progress::default() });
                done += 1;
            })?;
            *rows.lock().unwrap() = out;
            Ok(Summary::default())
        })
    };
    let window = ctx.window.clone();
    ops_ui::run_job(&ctx.window, "Computing SHA-256", job, move |result| {
        if result.is_err() {
            return ops_ui::report_failure(&window, &result);
        }
        let rows = std::mem::take(&mut *rows.lock().unwrap());
        let mut text = String::new();
        let mut good: Vec<(String, String)> = Vec::new();
        for (path, outcome) in &rows {
            let shown = path.strip_prefix(&cwd).unwrap_or(path).to_string_lossy().into_owned();
            match outcome {
                Ok(hash) => {
                    text.push_str(&format!("{hash}  {shown}\n"));
                    good.push((hash.clone(), shown));
                }
                Err(e) => text.push_str(&format!("# ERROR {shown}: {e}\n")),
            }
        }
        let (win, buttons) = text_window(&window, "SHA-256", &text);
        let save = gtk::Button::with_label("Save as SHA256SUMS");
        save.set_sensitive(!good.is_empty());
        let (window, win_weak) = (window.clone(), win.downgrade());
        save.connect_clicked(move |button| {
            let target = cwd.join("SHA256SUMS");
            let written = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .and_then(|mut f| std::io::Write::write_all(&mut f, checksum::format_sums(&good).as_bytes()));
            match written {
                Ok(()) => {
                    button.set_sensitive(false);
                    if let Some(win) = win_weak.upgrade() {
                        win.set_title(Some("SHA-256 (saved as SHA256SUMS)"));
                    }
                }
                Err(e) => ops_ui::show_error(&window, &format!("{}: {e}", target.display())),
            }
        });
        buttons.prepend(&save);
    });
}

fn verify_sums(ctx: &ActionCtx, sums: PathBuf) {
    let results: Arc<Mutex<Vec<checksum::VerifyResult>>> = Arc::default();
    let job: Job = {
        let (results, sums) = (results.clone(), sums.clone());
        Box::new(move |cancel, _| {
            *results.lock().unwrap() = checksum::verify_sums_file(&sums, cancel)?;
            Ok(Summary::default())
        })
    };
    let window = ctx.window.clone();
    ops_ui::run_job(&ctx.window, "Verifying checksums", job, move |result| {
        if result.is_err() {
            return ops_ui::report_failure(&window, &result);
        }
        let results = std::mem::take(&mut *results.lock().unwrap());
        let base = sums.parent().unwrap_or_else(|| Path::new(""));
        let (mut ok, mut bad) = (0, 0);
        let mut text = String::new();
        for r in &results {
            let shown = r.path.strip_prefix(base).unwrap_or(&r.path).display().to_string();
            let status = match &r.status {
                checksum::VerifyStatus::Ok => {
                    ok += 1;
                    "OK".to_owned()
                }
                checksum::VerifyStatus::Mismatch => {
                    bad += 1;
                    "FAILED".to_owned()
                }
                checksum::VerifyStatus::Missing => {
                    bad += 1;
                    "MISSING".to_owned()
                }
                checksum::VerifyStatus::Unreadable(e) => {
                    bad += 1;
                    format!("ERROR ({e})")
                }
            };
            text.push_str(&format!("{status:<10} {shown}\n"));
        }
        let summary = format!("{ok} OK, {bad} problem(s) in {} entries\n\n", results.len());
        text_window(&window, "Checksum verification", &(summary + &text));
    });
}

// -------------------------------------------------------------- archives

/// "name.tar.gz" -> "name"
use core_app::dialogs::{archive_stem, unique_dir_name};

/// Ctrl+Shift+P: zip the selection into the other pane's folder.
pub fn pack(ctx: &ActionCtx) {
    let src = ctx.src();
    let sources = src.selected_paths();
    let Some(first) = sources.first() else { return };
    let dest_dir = ctx.dst().cwd.borrow().clone();
    let default_name = if sources.len() == 1 {
        format!("{}.zip", file_name_of(first))
    } else {
        format!("{}.zip", file_name_of(&src.cwd.borrow()))
    };
    let window = ctx.window.clone();
    let queue = ctx.queue();
    ops_ui::ask_text(&ctx.window, "Create zip archive", "Archive name:", &default_name, move |name| {
        let name = if name.to_lowercase().ends_with(".zip") { name } else { format!("{name}.zip") };
        if !rename::is_valid_file_name(&name) {
            return ops_ui::show_error(&window, "That is not a valid file name.");
        }
        let out = dest_dir.join(&name);
        let sources = sources.clone();
        let job: Job = Box::new(move |cancel, report| archive::create_zip(&sources, &out, cancel, report));
        let done_window = window.clone();
        ops_ui::run_queued(&window, &queue, &format!("Creating {name}"), job, move |result| ops_ui::report_failure(&done_window, &result));
    });
}

/// Ctrl+Shift+A: add the selection to the .zip selected in the other pane.
pub fn add_to_archive(ctx: &ActionCtx) {
    let sources = ctx.src().selected_paths();
    if sources.is_empty() {
        return;
    }
    let targets: Vec<PathBuf> =
        ctx.dst().selected_paths().into_iter().filter(|p| p.is_file() && archive::is_archive(p)).collect();
    let [target] = targets.as_slice() else {
        return ops_ui::show_info(
            &ctx.window,
            "Select one archive in the other pane",
            "The items selected in this pane are added to the .zip archive selected in the other pane.",
        );
    };
    let is_zip = target
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| e == "zip" || e == "jar");
    if !is_zip {
        return ops_ui::show_info(
            &ctx.window,
            "Only .zip archives can be modified",
            "Tar and 7z archives can be browsed and extracted, but not changed.",
        );
    }
    let target = target.clone();
    let detail = format!("{} item(s) will be added to {}.", sources.len(), file_name_of(&target));
    let window = ctx.window.clone();
    let queue = ctx.queue();
    ops_ui::confirm(&ctx.window, "Add to archive?", &detail, "Add", move || {
        let job_target = target.clone();
        let job: Job = Box::new(move |cancel, report| archive::add_to_zip(&job_target, &sources, cancel, report));
        let done_window = window.clone();
        ops_ui::run_queued(&window, &queue, "Adding to archive", job, move |result| ops_ui::report_failure(&done_window, &result));
    });
}

/// Ctrl+Shift+E: extract selected archives into new folders in the other pane.
pub fn extract(ctx: &ActionCtx, same_pane: bool) {
    let archives: Vec<PathBuf> = ctx.src().selected_paths().into_iter().filter(|p| archive::is_archive(p)).collect();
    if archives.is_empty() {
        return;
    }
    let dest_dir = if same_pane { ctx.src().cwd.borrow().clone() } else { ctx.dst().cwd.borrow().clone() };
    let job: Job = Box::new(move |cancel, report| {
        let mut total = Summary::default();
        for archive_path in &archives {
            let target = unique_dir_name(&dest_dir, &archive_stem(&file_name_of(archive_path)));
            std::fs::create_dir(&target).map_err(|source| OpError::Io { path: target.clone(), source })?;
            let s = archive::extract(archive_path, &target, cancel, report)?;
            total.processed += s.processed;
            total.skipped += s.skipped;
            total.bytes += s.bytes;
        }
        Ok(total)
    });
    let window = ctx.window.clone();
    ops_ui::run_queued(&ctx.window, &ctx.queue(), "Extracting archives", job, move |result| ops_ui::report_failure(&window, &result));
}

/// Enter on an archive: extract it to a temporary folder and browse that.
/// The view is a read-only copy; changes are not written back.
pub fn browse_archive(window: &gtk::ApplicationWindow, state: &Rc<AppState>, tab: Rc<Tab>, archive_path: PathBuf) {
    let dir = match state.new_archive_dir(&archive_path) {
        Ok(dir) => dir,
        Err(e) => return ops_ui::show_error(window, &e.to_string()),
    };
    let back = tab.cwd.borrow().clone();
    let job: Job = {
        let dir = dir.clone();
        Box::new(move |cancel, report| archive::extract(&archive_path, &dir, cancel, report))
    };
    let win = window.clone();
    ops_ui::run_job(window, "Opening archive", job, move |result| match result {
        Ok(_) => tab.enter_archive(dir, back),
        other => ops_ui::report_failure(&win, &other),
    });
}

// ---------------------------------------------------------- user actions

/// F9: pick a user-defined action.
pub fn user_actions_menu(ctx: &ActionCtx) {
    let actions = ctx.state.config.actions.clone();
    if actions.is_empty() {
        let example = "[[actions]]\nname = \"Edit in gedit\"\ncommand = [\"gedit\", \"{files}\"]\nkey = \"<Control>e\"";
        let detail = format!(
            "Add actions to the config file. Placeholders: {{file}}, {{files}}, {{dir}}, {{other}}.\nExample:\n\n{example}"
        );
        return ops_ui::show_info(&ctx.window, "No custom actions defined", &detail);
    }
    let win = ops_ui::dialog_window(&ctx.window, "Actions", 360, 360, true);
    let list = gtk::ListBox::new();
    for action in &actions {
        let text = match &action.key {
            Some(key) => format!("{}    ({key})", action.name),
            None => action.name.clone(),
        };
        let label = gtk::Label::new(Some(&text));
        label.set_xalign(0.0);
        label.set_margin_top(6);
        label.set_margin_bottom(6);
        label.set_margin_start(8);
        list.append(&label);
    }
    win.set_child(Some(&gtk::ScrolledWindow::builder().child(&list).build()));
    ops_ui::close_on_escape(&win);
    let (ctx, weak) = (ctx.clone(), win.downgrade());
    list.connect_row_activated(move |_, row| {
        if let Some(win) = weak.upgrade() {
            win.destroy();
        }
        if let Some(action) = actions.get(row.index() as usize) {
            run_user_action(&ctx, action);
        }
    });
    win.present();
    list.grab_focus();
}

/// Runs a user action on the selection. The command is an argument list,
/// not a shell line, so file names cannot inject shell syntax.
pub fn run_user_action(ctx: &ActionCtx, action: &UserAction) {
    let src = ctx.src();
    let files = src.selected_paths();
    let dir = src.cwd.borrow().clone();
    let other = ctx.dst().cwd.borrow().clone();
    let Some(args) = expand_command(&action.command, &files, &dir, &other) else {
        return ops_ui::show_error(
            &ctx.window,
            &format!("\"{}\" needs a selected file, or has no command.", action.name),
        );
    };
    match std::process::Command::new(&args[0]).args(&args[1..]).current_dir(&dir).spawn() {
        Ok(mut child) => {
            // Reap the process so it does not stay a zombie.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(e) => ops_ui::show_error(&ctx.window, &format!("{}: {e}", action.name)),
    }
}
