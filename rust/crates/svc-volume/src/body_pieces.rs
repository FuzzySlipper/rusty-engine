//! Which cells of a body still hold together after some are taken away.
//!
//! Cells are searched a word at a time: sixty-four along x, spread along their
//! row by shifts and to the rows above, below, before and behind as whole
//! words.

use core_space::{LocalVoxelCoord, LocalVoxelRegion};

use crate::body::{CellMask, VoxelBody};
use crate::body_edit::VoxelBodyPlan;

/// The working space of a search, kept between edits.
#[derive(Debug, Clone, Default)]
pub(crate) struct PieceSearch {
    /// Cells a flood has yet to reach; all zero between searches.
    left: Vec<u64>,
    stack: Vec<(usize, u64)>,
    /// The cells each flood reached, piece after piece.
    found: Vec<(usize, u64)>,
}

/// A piece a body is in.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    pub count: u32,
    pub supported: bool,
}

/// What becomes of a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fate {
    Stays,
    Child,
    Rubble,
}

/// What becomes of each of a body's pieces, which are in the order of their
/// first cells: with `unsupported` nothing holds the body any more, and the
/// first of the largest is kept.
pub(crate) fn fates(pieces: &[Found], unsupported: bool, rubble_below: u32) -> Vec<Fate> {
    let largest = pieces.iter().map(|piece| piece.count).max();
    let mut largest = largest.filter(|_| unsupported);
    let fate = |piece: &Found| {
        if piece.supported {
            Fate::Stays
        } else if piece.count < rubble_below {
            Fate::Rubble
        } else if largest == Some(piece.count) {
            largest = None;
            Fate::Stays
        } else {
            Fate::Child
        }
    };
    pieces.iter().map(fate).collect()
}

impl PieceSearch {
    /// Add to `plan` the pieces that come loose when `taken` leaves `body`.
    /// Returns how many pieces stay in it.
    ///
    /// `holes` are the boxes about what each cut took. A hole whose rim still
    /// holds together inside its own box cannot have cut a connected body in
    /// two, so most hits end there and only the others search the whole body.
    pub(crate) fn split(
        &mut self,
        body: &VoxelBody,
        taken: &[u64],
        holes: Vec<LocalVoxelRegion>,
        rubble_below: u32,
        plan: &mut VoxelBodyPlan,
    ) -> Option<u32> {
        let solid = body.solid();
        let support = body.support();
        let support_taken = plan
            .destroyed
            .iter()
            .filter(|&&cell| support.contains(cell))
            .count() as u32;
        let remaining = solid.count() - plan.destroyed.len() as u32;
        let unsupported = support.count() == support_taken;
        if self.left.len() < solid.words().len() {
            self.left.resize(solid.words().len(), 0);
        }

        let settled = match body.pieces {
            // The support of one of several pieces may be gone.
            Some(pieces) => pieces == 1 || support_taken == 0,
            None => false,
        };
        let crumbles = unsupported && remaining < rubble_below;
        if settled
            && !crumbles
            && merged(holes)
                .into_iter()
                .all(|hole| self.rim_holds(solid, taken, hole))
        {
            return body.pieces;
        }

        for (left, (solid, taken)) in self.left.iter_mut().zip(solid.words().iter().zip(taken)) {
            *left = solid & !taken;
        }
        self.found.clear();
        let (mut pieces, mut ends) = (Vec::new(), Vec::new());
        for word in 0..solid.words().len() {
            while self.left[word] != 0 {
                let from = self.found.len();
                self.flood(solid, word);
                let found = &self.found[from..];
                ends.push(from..self.found.len());
                pieces.push(Found {
                    count: found.iter().map(|(_, bits)| bits.count_ones()).sum(),
                    supported: found
                        .iter()
                        .any(|&(word, bits)| support.words()[word] & bits != 0),
                });
            }
        }

        let mut stay = 0;
        let fates = fates(&pieces, unsupported, rubble_below);
        for (fate, found) in fates.into_iter().zip(ends) {
            let into = match fate {
                Fate::Stays => {
                    stay += 1;
                    continue;
                }
                Fate::Child => &mut plan.children,
                Fate::Rubble => &mut plan.rubble,
            };
            let cells = self.found[found].iter();
            into.push(
                cells
                    .flat_map(|&(word, bits)| solid.cells_of(word, bits))
                    .collect(),
            );
        }
        Some(stay)
    }

