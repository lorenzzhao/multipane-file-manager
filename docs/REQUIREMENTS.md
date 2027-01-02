# Requirements of multipane-file-manager (mpfm)

Structure: **Part 1** holds the requirements common to all platforms. **Part 2** (Linux) and
**Part 3** (Android) extend or restrict them for one platform. The shared logic lives in the core crates
(`core-config`, `core-ops`, `core-tools`, `core-app`); each platform has its own front end
(`app-gtk` for Linux, `android/` with the `android-bridge` crate for Android).

Wording: **shall** = required, **should** = wanted. Status: ✔ implemented and checked, ◇ implemented but not yet exercised on a device (its core logic is unit-tested), ◐ partly, ○ planned, – not applicable. `(?)` = reverse-engineered from the code and not yet verified.
Checked on 2026-12-20: `cargo test --workspace` (198 tests) and the headless self-test (192 checks) on Linux; the Android bridge tests (11) and the x86_64 emulator for Android. Nothing has run on a real phone and nothing on real Windows hardware yet.

**Rule (see `personal-ai/development/DEVELOPMENT.md`):** this file is the source of truth. A change to the software starts with a change here; tests are written from the requirements; Part 5 says which test covers which requirement and `scripts/check_traceability.sh` checks that the tests named there exist.

## Environment (part of the requirements)
| Item | Requirement |
|---|---|
| Linux | Ubuntu 24.04 LTS or newer and Debian releases with glibc 2.39+ and GTK 4.12+ (the `.deb` depends on `libgtk-4-1 (>= 4.12.0)` and `libc6 (>= 2.39)`); x86_64. Developed and tested on Ubuntu 26.04. GVfs (`gvfs-backends`, `gvfs-fuse`) for network locations and MTP. |
| Windows | Windows 10 or 11, x86_64 (?). The zip bundles GTK 4 and its libraries from MSYS2 UCRT64; nothing is installed. |
| Android | Android 8.0 (API 26) or newer, compile and target SDK 36; ABIs `arm64-v8a` and `x86_64`. Tested on the emulator image *Medium Phone API 36.1* (x86_64), storage access and copying also on Android 10. |
| Rust | Edition 2021, MSRV 1.85 (`rust-version`), built with the stable toolchain (1.100 on the development machine). |
| Android toolchain | Android Gradle Plugin 8.11.1, Gradle 8.14.3, Kotlin 2.2.0, JVM target 17, Compose BOM 2025.07.00, NDK 30 with `cargo-ndk` 4.x. |
| Key dependencies | `gtk4` 0.9 (feature `v4_12`), `zip` 2, `sevenz-rust` 0.6, `jni` 0.21 (Android); Android: SMBJ 0.14.0, rapid7 `dcerpc` 0.12.0, Bouncy Castle `bcprov` 1.87, Guava 33.8.0-android, Commons IO 2.22.0, Commons Lang 3.22.0 (the last three are needed by `dcerpc`, which asks for old versions with known security holes). All permissive licences; the complete lists are generated into `THIRD_PARTY_NOTICES.md` (`packaging/gen_notices.py`; Android: `packaging/android-notices.sh`). |
| Hardware | No special hardware. Phones and tablets with a touch screen for Android; for the desktop a pointing device and keyboard. |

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
| CR-70 | **Moving and duplicating tabs:** a tab can be moved to another pane by drag and drop or with *Move tab to other pane* in its tab menu. The moved tab keeps its whole state (folder, history, sort order, filter, selection, search results, view options). The menu also has *Duplicate tab to other pane* and *Duplicate tab to this pane* (right after the original); a duplicate has the same folder, sort order and view options, but a new history and no filter; the duplicate of a search tab is a normal tab of its folder. "Other pane" is the other pane of the same pair. The new or moved tab is shown and gets the focus; a hidden pane is shown again. The last tab of a pane cannot be moved away, and a pane with 16 tabs takes no more from the menu. | ✔ | ✔ |

### 1.2 Listing
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-10 | The list shall show folders first, then files, sorted by name (case-insensitive), size or modified time, ascending or descending. The order is the one of `core-app::listing`. | ✔ | ◇ |
| CR-11 | Hidden files shall be switchable (the default of `core-config` is to show them). | ✔ | ◇ |
| CR-12 | A quick filter shall narrow the current listing; typing a name jumps to it. While a filter is active its tab is prefixed "filter: " and green (a search tab: "search: " and blue). | ✔ | ◇ |
| CR-13 | A status line shall show item count, selection size and free space. | ✔ | ✔ |
| CR-14 | Empty or unreadable folders shall explain themselves. | ✔ | ✔ |
| CR-15 | Photos: optional thumbnails and a preview area. | ✔ | ◇ |
| CR-16 | The sort order (column and direction) belongs to the **tab**, not to the folder and not to the app: it stays when the tab opens another folder, is copied by *duplicate/reopen tab*, and is saved with the session. A new tab starts with name ascending. | ✔ | ✔ |

