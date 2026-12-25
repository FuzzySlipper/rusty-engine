//! The threads all places' blasts are stepped on. They are their own, as a step
//! waits for each of its parts some hundred times a batch, and would for
//! whatever else ran there.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        LazyLock, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

/// At most this many threads share the steps of the air: six took as long.
const MOST_THREADS: usize = 4;
/// The part of what the machine runs at once that they take: half of its cores
/// where each runs two. The game has the others.
const OF_THREADS: usize = 4;

/// The threads all places' blasts are stepped on. They are their own, as a step
/// waits for each of its parts some hundred times a batch, and would for
/// whatever else ran there.
static THREADS: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    rayon::ThreadPoolBuilder::new()
        .num_threads((cores / OF_THREADS).clamp(1, MOST_THREADS))
        .thread_name(|index| format!("blast-{index}"))
        // The game waits for the front, whatever else keeps the machine busy.
        .start_handler(|_| core_threads::run_above_normal())
        .build()
        .ok()
});

/// How long a batch waits for the other threads to wake. Those that get no turn
/// by then, beside other busy programs, are not kept awake for this one.
const WAKES: Duration = Duration::from_micros(200);

/// Works while the pool's other threads look for a share of it all the time. A
/// step hands its work out seven times, some 80 microseconds each: threads that
/// fell asleep in between took longer to wake than to do it.
///
/// Whoever waits for others in the middle of a piece of the work takes up any
/// job there is, so none may last until the work is over. One that begins to look
/// before there is any is in the middle of nothing, and one that comes later
/// ends at once. The pool must have no other work.
fn wide_awake<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    /// Lets them go, also if the work panics.
    struct Ends<'a>(&'a AtomicBool);
    impl Drop for Ends<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }
    let (begun, over) = (AtomicBool::new(false), AtomicBool::new(false));
    let awake = AtomicUsize::new(0);
    let others = rayon::current_num_threads() - 1;
    rayon::scope(|scope| {
        let _ends = Ends(&over);
        for _ in 0..others {
            scope.spawn(|_| {
                if begun.load(Ordering::Acquire) {
                    return;
                }
                awake.fetch_add(1, Ordering::Relaxed);
                while !begun.load(Ordering::Acquire) {
                    std::hint::spin_loop();
                }
                while !over.load(Ordering::Acquire) {
                    if rayon::yield_now() != Some(rayon::Yield::Executed) {
                        std::hint::spin_loop();
                    }
                }
            });
        }
        let called = Instant::now();
        while awake.load(Ordering::Relaxed) < others && called.elapsed() < WAKES {
            std::hint::spin_loop();
        }
        begun.store(true, Ordering::Release);
        work()
    })
}

/// Does a batch on them, `wide` where it is worth keeping them awake. Places take
/// turns, a batch each.
pub(super) fn run<T: Send>(wide: bool, batch: impl FnOnce() -> T + Send) -> T {
    static TURN: Mutex<()> = Mutex::new(());
    let Some(threads) = THREADS.as_ref() else {
        return batch();
    };
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    threads.install(|| if wide { wide_awake(batch) } else { batch() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    /// A thread that waits for others within a batch does whatever waits to be
    /// done, and must not come upon what lasts until the batch is over. Neither
    /// must several places' batches.
    #[test]
    fn a_batch_always_ends() {
        const BATCHES: u32 = 50;
        /// A piece that takes some microseconds, as those of a step do.
        fn piece(_: u32) -> u32 {
            let began = Instant::now();
            while began.elapsed() < Duration::from_micros(5) {
                std::hint::spin_loop();
            }
            1
        }
        let (tell, told) = std::sync::mpsc::channel();
        for place in 0..4 {
            let tell = tell.clone();
            std::thread::spawn(move || {
                for batch in 0..BATCHES {
                    let done = run(batch % 4 != place, || {
                        // Each of them has a part, and one waits for them all.
                        let each: u32 = rayon::broadcast(|_| piece(0)).iter().sum();
                        let pieces = (0..5u32).into_par_iter().with_max_len(1);
                        each > 0 && pieces.map(piece).sum::<u32>() == 5
                    });
                    tell.send(done).unwrap();
                    // The others fall asleep, as they do between two updates.
                    std::thread::sleep(Duration::from_micros(300));
                }
            });
        }
        for batch in 0..4 * BATCHES {
            let done = told.recv_timeout(Duration::from_secs(20));
            assert_eq!(done, Ok(true), "batch {batch}");
        }
    }
}
