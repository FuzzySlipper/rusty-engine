//! Many threads at one step, each at its own part of the place.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex, PoisonError,
};

use crate::net::Busy;

/// Does `work` with each of some blocks in which anything stirs and its number,
/// on all threads, and gives what came of each, in the blocks' order. A thread
/// begins with the same part of them every time, as their cells are then still
/// in its core's own memory: with any thread at any block, a step waited for
/// them more than it worked. One that is through helps the others, and nobody
/// waits for one that got no turn.
pub(crate) fn on_busy<T: Send, R: Send>(
    blocks: impl Iterator<Item = T>,
    busy: &Busy,
    work: impl Fn(usize, T) -> R + Sync,
) -> Vec<R> {
    let blocks = blocks.enumerate().filter(|(block, _)| busy.is(*block));
    let blocks: Vec<(usize, T)> = blocks.collect();
    let threads = rayon::current_num_threads().min(blocks.len());
    if threads < 2 {
        let done = blocks.into_iter().map(|(block, one)| work(block, one));
        return done.collect();
    }
    let ends = |share: usize| blocks.len() * share / threads;
    let next: Vec<AtomicUsize> = (0..threads).map(|k| AtomicUsize::new(ends(k))).collect();
    let ends: Vec<usize> = (1..=threads).map(ends).collect();
    let blocks: Vec<Mutex<Option<(usize, T)>>> =
        (blocks.into_iter().map(|one| Mutex::new(Some(one)))).collect();
    let all = Mutex::new(Vec::with_capacity(blocks.len()));
    let help = || {
        let mut done = Vec::new();
        let first = rayon::current_thread_index().unwrap_or_default();
        for share in (first..first + threads).map(|share| share % threads) {
            loop {
                let at = next[share].fetch_add(1, Ordering::Relaxed);
                if at >= ends[share] {
                    break;
                }
                let one = blocks[at].lock().unwrap_or_else(PoisonError::into_inner);
                let one = { one }.take();
                if let Some((block, one)) = one {
                    done.push((block, work(block, one)));
                }
            }
        }
        let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
        all.append(&mut done);
    };
    rayon::scope(|scope| {
        for _ in 1..threads {
            scope.spawn(|_| help());
        }
        help();
    });
    let mut done = all.into_inner().unwrap_or_else(PoisonError::into_inner);
    done.sort_unstable_by_key(|(block, _)| *block);
    done.into_iter().map(|(_, done)| done).collect()
}