### 1.3 File operations
| ID | Requirement | Linux | Android |
|---|---|---|---|
| CR-20 | Copy, move, delete, rename and new folder shall be available. Copy and move go to the other pane's folder. | ✔ | ✔ |
| CR-21 | Long operations shall run in the background with progress and cancel; the app stays usable. Copying and moving always go through the task queue (CR-22), also between network locations; meanwhile folders can be opened and further tasks added. *Cancel* in the progress window closes it at once, even if the task needs a moment to stop. | ✔ | ✔ |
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
| CR-66 | The program shall be free software under the MIT licence; third-party licence notices shall ship with every distributed artifact. They cover everything inside the artifact: the Rust crates, the Rust standard library and, on Android, every Java/Kotlin library, each with its own copyright line, licence text and NOTICE text where it has one. The generator stops when a component is not covered. | ✔ | ✔ |
| CR-67 | No passwords or secrets shall be stored in settings, logs or addresses. | ✔ | ✔ |
| CR-68 | **Menu structure:** every command appears in exactly one menu, grouped by what it acts on: *global* (whole app: find, compare, servers, bookmark manager, sessions, settings, add/close pair), *pane* (preview area, task queue, recent folders, reopen closed tab, tab caption style), *tab* (the folder shown: select all/none, new folder, sort, hidden files, thumbnails, filter, moving and duplicating the tab) and a *context menu* for the selected entries (copy, move, delete, rename, view, share, archives, checksums). Commands that have an obvious control elsewhere (new tab, switching tabs, editing the address, select-all button) need no menu entry. | ◐ menu bar by function | ✔ |
| CR-69 | **Releases:** a release is built from `main` only and tagged `vX.Y.Z`; Linux, Windows and Android share one version number, set only in `Cargo.toml` (`[workspace.package]`); the Android build reads its `versionName` from there and derives the `versionCode` (major × 1,000,000 + minor × 1,000 + patch). Every new package or APK handed out gets a higher patch number; a number may be skipped on a platform that got no build. Artifacts: Linux `tar.gz` and `.deb`, Windows `zip` (built by the workflow `windows-package`), Android debug APK of the `direct` version (AN-40), and `SHA256SUMS.txt`. Every artifact carries `LICENSE` and the generated `THIRD_PARTY_NOTICES.md`; none contains a build-machine path or personal data; the tests pass before it is built. A licence review of the released commit precedes publishing. | ✔ (Windows and Android artifacts not tried on real devices) | ✔ |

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
| LX-15 | Windows support lives in `app-gtk` behind `cfg(windows)`; see Part 4. | ◐ |
| LX-16 | Releases and `.deb` packages are built from `main` only, with `--remap-path-prefix` so no home path ends up in the binary. | ✔ |
| LX-17 | Opening a folder on a network share (a favorite, a typed `smb://` address or a saved path under the GVfs mount folder) shall mount the share first when it is not mounted, and then show the folder; the user is told while it connects. A mount that fails shows the reason instead of "No such folder". | ✔ |
| LX-18 | Server addresses may contain spaces (in share or folder names, typed or pasted); they are encoded for GVfs and shown readable. | ✔ |
| LX-19 | **Tabs of filtered or search state:** a search tab is blue with the caption "search: <folder>", a tab with an active filter is green with the prefix "filter: "; both colours are opaque and readable in light and dark themes. (Also CR-12, CR-40.) | ✔ |
| LX-20 | **Row focus after navigating:** going one level up (Backspace, "..", a parent in the address bar) shall focus and select the folder just left; Back and Forward shall focus the row that was focused when that folder was last left in this tab (if none is known: the subfolder just left). If the row no longer exists, nothing is selected. A pane without the keyboard focus only selects and shows the row; it does not take the focus. | ✔ |
| LX-21 | **Row focus after deleting:** when items were deleted or moved to the trash, the row right before the (first) deleted one shall be focused and selected; if no item is before it (only ".."), the row that follows. If the user has selected another row or left the folder meanwhile, that is kept. Reloading a listing shall keep the focused row. | ✔ |
| LX-22 | **Sash to the edge** (Linux and Windows; Android: AN-36): the sash between the two panes of a pair can be dragged all the way to the left or right edge. A pane stops at its smallest usable width; when the pointer goes past half of that width, the pane is hidden completely and only the sash with its buttons remains at the edge. Dragging the sash back or a double click on it (50:50) shows both panes again. If the hidden pane had the focus, the other pane of the pair gets it; Ctrl+Tab skips hidden panes; anything else that moves the focus into a hidden pane shows it again. The copy/move buttons of a hidden source pane only show that pane, so nothing unseen is copied or moved. Resizing the window keeps a hidden pane hidden. The sashes between pane pairs keep every pair visible. | ✔ (Windows: built from the same code, not run there) |
| LX-23 | **Dragging tabs** (CR-70; Linux and Windows): a tab can be dragged to any visible pane, also of another pair. Dropped on a tab row it lands at that place, dropped anywhere else in a pane it becomes the last tab. The pane under the pointer is highlighted. Dropped outside a pane nothing happens. Within its own row a drag still only reorders. | ✔ (Windows: built from the same code, not run there) |
| LX-24 | **Share lists** (Linux and Windows): a pane that lists the shares of a server has no folder, so commands that work on its files are refused there with "Open a share first". Commands that only use the current pane (new folder, rename, delete, trash, paste, cut, view, edit, open with, extract here, checksums, search) work normally while the *other* pane lists shares; only commands that use both panes (copy, move, pack, extract, add to archive, compare) are refused then. | ✔ |
| LX-25 | **Moving between network locations** (Linux): GVfs shows every share as part of one file system, where a rename from one share to another copies the whole file inside a single call that blocks the window and cannot be cancelled. Such a move shall copy and then delete the source instead, with progress and cancel; the window stays usable. Within one share the file is still renamed. | ✔ |

