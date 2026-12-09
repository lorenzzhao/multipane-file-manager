//! Bridge between the Kotlin/Compose front end and the core crates.
//!
//! `Engine` is plain Rust (testable on the host): folder listing in the shared sort order and a
//! task queue on `core_app::tasks`. The `jni` module wraps it in a few functions that pass text
//! (one line per item, fields separated by a tab) so the Kotlin side needs no generated bindings.

use core_app::listing::{compare_rows, Row};
use core_app::tasks::{spawn_worker, task_title, Msg, OpKind, TaskList, TaskState, TaskView};
use core_ops::{Conflict, OpError};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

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
pub fn list_dir(dir: &Path, column: usize, descending: bool) -> Result<Vec<ListedEntry>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let Ok(entry) = entry else { continue };
        let meta = entry.metadata().ok();
        let folder = meta.as_ref().is_some_and(|m| m.is_dir());
        out.push(ListedEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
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

/// The task queue: runs one job at a time on a worker thread.
#[derive(Default)]
pub struct Engine {
    tasks: TaskList<()>,
    running: Option<(u64, Receiver<Msg>)>,
}

impl Engine {
    pub fn submit(&mut self, kind: OpKind, sources: Vec<PathBuf>, dest: PathBuf) -> u64 {
        let title = task_title(kind, &sources, &dest);
        let job: core_app::tasks::Job = Box::new(move |cancel, progress| match kind {
            OpKind::Copy => core_ops::copy(&sources, &dest, Conflict::KeepBoth, cancel, progress),
            OpKind::Move => core_ops::move_items(&sources, &dest, Conflict::KeepBoth, cancel, progress),
            OpKind::Delete => core_ops::delete(&sources, cancel, progress),
            OpKind::Trash => Err(OpError::Invalid("This system has no trash.".into())),
        });
        let id = self.tasks.submit(&title, job, ());
        self.pump();
        id
    }

    pub fn cancel(&mut self, id: u64) {
        self.tasks.cancel(id);
    }

    /// Feeds worker messages into the list and starts the next waiting task; returns the views.
    pub fn poll(&mut self) -> Vec<TaskView> {
        self.pump();
        self.tasks.views()
    }

    fn pump(&mut self) {
        if let Some((id, rx)) = &self.running {
            let id = *id;
            let mut finished = false;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Msg::Progress(p) => self.tasks.apply_progress(id, &p),
                    Msg::Done(result) => {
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
}

/// One line per entry: `name TAB d|f TAB size TAB modified`.
pub fn encode_listing(entries: &[ListedEntry]) -> String {
    entries
        .iter()
        .map(|e| format!("{}\t{}\t{}\t{}", e.name.replace(['\t', '\n'], " "), if e.folder { 'd' } else { 'f' }, e.size, e.modified.unwrap_or(0)))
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
            format!("{}\t{}\t{:.3}\t{}\t{}", v.id, state, v.fraction, v.title.replace('\t', " "), v.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mpfm-bridge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn listing_puts_folders_first_and_sorts_by_name() {
        let d = temp("list");
        std::fs::create_dir(d.join("zeta")).unwrap();
        std::fs::write(d.join("b.txt"), "12345").unwrap();
        std::fs::write(d.join("A.txt"), "1").unwrap();
        let names: Vec<_> = list_dir(&d, 0, false).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["zeta", "A.txt", "b.txt"]);
        let by_size: Vec<_> = list_dir(&d, 1, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(by_size, ["zeta", "b.txt", "A.txt"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_copy_runs_through_the_queue() {
        let d = temp("copy");
        std::fs::write(d.join("f.txt"), "hello").unwrap();
        std::fs::create_dir(d.join("out")).unwrap();
        let mut engine = Engine::default();
        let id = engine.submit(OpKind::Copy, vec![d.join("f.txt")], d.join("out"));
        let start = Instant::now();
        loop {
            let views = engine.poll();
            let v = views.iter().find(|v| v.id == id).unwrap();
            if !v.state.is_active() {
                assert_eq!(v.state, TaskState::Done);
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "copy did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(std::fs::read_to_string(d.join("out/f.txt")).unwrap(), "hello");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn encoding_has_one_line_per_item() {
        let e = vec![ListedEntry { name: "a\tb".into(), folder: false, size: 3, modified: Some(7) }];
        assert_eq!(encode_listing(&e), "a b\tf\t3\t7");
    }
}
