//! A few threads that do many short pieces of work together, one after another.
//!
//! What asks for some hundred of them in a row, tens of microseconds each, cannot
//! have its threads fall asleep in between: they would take longer to wake than
//! to do their part. So they look out for the next for a while before they sleep.
//!
//! Nor may any of them give its processor away while it waits. Rayon's do
//! (`std::thread::yield_now`), and on Windows that hands it to any other program
//! that is ready, also one of a lower priority, for as long as that one's turn
//! lasts: beside programs that keep every processor busy, each short piece then
//! took milliseconds.

use std::cell::{RefCell, UnsafeCell};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::lock;

/// How long a thread of a crew looks out for more work before it sleeps.
const LOOKS_OUT: Duration = Duration::from_millis(1);
/// How long who leads waits for a thread in the middle of its part before it lets
/// others have its processor: that thread may be waiting for it.
const HOLDS_ON: Duration = Duration::from_millis(2);
/// Looks between two at the clock.
const LOOKS: u32 = 64;

/// Threads that work for whoever leads them.
pub struct Crew {
    board: Arc<Board>,
    helpers: usize,
    turn: Mutex<()>,
}

/// Who leads a crew on this thread, unless in the middle of work it does together
/// with it.
type Led = Option<(Arc<Board>, usize)>;

thread_local! {
    static LED: RefCell<Led> = const { RefCell::new(None) };
}

/// Has the thread lead this from its drop on, also if work panics.
struct Leads(Led);

impl Drop for Leads {
    fn drop(&mut self) {
        LED.set(self.0.take());
    }
}

impl Crew {
    /// Starts `helpers` threads, or as many as the machine has to spare. They run
    /// for good, above others on Windows ([`crate::run_above_normal`]).
    pub fn start(name: &str, helpers: usize) -> Self {
        let board = Arc::<Board>::default();
        let started = (1..=helpers).map_while(|hand| {
            let board = board.clone();
            std::thread::Builder::new()
                .name(format!("{name}-{hand}"))
                .spawn(move || board.help(hand))
                .ok()
        });
        let helpers = started.count();
        let turn = Mutex::default();
        Self {
            board,
            helpers,
            turn,
        }
    }

    /// Does `work` with the crew at hand for what it does [`together`]. Those who
    /// would lead it at once take turns.
    pub fn lead<T>(&self, work: impl FnOnce() -> T) -> T {
        let _turn = lock(&self.turn);
        let led = Some((self.board.clone(), self.helpers));
        let _leads = Leads(LED.replace(led));
        work()
    }
}

/// How many threads at most do something [`together`] with this one, itself
/// among them.
pub fn hands() -> usize {
    LED.with_borrow(|led| led.as_ref().map_or(1, |(_, helpers)| helpers + 1))
}

/// Calls `work` on this thread, and at the same time on each of the crew that it
/// leads which gets a turn before this one is through, each with a number of its
/// own below [`hands`]; this one's is 0. So `work` is to go on until nothing is
/// left to do. Without a crew this thread does all of it, as it does what is
/// asked for in the middle of such work.
pub fn together(work: impl Fn(usize) + Sync) {
    let led = Leads(LED.take());
    match &led.0 {
        Some((board, helpers)) if *helpers > 0 => board.show(&work),
        _ => work(0),
    }
}

/// `build` for each of `items`, done [`together`], `least` of them at a time or
/// more. What it built comes in the order of the items.
pub fn build<I: Sync, T: Send>(
    items: &[I],
    least: usize,
    build: impl Fn(&I) -> T + Sync,
) -> Vec<T> {
    /// Pieces for each thread, so that one which comes late takes fewer.
    const PIECES: usize = 4;
    let piece = items.len().div_ceil(hands() * PIECES).max(least).max(1);
    if hands() < 2 || items.len() <= piece {
        return items.iter().map(build).collect();
    }
    let next = AtomicUsize::new(0);
    let built = Mutex::new(Vec::new());
    together(|_| loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some(items) = items.chunks(piece).nth(at) else {
            break;
        };
        let done: Vec<T> = items.iter().map(&build).collect();
        lock(&built).push((at, done));
    });
    let mut built = built.into_inner().unwrap_or_else(PoisonError::into_inner);
    built.sort_unstable_by_key(|(at, _)| *at);
    built.into_iter().flat_map(|(_, done)| done).collect()
}

