//! The threads that make relief, for every scene and every loose piece.

use std::cmp::Ordering as CmpOrdering;
use std::collections::{BTreeSet, BinaryHeap};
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

/// Queue size at which abandoned jobs (whose `Asked` handle was dropped) are
/// swept out so fast movement never piles up stale closures.
const PRUNE_THRESHOLD: usize = 128;

type Job = Box<dyn FnOnce() + Send>;

struct QueuedJob {
    /// Lower priority runs first (`0` for urgent/edit jobs, distance-ranked
    /// values for streaming relief chunks).
    priority: u64,
    /// Monotonic insertion sequence for FIFO tie-breaking within equal priority.
    seq: u64,
    /// Optional liveness probe for pruning dropped jobs without running them.
    alive: Option<Weak<()>>,
    job: Job,
}

impl PartialEq for QueuedJob {
    fn eq(&self, other: &Self) -> bool {
        (self.priority, self.seq) == (other.priority, other.seq)
    }
}

impl Eq for QueuedJob {}

impl PartialOrd for QueuedJob {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for QueuedJob {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Reverse order: `BinaryHeap` is a max-heap, so lower `(priority, seq)`
        // pops first.
        (other.priority, other.seq).cmp(&(self.priority, self.seq))
    }
}

#[derive(Default)]
struct Pending {
    heap: BinaryHeap<QueuedJob>,
    seq: u64,
}

impl Pending {
    /// Remove abandoned jobs whose asker already dropped their `Asked` token,
    /// returning them so their lightweight cancellation notifications run
    /// outside the queue lock.
    fn drain_abandoned(&mut self) -> Vec<Job> {
        let mut stale = Vec::new();
        let mut kept = BinaryHeap::with_capacity(self.heap.len());
        for entry in self.heap.drain() {
            if entry
                .alive
                .as_ref()
                .is_some_and(|weak| weak.strong_count() == 0)
            {
                stale.push(entry.job);
            } else {
                kept.push(entry);
            }
        }
        self.heap = kept;
        stale
    }
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Pending>,
    more: Condvar,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hand the threads a job at `priority` (lower runs sooner; `0` is urgent).
fn work(job: Job, priority: u64, alive: Option<Weak<()>>) {
    static QUEUE: OnceLock<Arc<Queue>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let queue = Arc::new(Queue::default());
        for _ in 0..worker_count() {
            let queue = Arc::clone(&queue);
            let worker = move || loop {
                let mut pending = lock(&queue.jobs);
                let job = loop {
                    match pending.heap.pop() {
                        Some(entry) => break entry.job,
                        None => {
                            pending =
                                (queue.more.wait(pending)).unwrap_or_else(PoisonError::into_inner);
                        }
                    }
                };
                drop(pending);
                job();
            };
            let thread = std::thread::Builder::new().name("rusty-relief".to_owned());
            // Without one, cubes stay plain.
            let _ = thread.spawn(worker);
        }
        queue
    });
    let mut pending = lock(&queue.jobs);
    let stale = if pending.heap.len() >= PRUNE_THRESHOLD {
        pending.drain_abandoned()
    } else {
        Vec::new()
    };
    let seq = pending.seq;
    pending.seq += 1;
    pending.heap.push(QueuedJob {
        priority,
        seq,
        alive,
        job,
    });
    drop(pending);
    queue.more.notify_one();
    // Notify any pruned abandoned jobs so replay/out-sets stay balanced
    // without doing meshing work (`still.upgrade()` is already `None`).
    for cancelled in stale {
        cancelled();
    }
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
        work(Box::new(move || run(&shared, &done)), 0, None);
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
        self.ask_prioritized(if urgent { 0 } else { u64::MAX / 2 }, make)
    }

    /// Have a thread `make` something at `priority` (lower runs sooner; `0` is
    /// urgent).
    pub fn ask_prioritized(
        &mut self,
        priority: u64,
        make: impl FnOnce() -> T + Send + 'static,
    ) -> Asked {
        self.asked += 1;
        let (job, wanted) = (self.asked, Arc::new(()));
        self.out.insert(job);
        let (done, still): (_, Weak<()>) = (self.done.clone(), Arc::downgrade(&wanted));
        let alive = Weak::clone(&still);
        let job_done = move || {
            // Its end is told of whether or not it was given up: a replay waits
            // for all that came in when it was recorded.
            let made = still.upgrade().is_some().then(make);
            // Its asker may be gone.
            let _ = done.send((job, made));
        };
        work(Box::new(job_done), priority, Some(alive));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritized_queue_runs_closer_jobs_before_distant_ones_and_skips_dropped() {
        // Verify ordering directly on `Pending` without racing global worker threads.
        let mut pending = Pending::default();
        let live = Arc::new(());
        let dead = Arc::new(());
        let dead_weak = Arc::downgrade(&dead);
        drop(dead);

        let order = Arc::new(Mutex::new(Vec::new()));
        let push =
            |pending: &mut Pending, prio: u64, tag: &'static str, alive: Option<Weak<()>>| {
                let seq = pending.seq;
                pending.seq += 1;
                let out = Arc::clone(&order);
                pending.heap.push(QueuedJob {
                    priority: prio,
                    seq,
                    alive,
                    job: Box::new(move || lock(&out).push(tag)),
                });
            };

        push(&mut pending, 500, "far", Some(Arc::downgrade(&live)));
        push(&mut pending, 10, "near", Some(Arc::downgrade(&live)));
        push(&mut pending, 0, "urgent", Some(Arc::downgrade(&live)));
        push(&mut pending, 10, "near-second", Some(Arc::downgrade(&live)));
        push(&mut pending, 5, "abandoned", Some(dead_weak));

        let pruned = pending.drain_abandoned();
        assert_eq!(pruned.len(), 1);
        while let Some(entry) = pending.heap.pop() {
            (entry.job)();
        }
        assert_eq!(*lock(&order), vec!["urgent", "near", "near-second", "far"]);
    }
}
