//! Fire (`engine.Fire`, #12372): each fire's cells live on a worker of their
//! own, which runs [`flow_fire`] in admitted time, or by the product's steps
//! ([`stepped`]). As a call finishes, the
//! bridge hands over what the product changed, the chunks of the session that
//! the fire asked for or that changed since, and the air of the places it burns
//! in, and their weather; the heat and smoke it gave go to those places. Calls read what the
//! worker last published.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{Arc, Weak},
};

use core_space::{ChunkCoord, LocalVoxelCoord, VoxelCoord};
use csharp_engine_abi::*;
use engine_spatial::{VoxelBody, VoxelBodyId, VoxelBodyRevisions, VoxelCollisionScene};
use flow_fire::{Cell, Origin, Stance, Torch, What, SIDE};
use svc_volume::VoxelChunk;

use crate::{
    admitted_work::still_pending,
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    voxel_bodies::{Parent, RuntimeVoxelBodiesBridge},
    voxel_place::{Gift, PlaceAir, RuntimeVoxelPlaceBridge, Standing},
    CsharpEngineServicesError,
};

mod ground;
mod kept;
mod skies;
mod stepped;
mod worker;
use ground::{Tile, Under};
use kept::{Keepsake, Kept};
use stepped::Stepped;
use worker::{
    fire_coarsen, Ask, Back, Blocks, Captured, Cells, Changes, Done, Event, Picture, Put, Snapshot,
    Spot, Weather, Worker, COLUMNS, SOLID,
};

/// The share of a fire's watts that leaves it as light.
const SHINES: f32 = 0.3;
/// How many of its widths away a cluster of fires is one light.
const FAR: f32 = 2.0;
/// The cover of a column with none.
const BARE: u32 = u32::MAX;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_FIRE", message)
}

/// How a session's frame lies over a fire's cells: where the corner of cell
/// 0, 0, 0 is, a fire cell's side in metres, and how many session voxels pool
/// into one fire cell along each axis.
#[derive(Debug, Clone, Copy)]
struct Frame {
    corner: [f64; 3],
    edge: f64,
    voxel_edge: f64,
    coarsen: u32,
}

impl Frame {
    fn of(scene: &VoxelCollisionScene) -> Self {
        let corner = (scene.voxel_world().grid()).voxel_min_world(VoxelCoord::new(0, 0, 0));
        let voxel_edge = scene.voxel_size();
        let coarsen = fire_coarsen(voxel_edge, scene.chunk_size());
        Self {
            corner: [corner.x, corner.y, corner.z],
            edge: voxel_edge * f64::from(coarsen),
            voxel_edge,
            coarsen,
        }
    }

    fn cells(&self, point: NativeVec3) -> [f64; 3] {
        let point = [point.x, point.y, point.z].map(f64::from);
        [0, 1, 2].map(|axis| (point[axis] - self.corner[axis]) / self.edge)
    }

    fn point(&self, at: [f32; 3]) -> NativeVec3 {
        let [x, y, z] =
            [0, 1, 2].map(|axis| (self.corner[axis] + f64::from(at[axis]) * self.edge) as f32);
        NativeVec3 { x, y, z }
    }

    fn voxel_point(&self, at: [i64; 3]) -> NativeVec3 {
        let [x, y, z] = [0, 1, 2]
            .map(|axis| (self.corner[axis] + (at[axis] as f64 + 0.5) * self.voxel_edge) as f32);
        NativeVec3 { x, y, z }
    }

    fn cell(&self, point: NativeVec3) -> Cell {
        self.cells(point).map(|along| along.floor() as i32)
    }

    /// Where a body stands by its blocks.
    fn stance(&self, body: &VoxelBody, blocks: &Blocks) -> Stance {
        let pose = body.pose();
        let from = (blocks.phase).map(|along| -f64::from(along) * body.cell_size());
        let from = pose.to_world(from).to_array();
        let long =
            f64::from(blocks.side) * body.cell_size() / (f64::from(blocks.split) * self.edge);
        let way = |along: [f64; 3]| {
            let along = along.map(|along| along * long);
            (pose.to_world(along) - pose.to_world([0.0; 3])).to_array()
        };
        Stance {
            corner: [0, 1, 2].map(|axis| (from[axis] - self.corner[axis]) / self.edge),
            axes: [
                way([1.0, 0.0, 0.0]),
                way([0.0, 1.0, 0.0]),
                way([0.0, 0.0, 1.0]),
            ],
        }
    }

    /// How a body's cells stand for these: pooled (`side >= 1`) when no larger
    /// than the fire's edge, or subdivided (`split > 1`) to cover the full
    /// physical extent when larger.
    fn blocks(&self, body: &VoxelBody) -> Blocks {
        if body.cell_size() > self.edge * (1.0 + 1e-6) {
            let split = (body.cell_size() / self.edge).ceil().clamp(1.0, 16.0) as u32;
            Blocks {
                side: 1,
                split,
                phase: [0; 3],
            }
        } else {
            let side = (self.edge / body.cell_size()).round().max(1.0) as u32;
            Blocks {
                side,
                split: 1,
                phase: [0; 3],
            }
        }
    }

    /// The cells whose middles a box holds, or the one its middle is in.
    fn boxed(&self, centre: NativeVec3, half: NativeVec3) -> [Cell; 2] {
        let middle = self.cells(centre);
        let half = [half.x, half.y, half.z].map(|along| f64::from(along) / self.edge);
        let mut corners = [[0; 3]; 2];
        for axis in 0..3 {
            let (at, half) = (middle[axis], half[axis]);
            let (mut low, mut high) = ((at - half - 0.5).ceil(), (at + half - 0.5).floor() + 1.0);
            if low >= high {
                (low, high) = (at.floor(), at.floor() + 1.0);
            }
            corners[0][axis] = low as i32;
            corners[1][axis] = high as i32;
        }
        corners
    }
}

/// The cells along the sides of a solid as the fire has it: no larger than its
/// own, so that none is left open, and one where the solid is thinner.
fn along(solid: &Standing) -> [u32; 3] {
    let sides = solid.half.map(|half| (2.0 * half - 1e-6).ceil());
    sides.map(|side| side.max(1.0) as u32)
}

/// Where the first of those starts and how the others follow.
fn stance(solid: &Standing) -> Stance {
    let count = along(solid).map(f64::from);
    let from = |axis: usize| (0..3).map(move |way| solid.axes[way][axis] * solid.half[way]);
    Stance {
        corner: [0, 1, 2].map(|axis| solid.middle[axis] - from(axis).sum::<f64>()),
        axes: [0, 1, 2].map(|way| {
            let step = 2.0 * solid.half[way] / count[way];
            solid.axes[way].map(|part| part * step)
        }),
    }
}

/// A body the fire has.
struct Burnable {
    blocks: Blocks,
    revisions: VoxelBodyRevisions,
    stance: Option<Stance>,
}

/// The middle of a block (or sub-cell of a coarse body) of a voxel body now.
fn on_body(body: &VoxelBody, blocks: &Blocks, own: [u32; 3]) -> NativeVec3 {
    let middle = [0, 1, 2].map(|axis| {
        let along = (f64::from(own[axis]) + 0.5) * f64::from(blocks.side) / f64::from(blocks.split);
        (along - f64::from(blocks.phase[axis])) * body.cell_size()
    });
    let at = body.pose().to_world(middle);
    NativeVec3 {
        x: at.x as f32,
        y: at.y as f32,
        z: at.z as f32,
    }
}

