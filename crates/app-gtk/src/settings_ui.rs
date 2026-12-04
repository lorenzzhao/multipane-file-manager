//! The Settings window: the yes/no settings of `settings.toml`, changed and saved immediately.
//! Keybindings and custom actions are edited in that file by hand.

use crate::ops_ui;
use crate::pane::{ActionCtx, AppState};
use core_config::{CaptionEllipsis, MAX_CAPTION_LINES};
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// One row per setting: (key in the file, title, explanation).
pub const SETTINGS: [(&str, &str, &str); 7] = [
    ("show_hidden", "Show hidden files", "Files and folders whose name starts with a dot. Ctrl+H toggles this too."),
    ("restore_session", "Restore the session at start", "Reopen the pairs, tabs and folders of the previous run."),
    ("verify_after_copy", "Verify copies", "Read every copied file again and compare it with the original (slower, safer)."),
    ("auto_hide_progress", "Hide progress windows automatically", "Copy, move and delete tasks run without a window; the task queue (button on the sash) still lists them."),
    ("tab_full_path", "Show the full path in tab captions", "Off: a tab shows only the name of its folder. On: the whole path, cut as chosen below. The folder button in the menu bar switches this."),
    ("compact_rows", "Compact file lists", "Less space around each row, so more files fit on the screen."),
    ("auto_clear_finished", "Clear finished tasks automatically", "A task that finished successfully leaves the task queue at once. Failed and cancelled tasks stay listed."),
];

/// The three ways a tab caption can show its folder (the choices of the menu on the folder button).
pub const CAPTION_CHOICES: [&str; 3] = ["Folder name only", "Full path, \u{2026} in the middle", "Full path, \u{2026} at the beginning"];

/// Which of `CAPTION_CHOICES` the settings amount to.
pub fn caption_choice(state: &AppState) -> usize {
    match (state.tab_full_path.get(), state.tab_caption_ellipsis.get()) {
        (false, _) => 0,
        (true, CaptionEllipsis::Middle) => 1,
        (true, CaptionEllipsis::Start) => 2,
    }
}

/// Sets the settings that make up choice `choice` of `CAPTION_CHOICES`.
pub fn apply_caption_choice(state: &AppState, choice: usize) -> Result<(), String> {
    match choice {
        0 => state.set_setting("tab_full_path", false),
        1 | 2 => {
            let ellipsis = if choice == 1 { CaptionEllipsis::Middle } else { CaptionEllipsis::Start };
            let saved = state.set_tab_caption_ellipsis(ellipsis);
            state.set_setting("tab_full_path", true).and(saved)
        }
        _ => Ok(()),
    }
}

/// A spin button for the number of caption lines, saved on every change.
fn lines_spin(state: &Rc<AppState>, report: impl Fn(String) + 'static) -> gtk::SpinButton {
    let spin = gtk::SpinButton::with_range(1.0, f64::from(MAX_CAPTION_LINES), 1.0);
    spin.set_value(f64::from(state.tab_caption_lines.get()));
    let state = state.clone();
    spin.connect_value_changed(move |spin| {
        if let Err(message) = state.set_tab_caption_lines(spin.value() as u32) {
            report(message);
        }
    });
    spin
}

