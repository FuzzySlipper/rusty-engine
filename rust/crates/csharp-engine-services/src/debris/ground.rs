//! What debris bounces off: the solid cells of the scenes and voxel bodies
//! near what flies, sent to the renderer in bricks as far as it can have come
//! by now. They are found from brick to brick, outward from where it broke
//! out and through no brick that is solid all through, so what lies behind
//! walls costs nothing; and what an edit changed of them is sent again.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord, WorldPos, WorldVec};
use csharp_engine_abi::*;
use engine_spatial::{VoxelBody, VoxelBodyId, VoxelBodyPose, VoxelCollisionScene};
use render_presentation::{
    DebrisGround, DebrisPose, DebrisProjectionOp, DEBRIS_BRICK_EDGE, DEBRIS_BRICK_WORDS,
};

use crate::{
    spatial::RuntimeSpatialBridge, voxel_bodies::RuntimeVoxelBodiesBridge,
    voxel_scene_presentation::RuntimeVoxelScenePresentationBridge,
};

const EDGE: i64 = DEBRIS_BRICK_EDGE as i64;
/// How long a call goes on reading bricks: one that threw debris, which meets
/// what is near it at once, and one after it.
const AT_ONCE: Duration = Duration::from_micros(800);
const EACH_CALL: Duration = Duration::from_micros(250);
/// No debris is followed farther than this, in metres.
const FARTHEST: f64 = 10.0;
/// How far ahead of the debris bricks are sent, in seconds of its flight.
const AHEAD: f64 = 0.25;
/// How often it is looked how far it can have come by now, in seconds.
const EVERY: f64 = 0.05;
/// The most bodies it bounces off at once, the nearest; the renderer has
/// room for these and some scenes (render-wgpu `debris/ground.rs`).
const MOST_BODIES: usize = 48;
/// The most bricks of a grid the renderer has at once, of its 4,096; those
/// nearest to where debris broke out come first.
const MOST_SENT: usize = 3_000;
/// Places where debris broke out that are nearer to each other are one, in
/// metres.
const START: f64 = 0.4;
/// Throws no farther apart than this are followed as one, in metres.
const SAME: f64 = 1.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Scene(u64),
    Body(u64),
}

