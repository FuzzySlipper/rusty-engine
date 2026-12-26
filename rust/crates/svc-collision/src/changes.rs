//! Which chunks of a projection changed, and when: what a physics world that
//! followed it so far has to look at, however large the scene is (#12875).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use core_space::ChunkCoord;

/// Names one state of one projection. No two changes share one, also not those
/// of a projection and its clone, so who knows a state knows what it was.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct State(u64);

impl State {
    /// A state nobody has seen. The default is that of nothing at all.
    pub fn next() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

/// The latest changes of a projection's chunks, oldest first.
#[derive(Clone, Default)]
pub(crate) struct ChunkChanges {
    /// The state before the oldest of them.
    before: State,
    latest: VecDeque<(State, ChunkCoord)>,
}

impl ChunkChanges {
    /// Of a projection that did not come from nothing by changes.
    pub fn unknown() -> Self {
        Self {
            before: State::next(),
            latest: VecDeque::new(),
        }
    }

    /// `chunk` changed, and the projection has `resident` chunks now. No more
    /// changes are kept than that: who is further behind compares them all,
    /// which is then no more work.
    pub fn note(&mut self, chunk: ChunkCoord, resident: usize) {
        self.latest.push_back((State::next(), chunk));
        while self.latest.len() > resident {
            if let Some((state, _)) = self.latest.pop_front() {
                self.before = state;
            }
        }
    }

    pub fn state(&self) -> State {
        self.latest.back().map_or(self.before, |(state, _)| *state)
    }

    /// The chunks that changed after `state`, or nothing where that was not a
    /// state of this projection or is too long ago.
    pub fn after(&self, state: State) -> Option<BTreeSet<ChunkCoord>> {
        let from = if state == self.before {
            0
        } else {
            let at = (self.latest).binary_search_by_key(&state, |(state, _)| *state);
            at.ok()? + 1
        };
        Some(self.latest.range(from..).map(|(_, chunk)| *chunk).collect())
    }
}

/// Put `chunks`, in order, in a map. A whole scene of them builds it at once,
/// which takes a small part of putting them in one by one.
pub(crate) fn extend<T>(map: &mut BTreeMap<ChunkCoord, T>, chunks: Vec<(ChunkCoord, T)>) {
    if map.is_empty() {
        *map = chunks.into_iter().collect();
    } else {
        map.extend(chunks);
    }
}