## Part 3 – Android extension (`android/`, `android-bridge`)

| ID | Requirement | Status |
|---|---|---|
| AN-1 | The front end is Kotlin with Jetpack Compose; it calls the Rust core through the JNI crate `android-bridge` (text-based interface, no generated bindings). Minimum Android 8.0 (API 26); ABIs arm64-v8a and x86_64. | ✔ |
| AN-2 | **Storage access:** the app shall browse shared storage with plain paths via the all-files permission (`MANAGE_EXTERNAL_STORAGE`). Without it, the app shall explain why, say that files leave the device only when the user copies, shares or opens them elsewhere, and open the system settings page; it re-checks when it returns. Android 8 to 10 do not know this permission: there the app asks for the storage permission in a system dialog (`READ`/`WRITE_EXTERNAL_STORAGE`, limited to these versions, with the legacy storage mode on Android 10); after a final refusal the button opens the app's settings page. | ✔ (emulator, Android 10 and 16); ◇ Android 8 and 9 |
| AN-3 | **Permissions** are limited to what the features need: all-files access (AN-2), `INTERNET` and `ACCESS_NETWORK_STATE` (SMB, AN-12, AN-29), `FOREGROUND_SERVICE` with type data-sync (long jobs and streaming, AN-10, AN-24, AN-30), `REQUEST_INSTALL_PACKAGES` (AN-26, not in the Play version, AN-40), and the storage permissions of Android 8 to 10 (AN-2). The app shall **not** request the notification permission (AN-31). | ✔ |
| AN-4 | **Layout:** two panes per pair. In landscape they sit side by side, in portrait one above the other. Rotation shall keep all pane state (folders, selection). | ✔ |
| AN-5 | **Focus ratio:** on phones (shortest screen side under 600 dp) the focused pane shall automatically get the bigger part of the space (68 %), the other the rest; changing the focus animates the change. Larger screens keep 50 : 50. | ✔ |
| AN-6 | The focused pane shall be marked (accent frame and filled path bar). | ✔ |
| AN-7 | **Touch operation:** a tap opens a folder; a long-press starts the selection and opens no menu; while a selection exists, a tap toggles items and a long-press adds one. Copy, Move and Delete work on the selection. While a selection exists, a file menu icon (☰) next to the bookmark star in the top row opens the menu for the selected entries. | ✔ |
| AN-8 | The source of an operation is the pane that holds the selection (the focused one if both do); the target is the other pane's folder, so the target can be navigated without losing the selection. | ✔ |
| AN-9 | The system back gesture shall go to the parent folder of the focused pane before it leaves the app. | ✔ |
| AN-10 | Operations shall run in the core task queue with a progress bar and shall survive rotation. Long jobs should keep running while the app is in the background (foreground service, no notification: AN-31). When the system ends the service after its time limit (6 hours per day from Android 15 on), the app shall stop it properly instead of crashing. | ◇ (foreground service built and started; not observed on a phone) |
| AN-11 | There is no trash on Android: Delete is permanent and always asks first. (`core-ops` is built without the `trash` feature.) | ✔ |
| AN-12 | GVfs, SFTP/FTP mounts, MTP, drag and drop to other apps and a file clipboard are not part of the first version. **SMB (Samba)** is built in through SMBJ: `smb://host[/share/path]` in the address line, or "Connect to server…", opens the login dialog for an unknown server; the server's shares then appear as folders. Servers are kept in a manageable list (Servers…, with the password encrypted by the Android Keystore), so a saved server opens without asking. Browse, open, copy, move, delete, rename and new folder work (videos and music are not downloaded first: the player reads them from the server while it plays), but not the shared tools (find, checksums, archives) on network folders. | ◇ |
| AN-13 | Opening a file shall hand it to the matching app through the system (`ACTION_VIEW` via a content URI). When several apps fit, the system asks and offers *Just once* and *Always*; after *Always* files of that type open in the remembered app without asking. *Open with…* in the file menu always shows the app list, so another app can still be used. A file of unknown type always shows the list without *Always*, because the choice would apply to every kind of file. Files opened one after another in the same app shall use one instance of it: the new file replaces the one shown. Sharing files should use the system share sheet. | ✔ open; ◇ share |
| AN-14 | Add rename, new folder, sort order, hidden files and filter with touch-friendly controls; a conflict prompt (skip / keep both / overwrite) shall replace the fixed keep-both policy. | ✔ rename, new folder, conflict prompt; ◇ sort, hidden files, filter |
| AN-15 | Settings, bookmarks and sessions shall live in the app's private storage (via `set_base_dirs`) and use the same TOML formats as Linux. | ✔ session in the app-private folder; ◇ settings, bookmarks, saved sessions |
| AN-16 | Archives (browse, extract, create zip), find, checksums and compare/sync shall be offered through the shared `core-tools`, with touch-friendly dialogs. | ✔ zip, archive browse, checksum; ◇ extract, find, compare/sync (core tested) |
| AN-17 | The UI shall follow the system theme (light/dark), support TalkBack (content descriptions) and respect the system font size. | ◐ follows the system light/dark theme; content descriptions set; TalkBack not tried |
| AN-18 | Touch targets shall be at least 48 dp and one-handed use on a phone shall be possible (main actions in reach). | ◐ rows and buttons are at least 48 dp; one-handed use not judged |
| AN-19 | **Testing:** Rust logic via `cargo test` on the host; the app on the headless emulator (`-no-window`) driven by `adb`/`uiautomator`; a final check on a real phone over USB. Tests use only the app's own test folders under shared storage and remove them afterwards. | ◐ bridge tests on the host (10), emulator driven by adb/uiautomator; phone check outstanding |
| AN-20 | **Packaging:** a debug-signed APK for own devices; a signed release needs the owner's keystore, which is kept outside the repository; its password is typed for each build and never stored. The APK shall carry the licence and third-party notices. | ◐ debug APK with licence and third-party notices (About dialog verified); release keystore outstanding |
| AN-21 | **Sash:** the divider between the two panes can be dragged (double tap resets it); the chosen share applies to whichever pane has the focus, so the focus still alternates which pane is bigger. | ✔ |
| AN-22 | **Preview area:** when switched on (pane menu) it takes the place of the smaller, unfocused pane and shows the image last tapped in the focused pane. | ✔ |
| AN-23 | **Menus:** four menus without duplicates and without entries that have an obvious control elsewhere (new tab, tab switching, address editing). *Global* (top row ⋮): find, compare, connect to / manage servers, bookmarks manager, sessions, settings. *Pane* (tabs line ⋮): preview area, task queue, recent folders, reopen closed tab, reset split, tab caption style and lines (as on Linux). *Tab* (path bar ⋮): select all/none, new folder, sort, hidden files, thumbnails, filter, move or duplicate the tab. *File menu* (top row ☰, shown only while entries are selected): copy, move, delete, rename, open with, view, share, zip/extract, checksums. | ✔ |
| AN-24 | **Task queue:** copy/move/delete on network folders run as queued background jobs (one at a time, foreground service); the progress popup has Hide and Cancel, and every job is listed with the core tasks in the task queue (pane menu, or a tap on the progress strip). | ✔ |
| AN-25 | **Bookmark button** in the command row: a tap opens the bookmark menu: bookmark current folder, remove bookmark (greyed out when not bookmarked), bookmark manager, and the bookmarks. | ✔ |
| AN-26 | Opening an `.apk` hands it to the system installer (needs the "Install unknown apps" permission, which the app asks for); photos honour their EXIF rotation. The Play version (AN-40) cannot install: a tap on an `.apk` says so. | ✔ |
| AN-27 | **Storage level:** the address line starts with a 💾 crumb one level above the volumes. The first volume crumb (e.g. "SD card") opens that volume's root; going up from a volume root, or tapping 💾, shows the list of file systems (volumes and saved servers) in the tab. | ✔ |
| AN-28 | **Pane pairs (CR-9):** a swipe left/right switches the pair; a small marker at the left/right screen edge shows that another pair lies on that side. The global menu has *Add pane pair on the left / right* (a copy of the current folders) and *Close this pane pair*. The session stores all pairs (`L0`/`R0`, `L1`/`R1` … lines in the bridge). Tabs are drawn as rounded tabs; the selected one shares its colour with the address line and has a close button (if it is not the only tab), which is always completely visible: a long caption is shortened instead, a tab is never wider than the visible tab row, and the selected tab is scrolled into view when its pane or its caption changes size. | ✔ |
| AN-29 | **Unreachable network folder:** when a network tab cannot load (server off, no network, wrong name) it shows the reason in red. A tap on the message or anywhere on the empty list reconnects with the saved login and reloads the tab. While the app is visible, such a tab also retries by itself when the device gets a network (Wi-Fi/mobile connection becomes available) and every 20 seconds; as soon as the server answers the list appears. A retry never starts while the tab is still loading. Logs in with the saved server, so no dialog opens. | ◇ |
| AN-30 | **Streaming:** a video or music file on a network folder is not downloaded before it opens; the player (any app chosen through the system) reads it from the server while it plays, through a content provider that is not exported and grants access only to the chosen app. The background service that keeps the process alive ends by itself after playback (no longer than 15 s after the player closes the file, 10 min when it never reads, 2 min when it never opens it). | ◇ (checked on the emulator with a local file; not with a real SMB server) |
| AN-31 | **No notification:** the app shall not ask for the notification permission and shall show no notification of its own. On Android 13 and newer the system then shows none for the background service; on older versions Android shows its own mandatory entry for a foreground service while it runs. | ✔ (emulator, Android 16) |
| AN-32 | **Restore after a restart:** the session restores all tabs including network tabs (`/smb/host/share/folder`, kept even though they are not a folder on disk), the pane pair that was shown and the pane that had the focus. A restored network tab, a bookmark or a history entry on a saved server logs in with the saved login before it lists, so "Not connected to <host>" does not appear for a saved server. | ✔ restore (emulator, bridge test `network_tabs_survive_a_restore`); ◇ login to a real server |
| AN-33 | **Item lines:** each entry shows its name, and below it a subtitle with size (files only) and modification date and time in the device's format; no columns. Entries without a date show only the size. | ✔ (emulator) |
| AN-34 | **Sorting (CR-10, CR-16):** the sort order of the current tab (name, size, modified; ascending or descending) is chosen in the tab menu (path bar ⋮) only. The tab line has no sort buttons: sorting belongs to the tab, not to the pane, and the space is needed for the tabs. The choice is saved with the session at once. | ✔ |
| AN-35 | **Rename field:** the name field of the Rename dialog wraps a long name over up to six lines, so the whole name is visible and the cursor can be placed anywhere; the file name without its extension is preselected. | ✔ (emulator) |
| AN-36 | **Sash to the edge:** the sash between the two panes can be dragged all the way to the top or bottom edge (left or right in landscape). Then the pane on that side is not shown at all, only the sash handle remains, and the other pane has the focus. The handle follows the finger, and at a screen edge the system Back gesture does not take over the drag. Dragging the handle back (or a double tap) shows both panes again. | ✔ (emulator, portrait and landscape) |
| AN-37 | **Long names in the list:** a name never disappears from its row. A name that does not fit on one line wraps to a second line; a name that needs more than two lines is shortened in the middle with `…`, so its beginning and its end (with the extension) stay visible. The switch "Wrap long file names" in the settings (on by default, kept over a restart, applied at once) turns the wrapping off; every name then takes one line and is shortened in the middle. Rows with short names keep their height. Screen readers get the full name. | ✔ (emulator) |
| AN-38 | **Pictures in network folders:** the preview area (AN-22) and the thumbnails shall show pictures of SMB shares like those on the device, with the camera's rotation. A picture is fetched into a temporary file that is deleted right after decoding; decoded pictures are kept in memory only. Thumbnails use the small picture embedded in a photo when there is one, so that only the beginning of the file is read, and they never delay the preview. While a picture loads the preview says so; if it fails it shows the reason, and a tap tries again. When the server has dropped the connection, the app logs in again by itself. | ✔ (emulator with a Samba server) |
| AN-39 | **Privacy policy:** `PRIVACY.md` (English and German) states what the app stores and where data goes. The app collects nothing and has no advertising, analytics or crash reporting; it connects only to the servers the user enters. Settings → *Privacy policy…* shows the text without a network connection; the same file is the public policy for the store. | ✔ (emulator) |
| AN-40 | **Two versions from one source:** `direct` (own devices, GitHub) with all features, and `play` (Google Play) without the permission to install apps, because that store allows it only when installing is a main purpose of the app. Both have the app ID `com.gluttonvulture.mpfm`, which must not change after the first upload; the publisher name is Glutton Vulture. The Play version is delivered as a signed App Bundle (`packaging/build-play.sh`). Store texts, graphics and the answers for the store's declarations are kept in `packaging/play/`. | ✔ (trial bundle with a throwaway key; Play version on the emulator); ◇ upload to Google Play |
| AN-41 | **Dragging tabs** (CR-70): holding a tab and then moving the finger picks the tab up; its caption follows the finger and the other pane is highlighted while the finger is over it. Releasing it there moves the tab to the end of that pane, releasing it anywhere else changes nothing. A normal swipe still scrolls the tabs. A pane that is hidden at the screen edge is reached with the tab menu. | ✔ (emulator) |

