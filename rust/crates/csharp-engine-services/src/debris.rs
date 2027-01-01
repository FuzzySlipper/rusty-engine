//! Debris: the voxels an edit takes out fly off as the cubes they were
//! (`NativeVoxelDebris`).
//!
//! An edit says which voxels went and how they leave ([`Thrown`]), while the
//! hole is there to be looked at. As the call settles their looks are found
//! in what draws them, and they go to the renderer, which moves and draws
//! them; and the cells around them that are solid go with them, as far as
//! they have come (`debris/ground.rs`). How many of them fly is in
//! `debris/amount.rs`. Nothing of it is state of the game.

mod amount;
mod ground;

use std::{collections::BTreeMap, sync::Arc};

use core_space::{VoxelCoord, WorldVec};
use core_voxel::VoxelValue;
use csharp_engine_abi::*;
use engine_spatial::VoxelBodyPose;
use render_presentation::{DebrisLook, DebrisPiece, DebrisPose, DebrisProjectionOp, DebrisThrow};
use svc_mesh::state_direction;

use crate::{
    composition::borrowed_slice, spatial::RuntimeSpatialBridge,
    voxel_bodies::RuntimeVoxelBodiesBridge,
    voxel_scene_presentation::RuntimeVoxelScenePresentationBridge, CsharpEngineServicesError,
};
use amount::{cubes, Air};
use ground::Grounds;

/// How a material without a row of its own flies.
const MATTER: NativeVoxelDebrisMatter = NativeVoxelDebrisMatter {
    material_slot: 0,
    share: 1.0,
    speed: 1.0,
    seconds: 1.0,
    bounce: 0.25,
    friction: 0.6,
    halves: 0.0,
};
/// How a hit without one of its own flies.
pub(crate) const HIT: NativeVoxelDebrisHit = NativeVoxelDebrisHit {
    push: NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    },
    share: 1.0,
    speed: 1.0,
};
/// What a game has that says nothing of it.
pub(crate) const SETTINGS: NativeVoxelDebrisSettings = NativeVoxelDebrisSettings {
    share: 1.0,
    most: 4_096,
};
/// How many of the cubes of a voxel with relief are half cubes at the least,
/// as it is one of half cubes already.
const RELIEF: f32 = 0.35;
/// The half cubes of a voxel, by their corner from the first one: every other
/// corner, then those between.
const HALVES: [u8; 8] = [0, 3, 5, 6, 7, 4, 2, 1];
/// What crumbles away of a body goes off slower than what a hit threw.
pub(crate) const CRUMBLES: f32 = 0.35;
/// What goes off slower than this turns over less.
const SLOW: f32 = 0.5;
/// About how many places a hole's voxels are asked for their way out at.
const WAYS: f32 = 32.0;
/// How far the way out of a hole is looked for: at least 8 cells, or ~1 m in
/// fine voxels (capped so a lookup stays bounded).
const LOOKS_MIN: i64 = 8;
const LOOKS_MAX: i64 = 32;
const LOOKS_METRES: f64 = 1.0;

fn looks_for(cell_size: f64) -> i64 {
    ((LOOKS_METRES / cell_size).round() as i64).clamp(LOOKS_MIN, LOOKS_MAX)
}

/// A voxel that went.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gone {
    /// In its body's grid or its session's.
    pub cell: [i64; 3],
    pub value: VoxelValue,
    pub hit: NativeVoxelDebrisHit,
}

/// What draws the voxels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Drawn {
    /// A voxel body presentation.
    Body(u64),
    Session(NativeSpatialSessionHandle),
}

/// How an edit has its voxels fly: the product's `NativeVoxelDebris` with its
/// materials.
#[derive(Debug, Clone)]
pub(crate) struct Flight {
    how: NativeVoxelDebris,
    matters: BTreeMap<u16, NativeVoxelDebrisMatter>,
}

/// A voxel that flies.
#[derive(Debug, Clone, Copy)]
struct Piece {
    cell: [i64; 3],
    value: VoxelValue,
    /// In how many cubes.
    cubes: u8,
    slow: bool,
    velocity: [f32; 3],
}

