# multipane-file-manager

A lightweight, keyboard-driven two-pane file manager written in Rust with GTK4.

## Features

- Two panes, each with tabs; full keyboard control; configurable keybindings
- Copy, move, rename, new folder, trash (F8) or permanent delete (Shift+F8),
  with background progress, cancel, skip / keep both / overwrite, and optional
  verify-after-copy (SHA-256)
- Quick filter (Ctrl+F) and type-ahead (just type a name)
- Bookmarks, recent folders, mounted devices
- SFTP / SMB / FTP via GVfs (see Requirements)
- Zip, 7z and tar archives: Enter browses them (read-only copy), extract; create a zip or add files to an existing zip
- Find files by name pattern, content and size
- Multi-rename with template, counter, find/replace, case
- Compare folders and one-way sync (never deletes)
- SHA-256 checksums, write and verify `SHA256SUMS`
- Quick viewer (F3): text, hex or image
- User-defined actions (shell-free argument lists)

## Layout

| Crate | Purpose |
|---|---|
| `crates/core-vfs` | UI-independent `Vfs` trait and local backend (not yet used by the GUI) |
| `crates/core-config` | TOML config, bookmarks, user-action expansion |
| `crates/core-ops` | Copy, move, delete, trash with progress, cancel, conflict policy, hashing |
| `crates/core-tools` | Find, multi-rename, compare/sync, checksums, archives, preview |
| `crates/app-gtk` | GTK4 front end, binary `mpfm` |

## Build (Debian/Ubuntu)

```bash
sudo apt install build-essential pkg-config libgtk-4-dev
cargo run -p app-gtk
cargo test --workspace
```

Needs GTK 4.12 or newer.

Requirements for servers: `gvfs-backends` and `gvfs-fuse` (Ctrl+K cannot
browse SFTP/SMB/FTP without them). Passwords are asked for by GTK's own
mount dialog; never put one in the address.

## Keys (defaults)

| Key | Action |
|---|---|
| Enter / double click | open folder, browse archive, open file |
| Backspace | parent folder (leaves an archive) |
| Tab | switch pane |
| Ctrl+H | toggle hidden files |
| Ctrl+F | quick filter (Esc closes) |
| F5 / F6 | copy / move selection to the other pane |
| F7 | new folder |
| F8 | move to trash |
| Shift+F8 | delete permanently (asks first) |
| F2 | rename (single selection) |
| Ctrl+M | multi-rename |
| F3 | view file |
| Ctrl+O | open with... |
| Alt+F7 | find files |
| Ctrl+Shift+D | compare folders of both panes, then sync |
| Ctrl+G | SHA-256 of selection, or verify a `.sha256` / `SHA256SUMS` file |
| Ctrl+Shift+P | create zip from selection (into the other pane) |
| Ctrl+Shift+E | extract selected archives (into the other pane) |
| Ctrl+Shift+A | add the selection to the .zip selected in the other pane |
| Ctrl+T / Ctrl+W | new tab / close tab |
| Ctrl+PageDown / Ctrl+PageUp | next / previous tab |
| Ctrl+D / Ctrl+B | bookmark current folder / bookmarks and recent |
| Ctrl+Shift+M | places and devices |
| Ctrl+K | connect to server (sftp://, smb://, ftp://) |
| F9 | user-defined actions |

## Configuration

`~/.config/multipane-file-manager/config.toml` (all keys optional):

```toml
show_hidden = false
verify_after_copy = false

[keybindings]
parent_dir = "<Alt>Up"
# action names: toggle_hidden, parent_dir, switch_pane, copy, move, make_dir,
# delete, delete_permanent, rename, new_tab, close_tab, next_tab, prev_tab,
# filter, view, find, multi_rename, compare, checksum, bookmark_add, bookmarks,
# mounts, connect, open_with, user_actions, pack, extract, add_to_archive

[[actions]]
name = "Edit in gedit"
command = ["gedit", "{files}"]   # {file} {files} {dir} {other}
key = "<Control>e"               # optional
```

Bookmarks and recent folders are stored in `bookmarks.toml` next to it.

## Notes and limits

- Archives opened with Enter are extracted to a cache folder and shown
  read-only; changes are not written back. There is no size limit on
  extraction. Password-protected 7z and rar are not supported; only .zip
  can be modified (via Ctrl+Shift+A, which rewrites through a temporary copy).
- Content search folds case for ASCII only and skips binary files and files
  over 32 MiB.
- Sync copies newer and missing files; it never deletes.
- Self-test: `MPFM_SELFTEST=1 cargo run -p app-gtk` drives the real panes
  through a scripted scenario in a temporary folder and exits 0 if all
  checks pass.

## License

MIT, see [LICENSE](LICENSE).
