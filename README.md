# multipane-file-manager

A lightweight, keyboard-driven two-pane file manager written in Rust with GTK4.

Status: early. Two panes, directory navigation, sorting, hidden-file toggle,
copy/move/delete/rename/mkdir with progress and conflict handling,
configurable keybindings. Delete goes to the trash.

## Layout

| Crate | Purpose |
|---|---|
| `crates/core-vfs` | UI-independent `Vfs` trait and local backend |
| `crates/core-config` | TOML config (keybindings, defaults) |
| `crates/core-ops` | Copy, move, delete with progress, cancel, conflict policy |
| `crates/app-gtk` | GTK4 front end, binary `mpfm` |

## Build (Debian/Ubuntu)

```bash
sudo apt install build-essential pkg-config libgtk-4-dev
cargo run -p app-gtk
cargo test --workspace
```

## Keys (defaults)

| Key | Action |
|---|---|
| Enter / double click | open directory |
| Backspace | parent directory |
| Tab | switch pane |
| Ctrl+H | toggle hidden files |
| F5 / F6 | copy / move selection to the other pane |
| F7 | new folder |
| F8 | move to trash |
| Shift+F8 | delete permanently (asks first) |
| F2 | rename (single selection) |

Override in `~/.config/multipane-file-manager/config.toml`:

```toml
show_hidden = false

[keybindings]
parent_dir = "<Alt>Up"
copy = "<Control>c"   # action names: toggle_hidden, parent_dir, switch_pane,
                      # copy, move, make_dir, delete, delete_permanent, rename
```

## License

MIT, see [LICENSE](LICENSE).
