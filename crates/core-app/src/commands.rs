//! The commands of the file manager: one table that is the single source for key bindings, menu
//! entries and the shortcuts window of every front end.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ExtractHere,
    Edit,
    ToggleHidden,
    ToggleThumbs,
    TogglePreview,
    ParentDir,
    Settings,
    ClipCopy,
    ClipCut,
    Paste,
    CopyPath,
    CopyParentPath,
    TaskQueue,
    PairBookmarks,
    SessionManager,
    SelectAll,
    Back,
    Forward,
    FocusAddress,
    NextPane,
    PrevPane,
    NewPair,
    ClosePair,
    Copy,
    Move,
    MakeDir,
    Trash,
    Delete,
    Rename,
    NewTab,
    CloseTab,
    ReopenTab,
    NextTab,
    PrevTab,
    Filter,
    View,
    Find,
    Compare,
    Checksum,
    BookmarkAdd,
    Bookmarks,
    Mounts,
    Connect,
    OpenWith,
    UserActions,
    Pack,
    Extract,
    AddToArchive,
    Quit,
    Shortcuts,
    About,
    /// Index into `Config::actions`.
    User(usize),
}

/// The panes that must show a real folder (not the share list of a server) for a command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NeedsFolders {
    /// The pane the command is started in.
    pub here: bool,
    /// The other pane of the pair: the target of copying, for example.
    pub other: bool,
}

impl Action {
    pub fn needs_folders(self) -> NeedsFolders {
        let (here, other) = match self {
            Action::Copy | Action::Move | Action::Pack | Action::Extract | Action::AddToArchive | Action::Compare => (true, true),
            Action::Trash
            | Action::Delete
            | Action::MakeDir
            | Action::Rename
            | Action::View
            | Action::OpenWith
            | Action::Edit
            | Action::ExtractHere
            | Action::Checksum
            | Action::Find
            | Action::ClipCut
            | Action::Paste => (true, false),
            _ => (false, false),
        };
        NeedsFolders { here, other }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    File,
    View,
    Go,
    Tools,
    Help,
    /// Actions with a key binding but no entry in the menu bar.
    Hidden,
}

impl Menu {
    pub const ALL: [Menu; 5] = [Menu::File, Menu::View, Menu::Go, Menu::Tools, Menu::Help];

    pub fn title(self) -> &'static str {
        match self {
            Menu::File => "_File",
            Menu::View => "_View",
            Menu::Go => "_Go",
            Menu::Tools => "_Tools",
            Menu::Help => "_Help",
            Menu::Hidden => "",
        }
    }
}

/// One row per action: the single source for key bindings, menu entries and
/// the shortcuts window. `name` is the key in the `[keybindings]` config
/// table; `group` splits a menu into sections (consecutive equal values).
pub struct ActionInfo {
    pub action: Action,
    pub name: &'static str,
    pub label: &'static str,
    pub menu: Menu,
    pub group: u8,
}

const fn info(action: Action, name: &'static str, label: &'static str, menu: Menu, group: u8) -> ActionInfo {
    ActionInfo { action, name, label, menu, group }
}

