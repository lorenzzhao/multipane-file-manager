//! Bridge between the Kotlin/Compose front end and the core crates.
//!
//! `Engine::call(command, args)` is one text interface to everything the Android app needs: folder
//! listing in the shared sort order, file operations and tools on the `core-app` task queue,
//! navigation history, closed tabs, settings, bookmarks and sessions. Results are text (one line per
//! item, fields separated by a tab); an error starts with `!`. Long jobs return a task id; their
//! text result is fetched with `result` once the task is done. The engine is plain Rust, so it is
//! tested on the host; `jni_api` only wraps it for Android.

use core_app::history::History;
use core_app::listing::{compare_rows, format_size, status_text, Row};
use core_app::tabs::{can_close_tab, can_move_tab, cycle_index, ClosedTab, ClosedTabs};
use core_app::tasks::{spawn_worker, Job, Msg, TaskList, TaskState, TaskView};
use core_config::{Bookmarks, Config, PaneSession, PairSession, Session, Sessions};
use core_ops::{Conflict, OpError, Options};
use core_tools::{archive, checksum, compare, find, preview};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "android")]
mod jni_api;

/// One row of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEntry {
    pub name: String,
    pub folder: bool,
    pub size: i64,
    pub modified: Option<i64>,
}

/// Lists `dir` sorted by `column` (0 name, 1 size, 2 modified), folders first.
pub fn list_dir(dir: &Path, column: usize, descending: bool, hidden: bool) -> Result<Vec<ListedEntry>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !hidden && name.starts_with('.') {
            continue;
        }
        let meta = entry.metadata().ok();
        let folder = meta.as_ref().is_some_and(|m| m.is_dir());
        out.push(ListedEntry {
            name,
            folder,
            size: if folder { 0 } else { meta.as_ref().map_or(0, |m| m.len() as i64) },
            modified: meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
        });
    }
    let row = |e: &ListedEntry| Row { folder: e.folder, name: e.name.clone(), size: e.size, modified: e.modified };
    out.sort_by(|a, b| compare_rows(&row(a), &row(b), column, descending));
    Ok(out)
}

