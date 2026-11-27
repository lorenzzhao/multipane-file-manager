# multipane-file-manager

A lightweight, keyboard-driven two-pane file manager written in Rust with GTK4.

Status: early skeleton (phase 1). Two panes, directory navigation, sorting,
hidden-file toggle, configurable keybindings.

## Layout

| Crate | Purpose |
|---|---|
| `crates/core-vfs` | UI-independent `Vfs` trait and local backend |
| `crates/core-config` | TOML config (keybindings, defaults) |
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

Override in `~/.config/multipane-file-manager/config.toml`:

```toml
show_hidden = false

[keybindings]
parent_dir = "<Alt>Up"
```

## License

MIT, see [LICENSE](LICENSE).