/// The menu of the folder button: how tab captions show the folder, and how many lines they may take.
pub fn caption_popover(state: &Rc<AppState>, parent: &impl IsA<gtk::Widget>) -> gtk::Popover {
    let popover = gtk::Popover::new();
    popover.set_parent(parent);
    let menu = gtk::Box::new(gtk::Orientation::Vertical, 2);
    menu.set_margin_top(6);
    menu.set_margin_bottom(6);
    menu.set_margin_start(6);
    menu.set_margin_end(6);
    let title = gtk::Label::new(Some("Tab captions"));
    title.set_xalign(0.0);
    title.add_css_class("heading");
    menu.append(&title);
    // Setting the buttons from the settings must not apply the settings again.
    let syncing = Rc::new(Cell::new(false));
    let mut radios: Vec<gtk::CheckButton> = Vec::new();
    for (index, text) in CAPTION_CHOICES.iter().enumerate() {
        let radio = gtk::CheckButton::with_label(text);
        if let Some(first) = radios.first() {
            radio.set_group(Some(first));
        }
        let (state, syncing, popover) = (state.clone(), syncing.clone(), popover.clone());
        radio.connect_toggled(move |radio| {
            if radio.is_active() && !syncing.get() {
                if let Err(message) = apply_caption_choice(&state, index) {
                    eprintln!("mpfm: {message}");
                }
                popover.popdown();
            }
        });
        menu.append(&radio);
        radios.push(radio);
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_top(4);
    let label = gtk::Label::new(Some("Lines per caption"));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    row.append(&label);
    let spin = lines_spin(state, |message| eprintln!("mpfm: {message}"));
    row.append(&spin);
    menu.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    menu.append(&row);
    popover.set_child(Some(&menu));
    let state = state.clone();
    popover.connect_show(move |_| {
        syncing.set(true);
        radios[caption_choice(&state)].set_active(true);
        spin.set_value(f64::from(state.tab_caption_lines.get()));
        syncing.set(false);
    });
    popover
}

/// Opens the Settings window (one at a time).
pub fn show(ctx: &ActionCtx) {
    for window in gtk::Window::list_toplevels() {
        if let Ok(window) = window.downcast::<gtk::Window>() {
            if window.title().is_some_and(|t| t == "Settings") {
                window.present();
                return;
            }
        }
    }
    let win = ops_ui::dialog_window(&ctx.window, "Settings", 520, 0, false);
    let vbox = ops_ui::padded_box(12);
    for (key, title, explanation) in SETTINGS {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        let name = gtk::Label::new(Some(title));
        name.set_xalign(0.0);
        let detail = gtk::Label::new(Some(explanation));
        detail.set_xalign(0.0);
        detail.set_wrap(true);
        detail.add_css_class("dim-label");
        detail.add_css_class("caption");
        text.append(&name);
        text.append(&detail);
        let switch = gtk::Switch::new();
        switch.set_valign(gtk::Align::Center);
        switch.set_active(ctx.state.setting(key));
        let (state, window, layout) = (ctx.state.clone(), ctx.window.clone(), ctx.layout.clone());
        switch.connect_state_set(move |_, on| {
            if let Err(message) = state.set_setting(key, on) {
                ops_ui::show_error(&window, &message);
            }
            if key == "show_hidden" {
                layout.panes().iter().for_each(|p| p.refilter());
            }
            gtk::glib::Propagation::Proceed
        });
        row.append(&text);
        row.append(&switch);
        vbox.append(&row);
    }
    // Tab captions: where a long path is cut, and how many lines a caption may take.
    let cut = gtk::DropDown::from_strings(&["In the middle", "At the beginning"]);
    cut.set_selected(if ctx.state.tab_caption_ellipsis.get() == CaptionEllipsis::Start { 1 } else { 0 });
    {
        let (state, window) = (ctx.state.clone(), ctx.window.clone());
        cut.connect_selected_notify(move |cut| {
            let ellipsis = if cut.selected() == 1 { CaptionEllipsis::Start } else { CaptionEllipsis::Middle };
            if let Err(message) = state.set_tab_caption_ellipsis(ellipsis) {
                ops_ui::show_error(&window, &message);
            }
        });
    }
    let window = ctx.window.clone();
    let lines = lines_spin(&ctx.state, move |message| ops_ui::show_error(&window, &message));
    for (title, explanation, widget) in [
        ("Cut a long path", "Where the three dots go in a tab caption that shows the full path.", cut.upcast::<gtk::Widget>()),
        ("Lines per tab caption", "A caption longer than the tab wraps onto this many lines before it is cut.", lines.upcast()),
    ] {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        let name = gtk::Label::new(Some(title));
        name.set_xalign(0.0);
        let detail = gtk::Label::new(Some(explanation));
        detail.set_xalign(0.0);
        detail.set_wrap(true);
        detail.add_css_class("dim-label");
        detail.add_css_class("caption");
        text.append(&name);
        text.append(&detail);
        widget.set_valign(gtk::Align::Center);
        row.append(&text);
        row.append(&widget);
        vbox.append(&row);
    }
    vbox.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let path = core_config::Config::default_path();
    let shown = path.as_ref().map_or_else(|| "(no config folder)".to_owned(), |p| p.to_string_lossy().into_owned());
    let file = gtk::Label::new(Some(&format!("Saved in {shown}\nKeybindings and custom actions are edited there by hand.")));
    file.set_xalign(0.0);
    file.set_wrap(true);
    file.set_selectable(true);
    file.add_css_class("dim-label");
    vbox.append(&file);
    let open = gtk::Button::with_label("Open settings folder");
    open.set_halign(gtk::Align::Start);
    open.connect_clicked(move |_| {
        if let Some(folder) = path.as_ref().and_then(|p| p.parent()) {
            let _ = std::fs::create_dir_all(folder);
            let uri = gtk::gio::File::for_path(folder).uri();
            let _ = gtk::gio::AppInfo::launch_default_for_uri(uri.as_str(), gtk::gio::AppLaunchContext::NONE);
        }
    });
    vbox.append(&open);
    win.set_child(Some(&vbox));
    ops_ui::close_on_escape(&win);
    win.present();
}
