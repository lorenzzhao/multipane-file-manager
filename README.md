# multipane-file-manager

A lightweight, keyboard-driven multi-pane file manager written in Rust with GTK4.
Panes come in left/right pairs; pairs are stacked vertically (up to 8).

## Features

- Pairs of panes (left/right), stacked vertically with draggable dividers; each pane has tabs
- Layout, tabs and folders are restored on the next start
- Menu bar (File, View, Go, Tools, Help) showing every action with its shortcut,
  and a Keyboard shortcuts window (F1)
- Full keyboard control; configurable keybindings
- The pane with the focus has a thick accent frame and a filled path bar;
  tabs are separate bordered shapes
- Editable address bar per pane (Ctrl+L): type a folder (absolute, relative,
  `~`, `..`) or an sftp:// / smb:// / ftp:// address, Enter opens, Esc cancels;
  Tab completes folder names like a shell
- Drag the sash between two panes to the left or right edge to hide that pane completely;
  drag it back or double click it to show both again
- Double click on a sash: left/right back to 50:50; between rows, the two
  neighbouring panes get equal height and the other rows stay as they are
- Copy, move, rename, new folder, trash (Delete) or permanent delete (Shift+Delete),
  with background progress, cancel, skip / keep both / overwrite, and optional
  verify-after-copy (SHA-256)
- Quick filter (Ctrl+F) and type-ahead (just type a name); a ".." row at the top of every folder goes one level up
- Photos: per tab, thumbnails in the list and a resizable preview area under it (view icon in the top bar; right click for the options); both are saved with the session
- A click anywhere in a pane (also on its empty area) focuses it
- Status line under every pane (items, selection size, free space); empty folders explain themselves; compact or comfortable rows (Settings); tab captions show the folder name or, with the folder icon in the menu bar or the setting `tab_full_path`, the whole path, cut in the middle or at the beginning (`tab_caption_ellipsis = "middle" | "start"`) and wrapped onto up to 6 lines (`tab_caption_lines`); right click on the folder icon or the Settings window changes all of this; tabs can be dragged to reorder or to another pane, their menu (right click) moves or duplicates them to the other pane, and they close with a button on hover
- Drag and drop between panes and from or to other programs: a plain drop moves on the same drive and copies across drives, Shift moves, Alt copies, Ctrl on release opens a Copy/Move menu; drops go into the folder under the pointer
- Click a column header to sort by name, size or modified (click again to reverse; an arrow shows the order; folders stay first). Two kinds of bookmarks: folder favorites (star menu in the tab row; Ctrl+click opens in a new tab) and pane pair bookmarks (star on the sash: one folder per pane, opened in the current tabs, in new tabs, as a new pair above/below or in a new program instance; Ctrl/Shift+click on an entry); File > Bookmarks manager (Ctrl+B) adds, modifies, deletes and reorders them
- Named sessions: File > Session (submenu) and File > Session manager save, load, rename and delete layouts; "Copy parent path" in the file menu and the right-click menu; eye icon at the right of the menu bar toggles hidden files; recent folders, mounted devices
- File and folder icons; right-click menu on files; Ctrl+C / Ctrl+X / Ctrl+V with the desktop clipboard (works with other file managers)
- SFTP / SMB / FTP via GVfs (see Requirements)
- Zip, 7z and tar archives: Enter browses them (read-only copy), extract; create a zip or add files to an existing zip
- Search tab: names, contents or both; match case, whole word, regular expression; size range
- Compare folders and one-way sync (never deletes)
- SHA-256 checksums, write and verify `SHA256SUMS`
- Quick viewer (F3): text, hex or image
- User-defined actions (shell-free argument lists)

## Layout