/// The cells of a block of a body that burn, or that crack, as they stand now.
fn burning_cells(
    body: &VoxelBody,
    blocks: &Blocks,
    own: [u32; 3],
    acts: impl Fn(u16) -> bool,
) -> Vec<NativeFireChange> {
    let [from, to] = blocks.cells(own, body.dims().to_array());
    let rows = (from[2]..to[2]).flat_map(|z| (from[1]..to[1]).map(move |y| [y, z]));
    let cells = rows.flat_map(|[y, z]| (from[0]..to[0]).map(move |x| [x, y, z]));
    cells
        .filter(|&[x, y, z]| {
            let value = body.value(LocalVoxelCoord::new(x, y, z));
            value.material().is_some_and(|slot| acts(slot.raw()))
        })
        .map(|[x, y, z]| {
            let middle = body.cell_center(LocalVoxelCoord::new(x, y, z));
            let at = body.pose().to_world(middle);
            NativeFireChange {
                body_cell: NativeVoxelBodyCell { x, y, z },
                position: NativeVec3 {
                    x: at.x as f32,
                    y: at.y as f32,
                    z: at.z as f32,
                },
                size: body.cell_size() as f32,
                ..NativeFireChange::default()
            }
        })
        .collect()
}

impl Picture {
    /// Watts of light on a square metre at a point, in cells: a cluster far off
    /// is one light.
    fn glare(&self, at: [f64; 3], edge: f64) -> f32 {
        let from = |from: [f32; 3], watts: f32| {
            let square: f64 = (0..3)
                .map(|axis| (f64::from(from[axis]) - at[axis]).powi(2))
                .sum();
            let square = (square.max(1.0) * edge * edge) as f32;
            SHINES * watts / (4.0 * std::f32::consts::PI * square)
        };
        let clusters = self.clusters.iter();
        clusters
            .map(|cluster| {
                let near = (0..3).all(|axis| {
                    (f64::from(cluster.at[axis]) - at[axis]).abs() < f64::from(FAR) * SIDE as f64
                });
                if near {
                    let spots = self.spots[cluster.spots.clone()].iter();
                    spots.fold(0.0, |all, spot| all + from(spot.at, spot.watts))
                } else {
                    from(cluster.at, cluster.watts)
                }
            })
            .fold(0.0, |all, glare| all + glare)
    }
}

/// What a fire was as a call settled, for others' workers.
pub(crate) struct Blaze {
    latest: Arc<Snapshot>,
    frame: Frame,
}

impl Blaze {
    pub(crate) fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.latest, &other.latest) && self.frame.corner == other.frame.corner
    }

    /// Watts of light and heat on a square metre at a point of the session's.
    pub(crate) fn glare(&self, at: [f64; 3]) -> f32 {
        if self.latest.picture.clusters.is_empty() {
            return 0.0;
        }
        let at = [0, 1, 2].map(|axis| (at[axis] - self.frame.corner[axis]) / self.frame.edge);
        self.latest.picture.glare(at, self.frame.edge)
    }
}

impl RuntimeFireBridge {
    /// None for a fire that is gone.
    pub(crate) fn blaze(&self, fire: u64) -> Option<Blaze> {
        let fire = self.fires.get(&fire)?;
        Some(Blaze {
            latest: fire.latest.clone(),
            frame: self.frame(fire).ok()?,
        })
    }
}

struct Burns {
    /// None for one that takes its time from the updates.
    stepped: Option<Stepped>,
    session: NativeSpatialSessionHandle,
    coarsen: u32,
    worker: Worker,
    latest: Arc<Snapshot>,
    /// The number of the change that asked for a capture, until it is read, and
    /// what the worker captured since.
    asked: Option<u64>,
    captured: Option<Captured>,
    /// What happened and the product has not read.
    events: Vec<Event>,
    /// The number of the latest change handed over.
    revision: u64,
    /// Whether it waits for tiles of open ground, and those it was given.
    open: bool,
    tiles: BTreeSet<[i32; 2]>,
    /// The fire's chunks it was given, and the session's they were read from as
    /// last seen: none for one that is not there.
    given: BTreeSet<Cell>,
    seen: BTreeMap<ChunkCoord, Option<Weak<VoxelChunk>>>,
    publication: Option<u64>,
    /// The voxel places it burns in, and their air as it was last told of it.
    places: Vec<u64>,
    airs: Vec<(u64, PlaceAir)>,
    /// The weather it was last told, and whether that is the product's own for
    /// it and not its places'.
    weather: Weather,
    own_weather: bool,
    /// The bodies in it as they were last told of, and where they stood; none
    /// before that is known.
    bodies: BTreeMap<u64, Burnable>,
    /// Incremental sync cursor into `RuntimeVoxelBodiesBridge::place_events`.
    bodies_synced: bool,
    bodies_seq: u64,
    bodies_corner: [f64; 3],
    /// Newly joined bodies whose initial stance has not been sent yet.
    pending_bodies: Vec<u64>,
    #[cfg(test)]
    body_reconcile_visits: usize,
    /// The slots that fire does something to, and whether it cracks them.
    acts: BTreeMap<u16, bool>,
    /// The solids of its places by their numbers among the bodies, with the
    /// place of each, and how often those of each place had changed.
    solids: BTreeMap<u64, (u64, Standing)>,
    solids_seen: Vec<(u64, u64)>,
    /// Simulated seconds it was ever given to run.
    admitted: f64,
}

impl Burns {
    /// Hands the worker a change, in effect from the next admitted time.
    fn change(&mut self, apply: impl FnOnce(&mut Changes)) {
        self.revision += 1;
        let revision = self.revision;
        if let Some(stepped) = &mut self.stepped {
            apply(&mut stepped.changes);
            stepped.changes.revision = Some(revision);
            return;
        }
        let mut pending = self.worker.lane.queue();
        pending.change(|changes| {
            apply(changes);
            changes.revision = Some(revision);
        });
    }

    /// Takes in what the worker did, and says what it gave places.
    fn take(&mut self, did: Vec<(Arc<Snapshot>, Done)>) -> BTreeMap<u64, Vec<Gift>> {
        let mut given: BTreeMap<u64, Vec<Gift>> = BTreeMap::new();
        for (snapshot, done) in did {
            self.latest = snapshot;
            self.captured = done.captured.or(self.captured.take());
            self.events.extend(done.events);
            for chunk in done.forgot {
                self.given.remove(&chunk);
            }
            for (place, gifts) in done.gifts {
                given.entry(place).or_default().extend(gifts);
            }
        }
        given
    }

    fn has_captured(&self) -> bool {
        let captured = self.captured.as_ref().map(|captured| captured.revision);
        captured.is_some() && captured == self.asked
    }

    /// Whether all `coarsen × coarsen` underlying session tiles covering fire
    /// chunk column `[fx, fz]` have been supplied.
    fn has_tiles(&self, [fx, fz]: [i32; 2]) -> bool {
        if !self.open {
            return true;
        }
        let k = self.coarsen as i32;
        (0..k).all(|tz| (0..k).all(|tx| self.tiles.contains(&[fx * k + tx, fz * k + tz])))
    }

    /// The session tiles of open ground it waits for. When `coarsen == k > 1`,
    /// each fire chunk `(fx, fz)` spans `k × k` session tiles `(fx*k..+k, fz*k..+k)`.
    fn wanted(&self) -> BTreeSet<[i32; 2]> {
        if !self.open {
            return BTreeSet::new();
        }
        let k = self.coarsen as i32;
        let mut tiles = BTreeSet::new();
        for &[fx, _, fz] in &self.latest.wants {
            for tz in 0..k {
                for tx in 0..k {
                    let tile = [fx * k + tx, fz * k + tz];
                    if !self.tiles.contains(&tile) {
                        tiles.insert(tile);
                    }
                }
            }
        }
        tiles
    }

