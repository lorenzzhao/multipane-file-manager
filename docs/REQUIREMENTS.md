# Requirements of multipane-file-manager (mpfm)

Structure: **Part 1** holds the requirements common to all platforms. **Part 2** (Linux) and
**Part 3** (Android) extend or restrict them for one platform. The shared logic lives in the core crates
(`core-config`, `core-ops`, `core-tools`, `core-app`); each platform has its own front end
(`app-gtk` for Linux, `android/` with the `android-bridge` crate for Android).

Wording: **shall** = required, **should** = wanted. Status: ✔ implemented and checked, ◇ implemented but not yet exercised on a device (its core logic is unit-tested), ◐ partly, ○ planned, – not applicable.
Linux: checked with `cargo test --workspace` (196 tests) and the 190-check headless self-test on 2026-12-15. Android: checked on the x86_64 emulator and with the bridge tests (branch `feature/android`); nothing has run on a real phone yet.

## Part 1 – Common requirements (all platforms)

### 1.1 Panes and navigation
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-1 | The app shall show two folder panes at the same time. File operations work from one pane into the other. | ✔ | ✔ |
| CR-2 | Exactly one pane has the focus; it shall be visibly marked. A tap/click anywhere in a pane focuses it. | ✔ | ✔ |
| CR-3 | A pane shall open a folder, go to its parent, and show a ".." row to go one level up. | ✔ | ✔ |
| CR-4 | Each pane shall keep a navigation history (back/forward, at most 200 entries). | ✔ | ✔ |
| CR-5 | Each pane shall support several tabs, reopening the last closed tab (at most 20 kept), and shall never close the last tab. | ✔ | ✔ |
| CR-6 | The layout, tabs and folders shall be restored on the next start; folders that no longer exist fall back to the home folder. | ✔ | ✔ |
| CR-7 | Named sessions (saved layouts) shall be savable, loadable, renamable and deletable. | ✔ | ◇ |
| CR-8 | A pane shall react to changes on disk (also made by running tasks) and shall move to the nearest existing folder when its folder disappears. | ✔ | ✔ |
| CR-9 | Up to 8 **pane pairs** can be open; each pair has two panes with their own tabs, and exactly one pair is shown at a time (Linux: stacked, Android: switched by swiping). A pair can be added and closed from the global menu; the last pair cannot be closed. Pairs are saved and restored with the session. | ✔ | ✔ |

### 1.2 Listing
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-10 | The list shall show folders first, then files, sorted by name (case-insensitive), size or modified time, ascending or descending. The order is the one of `core-app::listing`. | ✔ | ◇ |
| CR-11 | Hidden files shall be switchable (the default of `core-config` is to show them). | ✔ | ◇ |
| CR-12 | A quick filter shall narrow the current listing; typing a name jumps to it. While a filter is active its tab is prefixed "filter: " and green (a search tab: "search: " and blue). | ✔ | ◇ |
| CR-13 | A status line shall show item count, selection size and free space. | ✔ | ✔ |
| CR-14 | Empty or unreadable folders shall explain themselves. | ✔ | ✔ |
| CR-15 | Photos: optional thumbnails and a preview area. | ✔ | ◇ |

### 1.3 File operations
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-20 | Copy, move, delete, rename and new folder shall be available. Copy and move go to the other pane's folder. | ✔ | ✔ |
| CR-21 | Long operations shall run in the background with progress and cancel; the app stays usable. | ✔ | ✔ |
| CR-22 | Tasks of one pane pair shall run one after another in a task queue showing waiting, running, done, failed and cancelled tasks. | ✔ | ✔ |
| CR-23 | Name conflicts shall be resolved by skip, keep both (`name (1).ext`) or overwrite, chosen by the user. | ✔ | ✔ |
| CR-24 | Copies shall keep modification times and permissions where the file system allows. | ✔ | ✔ |
| CR-25 | An optional verify-after-copy (SHA-256) shall be available. | ✔ | ◇ |
| CR-26 | Copying or moving a folder into itself shall be refused. | ✔ | ✔ |
| CR-27 | Permanent deletion shall always ask first and say that it cannot be undone. | ✔ | ✔ |
| CR-28 | No operation shall lose data silently: a failed or cancelled move leaves the source in place. | ✔ | ✔ |
| CR-29 | Items that cannot be moved to a trash are deleted only after an explicit confirmation. | ✔ | ✔ |
| CR-30 | Invalid names (empty, containing `/`, `.` or `..`) shall be refused when renaming or creating. | ✔ | ✔ |

