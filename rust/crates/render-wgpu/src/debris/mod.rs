//! Debris: the voxels an edit took out, flying off as the cubes they were
//! (`render_presentation::DebrisThrow`). A pool of pieces is moved on the
//! graphics card (`debris.wgsl`), against the voxels themselves (`ground.rs`)
//! and what else the last frame drew, and written as the rows of ordinary
//! parts: the world's own pipelines draw them, with the materials the voxels
//! had, as parts of a mesh that is one cube.
//!
//! The processor knows how long each piece is there and nothing else of it.
//! They are the renderer's, not part of the committed scene; `carry.rs` hands
//! them to another renderer.

mod card;
mod carry;
mod ground;
mod realize;

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use glam::{Quat, Vec3};
use render_presentation::{DebrisLook, DebrisPiece, DebrisProjectionOp, DebrisThrow};

pub(crate) use card::{Card, Kernel};
pub use carry::LivingDebris;

use crate::batch::Pass;
use crate::shaders::Features;
use ground::Ground;

/// The most pieces there are, on a graphics card and on a software adapter:
/// new ones take the places of the oldest.
const MOST_PIECES: u32 = 1 << 14;
const MOST_SOFTWARE_PIECES: u32 = 1 << 11;
/// The most batches.
const MOST_BATCHES: u32 = 1 << 10;
/// The longest a step of the card's takes, in seconds, and the most that one
/// frame takes: what is left makes each longer.
const LONGEST_STEP: f32 = 0.1;
const MOST_STEPS: usize = 8;

/// The floats of `debris.wgsl` `Piece` and `Batch`.
const PIECE_WORDS: usize = 6 * 4;
const BATCH_FLOATS: usize = 5 * 4;

/// The faces of a look that are of one material.
pub(crate) struct LookDraw {
    pub material: wgpu::BindGroup,
    pub features: Features,
    pub pass: Pass,
    /// Of the cube's.
    pub faces: Range<u32>,
}

/// What some of a throw look like, as the world's pipelines draw it.
pub(crate) struct Look {
    pub descriptor: DebrisLook,
    pub draws: Vec<LookDraw>,
    pub color: [f32; 4],
    pub emission: [f32; 3],
    /// What it is drawn as until what it draws with is made.
    pub before: Option<Arc<Look>>,
}

impl Look {
    /// This, or the one before while what this draws with is not `made`.
    pub fn drawn<'a>(self: &'a Arc<Self>, made: &BTreeSet<(Features, Pass)>) -> &'a Arc<Self> {
        let before = self.before.as_ref();
        before.filter(|_| !self.drawable(made)).unwrap_or(self)
    }

    /// Whether what it draws with is `made`.
    pub fn drawable(&self, made: &BTreeSet<(Features, Pass)>) -> bool {
        (self.draws.iter()).all(|draw| made.contains(&(draw.features, draw.pass)))
    }
}

/// Pieces side by side in the pool that look alike.
struct Lot {
    slots: Range<u32>,
    batch: u32,
    /// The throw they are of, and which of its pieces the first is.
    throw: (u64, u32),
    /// When the last of them goes, on the renderer's clock of debris.
    ends: f64,
}

struct Batch {
    look: Arc<Look>,
    gravity: [f32; 3],
    /// How many lots are of it.
    lots: u32,
}

/// Pieces that come with the next step.
struct Born {
    first: u32,
    words: Vec<u32>,
}

/// Which places' pieces go early in the next step, a bit each.
#[derive(Default)]
struct Hurry {
    places: Vec<u32>,
    any: bool,
}

impl Hurry {
    fn set(&mut self, place: u32) {
        let word = (place / 32) as usize;
        if self.places.len() <= word {
            self.places.resize(word + 1, 0);
        }
        self.places[word] |= 1 << (place % 32);
        self.any = true;
    }