    /// Hands over the chunks it asked for if it `answers`, and those that were
    /// edited since.
    fn hand_over_ground(&mut self, scene: &VoxelCollisionScene, publication: u64, answers: bool) {
        let coarsen = self.coarsen;
        let (world, own) = (scene.voxel_world(), SIDE as i64 * i64::from(coarsen));
        let side = i64::from(scene.chunk_size());
        let answers: BTreeSet<Cell> = (self.latest.wants.iter())
            .filter(|_| answers)
            .filter(|[x, _, z]| self.has_tiles([*x, *z]))
            .filter(|chunk| !self.given.contains(*chunk))
            .copied()
            .collect();
        let edited = self.publication.replace(publication) != Some(publication);
        if answers.is_empty() && !edited {
            return;
        }
        self.given.extend(&answers);
        // Session chunks that those it was given lie in, and what stands over
        // them, which keeps the rain off.
        let under = Under::new(&self.given);
        self.seen.retain(|at, _| {
            let lowest = world.grid().chunk_origin_voxel(*at).to_array();
            under.meets(lowest, side, coarsen)
        });
        let mut looks: BTreeSet<ChunkCoord> = self.seen.keys().copied().collect();
        for ([x, z], y) in under.columns(side, coarsen) {
            let lowest = world.grid().voxel_to_chunk(VoxelCoord::new(x, y, z));
            looks.extend(world.resident_above(lowest).map(|(at, _)| at));
        }
        let mut asked = BTreeSet::new();
        for chunk in &answers {
            let corner = |past: i64| {
                let at = chunk.map(|along| i64::from(along) * own + past);
                world
                    .grid()
                    .voxel_to_chunk(VoxelCoord::new(at[0], at[1], at[2]))
            };
            let (first, last) = (corner(0), corner(own - 1));
            for x in first.x..=last.x {
                for y in first.y..=last.y {
                    asked.extend((first.z..=last.z).map(|z| ChunkCoord::new(x, y, z)));
                }
            }
        }
        looks.extend(&asked);
        let mut chunks = BTreeMap::new();
        for at in looks {
            let chunk = world.get_shared(at);
            let same = match (chunk, self.seen.get(&at)) {
                (Some(chunk), Some(Some(seen))) => seen.as_ptr() == Arc::as_ptr(chunk),
                (None, Some(None)) => true,
                _ => false,
            };
            // The worker may have let go of one it had.
            if !same || asked.contains(&at) {
                self.seen.insert(at, chunk.map(Arc::downgrade));
                let lowest = world.grid().chunk_origin_voxel(at);
                chunks.insert(lowest.to_array(), chunk.cloned());
            }
        }
        if !chunks.is_empty() || !answers.is_empty() {
            self.change(|changes| {
                changes.chunks.extend(chunks);
                changes.answers.extend(answers);
            });
        }
    }

    /// Whether nothing happens in it, nor is about to.
    fn rests(&self) -> bool {
        self.latest.rests && self.latest.revision == self.revision
    }

    /// Takes in the bodies that came of its session or of the bodies it has.
    fn part(
        &mut self,
        bodies: &RuntimeVoxelBodiesBridge,
        parted: &[(VoxelBodyId, Parent)],
        frame: &Frame,
    ) {
        #[derive(Clone, Copy)]
        enum RawOrigin {
            Ground([i64; 3]),
            Body(u64, [u32; 3]),
        }
        // What came of what came in the same call was the first's.
        let mut origins: BTreeMap<VoxelBodyId, RawOrigin> = BTreeMap::new();
        for (id, parent) in parted {
            let origin = match *parent {
                Parent::Session(session, _) if session != self.session => continue,
                Parent::Session(_, first) => RawOrigin::Ground(first),
                Parent::Body(parent, first) => match origins.get(&parent) {
                    Some(RawOrigin::Ground(from)) => {
                        RawOrigin::Ground([0, 1, 2].map(|axis| from[axis] + i64::from(first[axis])))
                    }
                    Some(RawOrigin::Body(of, from)) => {
                        RawOrigin::Body(*of, [0, 1, 2].map(|axis| from[axis] + first[axis]))
                    }
                    None if self.bodies.contains_key(&parent.0) => RawOrigin::Body(parent.0, first),
                    None => continue,
                },
            };
            origins.insert(*id, origin);
        }
        let k = i64::from(frame.coarsen);
        for (id, origin) in origins {
            let Some(body) = bodies.body(id) else {
                continue;
            };
            // A piece's cells are as its parent's; one detached from a
            // coarsened session preserves block phase so fire transfers align.
            let from = match origin {
                RawOrigin::Body(parent, first) => (self.bodies.get(&parent)).map(|of| {
                    (
                        of.blocks.from(first),
                        Origin::Body(parent, of.blocks.of(first)),
                    )
                }),
                RawOrigin::Ground(first) => {
                    let mut blocks = frame.blocks(body);
                    if blocks.split == 1 && blocks.side == frame.coarsen && frame.coarsen > 1 {
                        blocks.phase = first.map(|along| along.rem_euclid(k) as u32);
                    }
                    let cell = first.map(|along| along.div_euclid(k) as i32);
                    Some((blocks, Origin::Ground(cell)))
                }
            };
            if let Some((blocks, origin)) = from {
                self.join(id, body, blocks, origin);
            }
        }
    }

    fn join(&mut self, id: VoxelBodyId, body: &VoxelBody, blocks: Blocks, origin: Origin) {
        let has = Burnable {
            blocks,
            revisions: body.revisions(),
            stance: None,
        };
        self.bodies.insert(id.0, has);
        self.pending_bodies.push(id.0);
        let cells = Cells::Voxels(body.cells().clone(), blocks);
        self.change(|changes| {
            changes.left.remove(&id.0);
            changes.bodies.push((id.0, cells, origin));
        });
    }

    fn leave(&mut self, id: u64) {
        if self.bodies.remove(&id).is_some() {
            self.change(|changes| {
                changes.left.insert(id);
            });
        }
    }

    /// Hands over what became of its bodies, while it burns. Uses
    /// `RuntimeVoxelBodiesBridge::place_events_since` so sleeping unchanged
    /// bodies are not walked or allocated over every frame.
    fn hand_over_bodies(&mut self, bodies: &RuntimeVoxelBodiesBridge, frame: &Frame) {
        if self.rests() || self.bodies.is_empty() {
            return;
        }
        let current_seq = bodies.place_seq();
        let events = bodies.place_events_since(self.bodies_seq);
        let full = !self.bodies_synced
            || self.bodies_corner != frame.corner
            || events.len() != (current_seq - self.bodies_seq) as usize;
        let mut left = Vec::new();
        let mut edited = Vec::new();
        let mut stances = Vec::new();
        let mut reconcile = |id: u64, has: &mut Burnable| -> bool {
            let Some(body) = bodies.body(VoxelBodyId(id)) else {
                left.push(id);
                return false;
            };
            let is = body.revisions();
            let was = std::mem::replace(&mut has.revisions, is);
            if (is.occupancy, is.material) != (was.occupancy, was.material) {
                let cells = Cells::Voxels(body.cells().clone(), has.blocks);
                edited.push((id, cells, Origin::New));
            }
            let stands = frame.stance(body, &has.blocks);
            if has.stance.replace(stands) != Some(stands) {
                stances.push((id, stands));
            }
            true
        };
        if full {
            self.pending_bodies.clear();
            let mut visits = 0usize;
            self.bodies.retain(|&id, has| {
                visits += 1;
                reconcile(id, has)
            });
            #[cfg(test)]
            {
                self.body_reconcile_visits += visits;
            }
            let _ = visits;
            self.bodies_synced = true;
            self.bodies_corner = frame.corner;
            self.bodies_seq = current_seq;
        } else {
            if self.pending_bodies.is_empty() && events.is_empty() {
                return;
            }
            let mut visits = 0usize;
            let mut visit = |id: u64| {
                let remove = if let Some(has) = self.bodies.get_mut(&id) {
                    visits += 1;
                    !reconcile(id, has)
                } else {
                    false
                };
                if remove {
                    self.bodies.remove(&id);
                }
            };
            for id in std::mem::take(&mut self.pending_bodies) {
                visit(id);
            }
            for &(_, id) in events {
                visit(id.0);
            }
            #[cfg(test)]
            {
                self.body_reconcile_visits += visits;
            }
            let _ = visits;
            self.bodies_seq = current_seq;
        }
        if !(left.is_empty() && edited.is_empty() && stances.is_empty()) {
            self.change(|changes| {
                changes.left.extend(left);
                changes.bodies.extend(edited);
                changes.stances.extend(stances);
            });
        }
    }