### 1.4 Tools
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-40 | **Search** opens a new tab (Linux: Ctrl+S; Android: tab menu → Search…) for the folder of the current tab. Its caption is "search: <folder>" and it is highlighted blue. The tab has a text field and these controls: toggles for **match case**, **whole word** and **regular expression** (shown on the field, on/off visible); a **scope** selector (names, contents, both); an optional **size range** and hidden files. The search runs while typing (after a short pause), finds files in subfolders, and lists the hits with their path below the folder; at most 5000 hits. Plain text means "contains" (in names `*` and `?` are wildcards). Names and folders are compared by name, contents only for text files up to 32 MiB. An invalid regular expression turns the field red with the reason and shows no hits. The hits behave like rows of a folder (open, copy, move, delete, rename, share); moving to a folder (breadcrumb, "..", an opened folder) turns the tab into a normal tab. The matcher for regular expressions is in `core-tools` (linear run time, no back-references or look-around). | ✔ | ✔ |
| CR-42 | Compare two folders and one-way sync that never deletes. | ✔ | ◇ |
| CR-43 | SHA-256 checksums: write and verify `SHA256SUMS`. | ✔ | ✔ |
| CR-44 | Browse zip, 7z and tar archives read-only; extract; create a zip; add to a zip. RAR and password-protected 7z are not supported. | ✔ | ✔ |
| CR-45 | Quick viewer for text, hex and images. | ✔ | ✔ |
| CR-46 | **Bookmarks:** folder favorites and pane-pair bookmarks, with a manager (add, modify, delete, reorder); recent folders. A bookmark button next to the navigation buttons opens the bookmark menu: *Bookmark current folder*, *Remove bookmark* (greyed out unless the current folder is bookmarked), the bookmark manager, and the bookmarked folders for quick access. Recent folders are listed in the pane menu, not in the manager. | ✔ star menu | ✔ except pair bookmarks |

### 1.5 Settings and data
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-50 | Settings, bookmarks, session and saved sessions shall be stored as TOML files via `core-config`; all keys are optional and unknown content is kept when saving. | ✔ | ✔ |
| CR-51 | Settings shall include show-hidden, verify-after-copy, restore-session, auto-hide-progress and auto-clear-finished. | ✔ | ◇ |
| CR-52 | The base folders (home, config, cache) shall be injectable so that a platform need not use environment variables (`core_config::set_base_dirs`). | – | ✔ |

### 1.6 Architecture and quality
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-60 | Logic that does not depend on a GUI toolkit shall live in the core crates; a front end shall only contain widgets, gestures and platform access. | ✔ | ✔ |
| CR-61 | The core crates shall build for the desktop and for Android (`aarch64-linux-android`, `x86_64-linux-android`) with `--no-default-features`. | ✔ | ✔ |
| CR-62 | Behaviour that both platforms share (sort order, task states, conflict policy, history/tab limits, dialog wording) shall come from the same core code, not be re-implemented per platform. | ✔ | ✔ |
| CR-63 | All core logic shall have unit tests; destructive operations shall have stress tests (deep trees, odd names, cancel at every step, hostile archives). | ✔ | ✔ (host tests) |
| CR-64 | Tests shall never touch real user data or network storage; they use temporary folders and private fixtures only. | ✔ | ✔ |
| CR-65 | The UI language is English. | ✔ | ✔ |
| CR-66 | The program shall be free software under the MIT licence; third-party licence notices shall ship with every distributed artifact. | ✔ | ✔ |
| CR-67 | No passwords or secrets shall be stored in settings, logs or addresses. | ✔ | ✔ |
| CR-68 | **Menu structure:** every command appears in exactly one menu, grouped by what it acts on: *global* (whole app: find, compare, servers, bookmark manager, sessions, settings, add/close pair), *pane* (preview area, task queue, recent folders, reopen closed tab, tab caption style), *tab* (the folder shown: select all/none, new folder, sort, hidden files, thumbnails, filter) and a *context menu* for the selected entries (copy, move, delete, rename, view, share, archives, checksums). Commands that have an obvious control elsewhere (new tab, switching tabs, editing the address, select-all button) need no menu entry. | ◐ menu bar by function | ✔ |

## Part 2 – Linux extension (`app-gtk`)