/// The cells of a grid that debris may bounce off.
#[derive(Clone, Copy)]
enum Cells<'a> {
    Scene(&'a VoxelCollisionScene),
    Body(&'a VoxelBody),
}

/// Debris in flight.
struct Flying {
    place: WorldPos,
    /// How far from there the farthest of it broke out.
    wide: f64,
    speed: f64,
    pull: f64,
    born: f64,
    ends: f64,
    /// Where it broke out, [`START`] apart, for the grids that come to be near.
    starts: Vec<WorldPos>,
    walks: BTreeMap<Key, Walk>,
}

/// How far the bricks of a grid were gone through for what flies.
#[derive(Default)]
struct Walk {
    seen: HashSet<[i32; 3]>,
    ahead: VecDeque<[i32; 3]>,
    /// Bricks farther off than it can be yet, and when they were last looked
    /// at.
    later: Vec<[i32; 3]>,
    looked: f64,
}

/// A grid the renderer was told of.
struct Told {
    id: u64,
    /// The cell its bricks count from: near what flies, so that places keep
    /// their precision.
    base: [i64; 3],
    pose: DebrisPose,
    /// What it was when its bricks were read (`VoxelCollisionScene::mesh_state`,
    /// or the count of a body's cuts).
    state: u64,
    bricks: HashMap<[i32; 3], u32>,
    /// How many of them the renderer has: all that are not open.
    sent: usize,
    /// Bricks that what is gone by now had come to.
    left: Vec<[i32; 3]>,
}

#[derive(Default)]
pub(super) struct Grounds {
    clock: f64,
    flying: Vec<Flying>,
    told: BTreeMap<Key, Told>,
    last: u64,
    /// Debris was thrown in this call.
    fresh: bool,
}

fn apart(a: WorldPos, b: WorldPos) -> f64 {
    let off = a - b;
    (off.x * off.x + off.y * off.y + off.z * off.z).sqrt()
}

impl Flying {
    fn start_at(&mut self, places: &[WorldPos]) {
        let part = |place: WorldPos| {
            let off = place - self.place;
            [off.x, off.y, off.z].map(|along| (along / START).floor() as i32)
        };
        let mut had: HashSet<_> = self.starts.iter().map(|place| part(*place)).collect();
        let new = places.iter().filter(|place| had.insert(part(**place)));
        let new: Vec<_> = new.copied().collect();
        self.starts.extend(new);
    }

    /// Whether some of it can have come to within `round` of `place`.
    fn reaches(&self, place: WorldPos, round: f64, clock: f64) -> bool {
        let time = clock - self.born + AHEAD;
        let off = place - self.place;
        let wide = self.wide + round;
        let across = off.x.hypot(off.z) - wide;
        let far = (self.speed * time).min(self.speed * 1.2 + 1.0) + 0.5;
        let fallen = self.speed * time + 0.5 * self.pull * time * time + 0.5;
        let risen = if self.pull > 0.0 {
            (self.speed * time).min(self.speed * self.speed / (2.0 * self.pull)) + 0.5
        } else {
            far
        };
        across <= far.min(FARTHEST)
            && off.y - wide <= risen.min(FARTHEST)
            && -off.y - wide <= fallen.min(FARTHEST)
    }
}

impl Cells<'_> {
    fn state(&self) -> u64 {
        match self {
            Self::Scene(scene) => scene.mesh_state(),
            Self::Body(body) => body.revisions().occupancy,
        }
    }

    fn cell_size(&self) -> f64 {
        match self {
            Self::Scene(scene) => scene.voxel_size(),
            Self::Body(body) => body.cell_size(),
        }
    }

    /// Where the low corner of `cell` stands, and how the grid is turned.
    fn pose(&self, cell: [i64; 3]) -> VoxelBodyPose {
        match self {
            Self::Scene(scene) => {
                let grid = scene.voxel_world().grid();
                VoxelBodyPose::at(grid.voxel_min_world(VoxelCoord::new(cell[0], cell[1], cell[2])))
            }
            Self::Body(body) => {
                let corner = cell.map(|along| along as f64 * body.cell_size());
                VoxelBodyPose {
                    translation: body.pose().to_world(corner),
                    ..body.pose()
                }
            }
        }
    }

    /// A body's bricks along each axis; a scene has no end.
    fn bricks(&self) -> Option<[i32; 3]> {
        let Self::Body(body) = self else {
            return None;
        };
        let dims = body.dims();
        Some([dims.x(), dims.y(), dims.z()].map(|cells| cells.div_ceil(DEBRIS_BRICK_EDGE) as i32))
    }

    /// What the brick from cell `low` on is, and its cells if it is neither
    /// open nor solid all through.
    fn brick(&self, low: [i64; 3], words: &mut [u32; DEBRIS_BRICK_WORDS]) -> u32 {
        match self {
            Self::Scene(scene) => scene_brick(scene, low, words),
            Self::Body(body) => {
                *words = [0; DEBRIS_BRICK_WORDS];
                let dims = body.dims();
                for z in 0..DEBRIS_BRICK_EDGE {
                    for y in 0..DEBRIS_BRICK_EDGE {
                        let (at_y, at_z) = (low[1] as u32 + y, low[2] as u32 + z);
                        if at_y >= dims.y() || at_z >= dims.z() {
                            continue;
                        }
                        // A row starts on a word, whose bits a brick's are a
                        // fourth of.
                        let row = body.solid().row(at_y, at_z);
                        let word = row.get(low[0] as usize / 64).copied().unwrap_or(0);
                        set_row(
                            words,
                            y,
                            z,
                            (word >> (low[0] as usize % 64)) as u32 & 0xffff,
                        );
                    }
                }
            }
        }
        if words.iter().all(|word| *word == 0) {
            DebrisGround::OPEN
        } else if words.iter().all(|word| *word == u32::MAX) {
            DebrisGround::SOLID
        } else {
            DebrisGround::CELLS
        }
    }
}