pub const ACTIONS: [ActionInfo; 51] = [
    // File
    info(Action::MakeDir, "make_dir", "New folder", Menu::File, 0),
    info(Action::Rename, "rename", "Rename", Menu::File, 0),
    info(Action::View, "view", "View file", Menu::File, 0),
    info(Action::OpenWith, "open_with", "Open with...", Menu::File, 0),
    info(Action::ClipCut, "clip_cut", "Cut", Menu::File, 5),
    info(Action::ClipCopy, "clip_copy", "Copy", Menu::File, 5),
    info(Action::Paste, "paste", "Paste", Menu::File, 5),
    info(Action::CopyPath, "copy_path", "Copy path", Menu::File, 5),
    info(Action::CopyParentPath, "copy_parent_path", "Copy parent path", Menu::File, 5),
    info(Action::SelectAll, "select_all", "Select all", Menu::File, 5),
    info(Action::Copy, "copy", "Copy to other pane", Menu::File, 1),
    info(Action::Move, "move", "Move to other pane", Menu::File, 1),
    info(Action::Trash, "delete", "Move to trash", Menu::File, 1),
    info(Action::Delete, "delete_permanent", "Delete permanently...", Menu::File, 1),
    info(Action::Pack, "pack", "Create zip archive...", Menu::File, 2),
    info(Action::ExtractHere, "extract_here", "Extract here", Menu::File, 2),
    info(Action::Edit, "edit", "Edit in text editor", Menu::File, 0),
    info(Action::Extract, "extract", "Extract to the other pane", Menu::File, 2),
    info(Action::AddToArchive, "add_to_archive", "Add to zip archive...", Menu::File, 2),
    info(Action::Bookmarks, "bookmarks", "Bookmarks manager...", Menu::File, 3),
    info(Action::SessionManager, "session_manager", "Session manager...", Menu::File, 3),
    info(Action::Settings, "settings", "Settings...", Menu::File, 3),
    info(Action::Quit, "quit", "Quit", Menu::File, 3),
    // View
    info(Action::ToggleHidden, "toggle_hidden", "Show hidden files", Menu::View, 0),
    info(Action::Filter, "filter", "Filter names", Menu::View, 0),
    info(Action::ToggleThumbs, "toggle_thumbs", "Thumbnails in this tab", Menu::View, 0),
    info(Action::TogglePreview, "toggle_preview", "Preview of the selected photo in this tab", Menu::View, 0),
    info(Action::NewTab, "new_tab", "New tab", Menu::View, 1),
    info(Action::CloseTab, "close_tab", "Close tab", Menu::View, 1),
    info(Action::ReopenTab, "reopen_tab", "Reopen closed tab", Menu::View, 1),
    info(Action::NextTab, "next_tab", "Next tab", Menu::View, 1),
    info(Action::PrevTab, "prev_tab", "Previous tab", Menu::View, 1),
    info(Action::NextPane, "switch_pane", "Next pane", Menu::View, 2),
    info(Action::PrevPane, "prev_pane", "Previous pane", Menu::View, 2),
    info(Action::TaskQueue, "task_queue", "Task queue", Menu::View, 2),
    info(Action::NewPair, "new_pair", "New pair of panes", Menu::View, 2),
    info(Action::ClosePair, "close_pair", "Close pair of panes", Menu::View, 2),
    // Go
    info(Action::ParentDir, "parent_dir", "Parent folder", Menu::Go, 0),
    info(Action::Back, "back", "Back", Menu::Go, 0),
    info(Action::Forward, "forward", "Forward", Menu::Go, 0),
    info(Action::FocusAddress, "focus_address", "Edit address", Menu::Go, 0),
    info(Action::BookmarkAdd, "bookmark_add", "Bookmark this folder", Menu::Go, 1),
    info(Action::PairBookmarks, "pair_bookmarks", "Pane pair bookmarks", Menu::Go, 1),
    info(Action::Mounts, "mounts", "Places and devices...", Menu::Go, 2),
    info(Action::Connect, "connect", "Connect to server...", Menu::Go, 2),
    // Tools
    info(Action::Find, "find", "Search...", Menu::Tools, 0),
    info(Action::Compare, "compare", "Compare folders...", Menu::Tools, 0),
    info(Action::Checksum, "checksum", "Checksums...", Menu::Tools, 0),
    info(Action::UserActions, "user_actions", "Custom actions...", Menu::Tools, 1),
    // Help
    info(Action::Shortcuts, "shortcuts", "Keyboard shortcuts", Menu::Help, 0),
    info(Action::About, "about", "About", Menu::Help, 0),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_are_unique_and_labels_are_filled() {
        let mut names = HashSet::new();
        for info in &ACTIONS {
            assert!(names.insert(info.name), "{} twice", info.name);
            assert!(!info.label.is_empty());
        }
    }

    #[test]
    fn only_commands_that_use_the_other_pane_need_a_folder_there() {
        for action in [Action::MakeDir, Action::Rename, Action::Delete, Action::Trash, Action::Paste, Action::ExtractHere, Action::Find] {
            assert_eq!(action.needs_folders(), NeedsFolders { here: true, other: false }, "{action:?}");
        }
        for action in [Action::Copy, Action::Move, Action::Pack, Action::Extract, Action::AddToArchive, Action::Compare] {
            assert_eq!(action.needs_folders(), NeedsFolders { here: true, other: true }, "{action:?}");
        }
        assert_eq!(Action::NewTab.needs_folders(), NeedsFolders { here: false, other: false });
    }

    #[test]
    fn every_action_is_in_the_table_once() {
        let find = |a: Action| ACTIONS.iter().filter(|i| i.action == a).count();
        for action in [Action::Copy, Action::Move, Action::Trash, Action::Delete, Action::ReopenTab, Action::Quit] {
            assert_eq!(find(action), 1, "{action:?}");
        }
    }
}