    fn clear(&mut self, places: Range<u32>) {
        for place in places.filter(|_| self.any) {
            if let Some(word) = self.places.get_mut((place / 32) as usize) {
                *word &= !(1 << (place % 32));
            }
        }
    }
}

pub(crate) struct Debris {
    pub card: Option<Card>,
    ground: Ground,
    lots: Vec<Lot>,
    batches: Vec<Option<Batch>>,
    born: Vec<Born>,
    /// Batches the card has not been told of.
    rebatched: bool,
    clock: f64,
    /// Time that has passed since the last step.
    waits: f32,
    shift: Vec3,
    hurry: Hurry,
    /// A frame drew the pieces since the last step.
    frame_drew: bool,
    /// They moved in the last step: the next frame's is taken though no time
    /// has passed, so that they are seen to stand.
    moved: bool,
    most: u32,
    /// What its looks draw with that is made, and what is asked for.
    pub drawable: BTreeSet<(Features, Pass)>,
    pub wanted: BTreeSet<(Features, Pass)>,
}

/// One draw of living pieces.
pub(crate) struct DebrisDraw<'a> {
    pub look: &'a LookDraw,
    pub slots: Range<u32>,
}

impl Debris {
    pub fn new(software: bool) -> Self {
        Self {
            card: None,
            ground: Ground::default(),
            lots: Vec::new(),
            batches: Vec::new(),
            born: Vec::new(),
            rebatched: false,
            clock: 0.0,
            waits: 0.0,
            shift: Vec3::ZERO,
            hurry: Hurry::default(),
            frame_drew: false,
            moved: false,
            most: if software {
                MOST_SOFTWARE_PIECES
            } else {
                MOST_PIECES
            },
            drawable: BTreeSet::new(),
            wanted: BTreeSet::new(),
        }
    }

    /// Whether none is there.
    pub fn is_empty(&self) -> bool {
        self.lots.is_empty()
    }

    /// How many are there.
    pub fn alive(&self) -> usize {
        self.lots.iter().map(|lot| lot.slots.len()).sum()
    }

    /// A frame whose next one may measure motion draws the pieces where they
    /// are.
    pub fn drawn(&mut self) {
        self.frame_drew = true;
    }

    pub fn advance(&mut self, seconds: f64) {
        self.clock += seconds;
        if !self.lots.is_empty() {
            self.waits += seconds as f32;
        }
    }

    /// Every place is `offset` further on: the next step moves what is there,
    /// and what is yet to be born with it.
    fn shift(&mut self, offset: Vec3) {
        if !self.lots.is_empty() {
            self.shift += offset;
        }
        self.ground.shift(offset);
    }

    /// Take in an op that is no throw.
    pub fn apply(&mut self, op: &DebrisProjectionOp) {
        match op {
            DebrisProjectionOp::Ground(ground) => self.ground.tell(ground),
            DebrisProjectionOp::DropGround { grid } => self.ground.drop_grid(*grid),
            DebrisProjectionOp::Shift { offset } => self.shift(Vec3::from(*offset)),
            DebrisProjectionOp::Hurry { throw, pieces } => {
                for lot in self.lots.iter().filter(|lot| lot.throw.0 == *throw) {
                    for piece in pieces {
                        let place = piece.wrapping_sub(lot.throw.1);
                        if place < lot.slots.len() as u32 {
                            self.hurry.set(lot.slots.start + place);
                        }
                    }
                }
            }
            DebrisProjectionOp::Throw(_) => {}
        }
    }

