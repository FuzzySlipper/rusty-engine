//! The threads all places' blasts are stepped on. They are their own, as a step
//! waits for each of its parts some hundred times a batch, and would for
//! whatever else ran there.

use std::sync::LazyLock;

use core_threads::crew::Crew;

/// At most this many threads share the steps of the air: six took as long.
const MOST_THREADS: usize = 4;
/// The part of what the machine runs at once that they take: half of its cores
/// where each runs two. The game has the others.
const OF_THREADS: usize = 4;

/// Those that help the worker of whichever place has its turn.
static CREW: LazyLock<Crew> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let threads = (cores / OF_THREADS).clamp(1, MOST_THREADS);
    Crew::start("blast", threads - 1)
});

/// Does a batch with them where it is `wide` enough to be worth it. Places take
/// turns, a batch each.
pub(super) fn run<T>(wide: bool, batch: impl FnOnce() -> T) -> T {
    if wide {
        CREW.lead(batch)
    } else {
        batch()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use core_threads::crew;

    use super::run;

    /// Neither the threads that help nor several places' batches ever keep one
    /// from its end.
    #[test]
    fn a_batch_always_ends() {
        const BATCHES: u32 = 50;
        /// A piece that takes some microseconds, as those of a step do.
        fn piece(_: &u32) -> u32 {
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
                        let step = |_| crew::build(&[0; 5], 1, piece).iter().sum::<u32>();
                        (0..100).map(step).sum::<u32>()
                    });
                    tell.send(done).unwrap();
                    // The others fall asleep now and then, as they do between
                    // two updates.
                    std::thread::sleep(Duration::from_micros(700));
                }
            });
        }
        for batch in 0..4 * BATCHES {
            let done = told.recv_timeout(Duration::from_secs(20));
            assert_eq!(done, Ok(500), "batch {batch}");
        }
    }
}