/// Sorts `items`, each part of them [`together`].
pub fn sort<T: Ord + Send>(items: &mut [T]) {
    /// So few are sorted before another thread has begun.
    const LEAST: usize = 1024;
    let part = items.len().div_ceil(hands()).max(LEAST);
    if items.len() > part {
        let parts: Vec<_> = items.chunks_mut(part).map(Mutex::new).collect();
        let next = AtomicUsize::new(0);
        together(|_| {
            while let Some(part) = parts.get(next.fetch_add(1, Ordering::Relaxed)) {
                lock(part).sort_unstable();
            }
        });
    }
    // This one finds the parts that are in order, and only merges them.
    items.sort();
}

type Work = dyn Fn(usize) + Sync;

/// Where who leads shows what is to be done.
#[derive(Default)]
struct Board {
    /// The number of the work, whether it is still open to who has not begun
    /// ([`OPEN`]), and how many are at it ([`INSIDE`]).
    gate: AtomicUsize,
    /// The work. It lives as long as it is open or anybody is inside, and only
    /// who leads writes it, while neither is so.
    work: UnsafeCell<Option<*const Work>>,
    panic: Mutex<Option<Box<dyn std::any::Any + Send>>>,
    /// How many fell asleep since they were last woken.
    asleep: AtomicUsize,
    sleep: Mutex<()>,
    woken: Condvar,
}

const INSIDE: usize = 0xff;
const OPEN: usize = 0x100;
const NUMBER: usize = 0x200;

// SAFETY: `work` is the only member that is not both already. The gate orders
// all that touches it (`Board::show`, `Board::enter`), and what it points at is
// `Sync`.
#[allow(unsafe_code)]
unsafe impl Send for Board {}
#[allow(unsafe_code)]
unsafe impl Sync for Board {}

/// Looks that somebody takes one after another, and since when.
#[derive(Default)]
struct Looks {
    count: u32,
    since: Option<Instant>,
}

impl Looks {
    /// Counts one more. Whether they have gone on for longer than `time`.
    fn longer_than(&mut self, time: Duration) -> bool {
        std::hint::spin_loop();
        self.count = (self.count + 1) % LOOKS;
        self.count == 0 && self.since.get_or_insert_with(Instant::now).elapsed() > time
    }
}