## Part 4 – Windows extension (`app-gtk` on Windows)

| ID | Requirement | Status |
|---|---|---|
| WN-1 | The app runs on Windows 10/11 x86_64 as `bin\mpfm.exe` from a portable zip that bundles GTK 4 and its libraries (MSYS2 UCRT64 builds) with `share/` next to `bin/`; no installer; the app writes only to the user's `%APPDATA%` and `%LOCALAPPDATA%` (WN-2). | ◇ (built in CI; not run on real Windows hardware) |
| WN-2 | Settings, bookmarks and sessions live in `%APPDATA%\multipane-file-manager`; temporary archive views in `%LOCALAPPDATA%` (`core-config`). | ◇ (unit-tested path rules) |
| WN-3 | Drives and UNC paths (`\\server\share`) are addressable in the address bar; long paths get the `\\?\` prefix for listing; SFTP/SMB through GVfs is not available. | ◇ |
| WN-4 | Delete moves to the Recycle Bin; symbolic links inside folders are skipped when copying (creating them needs privileges). | ◇ |
| WN-5 | Dragging files out of mpfm into a browser or Explorer starts a native OLE drag (system cursor, no drag image); `MPFM_GTK_DRAG=1` restores the GTK drag. Dropping entries of a ZIP shown in Explorer extracts them to a temporary folder and moves them into the pane under the pointer; old extraction folders are swept (`vdrop.rs`). | ◇ |
| WN-6 | The package carries `LICENSE`, `THIRD_PARTY_NOTICES.md`, a `licenses/` folder per bundled library package and `SOURCE_OFFER.txt` (written offer for the LGPL/GPL libraries). The build stops when the contact for the offer is missing or a bundled package's licence needs a decision (`packaging/windows/license_gate.py`). | ✔ (gate); ◇ package contents on a clean machine |
| WN-7 | The binary is unsigned (SmartScreen may warn); the build runs in CI (`.github/workflows/windows.yml`, manual start) and the portable crates' tests run there first. Tests that need Linux-only features are restricted to Unix. | ✔ |

## Part 5 – Traceability
How each requirement is verified. `t:name` is a Rust test (`#[test] fn name`, anywhere in `crates/`), `s:"text"` is a check of the headless self-test (`crates/app-gtk/src/selftest.rs`, run by `scripts/headless.sh`), `m:text` is a manual or emulator check that no automated test covers. `scripts/check_traceability.sh` fails when a named test does not exist or a requirement of this file has no row here. Where the tests were written after the code (most of them), this table was derived from the tests; new work starts from the requirement and its row.

