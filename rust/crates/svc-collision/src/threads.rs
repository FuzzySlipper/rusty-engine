//! The threads a crowded world is stepped on. Every solver shares them.
//!
//! They are not Rayon's own, as Rapier would have it: a step waits until each
//! thread has taken its part, and would wait for whatever else was running
//! there. A step gives the same answers on any number of them.

use std::sync::{Arc, LazyLock};

use rayon::{ThreadPool, ThreadPoolBuilder};

/// How many awake bodies make a crowd. Handing a step over takes some 40
/// microseconds, and milliseconds on a machine whose processors are all busy,
/// so a smaller world stays on the caller's thread.
const CROWD: usize = 32;
/// As many voxels count as one more body: finding the contacts of a ragged
/// piece of thousands takes milliseconds.
const VOXELS_A_BODY: usize = 256;
/// Half of what the machine has are for crowds, and at most this many.
const MOST: usize = 8;

static FOR_CROWDS: LazyLock<Arc<ThreadPool>> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    threads((cores / 2).clamp(1, MOST))
});

/// Cloth takes as long on one thread as on eight.
static FOR_SOFT_BODIES: LazyLock<Arc<ThreadPool>> = LazyLock::new(|| threads(1));

fn threads(count: usize) -> Arc<ThreadPool> {
    let pool = ThreadPoolBuilder::new()
        .num_threads(count)
        .thread_name(|index| format!("dynamics-{index}"))
        .build()
        .expect("threads to step on");
    Arc::new(pool)
}

/// The threads for a world where bodies of so many voxels each are `awake`, if
/// not the caller's.
pub(crate) fn step_on(
    mut awake: impl Iterator<Item = usize>,
    soft_bodies: bool,
) -> Option<Arc<ThreadPool>> {
    let mut bodies = 0;
    let crowded = awake.any(|voxels| {
        bodies += 1 + voxels / VOXELS_A_BODY;
        bodies >= CROWD
    });
    if crowded {
        Some(FOR_CROWDS.clone())
    } else if soft_bodies {
        Some(FOR_SOFT_BODIES.clone())
    } else {
        None
    }
}