fn set_row(words: &mut [u32; DEBRIS_BRICK_WORDS], y: u32, z: u32, bits: u32) {
    let row = y + DEBRIS_BRICK_EDGE * z;
    words[row as usize / 2] |= bits << (16 * (row % 2));
}

fn scene_brick(scene: &VoxelCollisionScene, low: [i64; 3], words: &mut [u32; DEBRIS_BRICK_WORDS]) {
    *words = [0; DEBRIS_BRICK_WORDS];
    let size = i64::from(scene.chunk_size());
    let passes = scene.noncollidable_materials();
    // The chunks the brick has a part in: one, where a chunk is of whole
    // bricks.
    let [first, last] = [0, EDGE - 1].map(|on| low.map(|along| (along + on).div_euclid(size)));
    for cz in first[2]..=last[2] {
        for cy in first[1]..=last[1] {
            for cx in first[0]..=last[0] {
                let Some(chunk) = scene.voxel_world().get(ChunkCoord::new(cx, cy, cz)) else {
                    continue;
                };
                let holds = |stops: bool| {
                    chunk.may_hold(|value| {
                        (value.material()).is_some_and(|slot| passes.contains(&slot.raw()) != stops)
                    })
                };
                // Far ground and grass stop nothing.
                if !passes.is_empty() && !holds(true) {
                    continue;
                }
                let sieves = !passes.is_empty() && holds(false);
                let rows = chunk.solid_rows();
                let corner = [cx * size, cy * size, cz * size];
                // The brick's cells that are the chunk's.
                let from = [0, 1, 2].map(|axis| (corner[axis] - low[axis]).max(0));
                let to = [0, 1, 2].map(|axis| (corner[axis] + size - low[axis]).min(EDGE));
                let mask = ((1u64 << (to[0] - from[0])) - 1) as u32;
                for z in from[2]..to[2] {
                    for y in from[1]..to[1] {
                        let [lx, ly, lz] = [
                            low[0] + from[0] - corner[0],
                            low[1] + y - corner[1],
                            low[2] + z - corner[2],
                        ];
                        let mut bits = (rows.row(ly as usize, lz as usize) >> lx) as u32 & mask;
                        if sieves && bits != 0 {
                            for x in 0..to[0] - from[0] {
                                let cell =
                                    LocalVoxelCoord::new((lx + x) as u32, ly as u32, lz as u32);
                                let slot = chunk.get(cell).and_then(|value| value.material());
                                if slot.is_some_and(|slot| passes.contains(&slot.raw())) {
                                    bits &= !(1 << x);
                                }
                            }
                        }
                        set_row(words, y as u32, z as u32, bits << from[0]);
                    }
                }
            }
        }
    }
}

fn sent(pose: VoxelBodyPose) -> DebrisPose {
    let place = pose.translation;
    DebrisPose {
        position: [place.x, place.y, place.z].map(|along| along as f32),
        rotation: pose.rotation.map(|part| part as f32),
    }
}

impl Told {
    fn low(&self, brick: [i32; 3]) -> [i64; 3] {
        [0, 1, 2].map(|axis| self.base[axis] + i64::from(brick[axis]) * EDGE)
    }

