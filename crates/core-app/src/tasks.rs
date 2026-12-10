//! The task queue of a pair of panes, without any user interface.
//!
//! Copy, move, delete, trash and archive tasks of one pair run one after another; the others wait.
//! `TaskList` holds the state (waiting, running, finished, progress); a front end runs the job of
//! the task it gets from `take_next` on `spawn_worker`, feeds the progress back and finishes the
//! task. Each task carries a front-end payload `P` (windows, callbacks).

use core_ops::{OpError, Progress, Summary};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Finished tasks stay in the list (newest last) up to this many.
pub const KEEP_FINISHED: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskState {
    Waiting,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_active(self) -> bool {
        matches!(self, TaskState::Waiting | TaskState::Running)
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskState::Waiting => "Waiting",
            TaskState::Running => "Running",
            TaskState::Done => "Done",
            TaskState::Failed => "Failed",
            TaskState::Cancelled => "Cancelled",
        }
    }
}

/// The kind of file operation a task performs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpKind {
    Copy,
    Move,
    Delete,
    Trash,
}

impl OpKind {
    /// 0 copy, 1 move, 2 delete, 3 trash (the codes of the text interface of a front end).
    pub fn from_code(code: u8) -> OpKind {
        match code {
            0 => OpKind::Copy,
            1 => OpKind::Move,
            3 => OpKind::Trash,
            _ => OpKind::Delete,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            OpKind::Copy => "Copying",
            OpKind::Move => "Moving",
            OpKind::Delete => "Deleting",
            OpKind::Trash => "Moving to trash",
        }
    }
}

/// "Copying 3 items to docs", "Moving report.txt to docs", "Moving to trash 2 items".
pub fn task_title(kind: OpKind, sources: &[PathBuf], dest: &Path) -> String {
    let name = |p: &Path| p.file_name().map_or_else(|| p.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
    let what = match sources {
        [one] => name(one),
        many => format!("{} items", many.len()),
    };
    match kind {
        OpKind::Copy | OpKind::Move => format!("{} {what} to {}", kind.title(), name(dest)),
        _ => format!("{} {what}", kind.title()),
    }
}

/// Work for the worker thread: gets the cancel flag and a progress callback.
pub type Job = Box<dyn FnOnce(&AtomicBool, &mut dyn FnMut(&Progress)) -> Result<Summary, OpError> + Send>;

pub enum Msg {
    Progress(Progress),
    Done(Result<Summary, OpError>),
}

/// Runs `job` on a worker thread; its (throttled) progress and its result arrive on the channel.
pub fn spawn_worker(job: Job, cancel: Arc<AtomicBool>) -> mpsc::Receiver<Msg> {
    let (tx, rx) = mpsc::channel::<Msg>();
    std::thread::spawn(move || {
        let mut last_sent = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
        let mut report = |p: &Progress| {
            // Throttle: at most ~20 updates per second.
            if last_sent.elapsed() >= Duration::from_millis(50) {
                last_sent = Instant::now();
                let _ = tx.send(Msg::Progress(p.clone()));
            }
        };
        let result = job(&cancel, &mut report);
        let _ = tx.send(Msg::Done(result));
    });
    rx
}

/// What the queue view shows about a task.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskView {
    pub id: u64,
    pub title: String,
    pub state: TaskState,
    pub fraction: f64,
    pub text: String,
}

pub struct Task<P> {
    pub id: u64,
    pub title: String,
    pub state: TaskState,
    pub fraction: f64,
    pub text: String,
    /// The item being worked on, once known.
    pub current: String,
    pub cancel: Arc<AtomicBool>,
    job: Option<Job>,
    pub payload: P,
}

/// What `cancel` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cancel {
    /// A waiting task was dropped (it is now `Cancelled`).
    Dropped,
    /// A running task was asked to stop; it ends with `OpError::Cancelled`.
    Requested,
    Ignored,
}

pub struct TaskList<P> {
    tasks: Vec<Task<P>>,
    next_id: u64,
}

impl<P> Default for TaskList<P> {
    fn default() -> Self {
        TaskList { tasks: Vec::new(), next_id: 1 }
    }
}

impl<P> TaskList<P> {
    /// Waiting and running tasks.
    pub fn active_count(&self) -> usize {
        self.tasks.iter().filter(|t| t.state.is_active()).count()
    }