/// The grid that voxels went out of, as it was then.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Grid {
    pub drawn: Drawn,
    /// Where a body stood.
    pub pose: VoxelBodyPose,
    pub cell_size: f64,
    /// The address a body's first cell has for its pictures.
    pub texture_origin: [i64; 3],
}

/// The voxels one edit threw, until the call settles.
#[derive(Debug, Clone)]
pub(crate) struct Thrown {
    grid: Grid,
    flight: Flight,
    seed: u32,
    pieces: Vec<Piece>,
    /// How far the call had moved the world when the edit was made.
    pub shifted: [f64; 3],
}

/// A number from 0 to 1, the same for the same three.
fn share(seed: u32, piece: u32, nth: u32) -> f32 {
    let mut word = u64::from(seed)
        .wrapping_add(u64::from(piece) << 32 | u64::from(nth))
        .wrapping_mul(0x9e37_79b9_7f4a_7c15);
    word = (word ^ word >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ word >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((word ^ word >> 31) >> 40) as f32 / (1u64 << 24) as f32
}

fn length([x, y, z]: [f32; 3]) -> f32 {
    (x * x + y * y + z * z).sqrt()
}

/// Which way is open from `cell`, the longer it is the more: none where it is
/// as open the other way.
fn way_out(cell: [i64; 3], looks: i64, open: &impl Fn([i64; 3]) -> bool) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    let faces = (0..3).flat_map(|axis| {
        [-1, 1].map(|side| {
            let mut way = [0i64; 3];
            way[axis] = side;
            way
        })
    });
    let corners = (0..8).map(|corner| [0, 1, 2].map(|axis| (corner >> axis & 1) * 2 - 1));
    for way in faces.chain(corners) {
        let clear = (1..=looks)
            .take_while(|&far| open([0, 1, 2].map(|axis| cell[axis] + way[axis] * far)))
            .count() as f32;
        let along = length(way.map(|along| along as f32));
        for axis in 0..3 {
            out[axis] += way[axis] as f32 / along * clear * clear;
        }
    }
    let long = length(out);
    let scale = looks as f32 / LOOKS_MIN as f32;
    // As good as closed in, or open all around.
    if long < 4.0 * scale * scale {
        return [0.0; 3];
    }
    out.map(|along| along / long)
}

impl Flight {
    /// The debris a request asks for, if any, in a game with `settings`.
    ///
    /// # Safety
    /// `matters` holds `len` rows for the call.
    pub unsafe fn asked(
        mut how: NativeVoxelDebris,
        settings: NativeVoxelDebrisSettings,
        matters: *const NativeVoxelDebrisMatter,
        len: usize,
    ) -> Result<Option<Self>, CsharpEngineServicesError> {
        how.share *= settings.share;
        if how.most == 0 || how.share <= 0.0 {
            return Ok(None);
        }
        // SAFETY: the caller's.
        let matters = unsafe { borrowed_slice(matters, len, "voxel debris matters")? };
        let slots = matters.iter();
        let matters = slots
            .filter_map(|row| Some((u16::try_from(row.material_slot).ok()?, *row)))
            .collect();
        Ok(Some(Self { how, matters }))
    }

    fn matter(&self, slot: u16) -> NativeVoxelDebrisMatter {
        self.matters.get(&slot).copied().unwrap_or(MATTER)
    }