    /// Whether the cells that lined `hole` still reach each other inside its
    /// box grown by one.
    fn rim_holds(&mut self, solid: &CellMask, taken: &[u64], hole: LocalVoxelRegion) -> bool {
        let words = solid.words_of(grown(hole, solid));
        for &(word, bits) in &words {
            self.left[word] = solid.words()[word] & !taken[word] & bits;
        }
        self.found.clear();
        if let Some(&(first, _)) = words.iter().find(|&&(word, _)| self.left[word] != 0) {
            self.flood(solid, first);
        }
        let holds = words
            .iter()
            .all(|&(word, _)| self.left[word] & solid.beside(taken, word) == 0);
        for (word, _) in words {
            self.left[word] = 0;
        }
        holds
    }

    /// Take the piece holding `word`'s first remaining cell out of `left` and
    /// onto `found`.
    fn flood(&mut self, solid: &CellMask, word: usize) {
        let seed = self.left[word] & self.left[word].wrapping_neg();
        self.stack.push((word, seed));
        while let Some((word, seed)) = self.stack.pop() {
            let reached = spread(self.left[word], seed & self.left[word]);
            if reached == 0 {
                continue;
            }
            self.left[word] &= !reached;
            self.found.push((word, reached));
            solid.beside_words(word, reached, |beside, bits| {
                let bits = bits & self.left[beside];
                if bits != 0 {
                    self.stack.push((beside, bits));
                }
            });
        }
    }
}

/// The runs of `open` that hold a bit of `seed`, which is within it.
pub fn spread(open: u64, seed: u64) -> u64 {
    let (mut up, mut open_up) = (seed, open);
    let (mut down, mut open_down) = (seed, open);
    for shift in [1, 2, 4, 8, 16, 32] {
        up |= open_up & (up << shift);
        open_up &= open_up << shift;
        down |= open_down & (down >> shift);
        open_down &= open_down >> shift;
    }
    up | down
}

fn grown(region: LocalVoxelRegion, solid: &CellMask) -> LocalVoxelRegion {
    let dims = solid.dims();
    let (min, max) = (region.min, region.max);
    LocalVoxelRegion::new(
        LocalVoxelCoord::new(
            min.x.saturating_sub(1),
            min.y.saturating_sub(1),
            min.z.saturating_sub(1),
        ),
        LocalVoxelCoord::new(
            (max.x + 1).min(dims.x()),
            (max.y + 1).min(dims.y()),
            (max.z + 1).min(dims.z()),
        ),
    )
}

/// The holes with those that may touch each other made one, so that each is
/// lined by cells no other hole took.
fn merged(mut holes: Vec<LocalVoxelRegion>) -> Vec<LocalVoxelRegion> {
    let apart = |a: &LocalVoxelRegion, b: &LocalVoxelRegion| {
        let (a, b) = (
            [a.min.to_array(), a.max.to_array()],
            [b.min.to_array(), b.max.to_array()],
        );
        (0..3).any(|axis| a[1][axis] < b[0][axis] || b[1][axis] < a[0][axis])
    };
    let mut at = 0;
    while at < holes.len() {
        let Some(other) = (at + 1..holes.len()).find(|&other| !apart(&holes[at], &holes[other]))
        else {
            at += 1;
            continue;
        };
        let other = holes.swap_remove(other);
        let last = |edge: u32| edge - 1;
        holes[at] = holes[at]
            .including(other.min)
            .including(LocalVoxelCoord::new(
                last(other.max.x),
                last(other.max.y),
                last(other.max.z),
            ));
        // It grew, and may touch one that was apart from it before.
        at = 0;
    }
    holes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seed_spreads_over_its_runs_alone() {
        assert_eq!(spread(0b1110_1101, 0b0000_0100), 0b0000_1100);
        assert_eq!(spread(0b1110_1101, 0b0100_0001), 0b1110_0001);
        assert_eq!(spread(u64::MAX, 1 << 63), u64::MAX);
        assert_eq!(spread(u64::MAX, 1), u64::MAX);
    }

    #[test]
    fn holes_that_touch_are_one_and_growing_can_touch_a_third() {
        let hole = |from: [u32; 3], to: [u32; 3]| {
            LocalVoxelRegion::new(
                LocalVoxelCoord::new(from[0], from[1], from[2]),
                LocalVoxelCoord::new(to[0], to[1], to[2]),
            )
        };
        let far = hole([20, 0, 0], [21, 1, 1]);
        let holes = vec![
            hole([4, 4, 0], [6, 6, 1]),
            far,
            hole([0, 0, 0], [2, 2, 1]),
            hole([2, 0, 0], [5, 1, 1]),
            hole([0, 2, 0], [1, 5, 1]),
        ];
        let merged = merged(holes);
        assert_eq!(merged.len(), 2);
        assert!(merged.contains(&far));
        assert!(merged.contains(&hole([0, 0, 0], [6, 6, 1])));
    }
}
