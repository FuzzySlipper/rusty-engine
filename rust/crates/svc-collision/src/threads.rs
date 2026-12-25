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

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use rapier3d_f64::prelude::{ColliderBuilder, PhysicsWorld, RigidBodyBuilder, Vector};

    /// As many worlds step at once as there are threads, so that each thread is
    /// in a step. A step hands part of its work on, and none of the threads
    /// may only wait for its part: nobody would be left to do it (#12658).
    #[test]
    fn as_many_worlds_step_at_once_as_there_are_threads() {
        const THREADS: usize = 2;
        const BODIES: usize = 64;
        const STEPS: usize = 2_000;
        let pool = super::threads(THREADS);
        let (done, all_done) = channel();
        for _ in 0..THREADS {
            let (pool, done) = (pool.clone(), done.clone());
            std::thread::spawn(move || {
                let mut world = PhysicsWorld::default();
                world.set_thread_pool(Some(pool));
                for body in 0..BODIES {
                    let at = Vector::new(body as f64 * 4.0, 0.0, 0.0);
                    let falls = RigidBodyBuilder::dynamic().translation(at);
                    world.insert(falls, ColliderBuilder::ball(0.5));
                }
                for step in 0..STEPS {
                    world.step();
                    done.send(step).expect("the test waits");
                }
            });
        }
        for steps in 0..THREADS * STEPS {
            let step = all_done.recv_timeout(Duration::from_secs(20));
            step.unwrap_or_else(|_| panic!("each thread waits in a step, after {steps} steps"));
        }
    }
}