    /// Throw some of `gone`, the voxels that went out of `grid`: `moving` is
    /// how fast its matter was at a cell, and `open` says which of its cells
    /// are now empty.
    pub fn throw(
        self,
        grid: Grid,
        gone: &[Gone],
        moving: impl Fn([i64; 3]) -> [f64; 3],
        open: impl Fn([i64; 3]) -> bool,
    ) -> Option<Thrown> {
        let first = gone.first()?;
        let seed = first.cell.iter().fold(gone.len() as u32, |seed, along| {
            (seed ^ *along as u32).wrapping_mul(0x0100_0193)
        });
        let count = gone.len() as f32;
        let middle = [0, 1, 2]
            .map(|axis| gone.iter().map(|gone| gone.cell[axis] as f32).sum::<f32>() / count);
        // Those side by side leave by one way: some dozens of ways in all.
        let block = (count / WAYS).cbrt().log2().ceil().clamp(1.0, 4.0) as u32;
        let looks = looks_for(grid.cell_size);
        let mut ways = BTreeMap::new();
        // How many cubes for a voxel of each material there is.
        let mut shares = BTreeMap::new();
        for value in gone.iter().map(|gone| gone.value) {
            (shares.entry(value.material())).or_insert_with_key(|material| {
                material.map_or(0.0, |slot| self.matter(slot.raw()).share * self.how.share)
            });
        }
        let wanted = (gone.iter()).map(|gone| shares[&gone.value.material()] * gone.hit.share);
        let flying = cubes(wanted, self.how.most as usize, seed);
        let mut pieces = Vec::with_capacity(flying.len());
        for (index, (at, cubes)) in (0u32..).zip(flying) {
            let gone = gone[at];
            let Some(slot) = gone.value.material().map(|slot| slot.raw()) else {
                continue;
            };
            let matter = self.matter(slot);
            let random = |nth| share(seed, index, nth);
            let out = *(ways.entry(gone.cell.map(|along| along >> block)))
                .or_insert_with(|| way_out(gone.cell, looks, &open));
            // Where nothing says which way, they part from their middle.
            let from = [0, 1, 2].map(|axis| gone.cell[axis] as f32 - middle[axis]);
            let far = length(from).max(1.0);
            let up = random(1) * 2.0 - 1.0;
            let (sin, cos) = (random(2) * std::f32::consts::TAU).sin_cos();
            let level = (1.0 - up * up).max(0.0).sqrt();
            let any = [cos * level, up, sin * level];
            let spread = self.how.spread.clamp(0.0, 1.0);
            let way = [0, 1, 2].map(|axis| {
                (out[axis] + from[axis] / far * 0.35) * (1.0 - spread) + any[axis] * spread
            });
            let speed = self.how.speed * matter.speed * gone.hit.speed;
            let speed = speed * (0.3 + 0.7 * random(3));
            let long = length(way).max(1e-3);
            let way = way.map(|along| f64::from(along / long * speed));
            let turned = VoxelBodyPose {
                translation: core_space::WorldPos::ORIGIN,
                ..grid.pose
            }
            .to_world(way);
            let had = moving(gone.cell);
            let (push, hit) = (self.how.push, gone.hit.push);
            let velocity = [
                turned.x + had[0] + f64::from(push.x + hit.x),
                turned.y + had[1] + f64::from(push.y + hit.y),
                turned.z + had[2] + f64::from(push.z + hit.z),
            ];
            pieces.push(Piece {
                cell: gone.cell,
                value: gone.value,
                cubes,
                slow: gone.hit.speed < SLOW,
                velocity: velocity.map(|along| along as f32),
            });
        }
        (!pieces.is_empty()).then_some(Thrown {
            grid,
            flight: self,
            seed,
            pieces,
            shifted: [0.0; 3],
        })
    }
}

impl Thrown {
    /// No more cubes than there is `room` for, and fewer of all alike.
    fn thin(&mut self, room: usize) {
        let all: usize = (self.pieces.iter())
            .map(|piece| usize::from(piece.cubes))
            .sum();
        if all <= room {
            return;
        }
        let wanted = self.pieces.iter().map(|piece| f32::from(piece.cubes));
        self.pieces = (cubes(wanted, room, self.seed).into_iter())
            .map(|(at, cubes)| Piece {
                cubes,
                ..self.pieces[at]
            })
            .collect();
    }
}

/// A face of a voxel as it is drawn: its material, and over how many cells the
/// pictures of that repeat.
#[derive(Debug, Clone)]
pub(crate) struct Face {
    pub material: Arc<str>,
    pub period: Option<f64>,
}

/// By a chunk's corner and a voxel in it, which of a throw's looks that has
/// and whether it has relief; none where nothing draws it.
type Looks = BTreeMap<([i64; 3], VoxelValue), Option<(u16, bool)>>;