    /// Hands over the solids of its places, where any is another than before.
    fn hand_over_solids(&mut self, places: &RuntimeVoxelPlaceBridge) {
        if self.rests() {
            return;
        }
        let seen: Vec<(u64, u64)> = (self.places.iter())
            .filter_map(|place| Some((*place, places.solids_revision(*place)?)))
            .collect();
        if seen == self.solids_seen {
            return;
        }
        self.solids_seen = seen;
        let scale = 1.0 / f64::from(self.coarsen);
        let solids: BTreeMap<u64, (u64, Standing)> = (self.places.iter())
            .flat_map(|place| {
                places.solids(*place).map(move |mut solid| {
                    if scale != 1.0 {
                        solid.middle = solid.middle.map(|along| along * scale);
                        solid.half = solid.half.map(|along| along * scale);
                    }
                    (*place, solid)
                })
            })
            .map(|of| (SOLID | of.1.number, of))
            .collect();
        let had = std::mem::replace(&mut self.solids, solids.clone());
        self.change(|changes| {
            let left = had.keys().filter(|id| !solids.contains_key(id));
            changes.left.extend(left);
            for (id, (_, solid)) in &solids {
                let was = had.get(id).map(|(_, was)| was);
                if was.is_none() {
                    let cells = Cells::Solid(along(solid), solid.slot);
                    changes.bodies.push((*id, cells, Origin::New));
                }
                if was != Some(solid) {
                    changes.stances.insert(*id, stance(solid));
                }
            }
        });
    }

    /// The middle of a cell of a solid now, in the session's voxels.
    fn on_solid(&self, id: u64, own: [u32; 3]) -> Option<[f64; 3]> {
        let Stance { corner, axes } = stance(&self.solids.get(&id)?.1);
        let along =
            |axis: usize| (0..3).map(move |way| axes[way][axis] * (f64::from(own[way]) + 0.5));
        Some([0, 1, 2].map(|axis| corner[axis] + along(axis).sum::<f64>()))
    }

    /// Whose solid that is.
    fn panel(&self, id: u64) -> NativeVoxelPlaceSolidReference {
        let solid = self.solids.get(&id);
        solid.map_or_else(Default::default, |(place, solid)| {
            NativeVoxelPlaceSolidReference {
                place: *place,
                id: solid.id,
            }
        })
    }

    /// Hands over the air of its places, where that is another than before.
    fn hand_over_air(&mut self, places: &RuntimeVoxelPlaceBridge) {
        if self.rests() {
            return;
        }
        let airs: Vec<(u64, PlaceAir)> = (self.places.iter())
            .filter_map(|place| Some((*place, places.air(*place)?)))
            .collect();
        let same = airs.len() == self.airs.len()
            && (airs.iter().zip(&self.airs)).all(|(is, was)| is.0 == was.0 && is.1.is(&was.1));
        if !same {
            self.airs.clone_from(&airs);
            self.change(|changes| changes.airs = Some(airs));
        }
    }

    /// Hands over the weather of the first of its places that has any, calm and
    /// dry where none has, unless it was told its own. Wind alone does not wake
    /// it: it is told that once something else does.
    fn hand_over_weather(&mut self, places: &RuntimeVoxelPlaceBridge) {
        if self.own_weather {
            return;
        }
        let outside = self.places.iter().find_map(|place| places.outside(*place));
        let weather = outside.map_or_else(Weather::default, |(wind, rain)| Weather { wind, rain });
        if weather == self.weather || self.rests() && weather.rain == self.weather.rain {
            return;
        }
        self.weather = weather;
        self.change(|changes| changes.weather = Some(weather));
    }

    /// Hands over the time a call admitted.
    fn admit(&mut self, seconds: f64) {
        let waits = self.latest.revision != self.revision;
        let burns = seconds > 0.0 && (waits || !self.latest.rests || self.latest.weathers);
        if burns {
            let load = runtime_replay::value("fire load", self.latest.load);
            let mut pending = self.worker.lane.queue();
            pending.admit(seconds, load, self.worker.most_owed());
            self.admitted += seconds;
        }
        if waits || burns {
            self.worker.wake();
        }
        self.worker.go_on();
    }

    fn readout(&self) -> NativeFireReadout {
        let latest = &self.latest;
        let dropped = {
            let pending = self.worker.lane.queue();
            pending.dropped
        };
        let account = &latest.account;
        NativeFireReadout {
            at_rest: self.rests(),
            burning: latest.picture.spots.len() as u32,
            watts: (latest.picture.clusters.iter()).fold(0.0, |all, of| all + f64::from(of.watts)),
            caught: latest.caught,
            burnt: latest.burnt,
            released: account.released,
            to_air: account.to_air,
            to_solids: account.to_solids,
            to_skins: account.to_skins,
            away: account.away,
            smoke: account.smoke,
            to_water: account.to_water,
            steam: account.steam,
            chunks: latest.chunks,
            awake: latest.awake(),
            time: latest.ran + self.stepped.as_ref().map_or(0.0, |stepped| stepped.rested),
            pending_seconds: still_pending(self.admitted - latest.ran - dropped),
            dropped_seconds: dropped,
            step_microseconds: runtime_replay::value("fire step", latest.step.as_micros() as u64),
            load: runtime_replay::value("fire load shown", latest.load),
        }
    }
}

fn give(all: &mut BTreeMap<u64, Vec<Gift>>, more: BTreeMap<u64, Vec<Gift>>) {
    for (place, gifts) in more {
        all.entry(place).or_default().extend(gifts);
    }
}

pub(crate) struct RuntimeFireBridge {
    spatial: SpatialCollisionSource,
    /// The sibling voxel bodies (`bind_bodies`).
    bodies: Option<*mut RuntimeVoxelBodiesBridge>,
    /// The sibling voxel places (`bind_places`).
    places: Option<*mut RuntimeVoxelPlaceBridge>,
    fires: BTreeMap<u64, Burns>,
    next: u64,
    /// Simulated seconds this call admitted.
    admitted: f64,
    /// Heat and smoke for voxel places.
    gifts: BTreeMap<u64, Vec<Gift>>,
    borrowed: BorrowedResult,
}

