//! Threads that help another one with work it waits for.
//!
//! Beside programs that keep every processor busy, a thread that is woken or
//! started waits for its turn: on Linux for milliseconds, on Windows for tens of
//! them, and a new one for up to seconds. So [`each`] and [`share`] never wait
//! for that. The thread that calls them goes through the work itself, piece after
//! piece, and whoever of the helpers gets a turn takes pieces too. In the end it
//! waits only for pieces that a helper is in the middle of.

#![deny(unsafe_code)]

pub mod crew;

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};

/// `work` for each number below `count`, by the calling thread and at most so
/// many `helpers`.
///
/// The helpers are the same for everybody: one that helps with much work turns
/// to other work between two pieces, so a long job does not keep them from a
/// short one. On Windows they work at the priority of the thread they help.
pub fn each(helpers: usize, count: usize, work: impl Fn(usize) + Sync) {
    if helpers == 0 || count < 2 {
        (0..count).for_each(work);
    } else {
        HELPERS.each(helpers, count, work);
    }
}

/// `build` for each of `items`, shared out like [`each`]. What it built comes in
/// the order of the items, whoever built what.
pub fn share<I: Sync, T: Send>(
    helpers: usize,
    items: &[I],
    build: impl Fn(&I) -> T + Sync,
) -> Vec<T> {
    if helpers == 0 || items.len() < 2 {
        items.iter().map(build).collect()
    } else {
        HELPERS.share(helpers, items, build)
    }
}

/// One for each processor but the caller's.
static HELPERS: LazyLock<Helpers> = LazyLock::new(|| {
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    Helpers::start(processors - 1)
});

/// Raises the calling thread above others on Windows, as the update is
/// (`product-host`): an update that waits for threads below it waits for all
/// that keeps the processors busy. Elsewhere a program may not raise a thread.
pub fn run_above_normal() {
    priority::set(priority::ABOVE_NORMAL);
}

/// Keeps the calling thread at the priority that it is given on Windows, for
/// one that builds for long at a time. Otherwise a thread that is woken goes
/// one or two above its own until it has used up its turn, some 30 ms, also if
/// it is lowered meanwhile: it then keeps the processor from an update that is
/// above it and ready.
pub fn run_without_boosts() {
    priority::without_boosts();
}

/// Puts the calling thread back at the priority it has now when it is dropped,
/// for a call into a library that lowers whoever calls it.
#[must_use]
pub struct KeepPriority(i32);

impl KeepPriority {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(priority::get())
    }
}

impl Drop for KeepPriority {
    fn drop(&mut self) {
        priority::set(self.0);
    }
}

/// Threads that wait for work to help with.
struct Helpers {
    waiting: Arc<Waiting>,
    count: usize,
}

/// The work helpers are asked to help with, once for each that may.
#[derive(Default)]
struct Waiting {
    jobs: Mutex<VecDeque<Arc<Job>>>,
    /// Whether there are any, for a helper to look at between two pieces.
    any: AtomicBool,
    came: Condvar,
}

/// Work that is shared out.
struct Job {
    /// Builds the next piece, and says whether there was one. It lives on the
    /// stack of the thread that shares, and as long as `state.open` or anybody
    /// is `inside`.
    piece: *const (dyn Fn() -> bool + Sync),
    /// Of the thread that shares.
    priority: i32,
    state: Mutex<State>,
    left: Condvar,
}

struct State {
    open: bool,
    inside: usize,
    panic: Option<Box<dyn Any + Send>>,
}

// SAFETY: `piece` is the only member that is not both already. What it points
// at is `Sync`, and outlives every use (`Job::help`, `Close`).
#[allow(unsafe_code)]
unsafe impl Send for Job {}
#[allow(unsafe_code)]
unsafe impl Sync for Job {}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Helpers {
    /// Starts `count` threads, or as many as the machine has to spare.
    fn start(count: usize) -> Self {
        let waiting = Arc::<Waiting>::default();
        let started = (0..count).map_while(|index| {
            let waiting = waiting.clone();
            std::thread::Builder::new()
                .name(format!("helper-{index}"))
                .spawn(move || waiting.help())
                .ok()
        });
        let count = started.count();
        Self { waiting, count }
    }

    fn share<I: Sync, T: Send>(
        &self,
        helpers: usize,
        items: &[I],
        build: impl Fn(&I) -> T + Sync,
    ) -> Vec<T> {
        let built: Vec<_> = items.iter().map(|_| Mutex::new(None)).collect();
        self.each(helpers, items.len(), |at| {
            let value = build(&items[at]);
            *lock(&built[at]) = Some(value);
        });
        let built = built.into_iter().map(Mutex::into_inner);
        built
            .map(|built| built.unwrap_or_else(PoisonError::into_inner))
            .map(|built| built.expect("every piece is built"))
            .collect()
    }