/// Where cells from `origin` on are on pictures that repeat over `period`
/// cells.
fn tile_origin(origin: [i64; 3], faces: &[Face; 6]) -> [f64; 3] {
    let period = faces[0].period;
    let alike = faces.iter().all(|face| face.period == period);
    origin.map(|cell| match period.filter(|_| alike) {
        Some(period) => render_model::wrap_by_period(cell as f64, period),
        None => cell as f64,
    })
}

#[derive(Default)]
pub(crate) struct RuntimeDebris {
    grounds: Grounds,
    air: Air,
    /// How many throws there have been.
    throws: u64,
}

impl RuntimeDebris {
    /// How many cubes are in the air or lie there.
    pub(crate) fn there(&self) -> usize {
        self.air.there()
    }

    /// Send what the call threw, and what is solid around all that flies, to
    /// the renderer. `seconds` have passed, and the call moved the world by
    /// `shifted`.
    pub(crate) fn settle(
        &mut self,
        seconds: f64,
        shifted: [f64; 3],
        bodies: &mut RuntimeVoxelBodiesBridge,
        spatial: &mut RuntimeSpatialBridge,
        scenes: &RuntimeVoxelScenePresentationBridge,
    ) -> Vec<DebrisProjectionOp> {
        self.grounds.advance(seconds, shifted);
        self.air.advance(seconds);
        let mut thrown = bodies.take_thrown();
        thrown.append(&mut spatial.thrown);
        let mut throws = Vec::new();
        let most = spatial.debris.most as usize;
        for thrown in &mut thrown {
            thrown.thin(self.air.room(most));
            self.send(thrown, shifted, bodies, spatial, scenes, &mut throws);
        }
        let mut ops = self.grounds.settle(bodies, spatial, scenes);
        let going = self.air.make_way(most).into_iter();
        ops.extend(going.map(|(throw, pieces)| DebrisProjectionOp::Hurry { throw, pieces }));
        ops.extend(throws.into_iter().map(DebrisProjectionOp::Throw));
        ops
    }

