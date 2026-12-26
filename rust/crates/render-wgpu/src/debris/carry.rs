//! Debris carried from one renderer to another, as living particles are
//! (`particles/carry.rs`): what a renderer built afresh from the scene is
//! given so that what flies goes on flying, against the ground it had.

use std::sync::Arc;

use glam::Vec3;
use render_presentation::{DebrisGround, DebrisLook, DebrisPose, DEBRIS_BRICK_WORDS};
use serde::{Deserialize, Serialize};

use super::ground::Held;
use super::{Debris, Look, PIECE_WORDS};
use crate::Gpu;

/// Where among a piece's words stand its lifetime, half its width and its batch
/// (`debris.wgsl` `Piece`).
const SECONDS: usize = 7;
const HALF: usize = 15;
const BATCH: usize = 19;

/// The debris of a renderer ([`crate::LivingParticles`]). Its numbers stand
/// beside it: each lot's pieces, then the cells of the grids' bricks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LivingDebris {
    lots: Vec<LivingLot>,
    grids: Vec<LivingGrid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LivingLot {
    look: DebrisLook,
    gravity: [f32; 3],
    throw: u64,
    /// Which of the throw's the first is.
    first: u32,
    pieces: u32,
    /// How long until the last of them goes.
    seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LivingGrid {
    grid: u64,
    pose: DebrisPose,
    cell_size: f32,
    #[serde(with = "render_model::packed")]
    bricks: Vec<[u32; 4]>,
}

impl LivingDebris {
    pub fn is_empty(&self) -> bool {
        self.lots.is_empty()
    }

    pub(super) fn looks(&self) -> impl Iterator<Item = &DebrisLook> {
        self.lots.iter().map(|lot| &lot.look)
    }

    /// Where its pieces are, each with half its width.
    pub(super) fn places(&self, words: &[u32]) -> Vec<(Vec3, f32)> {
        let count = self.lots.iter().map(|lot| lot.pieces as usize).sum();
        let pieces = words.as_chunks::<PIECE_WORDS>().0.iter().take(count);
        pieces
            .filter(|piece| f32::from_bits(piece[SECONDS]) > 0.0)
            .map(|piece| {
                let place = Vec3::from([0, 1, 2].map(|axis| f32::from_bits(piece[axis])));
                (place, f32::from_bits(piece[HALF]))
            })
            .collect()
    }
}

impl Debris {
    /// The living pieces, and the ground they are over, with their numbers
    /// put to `words`.
    pub fn read(&self, gpu: &Gpu, words: &mut Vec<u32>) -> LivingDebris {
        let card = self.card.as_ref().filter(|_| !self.lots.is_empty());
        let Some(pool) = card.and_then(|card| card.read(gpu)) else {
            return LivingDebris::default();
        };
        let pieces = pool.as_chunks::<PIECE_WORDS>().0;
        let mut lots = Vec::new();
        for lot in &self.lots {
            let Some(batch) = &self.batches[lot.batch as usize] else {
                continue;
            };
            // Those that have gone as well: each keeps its number.
            let own = &pieces[lot.slots.start as usize..lot.slots.end as usize];
            words.extend(own.as_flattened());
            lots.push(LivingLot {
                look: batch.look.descriptor.clone(),
                gravity: batch.gravity,
                throw: lot.throw.0,
                first: lot.throw.1,
                pieces: own.len() as u32,
                seconds: lot.ends - self.clock,
            });
        }
        let grids = (self.ground.grids.iter())
            .map(|(&grid, held)| {
                let mut bricks: Vec<_> = held.bricks.iter().collect();
                bricks.sort_unstable_by_key(|(at, _)| **at);
                let bricks = (bricks.into_iter())
                    .map(|(at, held)| {
                        let kind = match held {
                            Held::Solid => DebrisGround::SOLID,
                            Held::Cells(place) => {
                                let first = *place as usize * DEBRIS_BRICK_WORDS;
                                let cells = &self.ground.cells[first..];
                                words.extend(&cells[..DEBRIS_BRICK_WORDS]);
                                DebrisGround::CELLS
                            }
                        };
                        let [x, y, z] = at.map(|along| along as u32);
                        [x, y, z, kind]
                    })
                    .collect();
                LivingGrid {
                    grid,
                    pose: held.pose,
                    cell_size: held.cell_size,
                    bricks,
                }
            })
            .collect();
        LivingDebris { lots, grids }
    }

    /// Take on another renderer's debris, whose numbers `words` has: read
    /// before this renderer moved the world by `shifted`. `look` binds its
    /// materials.
    pub fn adopt(
        &mut self,
        living: LivingDebris,
        mut words: &[u32],
        shifted: Vec3,
        look: &mut dyn FnMut(&DebrisLook) -> Option<Arc<Look>>,
    ) {
        for lot in living.lots {
            let count = (lot.pieces as usize * PIECE_WORDS).min(words.len());
            let (own, after) = words.split_at(count);
            words = after;
            let Some(batch) = look(&lot.look).and_then(|look| self.batch(look, lot.gravity)) else {
                continue;
            };
            let mut own = own.to_vec();
            for piece in own.as_chunks_mut::<PIECE_WORDS>().0 {
                for (word, by) in piece.iter_mut().zip((shifted - self.shift).to_array()) {
                    *word = (f32::from_bits(*word) + by).to_bits();
                }
                piece[BATCH] = batch;
            }
            let ends = self.clock + lot.seconds;
            self.place(&own, batch, (lot.throw, lot.first), ends);
        }
        for grid in living.grids {
            let cells = (grid.bricks.iter())
                .filter(|[.., kind]| *kind == DebrisGround::CELLS)
                .count();
            let (own, after) = words.split_at((cells * DEBRIS_BRICK_WORDS).min(words.len()));
            words = after;
            let position = Vec3::from(grid.pose.position) + shifted;
            self.ground.tell(&DebrisGround {
                grid: grid.grid,
                pose: DebrisPose {
                    position: position.to_array(),
                    ..grid.pose
                },
                cell_size: grid.cell_size,
                bricks: grid.bricks,
                cells: own.to_vec(),
            });
        }
    }
}