impl Board {
    /// Has the crew do `work` with the calling thread, which leads it.
    #[allow(unsafe_code)]
    fn show<'a>(&self, work: &'a (dyn Fn(usize) + Sync + 'a)) {
        // SAFETY: only the lifetime changes. Whoever uses it is inside, and
        // `close` waits for them before `work`'s borrow ends: nothing between
        // the two unwinds.
        let shown = unsafe {
            std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + 'a),
                *const (dyn Fn(usize) + Sync + 'static),
            >(work)
        };
        // SAFETY: the last work was closed and nobody was left inside it, and
        // one thread at a time leads (`Crew::turn`).
        unsafe { *self.work.get() = Some(shown) };
        let gate = self.gate.load(Ordering::SeqCst);
        (self.gate).store(gate.wrapping_add(NUMBER) | OPEN, Ordering::SeqCst);
        if self.asleep.swap(0, Ordering::SeqCst) > 0 {
            drop(lock(&self.sleep));
            self.woken.notify_all();
        }
        let own = catch_unwind(AssertUnwindSafe(|| work(0)));
        self.close();
        let others = lock(&self.panic).take();
        if let Some(panic) = own.err().or(others) {
            resume_unwind(panic);
        }
    }

    /// Lets nobody begin any more and waits for those inside.
    fn close(&self) {
        let gate = &self.gate;
        let mut inside = gate.fetch_and(!OPEN, Ordering::SeqCst) & INSIDE;
        let mut looks = Looks::default();
        while inside > 0 {
            if looks.longer_than(HOLDS_ON) {
                std::thread::yield_now();
            }
            inside = gate.load(Ordering::SeqCst) & INSIDE;
        }
    }

    /// Waits for work with another number than `last`. Returns its number.
    fn enter(&self, last: usize) -> usize {
        let fresh = |gate: usize| gate & OPEN != 0 && gate / NUMBER != last;
        let mut looks = Looks::default();
        loop {
            let gate = self.gate.load(Ordering::SeqCst);
            if fresh(gate) {
                let entered =
                    self.gate
                        .compare_exchange(gate, gate + 1, Ordering::SeqCst, Ordering::SeqCst);
                if entered.is_ok() {
                    return gate / NUMBER;
                }
            } else if looks.longer_than(LOOKS_OUT) {
                let sleep = lock(&self.sleep);
                self.asleep.fetch_add(1, Ordering::SeqCst);
                // Who shows work after this look wakes it. That work is often
                // over before it is awake, so it looks out for the next again.
                if !fresh(self.gate.load(Ordering::SeqCst)) {
                    drop(self.woken.wait(sleep));
                }
                looks = Looks::default();
            }
        }
    }

    /// What a thread of the crew does, for good.
    #[allow(unsafe_code)]
    fn help(&self, hand: usize) {
        crate::run_above_normal();
        let mut last = 0;
        loop {
            last = self.enter(last);
            // SAFETY: it is inside, so the work is there and stays.
            let work = unsafe { (*self.work.get()).map(|work| &*work) };
            let done = catch_unwind(AssertUnwindSafe(|| {
                if let Some(work) = work {
                    work(hand);
                }
            }));
            if let Err(panic) = done {
                *lock(&self.panic) = Some(panic);
            }
            self.gate.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;
    use std::sync::Barrier;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    /// A crew that has long gone to sleep, one that still looks out, and none.
    #[test]
    fn what_a_crew_builds_and_sorts_is_as_one_thread_would() {
        let items: Vec<u32> = (0..20_000u32)
            .map(|at| at.wrapping_mul(7919) % 5000)
            .collect();
        let wanted: Vec<u32> = items.iter().map(|item| item + 1).collect();
        let mut sorted = items.clone();
        sorted.sort_unstable();
        for helpers in [0, 1, 3] {
            let crew = Crew::start("test", helpers);
            for turn in 0..200 {
                crew.lead(|| {
                    assert_eq!(hands(), helpers + 1);
                    assert_eq!(build(&items, 16, |item| item + 1), wanted);
                    let mut items = items.clone();
                    sort(&mut items);
                    assert_eq!(items, sorted);
                });
                if turn % 50 == 0 {
                    std::thread::sleep(3 * LOOKS_OUT);
                }
            }
        }
        assert_eq!(hands(), 1);
        assert_eq!(build(&items, 16, |item| item + 1), wanted);
        assert!(build(&[], 1, |item: &u8| *item).is_empty());
    }

    /// Several lead one crew by turns, and each thread of it has a number of its
    /// own in what they do.
    #[test]
    fn work_done_together_always_ends_and_nobody_is_two_hands() {
        const LEADERS: usize = 4;
        let crew = Arc::new(Crew::start("test", 3));
        let (tell, told) = channel();
        for _ in 0..LEADERS {
            let (crew, tell) = (crew.clone(), tell.clone());
            std::thread::spawn(move || {
                for turn in 0..50 {
                    let sum = crew.lead(|| {
                        (0..20).fold(0, |sum, _| {
                            let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
                            let hands: [AtomicBool; 4] = Default::default();
                            together(|hand| {
                                assert!(!hands[hand].swap(true, Ordering::SeqCst));
                                while next.fetch_add(1, Ordering::Relaxed) < 30 {
                                    done.fetch_add(1, Ordering::Relaxed);
                                    // Asked for in the middle, it is done alone.
                                    together(|hand| assert_eq!(hand, 0));
                                }
                            });
                            sum + done.into_inner()
                        })
                    });
                    tell.send(sum).unwrap();
                    if turn % 10 == 0 {
                        std::thread::sleep(2 * LOOKS_OUT);
                    }
                }
            });
        }
        for turn in 0..LEADERS * 50 {
            assert_eq!(told.recv_timeout(LONG), Ok(600), "turn {turn}");
        }
    }

    #[test]
    fn who_leads_waits_for_nobody_who_has_not_begun() {
        // One that never comes to the board, as if it got no turn.
        let board = Arc::<Board>::default();
        let calls = AtomicUsize::new(0);
        board.show(&|_| {
            calls.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(calls.into_inner(), 1);
        assert_eq!(board.gate.load(Ordering::SeqCst) & (INSIDE | OPEN), 0);
    }

    #[test]
    fn a_part_that_panics_does_so_where_the_crew_is_led() {
        let crew = Crew::start("test", 1);
        for bad in 0..2 {
            let both = Barrier::new(2);
            let done = catch_unwind(AssertUnwindSafe(|| {
                crew.lead(|| {
                    together(|hand| {
                        both.wait();
                        assert_ne!(hand, bad, "a bad part");
                    });
                });
            }));
            assert!(done.is_err());
        }
        assert_eq!(
            crew.lead(|| build(&[1, 2, 3], 1, |item| item + 1)),
            [2, 3, 4]
        );
    }
}