| ID | Verified by |
|---|---|
| CR-1 | s:"copy/move/compare use the other pane of the same pair" |
| CR-2 | s:"the focused pane (and only it) gets the active frame"; s:"a click in an unfocused pane moves the focus into it" |
| CR-3 | s:"the first row of a folder is .."; s:"activating .. goes one level up" |
| CR-4 | t:back_and_forward_walk_the_list; t:a_new_place_drops_the_forward_places_and_repeats_are_ignored; t:the_oldest_place_is_dropped_beyond_the_limit; s:"Back returns to the previous folder"; t:history_closed_tabs_and_tab_rules |
| CR-5 | t:the_newest_closed_tab_comes_back_first_and_old_ones_are_dropped; t:the_last_tab_is_never_closed; t:cycling_wraps_around_in_both_directions |
| CR-6 | t:session_round_trip_and_sanitizing; t:restore_session_flag_defaults_on; s:"a saved layout (pairs, tabs, current tab, sort order, thumbnails, preview) is rebuilt exactly"; t:settings_bookmarks_and_sessions_live_in_the_injected_folders |
| CR-7 | t:pair_bookmarks_and_sessions_round_trip; s:"a saved session appears in the Session menu"; s:"loading a session restores its tabs" |
| CR-8 | s:"a deleted file disappears"; s:"a file that arrives by rename shows up quickly"; s:"the size of a file that is still being written is updated" |
| CR-9 | s:"Ctrl+N adds a pair (4 panes)"; s:"the last pair cannot be closed"; s:"opening a pane pair in new tabs adds one tab to each pane"; m:Android pair swipe on the emulator |
| CR-70 | t:only_a_tab_that_leaves_others_behind_can_move_to_a_pane_with_room; t:history_closed_tabs_and_tab_rules; s:"a moved tab is the same tab with its history and sort order"; s:"the last tab of a pane cannot be moved"; s:"a duplicate in the other pane has the folder, sort order and view"; s:"a duplicate in this pane is next to the original"; m:emulator, all three menu entries |
| CR-10 | t:folders_stay_first_in_both_directions; t:columns_order_by_name_size_and_time_with_the_name_as_tie_break; t:the_sort_key_round_trips; s:"size descending puts the largest file first after the folders"; t:listing_sorts_hides_and_encodes |
| CR-11 | s:"show hidden files adds .hidden"; t:hidden_files_are_opt_in |
| CR-12 | s:"quick filter 'a.t' leaves only A.txt"; s:"clearing the filter restores the listing"; m:green "filter: " tab on the emulator and in a Broadway screenshot |
| CR-13 | t:the_status_line_names_items_selection_and_free_space; s:"the status line counts the selection"; t:status_text_and_delete_prompt |
| CR-14 | s:"an empty folder explains itself" |
| CR-15 | s:"selecting a photo shows it in the preview"; s:"the row of a photo shows its thumbnail" |
| CR-16 | t:the_sort_key_round_trips; s:"a saved layout (pairs, tabs, current tab, sort order, thumbnails, preview) is rebuilt exactly"; t:history_closed_tabs_and_tab_rules |
| CR-20 | t:copies_file_and_reports_progress; t:move_renames_and_removes_source; t:delete_removes_trees_without_following_links; t:mkdir_and_rename_validate_names; t:copy_with_each_conflict_policy_and_verify |
| CR-21 | t:cancel_mid_copy_removes_partial_file; s:"background copy (verified) creates the file"; s:"a running task does not block the window"; s:"folders can be opened while a task runs"; s:"a second task waits in the queue"; s:"the waiting task runs when the first one is done"; s:"Cancel closes the progress window at once" |
| CR-22 | t:tasks_run_one_after_another; t:cancelling_drops_a_waiting_task_and_asks_a_running_one; s:"the first task runs, the next ones wait" |
| CR-23 | t:conflict_skip_keeps_existing; t:conflict_overwrite_replaces; t:conflict_keep_both_numbers_the_copy; t:conflicts_are_the_names_that_exist_in_the_destination |
| CR-24 | t:copy_preserves_modification_times_and_permissions |
| CR-25 | t:verified_copy_succeeds_and_matches |
| CR-26 | t:directory_into_itself_is_rejected; t:copying_a_folder_into_itself_is_refused_however_it_is_spelled; t:a_folder_is_inside_itself_and_its_children_only |
| CR-27 | t:the_delete_question_lists_eight_names_and_counts_the_rest; s:"after confirming, the file on the share is deleted" |
| CR-28 | t:cancelling_at_every_step_never_loses_or_corrupts_data_same_filesystem; t:move_with_skipped_conflict_keeps_source; t:write_errors_keep_the_original_and_leave_no_partial_files |
| CR-29 | t:without_a_system_trash_the_error_is_clear |
| CR-30 | t:names_with_separators_or_dots_only_are_rejected; t:renaming_handles_unchanged_invalid_and_non_utf8_names |
| CR-40 | s:"Ctrl+S opens a search tab"; s:"searching names finds sub/inner.txt"; s:"an invalid regular expression shows an error and no hits"; s:"navigating turns the search tab into a normal tab"; t:finds_by_glob_and_substring; t:whole_word_and_regex_options; t:invalid_regex_is_reported_not_searched; t:hostile_patterns_run_in_linear_time |
| CR-42 | t:sync_copies_missing_and_newer_but_never_deletes; t:finds_only_and_newer |
| CR-43 | t:verify_reports_ok_mismatch_and_missing; t:parse_and_format_round_trip |
| CR-44 | t:zip_round_trip; t:sevenz_round_trip_including_solid_archives; t:tar_and_tgz_extract_without_links; t:add_to_zip_appends_and_keeps_old_entries; t:zip_slip_entries_are_skipped; s:"Extract here puts the archive's content in a folder next to it" |
| CR-45 | t:text_file_is_text; t:binary_file_is_hex; t:image_detection |
| CR-46 | t:bookmarks_add_remove_and_recent_order; t:bookmarks_can_be_reordered; s:"a pane pair bookmark can be added"; s:"navigation is recorded in recent folders" |
| CR-50 | t:saving_a_setting_creates_the_file_and_keeps_comments_and_tables; t:a_broken_settings_file_is_never_overwritten; t:empty_config_gives_defaults |
| CR-51 | t:user_values_override_defaults_individually; s:"a changed setting is saved in settings.toml" |
| CR-52 | t:injected_folders_replace_the_environment |
| CR-60 | m:review of the crate boundaries (`core-*` have no toolkit dependency; `cargo tree`) |
| CR-61 | m:`cargo ndk -t x86_64 -t arm64-v8a build -p android-bridge --release` |
| CR-62 | t:every_action_is_in_the_table_once; t:the_sort_key_round_trips; t:tasks_run_one_after_another |
| CR-63 | t:deep_tree_copy_scan_move_delete_on_a_worker_sized_stack; t:hostile_zip_entries_never_write_outside_the_destination; t:cancelling_at_every_step_never_loses_or_corrupts_data_across_filesystems; t:truncated_and_garbage_archives_fail_cleanly |
| CR-64 | m:review of the tests (temporary folders only); the self-test runs on a private display, D-Bus and folders |
| CR-65 | m:review of the UI texts |
| CR-66 | m:`packaging/gen_notices.py` and `packaging/java_notices.py` exit non-zero for a licence that needs review or a library that is not covered; texts looked up in the unpacked APK; licence review of each release |
| CR-67 | m:review (Android passwords only encrypted with the Keystore; no secrets in the repository) |
| CR-68 | t:every_action_is_in_the_table_once; s:"every action has a menu entry (GAction)" |
| CR-69 | m:`aapt dump badging` shows the version of `Cargo.toml`; release checklist (tests, tag, packages, checksums, licence review, path scan of the binaries) |
| LX-1 | m:`.deb` install and start on Ubuntu 26.04 |
| LX-2 | s:"double click on a left/right sash restores 50:50"; s:"left/right divider starts in the middle" |
| LX-3 | t:typing_keeps_only_command_shortcuts_and_function_keys; s:"Tab walks left, right, next pair left, right, wraps to first" |
| LX-4 | s:"every action has a menu entry (GAction)" |
| LX-5 | s:"Ctrl+L puts the focus into the address bar"; s:"Tab: a single match is completed with a slash"; t:single_match_and_common_prefix |
| LX-6 | t:keys_pick_the_action; s:"Alt+drop copies"; s:"Shift+drop moves"; s:"Ctrl+drop asks first" |
| LX-7 | t:gnome_format_says_copy_or_cut; t:uri_list_skips_comments_and_remote_locations |
| LX-8 | s:"the file menu offers Cut, Copy, Paste and Rename"; t:trash_respects_cancel_before_touching_anything |
| LX-9 | t:smb_address_maps_to_the_fuse_folder; t:gvfs_mounts_are_shown_as_uris; t:phones_and_cameras_are_mounted_like_servers |
| LX-10 | s:"the favorites menu is wide enough to show its entries" |
| LX-11 | t:expand_command_placeholders; t:user_actions_and_verify_flag_parse |
| LX-12 | m:look in the light and dark theme |
| LX-13 | t:user_folders_follow_the_platform_conventions |
| LX-14 | s:"every action has a menu entry (GAction)" |
| LX-15 | m:see WN-1 to WN-7 |
| LX-16 | m:`strings` over the binary finds no home path |
| LX-17 | t:a_saved_fuse_path_names_the_share_to_mount; m:live check against a real server (read-only) |
| LX-18 | t:share_address_is_server_plus_name |
| LX-19 | m:Broadway screenshot with the Yaru theme; s:"a tab shows only the folder name by default" |
| LX-20 | t:going_up_finds_the_folder_that_was_left; s:"one level up focuses the folder just left"; s:"Back focuses the folder that was opened"; s:"Forward focuses the row focused before" |
| LX-21 | t:after_deleting_the_row_before_gets_the_focus; s:"after deleting, the item before it is focused"; s:"after deleting the first item, the next one is focused" |
| LX-22 | t:a_pane_is_hidden_past_half_of_its_smallest_width; s:"dragging the sash to the left edge hides the left pane"; s:"dragging the sash to the right edge hides the right pane"; s:"double click on the sash at the edge shows both panes again"; s:"next pane skips a hidden pane" |
| LX-23 | s:"tabs can be dragged only while others stay behind"; m:drags in a Broadway window: onto a tab row, onto a file list, to another pair |
| LX-24 | t:only_commands_that_use_the_other_pane_need_a_folder_there; s:"a folder can be created while the other pane lists shares"; s:"a folder cannot be created in a share list"; s:"nothing can be copied to a share list" |
| LX-25 | t:moving_between_network_locations_copies_instead_of_renaming; m:two slow WebDAV locations in a private GVfs session |
| AN-1 | t:listing_sorts_hides_and_encodes; m:APK builds and starts on the emulator |
| AN-2 | m:emulator without and with the permission, Android 16 and an old version |
| AN-3 | m:`aapt dump permissions` of the APK |
| AN-4 | m:emulator rotation |
| AN-5 | t:a_phone_gives_the_focused_pane_the_bigger_share |
| AN-6 | m:emulator screenshot |
| AN-7 | m:emulator: long press selects without a menu; ☰ appears with a selection and opens the menu; it also fits on a 360 dp wide screen |
| AN-8 | m:emulator |
| AN-9 | m:emulator |
| AN-10 | m:emulator; not seen on a phone |
| AN-11 | t:without_a_system_trash_the_error_is_clear; t:status_text_and_delete_prompt |
| AN-12 | m:emulator against an unreachable host only; no SMB test server is available |
| AN-13 | m:emulator: Just once / Always offered; remembered app opens without asking; Open with… still shows the list; three videos in a row give one player instance (test app built like VLC, and a plain one) |
| AN-14 | t:copy_with_each_conflict_policy_and_verify; t:mkdir_and_rename_validate_names |
| AN-15 | t:settings_bookmarks_and_sessions_live_in_the_injected_folders |
| AN-16 | t:find_checksums_compare_sync; t:zip_extract_and_browse |
| AN-17 | m:emulator light/dark; TalkBack not tried |
| AN-18 | m:review of the layout |
| AN-19 | t:viewer |
| AN-20 | m:About dialog on the emulator; packaging check |
| AN-21 | m:emulator |
| AN-22 | m:emulator |
| AN-23 | m:emulator |
| AN-24 | m:emulator |
| AN-25 | m:emulator |
| AN-26 | m:emulator |
| AN-27 | m:emulator |
| AN-28 | m:emulator swipe and edge markers; close button with long captions, in the narrow pane and after resizing |
| AN-29 | m:emulator with an unreachable host (tap, timer, Wi-Fi off/on without a crash); recovery against a real server not tested |
| AN-30 | m:emulator with a local file standing in for the server |
| AN-31 | m:`dumpsys notification` shows none; `aapt` shows no notification permission |
| AN-32 | t:network_tabs_survive_a_restore; m:emulator restart keeps the tab and the focused pane |
| AN-33 | m:emulator screenshot |
| AN-34 | m:emulator: no sort buttons in the tab line; each order and direction chosen in the tab menu; kept after a forced stop |
| AN-35 | m:emulator, Rename of a file with a 80-character name |
| AN-36 | m:emulator, several drags in a row to both edges and back, handle position compared with the finger; double tap at both edges |
| AN-37 | m:emulator, names of three lengths with the switch on and off, restart |
| AN-38 | m:emulator with a Samba server in a container: JPEG, PNG, rotated photo, embedded thumbnail, broken file, connection cut, server off and on again; pictures on the device still work |
| AN-39 | m:emulator: Settings → Privacy policy… |
| AN-40 | m:`aapt dump badging` (app ID) and `aapt dump permissions` of both versions; emulator: tap on an `.apk` in the Play version; `jarsigner -verify` of the bundle |
| AN-41 | m:emulator, drag to the other pane and back, release in the own pane, swipe over the tabs |
| WN-1 | m:CI build only |
| WN-2 | t:user_folders_follow_the_platform_conventions |
| WN-3 | t:windows_addresses_are_clickable_too; t:long_windows_paths_get_the_verbatim_prefix_for_listing; t:windows_separators_are_recognised_only_on_windows |
| WN-4 | m:Windows hardware needed |
| WN-5 | t:entry_names_stay_inside_the_folder; t:top_level_names_are_unique_and_ordered; t:only_old_extraction_folders_are_swept |
| WN-6 | m:`packaging/windows/license_gate.py --selftest`; contents of the zip checked after each build |
| WN-7 | m:the workflow run |

## Open points
- Whether Android needs SMB/SFTP in a later version (Rust library) and whether `core-vfs` becomes the storage abstraction for it.
- Which tab, history and session features make sense on a phone screen (CR-4 to CR-7) or should stay desktop-only.