| Crate | Purpose |
|---|---|
| `crates/core-vfs` | UI-independent `Vfs` trait and local backend (not yet used by the GUI) |
| `crates/core-config` | TOML settings, bookmarks, user-action expansion |
| `crates/core-ops` | Copy, move, delete, trash with progress, cancel, conflict policy, hashing |
| `crates/core-tools` | Find, compare/sync, checksums, archives, preview |
| `crates/core-app` | Toolkit-independent application logic: tabs, history, task queue, commands, dialog texts, layout rules (shared by any front end) |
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
| Tab / Shift+Tab | next / previous tab of the current pane (wraps around); in the address bar they complete folders instead, Esc leaves the bar |
| Ctrl+Tab / Ctrl+Shift+Tab | next / previous pane (left, right, next pair's left, right, ... wraps around) |
| Ctrl+N | new pair below the current one (same two folders) |
| Ctrl+Shift+W | close the current pair (the last one stays) |
| F1 | keyboard shortcuts (all actions with their keys) |
| Ctrl+Q | quit |
| Ctrl+L | edit the address bar of the current pane (Tab completes: one match is completed, several first extend to the common prefix, then Tab / Shift+Tab step through them; typing starts over) |
| Double click on a sash | left/right: back to 50:50; between rows: the two neighbouring panes get equal height |
| Ctrl+C / Ctrl+X / Ctrl+V | copy / cut / paste files (desktop clipboard) |
| Ctrl+H | toggle hidden files |
| Ctrl+F | quick filter (Esc closes) |
| Ctrl+E | thumbnails of photos in the current tab |
| Ctrl+P | preview area for the selected photo in the current tab (drag its sash to resize) |
| F5 / F6 | copy / move selection to the other pane of the same pair |
| F7 | new folder |
| Delete | move to trash |
| Shift+Delete | delete permanently (asks first) |
| F2 | rename (single selection) |
| F3 | view file |
| F4 | edit the selected file in the text editor |
| Ctrl+O | open with... |
| Ctrl+S | search (opens a search tab) |
| Ctrl+Shift+D | compare the two folders of the current pair, then sync |
| Ctrl+G | SHA-256 of selection, or verify a `.sha256` / `SHA256SUMS` file |
| Ctrl+Shift+P | create zip from selection (into the other pane) |
| Ctrl+Shift+E | extract selected archives (into the other pane) |
| Ctrl+Shift+A | add the selection to the .zip selected in the other pane |
| Ctrl+T / Ctrl+W | new tab / close tab |
| Ctrl+Shift+T | reopen the last closed tab of the pane |
| Ctrl+PageDown / Ctrl+PageUp | next / previous tab |
| Ctrl+D / Ctrl+B | bookmark current folder / bookmarks manager |
| Ctrl+Shift+M | places and devices |
| Ctrl+K | connect to server (sftp://, smb://, ftp://) |
| F9 | user-defined actions |

## Settings

Three files in `~/.config/multipane-file-manager/`: `settings.toml` (settings, keybindings, custom actions),
`bookmarks.toml` (folder and pane pair bookmarks, recent folders), `session.toml` (the open pairs and tabs of the last run) and `sessions.toml` (sessions saved by name).

The yes/no settings can be changed in the **Settings** window (File menu, Ctrl+,), which saves them into
`settings.toml` and keeps everything else in that file (comments, keybindings, actions) as it is. The file
is optional and all keys are optional:

```toml
show_hidden = true           # also toggled with Ctrl+H (and saved)
verify_after_copy = false    # read copied files again and compare
restore_session = true       # reopen pairs, tabs and folders at start
auto_hide_progress = false   # run copy/move/delete without a progress window
auto_clear_finished = false  # successful tasks leave the task queue at once

[keybindings]
parent_dir = "<Alt>Up"
# action names: toggle_hidden, parent_dir, switch_pane, copy, move, make_dir,
# prev_pane, new_pair, close_pair, delete, delete_permanent, rename, new_tab, close_tab, next_tab, prev_tab,
# filter, view, find, compare, checksum, bookmark_add, bookmarks,
# mounts, connect, open_with, user_actions, pack, extract, add_to_archive,
# focus_address, settings, quit, shortcuts

[[actions]]
name = "Edit in gedit"
command = ["gedit", "{files}"]   # {file} {files} {dir} {other}
key = "<Control>e"               # optional
```

Versions before 0.1.1 read `config.toml`: it is still read when there is no `settings.toml` (and never changed).

## Task queue

Copy, move, delete, trash and zip/extract tasks of a pair of panes run one after another. Each running task
has a progress window with **Hide** and a "Hide progress windows automatically" check box (the same as the
setting); the app stays usable meanwhile. The list button on the sash of a pair opens that pair's queue:
all tasks with progress, Cancel and Show. A pair with unfinished tasks cannot be closed.

## Notes and limits

- Archives opened with Enter are extracted to a cache folder and shown
  read-only; changes are not written back. There is no size limit on
  extraction. RAR archives are not supported, and password-protected 7z archives are not either; only .zip
  can be modified (via Ctrl+Shift+A, which rewrites through a temporary copy).
- Content search folds case for ASCII only and skips binary files and files
  over 32 MiB.
- Sync copies newer and missing files; it never deletes.
- Address completion offers folders only; hidden folders appear when hidden
  files are shown or the typed name starts with a dot. After stepping to a
  match, type a character to continue into it.
- While a text field has the focus (address bar, filter, dialogs), plain keys
  such as Backspace and Tab edit text; only Ctrl/Alt shortcuts and F-keys
  still act.
- Pack, extract, copy and move always target the other pane of the active
  pair. Folders that no longer exist are replaced by your home folder when
  restoring.
- The self-test and screenshot modes run as separate, non-unique instances and
  never open windows in a running copy of the app.
- Screenshots: `MPFM_SCREENSHOT=/some/folder cargo run -p app-gtk` renders the
  main window (two and three rows of pairs) and the find,
  bookmarks and viewer dialogs to PNG files using a demo folder, without
  needing the window to be visible. Window decorations are not included.
- Copies keep modification times and permissions, so a copy compares as
  identical and a sync converges. Compare reports unreadable folders as errors
  instead of treating them as empty.
- A browsed archive is a read-only view: copying into it, moving, deleting,
  renaming and creating folders there are refused (they would only change a
  temporary copy).
- If a job deletes or moves a folder that another pane or tab shows, those
  panes jump to the nearest folder that still exists.
- Self-test: `MPFM_SELFTEST=1 cargo run -p app-gtk` drives the real panes
  through a scripted scenario in a temporary folder and exits 0 if all
  checks pass.

## Testing

```bash
cargo test --workspace            # unit tests plus the stress suites in crates/*/tests/
MPFM_SELFTEST=1 cargo run -p app-gtk          # scripted scenario on the real GTK widgets
MPFM_STRESS=2500:42 cargo run -p app-gtk      # randomized "monkey" run: 2500 steps, seed 42
MPFM_SCREENSHOT=/some/folder cargo run -p app-gtk   # render the window and dialogs to PNG
scripts/headless.sh [command ...]             # the self-test (or any command) without touching the desktop
scripts/check_traceability.sh                   # every requirement has a row, every named test exists
```

- `scripts/headless.sh` runs GTK on a private Broadway display with a private
  D-Bus session and private config, data (Trash), runtime (GVfs) and cache
  folders. No window opens on the real screen and nothing of the user's is
  touched. Use it for every GUI test (self-test, stress run, screenshots).

- The stress suites cover very deep folder trees on a small worker stack, odd
  file names (newlines, non-UTF-8, 255 bytes), permissions, symlink loops,
  hostile zip/tar/7z entries, cancelling at every step of a copy or move, and
  copy/compare/sync consistency.
- The monkey run fires random valid actions at the real window and checks
  invariants after every step (pane counts, address bar vs folder, session
  validity) and, at the end, that no file descriptors or threads leaked. The
  seed is printed so a failure can be repeated. It exits non-zero on any
  violation. `MPFM_STRESS_DESCRIBE=1` and `MPFM_STRESS_TRACE=1` print extra
  diagnostics when GTK complains.
- All test modes run in an isolated config/cache and never talk to a running
  copy of the app.

## Packaging

Release files: a Linux `tar.gz` and `.deb` (they use the GTK of the system), a Windows `zip` (bundles GTK and its
libraries) and a debug-signed Android `apk` (install it on your own devices only). How they are built: `packaging/README.md`. Every package carries `LICENSE` and a generated
`THIRD_PARTY_NOTICES.md` for the exact dependencies of that build.

## License

MIT, see [LICENSE](LICENSE). THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND (see the license): this program
copies, moves, renames and deletes files, so keep backups of data that matters.

Developed with AI assistance (Claude Code); the maintainer is responsible for the code. The program also contains third-party components under their own licenses; see
`THIRD_PARTY_NOTICES.md` in the packages (generated by `packaging/gen_notices.py`).