    fn each(&self, helpers: usize, count: usize, work: impl Fn(usize) + Sync) {
        let next = AtomicUsize::new(0);
        let piece = || {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at < count {
                work(at);
            }
            at < count
        };
        self.work(helpers.min(self.count).min(count - 1), &piece);
    }

    /// Calls `piece` until there are no more, with the help of so many.
    fn work(&self, helpers: usize, piece: &(dyn Fn() -> bool + Sync)) {
        let job = Arc::new(Job::new(piece));
        self.waiting.change(|jobs| {
            jobs.extend(std::iter::repeat_n(&job, helpers).cloned());
        });
        for _ in 0..helpers {
            self.waiting.came.notify_one();
        }
        let close = Close(&job);
        while piece() {}
        drop(close);
        if helpers > 0 {
            // Who did not get to it need not look.
            self.waiting
                .change(|jobs| jobs.retain(|waits| !Arc::ptr_eq(waits, &job)));
        }
        let panic = lock(&job.state).panic.take();
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
    }
}

impl Waiting {
    fn change(&self, change: impl FnOnce(&mut VecDeque<Arc<Job>>)) {
        let mut jobs = lock(&self.jobs);
        change(&mut jobs);
        self.any.store(!jobs.is_empty(), Ordering::Relaxed);
    }

    /// What a helper does, for good.
    fn help(&self) {
        run_without_boosts();
        run_above_normal();
        loop {
            let mut jobs = lock(&self.jobs);
            let job = loop {
                match jobs.pop_front() {
                    Some(job) => break job,
                    None => jobs = self.came.wait(jobs).unwrap_or_else(PoisonError::into_inner),
                }
            };
            self.any.store(!jobs.is_empty(), Ordering::Relaxed);
            drop(jobs);
            let more = job.help(|| self.any.load(Ordering::Relaxed));
            if more {
                self.change(|jobs| jobs.push_back(job));
            }
        }
    }
}

