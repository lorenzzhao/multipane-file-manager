//! The Settings window: the yes/no settings of `settings.toml`, changed and saved immediately.
//! Keybindings and custom actions are edited in that file by hand.

use crate::ops_ui;
use crate::pane::ActionCtx;
use gtk::prelude::*;

/// One row per setting: (key in the file, title, explanation).
pub const SETTINGS: [(&str, &str, &str); 7] = [
    ("show_hidden", "Show hidden files", "Files and folders whose name starts with a dot. Ctrl+H toggles this too."),
    ("restore_session", "Restore the session at start", "Reopen the pairs, tabs and folders of the previous run."),
    ("verify_after_copy", "Verify copies", "Read every copied file again and compare it with the original (slower, safer)."),
    ("auto_hide_progress", "Hide progress windows automatically", "Copy, move and delete tasks run without a window; the task queue (button on the sash) still lists them."),
    ("tab_full_path", "Show the full path in tab captions", "Off: a tab shows only the name of its folder. Long paths are shortened in the middle."),
    ("compact_rows", "Compact file lists", "Less space around each row, so more files fit on the screen."),
    ("auto_clear_finished", "Clear finished tasks automatically", "A task that finished successfully leaves the task queue at once. Failed and cancelled tasks stay listed."),
];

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