impl RuntimeFireBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            bodies: None,
            places: None,
            fires: BTreeMap::new(),
            next: 1,
            admitted: 0.0,
            gifts: BTreeMap::new(),
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_bodies(&mut self, bodies: &mut RuntimeVoxelBodiesBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only by the calls
        // made through it.
        self.bodies = Some(bodies as *mut RuntimeVoxelBodiesBridge);
    }

    fn bodies<'a>(&self) -> Result<&'a mut RuntimeVoxelBodiesBridge, CsharpEngineServicesError> {
        // SAFETY: as `bind_bodies` says; nothing else uses the bodies meanwhile.
        (self.bodies.map(|bodies| unsafe { &mut *bodies }))
            .ok_or_else(|| refused("the host has no voxel bodies"))
    }

    pub(crate) fn bind_places(&mut self, places: &mut RuntimeVoxelPlaceBridge) {
        // As `bind_bodies`.
        self.places = Some(places as *mut RuntimeVoxelPlaceBridge);
    }

    fn places<'a>(&self) -> Result<&'a mut RuntimeVoxelPlaceBridge, CsharpEngineServicesError> {
        // SAFETY: as `bind_places` says; nothing else uses the places meanwhile.
        (self.places.map(|places| unsafe { &mut *places }))
            .ok_or_else(|| refused("the host has no voxel places"))
    }

    /// A call begins: it admits `update`'s steps (none without an update), and
    /// reads what the workers have published since the last.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        for fire in self.fires.values_mut() {
            if fire.stepped.is_some() {
                fire.catch_up();
                continue;
            }
            let did = fire.worker.lane.read();
            give(&mut self.gifts, fire.take(did));
        }
    }

    /// Tells each fire of the bodies that came of its session or of its own.
    fn part(&mut self, bodies: &mut RuntimeVoxelBodiesBridge) {
        let parted = bodies.take_parted();
        for fire in self.fires.values_mut() {
            if let Ok(scene) = self.spatial.scene(fire.session) {
                fire.part(bodies, &parted, &Frame::of(&scene));
            }
        }
    }

    /// As a call finishes: hands over the ground and air the fires need and the
    /// time it admitted, and gives places what burning gave them.
    pub(crate) fn settle(
        &mut self,
        places: &mut RuntimeVoxelPlaceBridge,
        bodies: &mut RuntimeVoxelBodiesBridge,
    ) {
        let seconds = std::mem::take(&mut self.admitted);
        for (place, gifts) in std::mem::take(&mut self.gifts) {
            places.give(place, &gifts);
        }
        self.part(bodies);
        let needs_body_sync = self
            .fires
            .values()
            .any(|fire| !fire.rests() && !fire.bodies.is_empty());
        if needs_body_sync {
            bodies.sync_place_bodies();
        }
        for fire in self.fires.values_mut() {
            if fire.stepped.is_some() {
                continue;
            }
            // A session that went leaves its fire the ground it knew.
            let session = fire.session;
            if let (Ok(scene), Ok(publication)) = (
                self.spatial.scene(session),
                self.spatial.cursor_identity(session),
            ) {
                let frame = Frame::of(&scene);
                fire.hand_over_bodies(bodies, &frame);
                fire.hand_over_ground(&scene, publication, true);
            }
            fire.hand_over_solids(places);
            fire.hand_over_air(places);
            fire.hand_over_weather(places);
            fire.admit(seconds);
        }
    }

    /// Lets a blast in a place blow over the fires there: `speed` says how fast
    /// over a voxel of the session's, where that is worth telling and not solid.
    pub(crate) fn gust(&mut self, place: u64, speed: impl Fn([i64; 3]) -> Option<f32>) {
        for fire in self.fires.values_mut() {
            if !fire.places.contains(&place) {
                continue;
            }
            let k = i64::from(fire.coarsen);
            let half = k / 2;
            // The air by what burns: over it, or beside it on a wall.
            let beside: [[i64; 3]; 7] = [
                [0, 1, 0],
                [1, 0, 0],
                [-1, 0, 0],
                [0, 0, 1],
                [0, 0, -1],
                [0, -1, 0],
                [0, 0, 0],
            ];
            let gusts: Vec<(Cell, f32)> = (fire.latest.picture.spots.iter())
                .filter_map(|spot| {
                    let cell = [spot.at[0], spot.at[1] - 1.0e-3, spot.at[2]];
                    let cell = cell.map(|along| along.floor() as i32);
                    let base = cell.map(|along| i64::from(along) * k + half);
                    let by = |to: &[i64; 3]| speed([0, 1, 2].map(|axis| base[axis] + to[axis] * k));
                    let fastest = beside.iter().filter_map(by).fold(0.0, f32::max);
                    (fastest > 0.0).then_some((cell, fastest))
                })
                .collect();
            if !gusts.is_empty() {
                fire.change(|changes| changes.gusts.extend(gusts));
            }
        }
    }

    /// Leaves the flames of a charge in the air of a place, for the fires there:
    /// joules for voxels of the session's, after what [`Self::gust`] did.
    pub(crate) fn burn(&mut self, place: u64, flames: &[([i64; 3], f32)]) {
        if flames.is_empty() {
            return;
        }
        for fire in self.fires.values_mut() {
            if !fire.places.contains(&place) {
                continue;
            }
            if fire.coarsen == 1 {
                let flames =
                    (flames.iter()).map(|(at, joules)| (at.map(|along| along as i32), *joules));
                fire.change(|changes| changes.flames.extend(flames));
            } else {
                let k = i64::from(fire.coarsen);
                let mut pooled: BTreeMap<Cell, f32> = BTreeMap::new();
                for (at, joules) in flames {
                    let cell = at.map(|along| along.div_euclid(k) as i32);
                    *pooled.entry(cell).or_default() += *joules;
                }
                fire.change(|changes| changes.flames.extend(pooled));
            }
        }
    }

    fn fire(&self, handle: NativeFireHandle) -> Result<&Burns, CsharpEngineServicesError> {
        self.fires
            .get(&handle.value)
            .ok_or_else(|| refused("the fire does not live"))
    }

    fn frame(&self, fire: &Burns) -> Result<Frame, CsharpEngineServicesError> {
        Ok(Frame::of(&*self.spatial.scene(fire.session)?))
    }

    /// A fire to read, once it has done all that the product had it do.
    fn caught_up(&mut self, handle: NativeFireHandle) -> Result<&Burns, CsharpEngineServicesError> {
        self.fire(handle)?;
        let fire = self.fires.get_mut(&handle.value).expect("found above");
        fire.catch_up();
        Ok(fire)
    }

    /// Hands a fire's worker a change, in effect from the next admitted time.
    fn change(
        &mut self,
        handle: NativeFireHandle,
        apply: impl FnOnce(&Frame, &mut Changes),
    ) -> Result<&mut Burns, CsharpEngineServicesError> {
        let frame = self.frame(self.fire(handle)?)?;
        let fire = self.fires.get_mut(&handle.value).expect("found above");
        fire.change(|changes| apply(&frame, changes));
        Ok(fire)
    }

    fn create(
        &mut self,
        request: &NativeFireCreateRequest,
    ) -> Result<NativeFireHandle, CsharpEngineServicesError> {
        let scene = self.spatial.scene(request.session)?;
        let chunk = i64::from(scene.chunk_size());
        let coarsen = fire_coarsen(scene.voxel_size(), scene.chunk_size());
        let value = self.next;
        self.next += 1;
        let fire = Burns {
            stepped: (request.stepping == NativeFireStepping::Product).then(Stepped::default),
            session: request.session,
            coarsen,
            worker: Worker::new(crate::job::WORKERS, scene.voxel_size(), chunk, request.seed)?,
            latest: Arc::default(),
            asked: None,
            captured: None,
            events: Vec::new(),
            revision: 0,
            open: request.open_ground,
            tiles: BTreeSet::new(),
            given: BTreeSet::new(),
            seen: BTreeMap::new(),
            publication: None,
            places: Vec::new(),
            airs: Vec::new(),
            weather: Weather::default(),
            own_weather: false,
            bodies: BTreeMap::new(),
            bodies_synced: false,
            bodies_seq: 0,
            bodies_corner: [f64::NAN; 3],
            pending_bodies: Vec::new(),
            #[cfg(test)]
            body_reconcile_visits: 0,
            acts: BTreeMap::new(),
            solids: BTreeMap::new(),
            solids_seen: Vec::new(),
            admitted: 0.0,
        };
        self.fires.insert(value, fire);
        Ok(NativeFireHandle { value })
    }

    fn destroy(&mut self, handle: NativeFireHandle) -> Result<(), CsharpEngineServicesError> {
        let fire = self.fires.remove(&handle.value);
        if fire.is_some_and(|fire| fire.stepped.is_some()) {
            self.places()?.run_with(handle.value, &[]);
        }
        Ok(())
    }

    fn set_matters(
        &mut self,
        request: &NativeFireMattersRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let matters =
            unsafe { borrowed_slice(request.matters, request.matters_len, "fire matters")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed matters")? };
        let fire = self.change(request.fire, |_, changes| {
            let removed = removed.iter().map(|slot| (*slot as u16, None));
            let set = (matters.iter()).map(|matter| (matter.material_slot as u16, Some(*matter)));
            changes.matters.extend(removed.chain(set));
        })?;
        for slot in removed {
            fire.acts.remove(&(*slot as u16));
        }
        let acts = matters
            .iter()
            .map(|matter| (matter.material_slot as u16, matter.breaks));
        fire.acts.extend(acts);
        Ok(())
    }

    fn set_weather(
        &mut self,
        request: &NativeFireWeatherRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let NativeVec3 { x, y, z } = request.wind;
        let weather = Weather {
            wind: [x, y, z],
            rain: request.rain / 3600.0,
        };
        let fire = self.change(request.fire, |_, changes| changes.weather = Some(weather))?;
        (fire.weather, fire.own_weather) = (weather, true);
        Ok(())
    }

    fn set_torches(
        &mut self,
        request: &NativeFireTorchesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let torches =
            unsafe { borrowed_slice(request.torches, request.torches_len, "fire torches")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed torches")? };
        self.change(request.fire, |frame, changes| {
            changes.torches.extend(removed.iter().map(|id| (*id, None)));
            changes.torches.extend(torches.iter().map(|torch| {
                let at = frame.cells(torch.position).map(|along| along as f32);
                let watts = torch.watts;
                (torch.id, Some(Torch { at, watts }))
            }));
        })?;
        Ok(())
    }

    fn set_places(
        &mut self,
        request: &NativeFirePlacesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let places = unsafe { borrowed_slice(request.places, request.places_len, "fire places")? };
        let fire = self.change(request.fire, |_, _| ())?;
        fire.places = places.iter().map(|place| place.value).collect();
        if fire.stepped.is_some() {
            let named = fire.places.clone();
            self.places()?.run_with(request.fire.value, &named);
        }
        Ok(())
    }

    fn set_bodies(
        &mut self,
        request: &NativeFireBodiesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bodies = unsafe { borrowed_slice(request.bodies, request.bodies_len, "fire bodies")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed bodies")? };
        let frame = self.frame(self.fire(request.fire)?)?;
        let all = self.bodies()?;
        let fire = (self.fires.get_mut(&request.fire.value)).expect("found above");
        for body in removed {
            fire.leave(body.value);
        }
        for named in bodies {
            // One that is gone burns no more.
            let id = VoxelBodyId(named.value);
            let Some(body) = all.body(id) else { continue };
            let blocks = frame.blocks(body);
            if !fire.bodies.contains_key(&id.0) {
                fire.join(id, body, blocks, Origin::New);
            }
        }
        Ok(())
    }

    fn flare(
        &mut self,
        request: &NativeFireFlaresRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let flares = unsafe { borrowed_slice(request.flares, request.flares_len, "fire flares")? };
        self.change(request.fire, |frame, changes| {
            changes.puts.extend(flares.iter().map(|flare| {
                let cells = frame.boxed(flare.center, flare.half_extents);
                (cells, Put::Flames(flare.joules))
            }));
        })?;
        Ok(())
    }

    fn wet(
        &mut self,
        request: &NativeFireSplashesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let splashes =
            unsafe { borrowed_slice(request.splashes, request.splashes_len, "fire splashes")? };
        self.change(request.fire, |frame, changes| {
            changes.puts.extend(splashes.iter().map(|splash| {
                let cells = frame.boxed(splash.center, splash.half_extents);
                (cells, Put::Water(splash.water))
            }));
        })?;
        Ok(())
    }

    fn cover(
        &mut self,
        request: &NativeFireCoversRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let covers = unsafe { borrowed_slice(request.covers, request.covers_len, "fire covers")? };
        self.change(request.fire, |frame, changes| {
            changes.puts.extend(covers.iter().map(|cover| {
                let cells = frame.boxed(cover.center, cover.half_extents);
                let amount = if cover.amount > 0.0 {
                    cover.amount
                } else {
                    1.0
                };
                (cells, Put::Cover(cover.material_slot as u16, amount))
            }));
        })?;
        Ok(())
    }

    fn read_wanted(
        &mut self,
        fire: NativeFireHandle,
    ) -> Result<NativeFireTilesResult, CsharpEngineServicesError> {
        let wanted = self.caught_up(fire)?.wanted().into_iter();
        let tiles: Vec<_> = wanted.map(|[x, z]| NativeFireTile { x, z }).collect();
        let result = NativeFireTilesResult {
            tiles: tiles.as_ptr(),
            tiles_len: tiles.len(),
        };
        self.borrowed.hold(tiles);
        Ok(result)
    }

    fn set_ground(
        &mut self,
        request: &NativeFireGroundRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let heights = unsafe { borrowed_slice(request.heights, request.heights_len, "heights")? };
        let slots = unsafe { borrowed_slice(request.slots, request.slots_len, "ground slots")? };
        let covers = unsafe { borrowed_slice(request.covers, request.covers_len, "covers")? };
        let whole = |len: usize| len == COLUMNS;
        if !(whole(heights.len())
            && (whole(slots.len()) || slots.len() == 1)
            && (whole(covers.len()) || covers.is_empty()))
        {
            return Err(refused(format!(
                "a tile has 256 heights, 1 or 256 slots and 0 or 256 covers, not {}, {} and {}",
                heights.len(),
                slots.len(),
                covers.len()
            )));
        }
        let at = [request.tile.x, request.tile.z];
        let fire = self.change(request.fire, |frame, changes| {
            let up = |height: &f32| (f64::from(*height) - frame.corner[1]) / frame.edge;
            let mut slots: Vec<u16> = slots.iter().map(|slot| *slot as u16).collect();
            slots.resize(COLUMNS, slots[0]);
            let cover = |slot: &u32| (*slot != BARE).then_some(*slot as u16);
            let mut covers: Vec<_> = covers.iter().map(cover).collect();
            covers.resize(COLUMNS, None);
            let tile = Tile {
                heights: heights.iter().map(|height| up(height) as f32).collect(),
                slots,
                covers,
            };
            changes.tiles.insert(at, Arc::new(tile));
        })?;
        fire.tiles.insert(at);
        Ok(())
    }

    fn read_changes(
        &mut self,
        fire: NativeFireHandle,
    ) -> Result<NativeFireChangesResult, CsharpEngineServicesError> {
        let session = self.caught_up(fire)?.session;
        let scene = self.spatial.scene(session)?;
        let world = scene.voxel_world();
        let frame = Frame::of(&scene);
        let mut bodies = self.bodies().ok();
        let fire = self.fires.get_mut(&fire.value).expect("found above");
        let events = std::mem::take(&mut fire.events);
        // Each is told of once. The product may have taken a voxel away since
        // it burnt, and it is not to come back charred.
        let mut read = |event: Event, told: &mut Vec<NativeFireChange>| -> Option<()> {
            let mut burnt = Vec::new();
            let mut change = match event.body {
                Some((id, _)) if id & SOLID != 0 => {
                    let (_, solid) = fire.solids.get(&id)?;
                    let [x, y, z] = solid.middle.map(|along| along as f32);
                    NativeFireChange {
                        panel: fire.panel(id),
                        position: frame.point([x, y, z]),
                        size: frame.edge as f32,
                        material_slot: solid.slot.into(),
                        ..NativeFireChange::default()
                    }
                }
                Some((id, own)) => {
                    let body = bodies.as_mut()?.body_now(VoxelBodyId(id))?;
                    let blocks = fire.bodies.get(&id)?.blocks;
                    let cracks = event.what == What::Broke;
                    burnt = burning_cells(body, &blocks, own, |slot| {
                        blocks.side == 1 || fire.acts.get(&slot) == Some(&cracks)
                    });
                    let first = burnt.first()?;
                    NativeFireChange {
                        body: NativeVoxelBodyReference { value: id },
                        body_cell: first.body_cell,
                        position: if blocks.split > 1 {
                            first.position
                        } else {
                            on_body(body, &blocks, own)
                        },
                        size: blocks.side as f32 * body.cell_size() as f32,
                        ..NativeFireChange::default()
                    }
                }
                None => {
                    let k = i64::from(fire.coarsen);
                    if event.ground {
                        let [x, y, z] = event.cell.map(|along| i64::from(along) * k);
                        NativeFireChange {
                            address: NativeVoxelAddress { x, y, z },
                            position: frame.point(event.cell.map(|along| along as f32 + 0.5)),
                            size: frame.edge as f32,
                            ..NativeFireChange::default()
                        }
                    } else if k == 1 {
                        let [x, y, z] = event.cell.map(i64::from);
                        let at = VoxelCoord::new(x, y, z);
                        let (chunk, local) = (world.grid()).voxel_to_chunk_local(at);
                        let voxel = || world.get(chunk)?.get(local);
                        let stands = voxel().is_some_and(|voxel| voxel.is_solid());
                        stands.then(|| NativeFireChange {
                            address: NativeVoxelAddress { x, y, z },
                            position: frame.point(event.cell.map(|along| along as f32 + 0.5)),
                            size: frame.edge as f32,
                            ..NativeFireChange::default()
                        })?
                    } else {
                        let low = event.cell.map(|along| i64::from(along) * k);
                        let (chunk_coord, local0) = world
                            .grid()
                            .voxel_to_chunk_local(VoxelCoord::new(low[0], low[1], low[2]));
                        let chunk = world.get(chunk_coord)?;
                        let [lx0, ly0, lz0] = local0.to_array();
                        let ku = fire.coarsen;
                        let cracks = event.what == What::Broke;
                        let expand =
                            matches!(event.what, What::Charred | What::Burnt | What::Broke);
                        let mut first_solid: Option<NativeVoxelAddress> = None;
                        for dz in 0..ku {
                            for dy in 0..ku {
                                let row = chunk.row(ly0 + dy, lz0 + dz);
                                for dx in 0..ku {
                                    let Some(slot) =
                                        row.at((lx0 + dx) as usize).material().map(|s| s.raw())
                                    else {
                                        continue;
                                    };
                                    let at = [
                                        low[0] + i64::from(dx),
                                        low[1] + i64::from(dy),
                                        low[2] + i64::from(dz),
                                    ];
                                    let addr = NativeVoxelAddress {
                                        x: at[0],
                                        y: at[1],
                                        z: at[2],
                                    };
                                    first_solid.get_or_insert(addr);
                                    if fire.acts.get(&slot) == Some(&cracks) {
                                        burnt.push(NativeFireChange {
                                            address: addr,
                                            position: frame.voxel_point(at),
                                            size: frame.voxel_edge as f32,
                                            ..NativeFireChange::default()
                                        });
                                    }
                                }
                            }
                        }
                        if expand {
                            let first = burnt.first()?;
                            NativeFireChange {
                                address: first.address,
                                position: first.position,
                                size: first.size,
                                ..NativeFireChange::default()
                            }
                        } else {
                            let addr = burnt.first().map(|c| c.address).or(first_solid)?;
                            NativeFireChange {
                                address: addr,
                                position: frame.point(event.cell.map(|along| along as f32 + 0.5)),
                                size: frame.edge as f32,
                                ..NativeFireChange::default()
                            }
                        }
                    }
                }
            };
            change.event = match event.what {
                What::Caught => NativeFireEvent::Caught,
                What::Out => NativeFireEvent::Out,
                What::Charred => NativeFireEvent::Charred,
                What::Burnt => NativeFireEvent::Burnt,
                What::Bared => NativeFireEvent::Bared,
                What::Broke => NativeFireEvent::Broke,
            };
            // The cell that a solid was told of by says what that is now.
            if change.panel.place == 0 || matches!(event.what, What::Charred | What::Burnt) {
                change.material_slot = event.slot.unwrap_or_default().into();
            }
            (change.solid, change.ground) = (event.solid, event.ground);
            if matches!(event.what, What::Charred | What::Burnt | What::Broke) && burnt.len() > 1 {
                told.extend(burnt.into_iter().map(|cell| NativeFireChange {
                    address: if event.body.is_none() {
                        cell.address
                    } else {
                        change.address
                    },
                    body_cell: if event.body.is_some() {
                        cell.body_cell
                    } else {
                        change.body_cell
                    },
                    position: cell.position,
                    size: cell.size,
                    ..change
                }));
            } else {
                told.push(change);
            }
            Some(())
        };
        let mut changes = Vec::with_capacity(events.len());
        for event in events {
            read(event, &mut changes);
        }
        let result = NativeFireChangesResult {
            changes: changes.as_ptr(),
            changes_len: changes.len(),
        };
        self.borrowed.hold(changes);
        Ok(result)
    }

    fn read_burning(
        &mut self,
        fire: NativeFireHandle,
    ) -> Result<NativeFireSpotsResult, CsharpEngineServicesError> {
        self.caught_up(fire)?;
        let fire = self.fire(fire)?;
        let frame = self.frame(fire)?;
        let mut bodies = self.bodies().ok();
        let mut followed = None;
        let mut read = |spot: &Spot| {
            // What moves is where it is by now. The solver is asked once for
            // the cells of a body, which lie together.
            let (position, body, panel) = match spot.body {
                Some((id, own)) if id & SOLID != 0 => {
                    let at = fire.on_solid(id, own)?.map(|along| along as f32);
                    (frame.point(at), 0, fire.panel(id))
                }
                Some((id, own)) => {
                    let blocks = fire.bodies.get(&id)?.blocks;
                    let bodies = bodies.as_mut()?;
                    if followed.replace(id) != Some(id) {
                        bodies.body_now(VoxelBodyId(id));
                    }
                    let body = bodies.body(VoxelBodyId(id))?;
                    (on_body(body, &blocks, own), id, Default::default())
                }
                None => (frame.point(spot.at), 0, Default::default()),
            };
            Some(NativeFireSpot {
                position,
                body: NativeVoxelBodyReference { value: body },
                panel,
                watts: spot.watts,
                warmth: spot.warmth,
                material_slot: spot.slot.into(),
            })
        };
        let mut spots = Vec::with_capacity(fire.latest.picture.spots.len());
        spots.extend(fire.latest.picture.spots.iter().filter_map(&mut read));
        let result = NativeFireSpotsResult {
            spots: spots.as_ptr(),
            spots_len: spots.len(),
        };
        self.borrowed.hold(spots);
        Ok(result)
    }

    fn read_steaming(
        &mut self,
        fire: NativeFireHandle,
    ) -> Result<NativeFireSteamsResult, CsharpEngineServicesError> {
        self.caught_up(fire)?;
        let fire = self.fire(fire)?;
        let frame = self.frame(fire)?;
        let steams: Vec<_> = (fire.latest.picture.steams.iter())
            .map(|(cell, steam)| NativeFireSteam {
                position: frame.point(cell.map(|along| along as f32 + 0.5)),
                steam: *steam,
            })
            .collect();
        let result = NativeFireSteamsResult {
            steams: steams.as_ptr(),
            steams_len: steams.len(),
        };
        self.borrowed.hold(steams);
        Ok(result)
    }

    fn sample(
        &mut self,
        request: &NativeFireSampleRequest,
    ) -> Result<NativeFireSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "fire sample points")? };
        self.caught_up(request.fire)?;
        let fire = self.fire(request.fire)?;
        let frame = self.frame(fire)?;
        let samples: Vec<_> = (points.iter())
            .map(|point| {
                let (warmth, burning, flame) = fire.latest.at(frame.cell(*point));
                NativeFireSample {
                    burning,
                    warmth,
                    flames: flame / (frame.edge * frame.edge) as f32,
                    glare: fire.latest.picture.glare(frame.cells(*point), frame.edge),
                }
            })
            .collect();
        let result = NativeFireSamplesResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }
}

