//! The threads that make relief, for every scene and every loose piece.

use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

/// At least three threads (two chunks after a shot side by side) and up to
/// half the machine's processors (capped at eight) so small-voxel relief keeps
/// up without starving the game.
fn worker_count() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| {
        std::thread::available_parallelism().map_or(3, |cores| (cores.get() / 2).clamp(3, 8))
    })
}

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    more: Condvar,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hand the threads a job, before those that wait if it is `urgent`.
fn work(job: Job, urgent: bool) {
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let queue = Arc::new(Queue::default());
        for _ in 0..worker_count() {
            let queue = Arc::clone(&queue);
            let worker = move || loop {
                let mut jobs = lock(&queue.jobs);
                let job = loop {
                    match jobs.pop_front() {
                        Some(job) => break job,
                        None => {
                            jobs = (queue.more.wait(jobs)).unwrap_or_else(PoisonError::into_inner);
                        }
                    }
                };
                drop(jobs);
                job();
            };
            let thread = std::thread::Builder::new().name("rusty-relief".to_owned());
            // Without one, cubes stay plain.
            let _ = thread.spawn(worker);
        }
        queue
    });
    let mut jobs = lock(&queue.jobs);
    match urgent {
        true => jobs.push_front(job),
        false => jobs.push_back(job),
    }
    drop(jobs);
    queue.more.notify_one();
}

/// What `make` makes of each of `items`, on the threads and this one, however
/// busy they are.
pub fn make_relief<I, T>(items: Vec<I>, make: impl Fn(&I) -> T + Send + Sync + 'static) -> Vec<T>
where
    I: Send + Sync + 'static,
    T: Send + 'static,
{
    fn run<I, T>(
        (items, make, next): &(Vec<I>, impl Fn(&I) -> T, AtomicUsize),
        done: &Sender<(usize, T)>,
    ) {
        while let Some((at, item)) = {
            let at = next.fetch_add(1, Ordering::Relaxed);
            items.get(at).map(|item| (at, item))
        } {
            let _ = done.send((at, make(item)));
        }
    }
    let count = items.len();
    let shared = Arc::new((items, make, AtomicUsize::new(0)));
    let (done, finished) = channel();
    for _ in 1..count.min(worker_count() + 1) {
        let (shared, done) = (Arc::clone(&shared), done.clone());
        work(Box::new(move || run(&shared, &done)), true);
    }
    run(&shared, &done);
    drop(done);
    let mut made: Vec<_> = finished.iter().take(count).collect();
    made.sort_by_key(|(at, _)| *at);
    made.into_iter().map(|(_, made)| made).collect()
}

/// Something asked of the threads. Dropped, it is given up: it is not made if
/// it was not begun, and is never taken in.
#[derive(Debug)]
pub struct Asked {
    job: u64,
    _wanted: Arc<()>,
}

impl Asked {
    pub fn is(&self, job: u64) -> bool {
        self.job == job
    }
}

/// What one asker has the threads make, taken in where a session's tape can
/// say when.
#[derive(Debug)]
pub struct ReliefWork<T> {
    asked: u64,
    /// Those not taken in, given up or not.
    out: BTreeSet<u64>,
    done: Sender<(u64, Option<T>)>,
    finished: Receiver<(u64, Option<T>)>,
    early: Vec<(u64, Option<T>)>,
}

impl<T> Default for ReliefWork<T> {
    fn default() -> Self {
        let (done, finished) = channel();
        Self {
            asked: 0,
            out: BTreeSet::new(),
            done,
            finished,
            early: Vec::new(),
        }
    }
}

impl<T: Send + 'static> ReliefWork<T> {
    /// Have a thread `make` something, before what waits if it is `urgent`.
    pub fn ask(&mut self, urgent: bool, make: impl FnOnce() -> T + Send + 'static) -> Asked {
        self.asked += 1;
        let (job, wanted) = (self.asked, Arc::new(()));
        self.out.insert(job);
        let (done, still): (_, Weak<()>) = (self.done.clone(), Arc::downgrade(&wanted));
        let job_done = move || {
            // Its end is told of whether or not it was given up: a replay waits
            // for all that came in when it was recorded.
            let made = still.upgrade().is_some().then(make);
            // Its asker may be gone.
            let _ = done.send((job, made));
        };
        work(Box::new(job_done), urgent);
        Asked {
            job,
            _wanted: wanted,
        }
    }

    /// What was made since the last call, by its job, once all of `first` is,
    /// or after `at_most`.
    pub fn take_in<'a>(
        &mut self,
        first: impl IntoIterator<Item = &'a Asked>,
        at_most: Duration,
    ) -> Vec<(u64, T)> {
        if self.out.is_empty() {
            return Vec::new();
        }
        if !runtime_replay::answers() {
            let mut first: BTreeSet<u64> = first.into_iter().map(|asked| asked.job).collect();
            first.retain(|job| self.out.contains(job));
            for (job, _) in &self.early {
                first.remove(job);
            }
            let until = Instant::now() + at_most;
            while !first.is_empty() {
                let left = until.saturating_duration_since(Instant::now());
                let Ok(made) = self.finished.recv_timeout(left) else {
                    break;
                };
                first.remove(&made.0);
                self.early.push(made);
            }
        }
        let arrived =
            runtime_replay::arrivals("relief", &self.finished, &mut self.early, |(job, _)| *job);
        for (job, _) in &arrived {
            self.out.remove(job);
        }
        (arrived.into_iter())
            .filter_map(|(job, made)| Some((job, made?)))
            .collect()
    }
}