    fn send(
        &mut self,
        thrown: &Thrown,
        shifted: [f64; 3],
        bodies: &RuntimeVoxelBodiesBridge,
        spatial: &RuntimeSpatialBridge,
        scenes: &RuntimeVoxelScenePresentationBridge,
        throws: &mut Vec<DebrisThrow>,
    ) {
        let (how, grid) = (thrown.flight.how, thrown.grid);
        // The throw's cell 0 is one near its voxels.
        let (base, place, chunk_size) = match grid.drawn {
            Drawn::Body(_) => {
                let [x, y, z] = [0, 1, 2].map(|axis| shifted[axis] - thrown.shifted[axis]);
                let place = grid.pose.translation + WorldVec::new(x, y, z);
                ([0; 3], place, None)
            }
            Drawn::Session(session) => {
                let Some(session) = spatial.sessions.get(&session.value) else {
                    return;
                };
                let least = |axis: usize| thrown.pieces.iter().map(|piece| piece.cell[axis]).min();
                let base = [0, 1, 2].map(|axis| least(axis).unwrap_or(0));
                let cells = session.scene.voxel_world().grid();
                let place = cells.voxel_min_world(VoxelCoord::new(base[0], base[1], base[2]));
                (base, place, Some(i64::from(session.scene.chunk_size())))
            }
        };
        let faces = |slot: u16, state: u16| -> Option<([Face; 6], bool)> {
            let face = |direction| state_direction(direction, state);
            match grid.drawn {
                Drawn::Body(presentation) => bodies.debris_faces(presentation, slot, state, face),
                Drawn::Session(session) => scenes.debris_faces(session, slot, state, face),
            }
        };
        // A chunk's pictures count from its own corner, a body's from its
        // grid's.
        let chunk_of = |cell: [i64; 3]| {
            chunk_size.map_or(grid.texture_origin, |size| {
                cell.map(|along| along.div_euclid(size) * size)
            })
        };
        let mut looks: Looks = BTreeMap::new();
        let mut described = Vec::new();
        // Those that turn and last alike are of one throw.
        let mut flying: BTreeMap<(bool, u32), Vec<DebrisPiece>> = BTreeMap::new();
        let (mut fastest, mut longest) = (0.0f32, 0.0f32);
        for (index, piece) in (0u32..).zip(&thrown.pieces) {
            let Some(slot) = piece.value.material().map(|slot| slot.raw()) else {
                continue;
            };
            let matter = thrown.flight.matter(slot);
            let chunk = chunk_of(piece.cell);
            let look = *looks.entry((chunk, piece.value)).or_insert_with(|| {
                let state = piece.value.state().plain().raw();
                let (faces, relief) = faces(slot, state)?;
                let start = tile_origin(chunk, &faces);
                // Of a body, cell 0 is the chunk's own corner.
                let into = match grid.drawn {
                    Drawn::Body(_) => [0; 3],
                    Drawn::Session(_) => [0, 1, 2].map(|axis| base[axis] - chunk[axis]),
                };
                described.push(DebrisLook {
                    materials: faces.map(|face| face.material),
                    turns: (state & 3) as u8,
                    tile_origin: [0, 1, 2].map(|axis| (start[axis] + into[axis] as f64) as f32),
                    restitution: matter.bounce,
                    friction: matter.friction,
                });
                Some(((described.len() - 1) as u16, relief))
            });
            let Some((look, relief)) = look else {
                continue;
            };
            fastest = fastest.max(length(piece.velocity));
            let whole = DebrisPiece {
                cell: [0, 1, 2].map(|axis| (piece.cell[axis] - base[axis]) as i16),
                look,
                velocity: piece.velocity,
                half: None,
            };
            let seconds = (how.seconds * matter.seconds).max(0.1);
            longest = longest.max(seconds);
            let out = flying.entry((piece.slow, seconds.to_bits())).or_default();
            let random = |nth| share(thrown.seed ^ 0x5bd1_e995, index, nth);
            let halves = matter.halves.max(if relief { RELIEF } else { 0.0 });
            if piece.cubes == 1 && random(0) >= halves {
                out.push(whole);
                continue;
            }
            let first = (random(1) * 8.0) as u8;
            for (nth, corner) in (0..u32::from(piece.cubes)).zip(HALVES) {
                let half = (first ^ corner) & 7;
                let apart = |axis: u32| {
                    let side = f32::from(half >> axis & 1) * 2.0 - 1.0;
                    side * how.speed * 0.15 * (0.5 + random(2 + nth * 3 + axis))
                };
                out.push(DebrisPiece {
                    half: Some(half),
                    velocity: [0, 1, 2].map(|axis| whole.velocity[axis] + apart(axis as u32)),
                    ..whole
                });
            }
        }
        if described.is_empty() {
            return;
        }
        let pose = VoxelBodyPose {
            translation: place,
            ..grid.pose
        };
        self.grounds.throw(
            (thrown.pieces.iter()).map(|piece| {
                pose.to_world(
                    [0, 1, 2].map(|axis| {
                        ((piece.cell[axis] - base[axis]) as f64 + 0.5) * grid.cell_size
                    }),
                )
            }),
            fastest,
            longest,
            &how,
        );
        for ((slow, seconds), mut pieces) in flying {
            // Those of a look side by side.
            pieces.sort_by_key(|piece| piece.look);
            let seconds = f32::from_bits(seconds);
            self.throws += 1;
            let throw = DebrisThrow {
                throw: self.throws,
                pose: DebrisPose {
                    position: [place.x, place.y, place.z].map(|along| along as f32),
                    rotation: grid.pose.rotation.map(|part| part as f32),
                },
                cell_size: grid.cell_size as f32,
                seed: thrown.seed ^ u32::from(slow),
                spin: [0.0; 3],
                tumble: how.tumble * if slow { CRUMBLES } else { 1.0 },
                gravity: [how.gravity.x, how.gravity.y, how.gravity.z],
                seconds: [seconds * 0.5, seconds],
                looks: described.clone(),
                pieces: pieces.into_iter().map(DebrisPiece::pack).collect(),
            };
            self.air.throw(&throw);
            throws.push(throw);
        }
    }
}

#[cfg(test)]
mod tests;