    /// Have the pieces of `throw` fly from the next step on, with each of its
    /// looks as `looks` has it; those of none are not there.
    pub fn throw(&mut self, throw: &DebrisThrow, looks: &[Option<Arc<Look>>]) {
        let mut index = 0;
        for alike in throw
            .pieces
            .chunk_by(|a, b| DebrisPiece::unpack(*a).look == DebrisPiece::unpack(*b).look)
        {
            let first = index;
            index += alike.len() as u32;
            let look = usize::from(DebrisPiece::unpack(alike[0]).look);
            let Some(Some(look)) = looks.get(look) else {
                continue;
            };
            let Some(batch) = self.batch(look.clone(), throw.gravity) else {
                continue;
            };
            let mut words = Vec::with_capacity(alike.len() * PIECE_WORDS);
            let mut longest = 0.0f32;
            for (piece, number) in alike.iter().zip(first..) {
                let (piece, seconds) = self.piece(throw, &look.descriptor, *piece, number, batch);
                longest = longest.max(seconds);
                words.extend(piece);
            }
            let ends = self.clock + f64::from(longest);
            self.place(&words, batch, (throw.throw, first), ends);
        }
    }

    /// Put `words`, pieces of one batch and one after the other in `throw`
    /// from its so manyth on, where there is room.
    fn place(&mut self, words: &[u32], batch: u32, mut throw: (u64, u32), ends: f64) {
        let mut left = words;
        while !left.is_empty() {
            let slots = self.room((left.len() / PIECE_WORDS) as u32);
            let (now, after) = left.split_at(slots.len() * PIECE_WORDS);
            left = after;
            self.born.push(Born {
                first: slots.start,
                words: now.to_vec(),
            });
            let count = slots.len() as u32;
            self.lots.push(Lot {
                slots,
                batch,
                throw,
                ends,
            });
            throw.1 += count;
            if let Some(Some(batch)) = self.batches.get_mut(batch as usize) {
                batch.lots += 1;
            }
        }
    }

    /// Up to `count` places side by side, those of the oldest lot if no
    /// others are free.
    fn room(&mut self, count: u32) -> Range<u32> {
        loop {
            let mut taken: Vec<&Range<u32>> = self.lots.iter().map(|lot| &lot.slots).collect();
            taken.sort_unstable_by_key(|slots| slots.start);
            let mut largest = 0..0;
            let mut from = 0;
            for end in taken
                .iter()
                .map(|slots| (slots.start, slots.end))
                .chain([(self.most, self.most)])
            {
                let gap = from..end.0;
                if gap.len() as u32 >= count {
                    return gap.start..gap.start + count;
                }
                if gap.len() > largest.len() {
                    largest = gap;
                }
                from = end.1;
            }
            // Gaps too small to matter are left to grow.
            if largest.len() as u32 >= count.min(64) {
                return largest;
            }
            let oldest = (self.lots.iter())
                .enumerate()
                .min_by(|(_, a), (_, b)| a.ends.total_cmp(&b.ends))
                .map(|(index, _)| index)
                .expect("the pool is full of lots");
            self.end_lot(oldest);
        }
    }

    fn end_lot(&mut self, index: usize) {
        let lot = self.lots.swap_remove(index);
        self.hurry.clear(lot.slots);
        let batch = &mut self.batches[lot.batch as usize];
        if let Some(held) = batch {
            held.lots -= 1;
            if held.lots == 0 {
                *batch = None;
            }
        }
    }

    /// A batch of `look`, one there is already if it is the same.
    fn batch(&mut self, look: Arc<Look>, gravity: [f32; 3]) -> Option<u32> {
        let same = |batch: &Batch| Arc::ptr_eq(&batch.look, &look) && batch.gravity == gravity;
        let found = (self.batches.iter()).position(|batch| batch.as_ref().is_some_and(same));
        if let Some(found) = found {
            return Some(found as u32);
        }
        let free = self.batches.iter().position(Option::is_none);
        let place = free.unwrap_or_else(|| {
            self.batches.push(None);
            self.batches.len() - 1
        });
        if place >= MOST_BATCHES as usize {
            self.batches.truncate(MOST_BATCHES as usize);
            return None;
        }
        self.batches[place] = Some(Batch {
            look,
            gravity,
            lots: 0,
        });
        self.rebatched = true;
        Some(place as u32)
    }