impl Job {
    #[allow(unsafe_code)]
    fn new<'a>(piece: &'a (dyn Fn() -> bool + Sync + 'a)) -> Self {
        // SAFETY: only the lifetime changes. `help` alone uses it, while the
        // job is open, and `Close` keeps `piece` borrowed until nobody does.
        let piece = unsafe {
            std::mem::transmute::<
                *const (dyn Fn() -> bool + Sync + 'a),
                *const (dyn Fn() -> bool + Sync + 'static),
            >(piece)
        };
        Self {
            piece,
            priority: priority::get(),
            state: Mutex::new(State {
                open: true,
                inside: 0,
                panic: None,
            }),
            left: Condvar::new(),
        }
    }

    /// Builds pieces until there are no more, or `others` wait for help after
    /// one of them. Returns whether there may be more.
    #[allow(unsafe_code)]
    fn help(&self, others: impl Fn() -> bool) -> bool {
        let mut state = lock(&self.state);
        if !state.open {
            return false;
        }
        state.inside += 1;
        drop(state);
        // Back above normal before it touches what other helpers wait for.
        let lowered = self.priority != priority::ABOVE_NORMAL;
        if lowered {
            priority::set(self.priority);
        }
        // SAFETY: the job was open and this thread is counted inside, so
        // `Close` waits for it below, and `piece` lives.
        let piece = unsafe { &*self.piece };
        let helped = catch_unwind(AssertUnwindSafe(|| {
            while piece() {
                if others() {
                    return true;
                }
            }
            false
        }));
        if lowered {
            priority::set(priority::ABOVE_NORMAL);
        }
        let mut state = lock(&self.state);
        state.inside -= 1;
        if state.inside == 0 {
            self.left.notify_all();
        }
        helped.unwrap_or_else(|panic| {
            state.panic = Some(panic);
            false
        })
    }
}

/// Lets nobody begin on a job any more and waits for those inside, also when a
/// piece of the sharing thread's panics.
struct Close<'a>(&'a Job);

impl Drop for Close<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.0.state);
        state.open = false;
        while state.inside > 0 {
            state = (self.0.left.wait(state)).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod priority {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, SetThreadPriorityBoost,
        THREAD_PRIORITY_ABOVE_NORMAL,
    };

    pub const ABOVE_NORMAL: i32 = THREAD_PRIORITY_ABOVE_NORMAL;

    pub fn get() -> i32 {
        // SAFETY: the current thread's pseudo-handle is always valid and is not
        // closed.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    /// A refusal leaves the thread as it is.
    pub fn set(priority: i32) {
        // SAFETY: as above.
        unsafe { SetThreadPriority(GetCurrentThread(), priority) };
    }

    /// A refusal leaves the thread as it is.
    pub fn without_boosts() {
        const DISABLED: i32 = 1;
        // SAFETY: as above.
        unsafe { SetThreadPriorityBoost(GetCurrentThread(), DISABLED) };
    }
}

/// Threads keep the priority they have.
#[cfg(not(windows))]
mod priority {
    pub const ABOVE_NORMAL: i32 = 0;

    pub fn get() -> i32 {
        ABOVE_NORMAL
    }

    pub fn set(_: i32) {}

    pub fn without_boosts() {}
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use std::sync::{Arc, Barrier, Mutex};
    use std::time::Duration;

    use super::Helpers;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn what_is_built_is_in_order_whoever_builds_it() {
        let helpers = Helpers::start(3);
        for count in [1, 2, 3, 100] {
            let items: Vec<usize> = (0..count).collect();
            let built = helpers.share(7, &items, |item| format!("{item}"));
            let wanted: Vec<_> = items.iter().map(usize::to_string).collect();
            assert_eq!(built, wanted);
        }
        assert_eq!(super::share(4, &[1, 2, 3], |item| item * 2), [2, 4, 6]);
        assert!(super::share(4, &[], |item: &u8| *item).is_empty());
        for count in [0, 1, 50] {
            let sum = AtomicUsize::new(0);
            super::each(3, count, |at| {
                sum.fetch_add(at + 1, Ordering::Relaxed);
            });
            assert_eq!(sum.into_inner(), count * (count + 1) / 2);
        }
    }

    /// A machine that gives the helpers no turn is one whose helpers are all
    /// held up: they are, in the middle of other work.
    #[test]
    fn who_shares_waits_for_no_helper_that_has_not_begun() {
        const HELPERS: usize = 2;
        let helpers = Arc::new(Helpers::start(HELPERS));
        let all_inside = Arc::new(Barrier::new(HELPERS + 2));
        let (release, released) = channel::<()>();
        let released = Mutex::new(released);
        let held = std::thread::spawn({
            let (helpers, all_inside) = (helpers.clone(), all_inside.clone());
            move || {
                helpers.share(HELPERS, &[(); HELPERS + 1], |()| {
                    all_inside.wait();
                    // Nothing is sent: this ends as the sender goes.
                    let _ = released.lock().unwrap().recv();
                })
            }
        });
        all_inside.wait();
        let (done, is_done) = channel();
        let alone = std::thread::spawn({
            let helpers = helpers.clone();
            move || done.send(helpers.share(HELPERS, &[1, 2, 3, 4], |item| item * 2))
        });
        let built = is_done.recv_timeout(LONG);
        drop(release);
        assert_eq!(built.as_deref(), Ok(&[2, 4, 6, 8][..]));
        alone.join().unwrap().unwrap();
        held.join().unwrap();
    }

    /// Both pieces of the short work must be built at once, so it needs a helper
    /// while long work goes on that has enough for every one.
    #[test]
    fn long_work_does_not_keep_the_helpers_from_short_work() {
        let helpers = Arc::new(Helpers::start(2));
        let begun = Arc::new(Barrier::new(4));
        let (end, ends) = channel::<()>();
        let ends = Mutex::new(ends);
        let long = std::thread::spawn({
            let (helpers, begun) = (helpers.clone(), begun.clone());
            move || {
                let pieces: Vec<usize> = (0..2_000_000).collect();
                helpers.share(2, &pieces, |piece| {
                    if *piece < 3 {
                        begun.wait();
                    }
                    let over = ends.lock().unwrap().try_recv().is_err_and(|error| {
                        matches!(error, std::sync::mpsc::TryRecvError::Disconnected)
                    });
                    if !over {
                        std::thread::sleep(Duration::from_micros(50));
                    }
                })
            }
        });
        begun.wait();
        let (met, meet) = (Arc::new(AtomicUsize::new(0)), Barrier::new(2));
        let (done, is_done) = channel();
        let short = std::thread::spawn({
            let (helpers, met) = (helpers.clone(), met.clone());
            move || {
                helpers.share(1, &[(), ()], |()| {
                    meet.wait();
                    met.fetch_add(1, Ordering::Relaxed);
                });
                done.send(()).unwrap();
            }
        });
        let short_is_done = is_done.recv_timeout(LONG);
        drop(end);
        assert_ne!(short_is_done, Err(RecvTimeoutError::Timeout));
        assert_eq!(met.load(Ordering::Relaxed), 2);
        short.join().unwrap();
        long.join().unwrap();
    }

    #[test]
    fn a_piece_that_panics_does_so_where_the_work_is_shared() {
        let helpers = Arc::new(Helpers::start(2));
        for bad in 0..3 {
            let both = Barrier::new(3);
            let helpers = helpers.clone();
            let shared = std::thread::spawn(move || {
                helpers.share(2, &[0, 1, 2], |piece| {
                    both.wait();
                    assert_ne!(*piece, bad, "a bad piece");
                })
            });
            assert!(shared.join().is_err());
        }
        assert_eq!(helpers.share(2, &[1, 2, 3], |item| item + 1), [2, 3, 4]);
    }
}