impl RuntimeFireBridge {
    fn begin_capture(
        &mut self,
        request: &NativeFireCaptureRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bodies = unsafe { borrowed_slice(request.bodies, request.bodies_len, "fire bodies")? };
        let boxes = unsafe { borrowed_slice(request.boxes, request.boxes_len, "voxel boxes")? };
        let bodies = bodies.iter().map(|body| body.value).collect();
        let coarsen = self.fire(request.fire)?.coarsen;
        let k = i64::from(coarsen);
        let boxes = (boxes.iter())
            .map(|of| {
                let low = [of.corner.x, of.corner.y, of.corner.z];
                let dims = [
                    i64::from(of.size.x),
                    i64::from(of.size.y),
                    i64::from(of.size.z),
                ];
                let blocks = Blocks {
                    side: coarsen,
                    split: 1,
                    phase: low.map(|along| along.rem_euclid(k) as u32),
                };
                let min = low.map(|along| along.div_euclid(k) as i32);
                let max = [0, 1, 2].map(|axis| {
                    if dims[axis] > 0 {
                        (low[axis] + dims[axis] - 1).div_euclid(k) as i32 + 1
                    } else {
                        min[axis]
                    }
                });
                ([min, max], blocks)
            })
            .collect();
        let fire = (self.fires.get_mut(&request.fire.value)).expect("found above");
        let revision = fire.revision + 1;
        let ask = Ask {
            revision,
            bodies,
            boxes,
        };
        fire.change(|changes| changes.ask = Some(ask));
        (fire.asked, fire.captured) = (Some(revision), None);
        fire.hand_over(0.0);
        Ok(())
    }