    /// Read `brick` for the renderer; what it is.
    fn tell(&mut self, cells: Cells<'_>, brick: [i32; 3], told: &mut DebrisGround) -> u32 {
        let mut words = [0; DEBRIS_BRICK_WORDS];
        let kind = cells.brick(self.low(brick), &mut words);
        let had = self.bricks.insert(brick, kind);
        let sent = |kind: u32| usize::from(kind != DebrisGround::OPEN);
        self.sent = self.sent + sent(kind) - had.map_or(0, sent);
        // What it was not told of is open to it.
        if kind != DebrisGround::OPEN || had.is_some_and(|had| had != kind) {
            let [x, y, z] = brick.map(|along| along as u32);
            told.bricks.push([x, y, z, kind]);
            if kind == DebrisGround::CELLS {
                told.cells.extend(words);
            }
        }
        kind
    }
}

impl Told {
    /// Let go of the bricks that only what is gone had come to.
    fn let_go<'a>(
        &mut self,
        walks: impl Iterator<Item = &'a Walk> + Clone,
        told: &mut DebrisGround,
    ) {
        for brick in std::mem::take(&mut self.left) {
            if walks.clone().any(|walk| walk.seen.contains(&brick)) {
                continue;
            }
            let had = self.bricks.remove(&brick);
            if had.is_some_and(|had| had != DebrisGround::OPEN) {
                self.sent -= 1;
                let [x, y, z] = brick.map(|along| along as u32);
                told.bricks.push([x, y, z, DebrisGround::OPEN]);
            }
        }
    }
}

impl Walk {
    fn come(&mut self, brick: [i32; 3], bricks: Option<[i32; 3]>) {
        let outside = bricks.is_some_and(|bricks| {
            (0..3).any(|axis| brick[axis] < 0 || brick[axis] >= bricks[axis])
        });
        if !outside && self.seen.insert(brick) {
            self.ahead.push_back(brick);
        }
    }

    fn come_beside(&mut self, brick: [i32; 3], bricks: Option<[i32; 3]>) {
        for axis in 0..3 {
            for side in [-1, 1] {
                let mut beside = brick;
                beside[axis] += side;
                self.come(beside, bricks);
            }
        }
    }
}

impl Grounds {
    pub fn advance(&mut self, seconds: f64, [x, y, z]: [f64; 3]) {
        self.clock += seconds;
        let clock = self.clock;
        let told = &mut self.told;
        self.flying.retain_mut(|flying| {
            let flies = flying.ends > clock;
            if !flies {
                for (key, walk) in std::mem::take(&mut flying.walks) {
                    if let Some(told) = told.get_mut(&key) {
                        told.left.extend(walk.seen);
                    }
                }
            }
            flies
        });
        let shifted = WorldVec::new(x, y, z);
        for flying in &mut self.flying {
            flying.place = flying.place + shifted;
            for start in &mut flying.starts {
                *start = *start + shifted;
            }
        }
        self.fresh = false;
    }

    /// Debris breaks out at `places`, the fastest at `speed`, for `seconds`.
    pub fn throw(
        &mut self,
        places: impl Iterator<Item = WorldPos>,
        speed: f32,
        seconds: f32,
        how: &NativeVoxelDebris,
    ) {
        let places: Vec<_> = places.collect();
        let count = places.len() as f64;
        let sum = places.iter().fold([0.0; 3], |sum, place| {
            [sum[0] + place.x, sum[1] + place.y, sum[2] + place.z]
        });
        let middle = WorldPos::new(sum[0] / count, sum[1] / count, sum[2] / count);
        let wide = (places.iter()).fold(0.0f64, |wide, place| wide.max(apart(*place, middle)));
        let ends = self.clock + f64::from(seconds) + AHEAD;
        let pull = f64::from(-how.gravity.y).max(0.0);
        let speed = f64::from(speed);
        self.fresh = true;
        let clock = self.clock;
        let near = (self.flying.iter_mut()).find(|flying| {
            apart(flying.place, middle) < SAME && wide < flying.wide + SAME && flying.born < clock
        });
        if let Some(same) = near {
            same.ends = same.ends.max(ends);
            same.speed = same.speed.max(speed);
            same.pull = same.pull.max(pull);
            same.wide = same.wide.max(wide + apart(same.place, middle));
            same.start_at(&places);
            return;
        }
        let mut flying = Flying {
            place: middle,
            wide,
            speed,
            pull,
            born: clock,
            ends,
            starts: Vec::new(),
            walks: BTreeMap::new(),
        };
        flying.start_at(&places);
        self.flying.push(flying);
    }