    pub fn views(&self) -> Vec<TaskView> {
        self.tasks
            .iter()
            .map(|t| TaskView { id: t.id, title: t.title.clone(), state: t.state, fraction: t.fraction, text: t.text.clone() })
            .collect()
    }

    pub fn get(&self, id: u64) -> Option<&Task<P>> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Task<P>> {
        self.tasks.iter_mut().find(|t| t.id == id)
    }

    /// Adds a waiting task.
    pub fn submit(&mut self, title: &str, job: Job, payload: P) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(Task {
            id,
            title: title.to_owned(),
            state: TaskState::Waiting,
            fraction: 0.0,
            text: String::new(),
            current: String::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            job: Some(job),
            payload,
        });
        id
    }

    /// Cancels a task: a waiting one is dropped, a running one is asked to stop.
    pub fn cancel(&mut self, id: u64) -> Cancel {
        let Some(task) = self.get_mut(id) else { return Cancel::Ignored };
        match task.state {
            TaskState::Waiting => {
                task.state = TaskState::Cancelled;
                task.job = None;
                Cancel::Dropped
            }
            TaskState::Running => {
                task.cancel.store(true, Ordering::Relaxed);
                Cancel::Requested
            }
            _ => Cancel::Ignored,
        }
    }

    /// Starts the oldest waiting task unless one is running: marks it running and hands out its
    /// job and cancel flag.
    pub fn take_next(&mut self) -> Option<(u64, Job, Arc<AtomicBool>)> {
        if self.tasks.iter().any(|t| t.state == TaskState::Running) {
            return None;
        }
        let task = self.tasks.iter_mut().find(|t| t.state == TaskState::Waiting)?;
        let job = task.job.take()?;
        task.state = TaskState::Running;
        Some((task.id, job, task.cancel.clone()))
    }

    /// Updates fraction, text and current item of a running task from a progress report.
    pub fn apply_progress(&mut self, id: u64, p: &Progress) {
        let Some(task) = self.get_mut(id) else { return };
        if p.bytes_total > 0 {
            task.fraction = (p.bytes_done as f64 / p.bytes_total as f64).clamp(0.0, 1.0);
        } else if p.items_total > 0 {
            task.fraction = (p.items_done as f64 / p.items_total as f64).clamp(0.0, 1.0);
        }
        if p.items_total > 0 {
            task.text = format!("{} / {} items", p.items_done, p.items_total);
        } else if p.items_done > 0 {
            task.text = format!("{} items", p.items_done);
        }
        if !p.current.as_os_str().is_empty() {
            task.current = p.current.to_string_lossy().into_owned();
        }
    }

    /// Records the end of a task, keeps only the newest finished tasks, and with `auto_clear`
    /// drops a successful one at once. Returns its final state.
    pub fn finish(&mut self, id: u64, result: &Result<Summary, OpError>, auto_clear: bool) -> Option<TaskState> {
        let task = self.get_mut(id)?;
        task.state = match result {
            Ok(_) => TaskState::Done,
            Err(OpError::Cancelled) => TaskState::Cancelled,
            Err(_) => TaskState::Failed,
        };
        if task.state == TaskState::Done {
            task.fraction = 1.0;
        }
        let state = task.state;
        let finished = self.tasks.iter().filter(|t| !t.state.is_active()).count();
        if finished > KEEP_FINISHED {
            let mut drop = finished - KEEP_FINISHED;
            self.tasks.retain(|t| {
                if drop > 0 && !t.state.is_active() {
                    drop -= 1;
                    false
                } else {
                    true
                }
            });
        }
        if auto_clear && state == TaskState::Done {
            self.tasks.retain(|t| t.id != id);
        }
        Some(state)
    }

    /// Removes the tasks that finished successfully (failed and cancelled ones stay).
    pub fn clear_done(&mut self) {
        self.tasks.retain(|t| t.state != TaskState::Done);
    }

    /// Removes finished tasks from the list.
    pub fn clear_finished(&mut self) {
        self.tasks.retain(|t| t.state.is_active());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_job() -> Job {
        Box::new(|_, _| Ok(Summary::default()))
    }

    #[test]
    fn titles_name_the_item_count_and_the_destination() {
        let one = [PathBuf::from("/a/report.txt")];
        let two = [PathBuf::from("/a/x"), PathBuf::from("/a/y")];
        assert_eq!(task_title(OpKind::Copy, &two, Path::new("/b/docs")), "Copying 2 items to docs");
        assert_eq!(task_title(OpKind::Move, &one, Path::new("/b/docs")), "Moving report.txt to docs");
        assert_eq!(task_title(OpKind::Trash, &two, Path::new("")), "Moving to trash 2 items");
        assert_eq!(task_title(OpKind::Delete, &one, Path::new("")), "Deleting report.txt");
    }

    #[test]
    fn tasks_run_one_after_another() {
        let mut list: TaskList<()> = TaskList::default();
        let (a, b) = (list.submit("a", ok_job(), ()), list.submit("b", ok_job(), ()));
        assert_eq!(list.active_count(), 2);
        let (first, _, _) = list.take_next().unwrap();
        assert_eq!(first, a);
        assert!(list.take_next().is_none(), "a is still running");
        list.finish(a, &Ok(Summary::default()), false);
        assert_eq!(list.take_next().unwrap().0, b);
    }

    #[test]
    fn cancelling_drops_a_waiting_task_and_asks_a_running_one() {
        let mut list: TaskList<()> = TaskList::default();
        let (a, b) = (list.submit("a", ok_job(), ()), list.submit("b", ok_job(), ()));
        list.take_next();
        assert_eq!(list.cancel(b), Cancel::Dropped);
        assert_eq!(list.get(b).unwrap().state, TaskState::Cancelled);
        assert_eq!(list.cancel(a), Cancel::Requested);
        assert!(list.get(a).unwrap().cancel.load(Ordering::Relaxed));
        assert_eq!(list.cancel(b), Cancel::Ignored);
        assert_eq!(list.cancel(99), Cancel::Ignored);
        assert!(list.take_next().is_none(), "the cancelled task never starts");
    }

    #[test]
    fn finishing_maps_the_result_and_trims_old_tasks() {
        let mut list: TaskList<()> = TaskList::default();
        let failed = list.submit("f", ok_job(), ());
        list.take_next();
        assert_eq!(list.finish(failed, &Err(OpError::Invalid("x".into())), false), Some(TaskState::Failed));
        let stopped = list.submit("c", ok_job(), ());
        list.take_next();
        assert_eq!(list.finish(stopped, &Err(OpError::Cancelled), false), Some(TaskState::Cancelled));
        for _ in 0..KEEP_FINISHED + 5 {
            let id = list.submit("d", ok_job(), ());
            list.take_next();
            assert_eq!(list.finish(id, &Ok(Summary::default()), false), Some(TaskState::Done));
        }
        assert_eq!(list.views().len(), KEEP_FINISHED);
        assert!(list.views().iter().all(|v| v.title == "d"), "the oldest ones were dropped");
    }

    #[test]
    fn auto_clear_removes_only_successful_tasks() {
        let mut list: TaskList<()> = TaskList::default();
        let ok = list.submit("ok", ok_job(), ());
        list.take_next();
        list.finish(ok, &Ok(Summary::default()), true);
        assert!(list.views().is_empty());
        let bad = list.submit("bad", ok_job(), ());
        list.take_next();
        list.finish(bad, &Err(OpError::Invalid("x".into())), true);
        assert_eq!(list.views().len(), 1);
        list.clear_done();
        assert_eq!(list.views().len(), 1);
        list.clear_finished();
        assert!(list.views().is_empty());
    }

    #[test]
    fn progress_sets_fraction_text_and_current_item() {
        let mut list: TaskList<()> = TaskList::default();
        let id = list.submit("t", ok_job(), ());
        list.take_next();
        list.apply_progress(id, &Progress { items_done: 1, items_total: 4, bytes_done: 0, bytes_total: 0, current: PathBuf::from("/x/f") });
        let task = list.get(id).unwrap();
        assert_eq!((task.fraction, task.text.as_str(), task.current.as_str()), (0.25, "1 / 4 items", "/x/f"));
        list.apply_progress(id, &Progress { items_done: 2, items_total: 4, bytes_done: 50, bytes_total: 100, current: PathBuf::new() });
        let task = list.get(id).unwrap();
        assert_eq!((task.fraction, task.current.as_str()), (0.5, "/x/f"), "bytes win, the item stays");
    }
}