    fn read_capture(
        &mut self,
        request: &NativeFireCaptureReadRequest,
    ) -> Result<NativeFireCaptureResult, CsharpEngineServicesError> {
        self.fire(request.fire)?;
        let fire = (self.fires.get_mut(&request.fire.value)).expect("found above");
        fire.catch_up();
        if let (Some(asked), true) = (fire.asked, request.wait && !fire.has_captured()) {
            let did = fire.worker.wait_for(asked);
            give(&mut self.gifts, fire.take(did));
        }
        let ready = fire.has_captured();
        let captured = if ready {
            fire.asked = None;
            fire.captured.take().unwrap_or_default()
        } else {
            Captured::default()
        };
        let result = NativeFireCaptureResult {
            ready,
            time: captured.time,
            parts: captured.parts.as_ptr(),
            parts_len: captured.parts.len(),
            bytes: captured.bytes.as_ptr(),
            bytes_len: captured.bytes.len(),
        };
        self.borrowed.hold(captured);
        Ok(result)
    }

    fn restore(
        &mut self,
        request: &NativeFireRestoreRequest,
    ) -> Result<NativeFireRestoreResult, CsharpEngineServicesError> {
        let NativeByteSlice { bytes, len } = request.captured;
        let bytes = unsafe { borrowed_slice(bytes, len, "a captured fire")? };
        let fire = self.fire(request.fire)?;
        let Some(kept) = Keepsake::read(bytes) else {
            return Ok(NativeFireRestoreResult::default());
        };
        let cells = kept.cells.len() as u32;
        let burns = |slot: u16| fire.acts.contains_key(&slot);
        // A cover burns on any solid.
        let suits = |kept: &Kept, slot: u16| kept.cover.is_some_and(burns) || burns(slot);
        let (back, fits) = if request.body.value == 0 {
            let k = i64::from(fire.coarsen);
            let low = [request.corner.x, request.corner.y, request.corner.z];
            let blocks = Blocks {
                side: fire.coarsen,
                split: 1,
                phase: low.map(|along| along.rem_euclid(k) as u32),
            };
            let min_fire = low.map(|along| along.div_euclid(k) as i32);
            let scene = self.spatial.scene(fire.session)?;
            let world = scene.voxel_world();
            let mut cells = kept.by(blocks);
            cells.retain(|cell| {
                let fire_cell =
                    [0, 1, 2].map(|axis| i64::from(min_fire[axis]) + i64::from(cell.own[axis]));
                let base = fire_cell.map(|along| along * k);
                if k == 1 {
                    let at = VoxelCoord::new(base[0], base[1], base[2]);
                    let (chunk, local) = world.grid().voxel_to_chunk_local(at);
                    let value = world.get(chunk).and_then(|chunk| chunk.get(local));
                    let slot = value.and_then(|value| value.material());
                    return slot.is_some_and(|slot| suits(cell, slot.raw()));
                }
                let (chunk_coord, local0) = world
                    .grid()
                    .voxel_to_chunk_local(VoxelCoord::new(base[0], base[1], base[2]));
                let Some(chunk) = world.get(chunk_coord) else {
                    return false;
                };
                let [lx0, ly0, lz0] = local0.to_array();
                let ku = fire.coarsen;
                for dz in 0..ku {
                    for dy in 0..ku {
                        let row = chunk.row(ly0 + dy, lz0 + dz);
                        for dx in 0..ku {
                            if row
                                .at((lx0 + dx) as usize)
                                .material()
                                .is_some_and(|slot| suits(cell, slot.raw()))
                            {
                                return true;
                            }
                        }
                    }
                }
                false
            });
            let fits = cells.len();
            (Back::Voxels(min_fire, cells), fits)
        } else {
            let id = VoxelBodyId(request.body.value);
            let has =
                (fire.bodies.get(&id.0)).ok_or_else(|| refused("no such body in the fire"))?;
            let body = (self.bodies()?.body_now(id)).ok_or_else(|| refused("the body is gone"))?;
            let mut cells = kept.by(has.blocks);
            cells.retain(|cell| {
                !burning_cells(body, &has.blocks, cell.own, |slot| suits(cell, slot)).is_empty()
            });
            let fits = cells.len();
            (Back::Body(id.0, cells), fits)
        };
        let fire = (self.fires.get_mut(&request.fire.value)).expect("found above");
        fire.change(|changes| changes.back.push(back));
        Ok(NativeFireRestoreResult {
            understood: true,
            cells,
            left_out: cells - fits as u32,
        })
    }
}