    /// A living look like this one, whose materials are bound already.
    pub fn look_like(&self, descriptor: &DebrisLook) -> Option<Arc<Look>> {
        (self.batches.iter().flatten())
            .find(|batch| batch.look.descriptor == *descriptor)
            .map(|batch| batch.look.clone())
    }

    /// The living looks with a face of `material`.
    pub fn looks_of(&self, material: &str) -> Vec<Arc<Look>> {
        let mut looks: Vec<Arc<Look>> = Vec::new();
        for Batch { look, .. } in self.batches.iter().flatten() {
            let of = (look.descriptor.materials.iter()).any(|name| **name == *material);
            if of && !looks.iter().any(|held| Arc::ptr_eq(held, look)) {
                looks.push(look.clone());
            }
        }
        looks
    }

    /// What looks like `before` looks like `now`.
    pub fn show_as(&mut self, before: &Arc<Look>, now: &Arc<Look>) {
        for batch in self.batches.iter_mut().flatten() {
            if Arc::ptr_eq(&batch.look, before) {
                batch.look = now.clone();
                self.rebatched = true;
            }
        }
    }

    /// The words of a piece (`debris.wgsl` `Piece`), and how long it is there.
    fn piece(
        &self,
        throw: &DebrisThrow,
        look: &DebrisLook,
        piece: [u32; 4],
        number: u32,
        batch: u32,
    ) -> ([u32; PIECE_WORDS], f32) {
        const HALF: u32 = 1;
        let piece = DebrisPiece::unpack(piece);
        let random = |nth| throw.random(number, nth);
        let corner = Vec3::from(piece.cell.map(f32::from));
        let (corner, width) = match piece.half {
            None => (corner, 1.0),
            Some(half) => {
                let octant = [0, 1, 2].map(|axis| f32::from(half >> axis & 1) * 0.5);
                (corner + Vec3::from(octant), 0.5)
            }
        };
        let turn = Quat::from_array(throw.pose.rotation);
        let middle = (corner + width * 0.5) * throw.cell_size;
        // The step that has it born moves it by what waits.
        let place = Vec3::from(throw.pose.position) + turn * middle - self.shift;
        let seconds = throw.seconds_of(number);
        // Any way as likely as another.
        let up = random(1) * 2.0 - 1.0;
        let (sin, cos) = (random(2) * std::f32::consts::TAU).sin_cos();
        let level = (1.0 - up * up).max(0.0).sqrt();
        let about = Vec3::new(cos * level, up, sin * level);
        let spin = Vec3::from(throw.spin) + about * throw.tumble * (0.3 + 0.7 * random(3));
        let tile = Vec3::from(look.tile_origin) + corner;
        let state = if piece.half.is_some() { HALF } else { 0 };
        let mut words = [0; PIECE_WORDS];
        let floats = [
            place.extend(-self.waits).to_array(),
            Vec3::from(piece.velocity).extend(seconds).to_array(),
            turn.to_array(),
            spin.extend(width * 0.5 * throw.cell_size).to_array(),
            tile.extend(f32::from_bits(batch)).to_array(),
            [0.0, 1.0, 0.0, f32::from_bits(state)],
        ];
        for (word, float) in words.iter_mut().zip(floats.as_flattened()) {
            *word = float.to_bits();
        }
        (words, seconds)
    }

    /// What draws the living pieces: those that blend, or the others.
    pub fn draws(&self, blended: bool) -> impl Iterator<Item = DebrisDraw<'_>> {
        self.lots.iter().flat_map(move |lot| {
            let batch = self.batches[lot.batch as usize].as_ref();
            let draws = batch.map_or(&[][..], |batch| &batch.look.drawn(&self.drawable).draws);
            draws
                .iter()
                .filter(move |draw| draw.pass.blends() == blended)
                .map(|look| DebrisDraw {
                    look,
                    slots: lot.slots.clone(),
                })
        })
    }
}

#[cfg(test)]
mod tests;