    /// Tell the renderer of what is solid where debris is or comes to.
    pub fn settle(
        &mut self,
        bodies: &mut RuntimeVoxelBodiesBridge,
        spatial: &RuntimeSpatialBridge,
        scenes: &RuntimeVoxelScenePresentationBridge,
    ) -> Vec<DebrisProjectionOp> {
        let mut ops = Vec::new();
        if self.flying.is_empty() && self.told.is_empty() {
            return ops;
        }
        let clock = self.clock;
        let mut grids: Vec<(Key, Cells<'_>)> = Vec::new();
        if !self.flying.is_empty() {
            for (session, state) in &spatial.sessions {
                if scenes.stands_in_scene(NativeSpatialSessionHandle { value: *session }) {
                    grids.push((Key::Scene(*session), Cells::Scene(state.scene.as_ref())));
                }
            }
            grids.extend(self.bodies_near(bodies));
        }
        let live: BTreeSet<Key> = grids.iter().map(|(key, _)| *key).collect();
        self.told.retain(|key, told| {
            let stays = live.contains(key);
            if !stays {
                ops.push(DebrisProjectionOp::DropGround { grid: told.id });
            }
            stays
        });
        let told = &self.told;
        for flying in &mut self.flying {
            flying.walks.retain(|key, _| told.contains_key(key));
        }
        let started = Instant::now();
        let time = if self.fresh { AT_ONCE } else { EACH_CALL };
        for (key, cells) in grids {
            if let Some(op) = self.tell(key, cells, || started.elapsed() < time, clock) {
                ops.push(DebrisProjectionOp::Ground(op));
            }
        }
        ops
    }

    /// The bodies debris can have come to, the nearest first.
    fn bodies_near<'a>(&self, bodies: &'a mut RuntimeVoxelBodiesBridge) -> Vec<(Key, Cells<'a>)> {
        let mut near: Vec<(f64, VoxelBodyId, &VoxelBody)> = Vec::new();
        for (id, body) in bodies.where_they_are() {
            let size = body.cell_size();
            let dims = body.dims();
            let half = [dims.x(), dims.y(), dims.z()].map(|cells| f64::from(cells) * size * 0.5);
            let middle = body.pose().to_world(half);
            let round = half.iter().map(|half| half * half).sum::<f64>().sqrt();
            let nearest = (self.flying.iter())
                .filter(|flying| flying.reaches(middle, round, self.clock))
                .map(|flying| apart(middle, flying.place) - round)
                .min_by(f64::total_cmp);
            if let Some(nearest) = nearest {
                near.push((nearest, id, body));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MOST_BODIES);
        near.into_iter()
            .map(|(_, id, body)| (Key::Body(id.0), Cells::Body(body)))
            .collect()
    }

    /// What is new of one grid.
    fn tell(
        &mut self,
        key: Key,
        cells: Cells<'_>,
        more: impl Fn() -> bool,
        clock: f64,
    ) -> Option<DebrisGround> {
        let size = cells.cell_size();
        let bounds = cells.bricks();
        let last = &mut self.last;
        let known = self.told.contains_key(&key);
        let told = self.told.entry(key).or_insert_with(|| {
            *last += 1;
            let base = match cells {
                Cells::Body(_) => [0; 3],
                // The brick the first debris broke out in.
                Cells::Scene(scene) => {
                    let grid = scene.voxel_world().grid();
                    let at = grid.world_to_voxel(self.flying[0].place).to_array();
                    at.map(|along| along.div_euclid(EDGE) * EDGE)
                }
            };
            Told {
                id: *last,
                base,
                pose: sent(cells.pose(base)),
                state: cells.state(),
                bricks: HashMap::new(),
                sent: 0,
                left: Vec::new(),
            }
        });
        let stands = cells.pose(told.base);
        let mut op = DebrisGround {
            grid: told.id,
            pose: sent(stands),
            cell_size: size as f32,
            bricks: Vec::new(),
            cells: Vec::new(),
        };
        let walks = self.flying.iter();
        told.let_go(walks.filter_map(|flying| flying.walks.get(&key)), &mut op);
        // What changed since is read again; the walls that opened let on.
        if known && told.state != cells.state() {
            let dirty = match cells {
                Cells::Scene(scene) => scene.dirty_chunks_since(told.state),
                Cells::Body(_) => None,
            };
            let chunk = match cells {
                Cells::Scene(scene) => i64::from(scene.chunk_size()),
                Cells::Body(_) => EDGE,
            };
            let dirty: Option<Vec<[i64; 3]>> = dirty.map(|chunks| chunks.into_iter().collect());
            let again: Vec<_> = (told.bricks.iter())
                .filter(|(brick, _)| {
                    let low = told.low(**brick);
                    let [first, last] =
                        [0, EDGE - 1].map(|on| low.map(|along| (along + on).div_euclid(chunk)));
                    let touches = |changed: &[i64; 3]| {
                        (0..3).all(|axis| (first[axis]..=last[axis]).contains(&changed[axis]))
                    };
                    dirty.as_ref().is_none_or(|dirty| dirty.iter().any(touches))
                })
                .map(|(brick, kind)| (*brick, *kind))
                .collect();
            for (brick, had) in again {
                let kind = told.tell(cells, brick, &mut op);
                if had == DebrisGround::SOLID && kind != had {
                    for flying in &mut self.flying {
                        if let Some(walk) = flying.walks.get_mut(&key) {
                            if walk.seen.contains(&brick) {
                                walk.come_beside(brick, bounds);
                            }
                        }
                    }
                }
            }
            told.state = cells.state();
        }
        let middle = f64::from(DEBRIS_BRICK_EDGE) * 0.5;
        for flying in &mut self.flying {
            let known = flying.walks.remove(&key);
            let new = known.is_none();
            let mut walk = known.unwrap_or_default();
            if new || self.fresh {
                for start in &flying.starts {
                    let at = stands.to_local(*start);
                    let mut brick = at.map(|along| (along / size / EDGE as f64).floor() as i32);
                    if let Some(bricks) = bounds {
                        brick = [0, 1, 2].map(|axis| brick[axis].clamp(0, bricks[axis] - 1));
                    }
                    if walk.seen.insert(brick) {
                        // What is near is met first.
                        walk.ahead.push_front(brick);
                    }
                }
            }
            if new || self.fresh || clock >= walk.looked + EVERY {
                walk.looked = clock;
                walk.ahead.extend(walk.later.drain(..));
            }
            while let Some(brick) = walk.ahead.pop_front() {
                let center =
                    [0, 1, 2].map(|axis| (f64::from(brick[axis]) * EDGE as f64 + middle) * size);
                let place = stands.to_world(center);
                if !flying.reaches(place, EDGE as f64 * size * 0.5, clock) {
                    walk.later.push(brick);
                    continue;
                }
                let kind = match told.bricks.get(&brick) {
                    Some(kind) => *kind,
                    None if told.sent < MOST_SENT && more() => told.tell(cells, brick, &mut op),
                    None => {
                        walk.ahead.push_front(brick);
                        break;
                    }
                };
                if kind != DebrisGround::SOLID {
                    walk.come_beside(brick, bounds);
                }
            }
            flying.walks.insert(key, walk);
        }
        let moved = told.pose != op.pose;
        told.pose = op.pose;
        (moved || !known || !op.bricks.is_empty()).then_some(op)
    }
}