| ID | Requirement | Status |
|---|---|---|
| LX-1 | The front end is GTK 4 (4.12 or newer) with the binary `mpfm`; it runs on Debian/Ubuntu, packaged as `.deb`. | ✔ |
| LX-2 | Panes come in left/right pairs; up to 8 pairs are stacked vertically with draggable sashes. A double click on a sash resets it to 50:50 (between rows: equal height of the two neighbours). | ✔ |
| LX-3 | The app shall be fully usable by keyboard, with the default keys of the README, configurable in `settings.toml`; plain keys edit text while a text field has the focus. | ✔ |
| LX-4 | A menu bar shall show every action with its shortcut; F1 lists all shortcuts. | ✔ |
| LX-5 | An editable address bar per pane (Ctrl+L) takes absolute and relative paths, `~`, `..` and server addresses, with shell-like Tab completion. | ✔ |
| LX-6 | Drag and drop between panes and from/to other programs: plain drop moves on the same drive and copies across drives; Shift moves, Alt copies, Ctrl on release asks. | ✔ |
| LX-7 | The clipboard (Ctrl+C/X/V) shall work with other file managers. | ✔ |
| LX-8 | Deleting moves to the system trash; Shift+Delete deletes permanently after asking. | ✔ |
| LX-9 | SFTP, SMB and FTP shall be reachable through GVfs (`gvfs-backends`, `gvfs-fuse`), also MTP devices; passwords are asked by the system mount dialog. | ✔ |
| LX-10 | Places and mounted devices shall be listed; recent folders and favorites in a star menu. | ✔ |
| LX-11 | "Open with…", open in the default application, and user-defined actions (shell-free argument lists with `{file}`, `{files}`, `{dir}`, `{other}`) shall be available. | ✔ |
| LX-12 | The system icon theme, dark mode, input methods and accessibility of GTK shall be used. | ✔ |
| LX-13 | Settings live in `~/.config/multipane-file-manager/` (`settings.toml`, `bookmarks.toml`, `session.toml`, `sessions.toml`). | ✔ |
| LX-14 | A headless self-test (`scripts/headless.sh`, Broadway, private D-Bus and folders) shall exercise the real widgets without opening a window on the user's desktop; it shall pass before every commit and release. | ✔ |
| LX-15 | Windows support (OLE drag and drop out of archive views) is optional and kept in `app-gtk`. | ◐ |
| LX-16 | Releases and `.deb` packages are built from `main` only, with `--remap-path-prefix` so no home path ends up in the binary. | ✔ |

## Part 3 – Android extension (`android/`, `android-bridge`)

