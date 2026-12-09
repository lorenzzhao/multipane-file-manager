//! Application logic that does not depend on a GUI toolkit, shared by the front ends
//! (GTK on the desktop, others later). Nothing here may use gtk, gio or glib.

pub mod caption;
pub mod history;
pub mod listing;
pub mod tabs;
pub mod tasks;
pub mod commands;
pub mod dialogs;
pub mod layout;
pub mod transfer;
pub mod clipboard;