pub(crate) fn api(bridge: &mut RuntimeFireBridge) -> NativeFireApi {
    NativeFireApi {
        context: (bridge as *mut RuntimeFireBridge).cast(),
        create,
        destroy,
        set_matters,
        set_weather,
        set_torches,
        set_places,
        set_bodies,
        flare,
        wet,
        cover,
        read_wanted,
        set_ground,
        read_changes,
        read_burning,
        read_steaming,
        sample,
        read,
        begin_capture,
        read_capture,
        restore,
        step,
    }
}

/// A call that takes a request, and one that also gives something back.
macro_rules! calls {
    ($($name:ident($request:ty) $(-> $result:ty)?;)*) => {$(
        unsafe extern "C" fn $name(
            context: *mut c_void,
            request: *const $request,
            $(result: *mut $result,)?
            error: *mut NativeOperationErrorReceipt,
        ) -> i32 {
            calls!(@serve $name, context, request, error $(, result as *mut $result)?)
        }
    )*};
    (@serve $name:ident, $context:ident, $request:ident, $error:ident) => {
        serve($context, &mut (), $error, |bridge: &mut RuntimeFireBridge| bridge.$name(&*$request))
    };
    (@serve $name:ident, $context:ident, $request:ident, $error:ident, $result:expr) => {
        serve($context, $result, $error, |bridge: &mut RuntimeFireBridge| bridge.$name(&*$request))
    };
}

calls! {
    create(NativeFireCreateRequest) -> NativeFireHandle;
    set_matters(NativeFireMattersRequest);
    set_weather(NativeFireWeatherRequest);
    set_torches(NativeFireTorchesRequest);
    set_places(NativeFirePlacesRequest);
    set_bodies(NativeFireBodiesRequest);
    flare(NativeFireFlaresRequest);
    wet(NativeFireSplashesRequest);
    cover(NativeFireCoversRequest);
    set_ground(NativeFireGroundRequest);
    sample(NativeFireSampleRequest) -> NativeFireSamplesResult;
    step(NativeFireStepRequest);
    begin_capture(NativeFireCaptureRequest);
    read_capture(NativeFireCaptureReadRequest) -> NativeFireCaptureResult;
    restore(NativeFireRestoreRequest) -> NativeFireRestoreResult;
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    fire: NativeFireHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, &mut (), error, |bridge: &mut RuntimeFireBridge| {
        bridge.destroy(fire)
    })
}

unsafe extern "C" fn read_wanted(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireTilesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeFireBridge| {
        bridge.read_wanted(fire)
    })
}

unsafe extern "C" fn read_changes(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireChangesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeFireBridge| {
        bridge.read_changes(fire)
    })
}

unsafe extern "C" fn read_burning(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireSpotsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeFireBridge| {
        bridge.read_burning(fire)
    })
}

unsafe extern "C" fn read_steaming(
    context: *mut c_void,
    fire: NativeFireHandle,
    result: *mut NativeFireSteamsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeFireBridge| {
        bridge.read_steaming(fire)
    })
}

unsafe extern "C" fn read(
    context: *mut c_void,
    fire: NativeFireHandle,
    readout: *mut NativeFireReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, readout, error, |bridge: &mut RuntimeFireBridge| {
        bridge.caught_up(fire).map(Burns::readout)
    })
}

#[cfg(test)]
#[path = "fire_tests.rs"]
mod tests;

#[cfg(test)]
mod scale_tests;