/// One line per entry: `name TAB d|f TAB size TAB modified`.
pub fn encode_listing(entries: &[ListedEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{}\t{}\t{}\t{}", clean(&e.name), if e.folder { 'd' } else { 'f' }, e.size, e.modified.unwrap_or(0)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One line per task: `id TAB state TAB fraction TAB title TAB text`.
pub fn encode_tasks(views: &[TaskView]) -> String {
    views
        .iter()
        .map(|v| {
            let state = match v.state {
                TaskState::Waiting => "waiting",
                TaskState::Running => "running",
                TaskState::Done => "done",
                TaskState::Failed => "failed",
                TaskState::Cancelled => "cancelled",
            };
            format!("{}\t{}\t{:.3}\t{}\t{}", v.id, state, v.fraction, clean(&v.title), clean(&v.text))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n'], " ")
}

fn err(e: impl std::fmt::Display) -> String {
    format!("!{e}")
}

/// A task's text result, written by its job and read after it finished.
type Slot = Arc<Mutex<String>>;

fn put(slot: &Slot, text: String) {
    if let Ok(mut s) = slot.lock() {
        *s = text;
    }
}

fn paths(args: &[String]) -> Vec<PathBuf> {
    args.iter().filter(|a| !a.is_empty()).map(PathBuf::from).collect()
}

fn flag(args: &[String], i: usize) -> bool {
    args.get(i).is_some_and(|a| a == "1")
}

fn pane_state_lines(pane: &str, p: &PaneSession) -> String {
    p.tabs
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{pane}\t{}\t{}\t{}", p.current, clean(t), p.sorts.get(i).map_or("name", |s| s.as_str())))
        .collect::<Vec<_>>()
        .join("\n")
}

fn pane_from_args(current: &str, tabs: &str, sorts: &str) -> PaneSession {
    PaneSession {
        tabs: tabs.lines().map(str::to_owned).collect(),
        current: current.parse().unwrap_or(0),
        sorts: sorts.lines().map(str::to_owned).collect(),
        ..Default::default()
    }
}

fn session_lines(s: &Session) -> String {
    // tags L0 R0 L1 R1 ...: the left and right pane of every pair
    s.pairs.iter().enumerate().flat_map(|(i, pair)| [pane_state_lines(&format!("L{i}"), &pair.left), pane_state_lines(&format!("R{i}"), &pair.right)]).collect::<Vec<_>>().join("\n")
}

/// A folder a saved tab may come back to: an existing one, or a network folder (the app's
/// `/smb/host/share` paths), which is connected to when the tab is shown.
fn is_restorable(d: &str) -> bool {
    d.starts_with("/smb/") || Path::new(d).is_dir()
}

fn session_from_args(a: &[String]) -> Session {
    // a: per pair leftCurrent, leftTabs, leftSorts, rightCurrent, rightTabs, rightSorts
    let get = |i: usize| a.get(i).map_or("", |s| s.as_str());
    let pairs = (0..a.len() / 6)
        .map(|k| PairSession { left: pane_from_args(get(6 * k), get(6 * k + 1), get(6 * k + 2)), right: pane_from_args(get(6 * k + 3), get(6 * k + 4), get(6 * k + 5)) })
        .collect();
    Session { pairs }
}

fn settings_path() -> Option<PathBuf> {
    Config::default_path()
}

/// The task queue and the small state kept per tab or pane. One job runs at a time.
#[derive(Default)]
pub struct Engine {
    tasks: TaskList<Slot>,
    running: Option<(u64, Receiver<Msg>)>,
    history: HashMap<u64, History<String>>,
    closed: HashMap<u64, ClosedTabs<String>>,
    searches: HashMap<u64, Search>,
    next_search: u64,
}

/// The most hits one search collects; it stops there so a broad pattern cannot fill the memory.
const SEARCH_LIMIT: usize = 5000;

/// A running or finished search tab: runs on its own thread, independent of the one-job-at-a-time queue.
struct Search {
    hits: Arc<Mutex<Vec<String>>>,
    /// `None` while running, then "done", "stopped", "limit" or "!message".
    state: Arc<Mutex<Option<String>>>,
    cancel: Arc<AtomicBool>,
}

fn search_query(a: &[String]) -> find::Query {
    // text scope regex word case min max hidden
    let arg = |i: usize| a.get(i).map_or("", |s| s.as_str());
    find::Query {
        text: arg(0).to_owned(),
        scope: find::Scope::from_index(arg(1).parse().unwrap_or(0)),
        regex: flag(a, 2),
        whole_word: flag(a, 3),
        case_sensitive: flag(a, 4),
        min_size: arg(5).parse().ok(),
        max_size: arg(6).parse().ok(),
        include_hidden: flag(a, 7),
    }
}

impl Engine {
    /// Queues a job; its text result lands in the task's slot.
    fn submit(&mut self, title: &str, job: Job, slot: Slot) -> u64 {
        let id = self.tasks.submit(title, job, slot);
        self.pump();
        id
    }

    /// Feeds worker messages into the list and starts the next waiting task.
    fn pump(&mut self) {
        if let Some((id, rx)) = &self.running {
            let id = *id;
            let mut finished = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Msg::Progress(p) => self.tasks.apply_progress(id, &p),
                    Msg::Done(result) => {
                        if let Err(e) = &result {
                            if let Some(t) = self.tasks.get(id) {
                                if !matches!(e, OpError::Cancelled) {
                                    put(&t.payload, format!("!{e}"));
                                }
                            }
                        }
                        self.tasks.finish(id, &result, false);
                        finished = true;
                    }
                }
            }
            if finished {
                self.running = None;
            }
        }
        if self.running.is_none() {
            if let Some((id, job, cancel)) = self.tasks.take_next() {
                self.running = Some((id, spawn_worker(job, cancel)));
            }
        }
    }

    pub fn poll(&mut self) -> Vec<TaskView> {
        self.pump();
        self.tasks.views()
    }

    /// Runs one command; see the match arms for the arguments.
    pub fn call(&mut self, cmd: &str, a: &[String]) -> String {
        let arg = |i: usize| a.get(i).map_or("", |s| s.as_str());
        match cmd {
            // ---- listing and names --------------------------------------------------------
            // list dir column descending hidden
            "list" => match list_dir(Path::new(arg(0)), arg(1).parse().unwrap_or(0), flag(a, 2), flag(a, 3)) {
                Ok(e) => encode_listing(&e),
                Err(e) => err(e),
            },
            // status items selected bytes free(-1 = unknown)
            "status" => {
                let free = arg(3).parse::<i64>().ok().filter(|f| *f >= 0).map(|f| f as u64);
                status_text(arg(0).parse().unwrap_or(0), arg(1).parse().unwrap_or(0), arg(2).parse().unwrap_or(0), free, &format_size)
            }
            "size_text" => format_size(arg(0).parse().unwrap_or(0)),
            // mkdir parent name
            "mkdir" => {
                if !core_app::dialogs::valid_name(arg(1)) {
                    return err("That is not a valid name.");
                }
                let target = Path::new(arg(0)).join(arg(1));
                if target.symlink_metadata().is_ok() {
                    return err(format!("{} already exists.", arg(1)));
                }
                std::fs::create_dir(&target).map_or_else(err, |_| String::new())
            }
            // rename path newname
            "rename" => {
                let path = Path::new(arg(0));
                let shown = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                core_app::dialogs::rename_to(path, &shown, arg(1)).map_or_else(err, |_| String::new())
            }
            // conflicts dest sources...
            "conflicts" => core_app::dialogs::find_conflicts(&paths(&a[1.min(a.len())..]), Path::new(arg(0))).join("\n"),
            // delete_prompt why sources...  -> title TAB detail
            "delete_prompt" => {
                let why = Some(arg(0)).filter(|w| !w.is_empty());
                let (t, d) = core_app::dialogs::delete_prompt(&paths(&a[1.min(a.len())..]), why);
                format!("{t}\t{}", d.replace('\t', " "))
            }
            "can_close_tab" => (can_close_tab(arg(0).parse().unwrap_or(0), arg(1).parse().unwrap_or(0))).to_string(),
            // cycle current step count
            "cycle" => {
                let count: usize = arg(2).parse().unwrap_or(0);
                if count == 0 { "0".into() } else { cycle_index(arg(0).parse().unwrap_or(0), arg(1).parse().unwrap_or(0), count).to_string() }
            }
            "can_move_tab" => {
                let n = |i: usize| arg(i).parse().unwrap_or(0);
                can_move_tab(n(0), n(1), n(2), core_config::MAX_TABS).to_string()
            }
            "max_tabs" => core_config::MAX_TABS.to_string(),
            "focus_share" => core_app::layout::focused_share(flag(a, 0)).to_string(),
            "valid_name" => core_app::dialogs::valid_name(arg(0)).to_string(),
            "is_archive" => archive::is_archive(Path::new(arg(0))).to_string(),
            "archive_stem" => core_app::dialogs::archive_stem(arg(0)),

            // ---- history and closed tabs --------------------------------------------------
            "hist_new" => {
                self.history.insert(arg(0).parse().unwrap_or(0), History::new(arg(1).to_owned()));
                String::new()
            }
            "hist_record" => {
                if let Some(h) = self.history.get_mut(&arg(0).parse().unwrap_or(0)) {
                    h.record(arg(1).to_owned());
                }
                String::new()
            }
            // hist_step id -1|1 -> the place, or empty
            "hist_step" => self.history.get_mut(&arg(0).parse().unwrap_or(0)).and_then(|h| h.step(arg(1).parse().unwrap_or(0))).unwrap_or_default(),
            // hist_state id -> "back forward" as 0/1
            "hist_state" => self
                .history
                .get(&arg(0).parse().unwrap_or(0))
                .map_or("00".to_owned(), |h| format!("{}{}", h.can_go_back() as u8, h.can_go_forward() as u8)),
            "hist_drop" => {
                self.history.remove(&arg(0).parse().unwrap_or(0));
                String::new()
            }
            // closed_push pane dir index sort
            "closed_push" => {
                self.closed.entry(arg(0).parse().unwrap_or(0)).or_default().push(ClosedTab {
                    dir: arg(1).to_owned(),
                    index: arg(2).parse().unwrap_or(0),
                    sort: arg(3).to_owned(),
                    thumbs: false,
                    preview: false,
                });
                String::new()
            }
            // closed_pop pane -> dir TAB index TAB sort, or empty
            "closed_pop" => self
                .closed
                .get_mut(&arg(0).parse().unwrap_or(0))
                .and_then(|c| c.pop())
                .map_or(String::new(), |t| format!("{}\t{}\t{}", clean(&t.dir), t.index, t.sort)),

            // ---- file operations (task queue) ----------------------------------------------
            // op kind(0 copy,1 move,2 delete) conflict(0 skip,1 overwrite,2 keep both) verify dest sources...
            "op" => {
                let kind: u8 = arg(0).parse().unwrap_or(0);
                let conflict = match arg(1) {
                    "0" => Conflict::Skip,
                    "1" => Conflict::Overwrite,
                    _ => Conflict::KeepBoth,
                };
                let opts = Options { conflict, verify: flag(a, 2) };
                let dest = PathBuf::from(arg(3));
                let sources = paths(&a[4.min(a.len())..]);
                let kind_name = core_app::tasks::OpKind::from_code(kind);
                let title = core_app::tasks::task_title(kind_name, &sources, &dest);
                let job: Job = Box::new(move |cancel, progress| match kind {
                    0 => core_ops::copy_with(&sources, &dest, opts, cancel, progress),
                    1 => core_ops::move_with(&sources, &dest, opts, cancel, progress),
                    _ => core_ops::delete(&sources, cancel, progress),
                });
                self.submit(&title, job, Slot::default()).to_string()
            }
            "cancel" => {
                self.tasks.cancel(arg(0).parse().unwrap_or(0));
                String::new()
            }
            "poll" => encode_tasks(&self.poll()),
            "clear_finished" => {
                self.tasks.clear_finished();
                String::new()
            }
            // result id -> text result of a finished job
            "result" => self.tasks.get(arg(0).parse().unwrap_or(0)).and_then(|t| t.payload.lock().ok().map(|s| s.clone())).unwrap_or_default(),

            // ---- tools (task queue) --------------------------------------------------------
            // search_check text scope regex word case  -> "" or "!message" (is the regular expression valid?)
            "search_check" => match find::validate(&search_query(a)) {
                Ok(()) => String::new(),
                Err(m) => err(m),
            },
            // search_start root text scope regex word case min max hidden  -> search id
            "search_start" => {
                let root = PathBuf::from(arg(0));
                let q = search_query(&a[1.min(a.len())..]);
                if let Err(m) = find::validate(&q) {
                    return err(m);
                }
                self.next_search += 1;
                let id = self.next_search;
                let search = Search { hits: Arc::default(), state: Arc::default(), cancel: Arc::default() };
                let (hits, state, cancel) = (search.hits.clone(), search.state.clone(), search.cancel.clone());
                self.searches.insert(id, search);
                std::thread::spawn(move || {
                    let mut limit = false;
                    let result = find::find(&root, &q, &cancel, &mut |p| {
                        if let Ok(mut h) = hits.lock() {
                            if h.len() >= SEARCH_LIMIT {
                                limit = true;
                                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                            } else {
                                h.push(clean(&p.to_string_lossy()));
                            }
                        }
                    });
                    let text = match result {
                        Ok(()) => "done".to_owned(),
                        Err(core_ops::OpError::Cancelled) if limit => "limit".to_owned(),
                        Err(core_ops::OpError::Cancelled) => "stopped".to_owned(),
                        Err(e) => err(e),
                    };
                    if let Ok(mut s) = state.lock() {
                        *s = Some(text);
                    }
                });
                id.to_string()
            }
            // search_poll id from  -> first line the state (running/done/stopped/limit/!message), then the hits from index `from`
            "search_poll" => {
                let Some(search) = self.searches.get(&arg(0).parse().unwrap_or(0)) else { return err("no such search") };
                let from = arg(1).parse::<usize>().unwrap_or(0);
                let state = search.state.lock().ok().and_then(|s| s.clone());
                let mut out = state.unwrap_or_else(|| "running".to_owned());
                if let Ok(h) = search.hits.lock() {
                    for p in h.iter().skip(from) {
                        out.push('\n');
                        out.push_str(p);
                    }
                }
                out
            }
            "search_stop" => {
                if let Some(s) = self.searches.get(&arg(0).parse().unwrap_or(0)) {
                    s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                String::new()
            }
            "search_drop" => {
                if let Some(s) = self.searches.remove(&arg(0).parse().unwrap_or(0)) {
                    s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                String::new()
            }
            // sums files...  -> "hash TAB path" lines (errors "!message TAB path")
            "sums" => {
                let files = paths(a);
                let slot = Slot::default();
                let out = slot.clone();
                let job: Job = Box::new(move |cancel, _| {
                    let done = checksum::checksum_files(&files, cancel, &mut |_| {})?;
                    let mut text = String::new();
                    for (p, r) in &done {
                        match r {
                            Ok(h) => { let _ = writeln!(text, "{h}\t{}", clean(&p.to_string_lossy())); }
                            Err(e) => { let _ = writeln!(text, "!{}\t{}", clean(e), clean(&p.to_string_lossy())); }
                        }
                    }
                    put(&out, text);
                    Ok(core_ops::Summary { processed: done.len() as u64, ..Default::default() })
                });
                self.submit("Calculating SHA-256", job, slot).to_string()
            }
            // sums_write folder files...  writes SHA256SUMS into folder
            "sums_write" => {
                let dir = PathBuf::from(arg(0));
                let files = paths(&a[1.min(a.len())..]);
                let slot = Slot::default();
                let job: Job = Box::new(move |cancel, _| {
                    let done = checksum::checksum_files(&files, cancel, &mut |_| {})?;
                    let entries: Vec<(String, String)> = done
                        .iter()
                        .filter_map(|(p, r)| Some((r.as_ref().ok()?.clone(), p.file_name()?.to_string_lossy().into_owned())))
                        .collect();
                    let target = dir.join("SHA256SUMS");
                    std::fs::write(&target, checksum::format_sums(&entries)).map_err(|source| OpError::Io { path: target.clone(), source })?;
                    Ok(core_ops::Summary { processed: entries.len() as u64, ..Default::default() })
                });
                self.submit("Writing SHA256SUMS", job, slot).to_string()
            }
            // verify sumsfile -> "status TAB path"
            "verify" => {
                let file = PathBuf::from(arg(0));
                let slot = Slot::default();
                let out = slot.clone();
                let job: Job = Box::new(move |cancel, _| {
                    let results = checksum::verify_sums_file(&file, cancel)?;
                    let mut text = String::new();
                    for r in &results {
                        let status = match &r.status {
                            checksum::VerifyStatus::Ok => "ok".to_owned(),
                            checksum::VerifyStatus::Mismatch => "mismatch".to_owned(),
                            checksum::VerifyStatus::Missing => "missing".to_owned(),
                            checksum::VerifyStatus::Unreadable(m) => format!("unreadable: {}", clean(m)),
                        };
                        let _ = writeln!(text, "{status}\t{}", clean(&r.path.to_string_lossy()));
                    }
                    put(&out, text);
                    Ok(core_ops::Summary { processed: results.len() as u64, ..Default::default() })
                });
                self.submit("Verifying checksums", job, slot).to_string()
            }
            // compare left right by_content -> "kind TAB rel TAB isdir"
            "compare" => {
                let (l, r, content) = (PathBuf::from(arg(0)), PathBuf::from(arg(1)), flag(a, 2));
                let slot = Slot::default();
                let out = slot.clone();
                let job: Job = Box::new(move |cancel, _| {
                    let diffs = compare::compare_dirs(&l, &r, content, cancel)?;
                    let mut text = String::new();
                    for d in &diffs {
                        let kind = match d.kind {
                            compare::DiffKind::OnlyLeft => "only-left",
                            compare::DiffKind::OnlyRight => "only-right",
                            compare::DiffKind::LeftNewer => "left-newer",
                            compare::DiffKind::RightNewer => "right-newer",
                            compare::DiffKind::Different => "different",
                        };
                        let _ = writeln!(text, "{kind}\t{}\t{}", clean(&d.rel.to_string_lossy()), d.is_dir as u8);
                    }
                    put(&out, text);
                    Ok(core_ops::Summary { processed: diffs.len() as u64, ..Default::default() })
                });
                self.submit("Comparing folders", job, slot).to_string()
            }
            // sync left right direction(0 left to right, 1 right to left): copies newer and missing, never deletes
            "sync" => {
                let (l, r) = (PathBuf::from(arg(0)), PathBuf::from(arg(1)));
                let dir = if arg(2) == "1" { compare::Direction::RightToLeft } else { compare::Direction::LeftToRight };
                let job: Job = Box::new(move |cancel, progress| {
                    let diffs = compare::compare_dirs(&l, &r, false, cancel)?;
                    let plan = compare::plan_sync(&l, &r, &diffs, dir);
                    compare::execute_sync(&plan, cancel, progress)
                });
                self.submit("Synchronizing folders", job, Slot::default()).to_string()
            }
            // zip out sources...
            "zip" => {
                let out = PathBuf::from(arg(0));
                let sources = paths(&a[1.min(a.len())..]);
                let job: Job = Box::new(move |cancel, progress| archive::create_zip(&sources, &out, cancel, progress));
                self.submit("Creating zip", job, Slot::default()).to_string()
            }
            // addzip archive sources...
            "addzip" => {
                let zip = PathBuf::from(arg(0));
                let sources = paths(&a[1.min(a.len())..]);
                let job: Job = Box::new(move |cancel, progress| archive::add_to_zip(&zip, &sources, cancel, progress));
                self.submit("Adding to zip", job, Slot::default()).to_string()
            }
            // extract archive dest   (dest is created)
            "extract" => {
                let (src, dest) = (PathBuf::from(arg(0)), PathBuf::from(arg(1)));
                let job: Job = Box::new(move |cancel, progress| {
                    std::fs::create_dir_all(&dest).map_err(|source| OpError::Io { path: dest.clone(), source })?;
                    archive::extract(&src, &dest, cancel, progress)
                });
                self.submit("Extracting archive", job, Slot::default()).to_string()
            }
            // archive_open archive cachefolder -> result = folder to browse (a read-only copy)
            "archive_open" => {
                let (src, cache) = (PathBuf::from(arg(0)), PathBuf::from(arg(1)));
                let stem = core_app::dialogs::archive_stem(&src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                let dest = core_app::dialogs::unique_dir_name(&cache, &stem);
                let slot = Slot::default();
                let out = slot.clone();
                let job: Job = Box::new(move |cancel, progress| {
                    std::fs::create_dir_all(&dest).map_err(|source| OpError::Io { path: dest.clone(), source })?;
                    let s = archive::extract(&src, &dest, cancel, progress)?;
                    put(&out, dest.to_string_lossy().into_owned());
                    Ok(s)
                });
                self.submit("Opening archive", job, slot).to_string()
            }

            // ---- viewer (immediate) ---------------------------------------
            // preview path maxbytes -> "T" or "H", then "1" if truncated, newline, the text
            "preview" => match preview::read_preview(Path::new(arg(0)), arg(1).parse().unwrap_or(65536)) {
                Ok(d) => {
                    let (kind, text) = match d.preview {
                        preview::Preview::Text(t) => ('T', t),
                        preview::Preview::Hex(t) => ('H', t),
                    };
                    format!("{kind}{}\n{text}", d.truncated as u8)
                }
                Err(e) => err(e),
            },
            "is_image" => preview::is_image(Path::new(arg(0))).to_string(),

            // ---- settings, bookmarks, sessions ---------------------------------------------
            "cfg_get" => {
                let c = settings_path().and_then(|p| Config::load(&p).ok()).unwrap_or_default();
                format!(
                    "show_hidden\t{}\nverify_after_copy\t{}\nrestore_session\t{}\nauto_clear_finished\t{}\ntab_full_path\t{}\ntab_caption_ellipsis\t{}\ntab_caption_lines\t{}",
                    c.show_hidden as u8, c.verify_after_copy as u8, c.restore_session as u8, c.auto_clear_finished as u8,
                    c.tab_full_path as u8, c.tab_caption_ellipsis.as_str(), c.tab_caption_lines
                )
            }
            "cfg_set" => match settings_path() {
                Some(p) => Config::save_setting(&p, arg(0), flag(a, 1)).map_or_else(err, |_| String::new()),
                None => err("no settings folder"),
            },
            // cfg_text key value / cfg_int key value
            "cfg_text" => match settings_path() {
                Some(p) => Config::save_text(&p, arg(0), arg(1)).map_or_else(err, |_| String::new()),
                None => err("no settings folder"),
            },
            "cfg_int" => match settings_path() {
                Some(p) => Config::save_int(&p, arg(0), arg(1).parse().unwrap_or(1)).map_or_else(err, |_| String::new()),
                None => err("no settings folder"),
            },
            // caption shown(path) full(0/1) widthChars lines cut(middle/start): the tab caption as the Linux version builds it
            "caption" => {
                let text = core_app::listing::tab_caption(arg(0), flag(a, 1), false);
                let cut = if arg(4) == "start" { core_app::caption::Cut::Start } else { core_app::caption::Cut::Middle };
                let width: i32 = arg(2).parse().unwrap_or(0);
                if !flag(a, 1) { text } else { core_app::caption::fit(&|t: &str| t.chars().count() as i32, &text, width, arg(3).parse().unwrap_or(1), cut) }
            }
            "bm_list" => {
                let b = Bookmarks::default_path().map(|p| Bookmarks::load(&p)).unwrap_or_default();
                let mut lines: Vec<String> = b.bookmarks.iter().map(|f| format!("f\t{}", clean(f))).collect();
                lines.extend(b.pairs.iter().map(|p| format!("p\t{}\t{}\t{}", clean(&p.name), clean(&p.left), clean(&p.right))));
                lines.extend(b.recent.iter().map(|f| format!("r\t{}", clean(f))));
                lines.join("\n")
            }
            // bm kind(add|remove|add_pair|remove_pair|recent) args...
            "bm" => {
                let Some(path) = Bookmarks::default_path() else { return err("no settings folder") };
                let mut b = Bookmarks::load(&path);
                match arg(0) {
                    "add" => { b.add(arg(1)); }
                    "remove" => b.remove(arg(1)),
                    "add_pair" => { b.add_pair(arg(1), arg(2), arg(3)); }
                    "remove_pair" => b.pairs.retain(|p| p.name != arg(1)),
                    "recent" => b.push_recent(arg(1)),
                    _ => return err("unknown bookmark command"),
                }
                b.save(&path).map_or_else(err, |_| String::new())
            }
            // session_save leftCur leftTabs leftSorts rightCur rightTabs rightSorts
            "session_save" => match Session::default_path() {
                Some(p) => session_from_args(a).save(&p).map_or_else(err, |_| String::new()),
                None => err("no settings folder"),
            },
            // session_load home -> lines "L|R TAB current TAB path TAB sort"
            "session_load" => {
                let Some(s) = Session::default_path().and_then(|p| Session::load(&p)) else { return String::new() };
                session_lines(&s.sanitized(arg(0), is_restorable))
            }
            "sessions_list" => Sessions::default_path().map(|p| Sessions::load(&p)).unwrap_or_default().sessions.iter().map(|s| clean(&s.name)).collect::<Vec<_>>().join("\n"),
            // sessions op(put|get|remove|rename) name [args...]
            "sessions" => {
                let Some(path) = Sessions::default_path() else { return err("no settings folder") };
                let mut all = Sessions::load(&path);
                match arg(0) {
                    "put" => {
                        if !all.put(arg(1), &session_from_args(&a[2.min(a.len())..])) {
                            return err("That name cannot be used.");
                        }
                    }
                    "get" => {
                        return all.get(arg(1)).map(|s| session_lines(&s.sanitized(arg(2), is_restorable))).unwrap_or_default();
                    }
                    "remove" => all.remove(arg(1)),
                    "rename" => {
                        if !all.rename(arg(1), arg(2)) {
                            return err("That name cannot be used.");
                        }
                    }
                    _ => return err("unknown session command"),
                }
                all.save(&path).map_or_else(err, |_| String::new())
            }
            _ => err(format!("unknown command {cmd}")),
        }
    }
}

#[cfg(test)]
mod tests;