| ID | Requirement | Status |
|---|---|---|
| AN-1 | The front end is Kotlin with Jetpack Compose; it calls the Rust core through the JNI crate `android-bridge` (text-based interface, no generated bindings). Minimum Android 8.0 (API 26); ABIs arm64-v8a and x86_64. | ✔ |
| AN-2 | **Storage access:** the app shall browse shared storage with plain paths via the all-files permission (`MANAGE_EXTERNAL_STORAGE`). Without it, the app shall explain why and open the system settings page; it re-checks when it returns. | ✔ |
| AN-3 | The app shall not need the network or any other permission. | ✔ |
| AN-4 | **Layout:** two panes per pair. In landscape they sit side by side, in portrait one above the other. Rotation shall keep all pane state (folders, selection). | ✔ |
| AN-5 | **Focus ratio:** on phones (shortest screen side under 600 dp) the focused pane shall automatically get the bigger part of the space (68 %), the other the rest; changing the focus animates the change. Larger screens keep 50 : 50. | ✔ |
| AN-6 | The focused pane shall be marked (accent frame and filled path bar). | ✔ |
| AN-7 | **Touch operation:** a tap opens a folder; a long-press starts the selection; while a selection exists, a tap toggles items. Copy, Move and Delete work on the selection. | ✔ |
| AN-8 | The source of an operation is the pane that holds the selection (the focused one if both do); the target is the other pane's folder, so the target can be navigated without losing the selection. | ✔ |
| AN-9 | The system back gesture shall go to the parent folder of the focused pane before it leaves the app. | ✔ |
| AN-10 | Operations shall run in the core task queue with a progress bar and shall survive rotation. Long jobs should keep running while the app is in the background (foreground service). | ◇ (foreground service built and started; not observed on a phone) |
| AN-11 | There is no trash on Android: Delete is permanent and always asks first. (`core-ops` is built without the `trash` feature.) | ✔ |
| AN-12 | GVfs, SFTP/FTP mounts, MTP, drag and drop to other apps and a file clipboard are not part of the first version. **SMB (Samba)** is built in through SMBJ: `smb://host[/share/path]` in the address line, or "Connect to server…", opens the login dialog for an unknown server; the server's shares then appear as folders. Servers are kept in a manageable list (Servers…, with the password encrypted by the Android Keystore), so a saved server opens without asking. Browse, open, copy, move, delete, rename and new folder work (videos and music are not downloaded first: the player reads them from the server while it plays), but not the shared tools (find, checksums, archives) on network folders. | ◇ |
| AN-13 | Opening a file shall hand it to the matching app through the system (`ACTION_VIEW` via a content URI). Sharing files should use the system share sheet. | ✔ open (system chooser appeared); ◇ share |
| AN-14 | Add rename, new folder, sort order, hidden files and filter with touch-friendly controls; a conflict prompt (skip / keep both / overwrite) shall replace the fixed keep-both policy. | ✔ rename, new folder, conflict prompt; ◇ sort, hidden files, filter |
| AN-15 | Settings, bookmarks and sessions shall live in the app's private storage (via `set_base_dirs`) and use the same TOML formats as Linux. | ✔ session in the app-private folder; ◇ settings, bookmarks, saved sessions |
| AN-16 | Archives (browse, extract, create zip), find, checksums and compare/sync shall be offered through the shared `core-tools`, with touch-friendly dialogs. | ✔ zip, archive browse, checksum; ◇ extract, find, compare/sync (core tested) |
| AN-17 | The UI shall follow the system theme (light/dark), support TalkBack (content descriptions) and respect the system font size. | ◐ follows the system light/dark theme; content descriptions set; TalkBack not tried |
| AN-18 | Touch targets shall be at least 48 dp and one-handed use on a phone shall be possible (main actions in reach). | ◐ rows and buttons are at least 48 dp; one-handed use not judged |
| AN-19 | **Testing:** Rust logic via `cargo test` on the host; the app on the headless emulator (`-no-window`) driven by `adb`/`uiautomator`; a final check on a real phone over USB. Tests use only the app's own test folders under shared storage and remove them afterwards. | ◐ bridge tests on the host (10), emulator driven by adb/uiautomator; phone check outstanding |
| AN-20 | **Packaging:** a debug-signed APK for own devices; a signed release APK needs the owner's keystore (kept outside the repository). The APK shall carry the licence and third-party notices. The Android code lives on `feature/android` and reaches `main` only when the owner decides. | ◐ debug APK with licence and third-party notices (About dialog verified); release keystore outstanding |
| AN-21 | **Sash:** the divider between the two panes can be dragged (double tap resets it); the chosen share applies to whichever pane has the focus, so the focus still alternates which pane is bigger. | ✔ |
| AN-22 | **Preview area:** when switched on (pane menu) it takes the place of the smaller, unfocused pane and shows the image last tapped in the focused pane. | ✔ |
| AN-23 | **Menus:** four menus without duplicates and without entries that have an obvious control elsewhere (new tab, tab switching, address editing). *Global* (top row ⋮): find, compare, connect to / manage servers, bookmarks manager, sessions, settings. *Pane* (tabs line ⋮): preview area, task queue, recent folders, reopen closed tab, reset split, tab caption style and lines (as on Linux). *Tab* (path bar ⋮): select all/none, new folder, sort, hidden files, thumbnails, filter. *Context menu* (long press on an entry, or on the selection): copy, move, delete, rename, view, share, zip/extract, checksums. | ✔ |
| AN-24 | **Task queue:** copy/move/delete on network folders run as queued background jobs (one at a time, foreground service); the progress popup has Hide and Cancel, and every job is listed with the core tasks in the task queue (pane menu, or a tap on the progress strip). | ✔ |
| AN-25 | **Bookmark button** in the command row: a tap opens the bookmark menu: bookmark current folder, remove bookmark (greyed out when not bookmarked), bookmark manager, and the bookmarks. | ✔ |
| AN-26 | Opening an `.apk` hands it to the system installer (needs the "Install unknown apps" permission, which the app asks for); photos honour their EXIF rotation. | ✔ |
| AN-27 | **Storage level:** the address line starts with a 💾 crumb one level above the volumes. The first volume crumb (e.g. "SD card") opens that volume's root; going up from a volume root, or tapping 💾, shows the list of file systems (volumes and saved servers) in the tab. | ✔ |
| AN-28 | **Pane pairs (CR-9):** a swipe left/right switches the pair; a small marker at the left/right screen edge shows that another pair lies on that side. The global menu has *Add pane pair on the left / right* (a copy of the current folders) and *Close this pane pair*. The session stores all pairs (`L0`/`R0`, `L1`/`R1` … lines in the bridge). Tabs are drawn as rounded tabs; the selected one shares its colour with the address line. | ✔ |

## Open points
- Whether Android needs SMB/SFTP in a later version (Rust library) and whether `core-vfs` becomes the storage abstraction for it.
- Whether to use the Storage Access Framework instead of the all-files permission if the app is ever published on Google Play (that store restricts the all-files permission).
- Which tab, history and session features make sense on a phone screen (CR-4 to CR-7) or should stay desktop-only.
