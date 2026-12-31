//! Voxel places (#12336): boxes of a session's voxels whose rooms and
//! openings the Engine keeps, for what flows through them (smoke, heat,
//! water). A place's voxels and the pockets of air read from them
//! ([`voxel_pockets`]), its smoke and its water each live on a worker thread
//! the bridge owns ([`worker`]). As a call finishes, the bridge looks which
//! chunks of the session changed and which voxel bodies stand still in it, and
//! hands over those; the cells that are not as they were are read again, what
//! flows goes over to that reading, and a call takes what was published.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{Arc, Weak},
    time::Duration,
};

use core_math::Vec3;
use core_space::{ChunkCoord, VoxelCoord};
use csharp_engine_abi::*;
use engine_spatial::{EntityTransform, VoxelBodyId, VoxelCollisionScene};
use render_model::{RenderDiff, RenderFrameDiff};
use render_projection::WaterSurfaceProjector;
use svc_volume::VoxelChunk;

use crate::{
    admitted_work::{Absorb, TIME_EPSILON},
    appearance::RuntimeAppearanceBridge,
    composition::{borrowed_slice, native_quat_value},
    ocean::RuntimeOceanBridge,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    voxel_bodies::RuntimeVoxelBodiesBridge,
    water_field::RuntimeWaterFieldBridge,
    CsharpEngineServicesError,
};

mod air;
mod bodies;
mod ground;
mod line;
mod shock;
mod smoke;
mod smoke_show;
mod space;
mod stands;
mod water;
mod water_calls;
mod worker;
pub(crate) use air::{Gift, Part, PlaceAir, Standing, Wet};
use ground::Surfaces;
use line::Line;
pub(crate) use smoke::smoke_api;
use smoke::SmokeHeld;
use space::{Area, Solid};
pub(crate) use stands::{Blown, Break, Whose};
use water::{WaterHeld, WaterSnapshot};
pub(crate) use water_calls::{water_api, PlaceMoment};
use worker::{Reading, Shared, VoxelChanges, Weather, Workers};

/// The cell size aimed for where the product names none, in metres.
const DEFAULT_CELL_METRES: f64 = 1.0;
/// Fine voxel size below which default places (`cell == 0 && subdivide == 0`)
/// pool session voxels by powers of two (`AnySolid`) so cells stay near 1 m
/// without multiplying RAM and `TraceShock` cost.
const TARGET_FINE_METRES: f64 = 0.06;
/// How long a call waits for the workers of a place that runs with a fire.
const PATIENCE: Duration = Duration::from_secs(10);
/// Simulated seconds from one reading of a place to the next at the least,
/// while its voxels go on changing: a fire takes some away many times a second.
const BETWEEN_READINGS: f64 = 0.1;
/// Readings that may wait for the reader; what changes then waits for one of
/// them to be there, and is read all at once.
const READINGS: u64 = 4;
/// Simulated seconds over which the load of the readings is found.
const LOAD_OVER: f64 = 1.0;
/// In a metre a second.
const MILLIMETRES_AN_HOUR: f64 = 3.6e6;
/// Fine voxels along a cell's side.
const CELL_VOXELS: std::ops::RangeInclusive<u32> = 4..=voxel_pockets::MAX_SIDE as u32;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_VOXEL_PLACE", message)
}

struct Place {
    session: NativeSpatialSessionHandle,
    /// The fire of the product's stepping that it takes its time from, instead
    /// of the updates.
    runs_with: Option<u64>,
    /// Whether that has yet to begin: until then it is read as the calls finish,
    /// but no time goes by in it.
    meets: bool,
    area: Area,
    shared: Arc<Shared>,
    /// The latest reading of its voxels; none until the first.
    reading: Option<Arc<Reading>>,
    /// What changed of them that was not handed over yet, and the number of the
    /// reading that was last asked for.
    changes: VoxelChanges,
    asked: u64,
    /// Simulated seconds since then.
    since: f64,
    /// Whether a blast goes on in it, for which what changes can't wait.
    hurries: bool,
    /// Whether this call put something in it once, as a pour or a puff. That is
    /// lost where a wall stands, so a wall that went is read before it.
    puts: bool,
    /// Whether the session changed since it was last looked over.
    late: bool,
    load: ReadingLoad,
    /// The session's publication and mesh state last looked at, and its chunks
    /// there. A chunk is another once it is written to, for as long as this
    /// looks on.
    publication: Option<u64>,
    mesh_state: Option<u64>,
    seen: BTreeMap<ChunkCoord, Weak<VoxelChunk>>,
    /// How the session drew its materials then.
    surfaces: Surfaces,
    bodies: BTreeMap<VoxelBodyId, bodies::Seen>,
    /// Whether `bodies` has completed its initial full body scan.
    bodies_initialized: bool,
    /// `RuntimeVoxelBodiesBridge::place_seq` last reconciled into `bodies`.
    bodies_seq: u64,
    /// The place corner when `bodies` was last reconciled.
    bodies_corner: [f64; 3],
    /// The water the bodies were last looked at with.
    bathed: Option<Weak<WaterSnapshot>>,
    /// What it was last told is outside.
    weather: Option<Weather>,
    /// Whether the product has put any smoke or heat in it.
    smokes: bool,
    /// The solids set in it, each with a number that a new one has another of,
    /// and how often they changed.
    solids: BTreeMap<u64, (u64, Solid)>,
    solids_revision: u64,
    /// The fog region its smoke shows in.
    shown: Option<smoke_show::Shown>,
    /// None until the product has named any water in it.
    kept: Option<water_calls::Kept>,
    /// What its materials stand against the water, Pa, and what gave way since
    /// the product last asked.
    stands: BTreeMap<u16, f32>,
    breaks: Vec<Break>,
    smoke: Line<SmokeHeld>,
    water: Line<WaterHeld>,
    /// The water its smoke was last told of, and the simulated seconds since.
    flooded: (Option<Weak<WaterSnapshot>>, f64),
}

/// Worker seconds that the readings of a place take for a simulated one.
#[derive(Default)]
struct ReadingLoad {
    /// Of the time since the load was last found.
    microseconds: u64,
    seconds: f64,
    load: f64,
}

impl ReadingLoad {
    fn pass(&mut self, seconds: f64) {
        self.seconds += seconds;
        if self.seconds >= LOAD_OVER {
            self.load = self.microseconds as f64 * 1e-6 / self.seconds;
            (self.microseconds, self.seconds) = (0, 0.0);
        }
    }
}

impl Place {
    /// Takes in what its workers published.
    fn read(&mut self, warnings: &mut crate::diagnostics::RequestWarnings) {
        self.take_in(self.shared.voxels.read(), warnings);
        self.smoke.read(|_| {});
        let breaks = &mut self.breaks;
        (self.water).read(|water| breaks.extend_from_slice(&water.breaks));
    }

    /// As [`Self::read`], once they have done all they were given.
    fn catch_up(&mut self, warnings: &mut crate::diagnostics::RequestWarnings) {
        // Its session went before it was ever read, so nothing flows there.
        if self.asked == 0 {
            return;
        }
        if self.unread() > 0 {
            let asked = self.asked;
            let read = (self.shared.voxels).read_until(PATIENCE, |last| last.number == asked);
            self.take_in(read, warnings);
        }
        // Said after the time they were given, so that that is done too.
        self.smoke.change(|_| {});
        self.smoke.catch_up(PATIENCE, |_| {});
        self.water.change(|_| {});
        let breaks = &mut self.breaks;
        (self.water).catch_up(PATIENCE, |water| breaks.extend_from_slice(&water.breaks));
    }

    fn take_in(
        &mut self,
        readings: Vec<Arc<Reading>>,
        warnings: &mut crate::diagnostics::RequestWarnings,
    ) {
        for reading in readings {
            let reads = self.reading.as_ref().map_or(0, |last| last.reads);
            if reading.reads != reads {
                self.load.microseconds += reading.microseconds;
            }
            if let Some((first, count)) = reading.overflow {
                warnings.warn("CSHARP_VOXEL_PLACE_MATERIALS", || {
                    format!(
                        "a voxel place met more than 255 solid materials (first overflow slot {first}, {count} total); extra slots alias to kind 255"
                    )
                });
            }
            self.reading = Some(reading);
        }
    }

    /// Gives what flows in it time to run: all of it, unless it `drops` what its
    /// workers are too slow for.
    fn flow(&mut self, seconds: f64, drops: bool) {
        let ran = (seconds > 0.0).then_some(seconds);
        self.flood_smoke(seconds);
        let load = self.smoke.of().filter(|_| drops);
        let load = runtime_replay::value("smoke admits", load.map_or(0.0, |smoke| smoke.load));
        let smoked = ran.filter(|_| self.smokes());
        self.smoke.settle(smoked, load);
        let load = self.water.of().filter(|_| drops);
        let load = runtime_replay::value("water admits", load.map_or(0.0, |water| water.load));
        let flooded = ran.filter(|_| self.floods());
        self.water.settle(flooded, load);
    }

    /// The readings that were asked for and are not there yet.
    fn unread(&self) -> u64 {
        self.asked - self.reading.as_ref().map_or(0, |reading| reading.number)
    }

    /// Has what changed of its voxels read, and what flows go by that from the
    /// next admitted time.
    fn hand_over(&mut self) {
        if self.changes.is_empty() && self.asked > 0 {
            return;
        }
        self.asked += 1;
        self.since = 0.0;
        self.changes.reading = self.asked;
        let changes = std::mem::take(&mut self.changes);
        self.shared.voxels.hand(changes);
        self.smoke.go_by(self.asked);
        self.water.go_by(self.asked);
    }

    /// Whether it is time to look what changed, as a call finishes that
    /// admitted so much of it.
    fn is_due(&mut self, seconds: f64) -> bool {
        self.since += seconds;
        self.load.pass(seconds);
        let hurries = std::mem::take(&mut self.hurries) || seconds == 0.0;
        let due = hurries || self.since + TIME_EPSILON >= BETWEEN_READINGS;
        std::mem::take(&mut self.puts) || due && self.unread() < READINGS
    }

    /// The place's chunks in a scene that are not those last seen, by their
    /// lowest voxels. One that went stays as it was: its room is still there.
    /// Uses `scene.dirty_chunks_since` when available to avoid scanning the
    /// entire chunk bounding box.
    fn look(
        &mut self,
        scene: &VoxelCollisionScene,
        force_full: bool,
    ) -> BTreeMap<[i64; 3], Arc<VoxelChunk>> {
        let (world, area) = (scene.voxel_world(), &self.area);
        let corner = |past: [i64; 3]| {
            let at = [0, 1, 2].map(|axis| area.min[axis] + past[axis]);
            world
                .grid()
                .voxel_to_chunk(VoxelCoord::new(at[0], at[1], at[2]))
        };
        let first = corner([0; 3]);
        let last = corner(area.size.map(|along| along as i64 - 1));
        let mut changed = BTreeMap::new();
        let dirty = if force_full {
            None
        } else {
            self.mesh_state
                .and_then(|prev| scene.dirty_chunks_since(prev))
        };
        if let Some(dirty) = dirty {
            for [x, y, z] in dirty {
                if !(first.x..=last.x).contains(&x)
                    || !(first.y..=last.y).contains(&y)
                    || !(first.z..=last.z).contains(&z)
                {
                    continue;
                }
                let at = ChunkCoord::new(x, y, z);
                let Some(chunk) = world.get_shared(at) else {
                    continue;
                };
                let seen = self.seen.insert(at, Arc::downgrade(chunk));
                if !seen.is_some_and(|seen| seen.as_ptr() == Arc::as_ptr(chunk)) {
                    let lowest = world.grid().chunk_origin_voxel(at);
                    changed.insert(lowest.to_array(), chunk.clone());
                }
            }
        } else {
            for x in first.x..=last.x {
                for y in first.y..=last.y {
                    for z in first.z..=last.z {
                        let at = ChunkCoord::new(x, y, z);
                        let Some(chunk) = world.get_shared(at) else {
                            continue;
                        };
                        let seen = self.seen.insert(at, Arc::downgrade(chunk));
                        if !seen.is_some_and(|seen| seen.as_ptr() == Arc::as_ptr(chunk)) {
                            let lowest = world.grid().chunk_origin_voxel(at);
                            changed.insert(lowest.to_array(), chunk.clone());
                        }
                    }
                }
            }
        }
        self.mesh_state = Some(scene.mesh_state());
        changed
    }

    fn readout(&self) -> NativeVoxelPlaceReadout {
        let area = &self.area;
        let waits = self.unread() > 0 || self.late || !self.changes.is_empty();
        let reading = self.reading.as_ref();
        let totals = reading.map_or_else(Default::default, |reading| reading.pockets.totals());
        let [cells_x, cells_y, cells_z] = area.cells().map(|along| along as u32);
        NativeVoxelPlaceReadout {
            min: NativeVoxelAddress {
                x: area.min[0],
                y: area.min[1],
                z: area.min[2],
            },
            size_x: area.size[0] as u32,
            size_y: area.size[1] as u32,
            size_z: area.size[2] as u32,
            cell_size: (area.fine() * area.side as f64) as f32,
            cells_x,
            cells_y,
            cells_z,
            reads: reading.map_or(0, |reading| reading.reads),
            pending: waits || self.smoke.waits() || self.water.waits(),
            pockets: totals.pockets as u32,
            openings: totals.openings as u32,
            cells_read: reading.map_or(0, |reading| reading.cells),
            read_microseconds: runtime_replay::value(
                "place reading",
                reading.map_or(0, |reading| reading.microseconds),
            ),
            load: runtime_replay::value("place load", self.load.load),
            bytes: totals.bytes as u64,
        }
    }
}

pub(crate) struct RuntimeVoxelPlaceBridge {
    spatial: SpatialCollisionSource,
    places: BTreeMap<u64, Place>,
    next: u64,
    /// Solids there ever were.
    solids: u64,
    workers: Option<Workers>,
    /// Simulated seconds this call admitted.
    admitted: f64,
    borrowed: BorrowedResult,
    /// Fog regions in the picture whose places went or are hidden.
    gone: Vec<u32>,
    /// What water fields are owed by places that went in this call.
    owing: Vec<water_calls::Owing>,
    /// The drawn surfaces of the places' water, and the call's work on them:
    /// removals of what was made before the call go ahead of its Graphics
    /// work (`early`), the rest after.
    projector: WaterSurfaceProjector,
    pub(crate) frames: Vec<RenderFrameDiff>,
    pub(crate) early: Vec<RenderDiff>,
    appearance: Option<*mut RuntimeAppearanceBridge>,
    /// The sibling voxel bodies (`bind_bodies`).
    bodies: Option<*mut RuntimeVoxelBodiesBridge>,
    /// Previous settle's minimum `place_seq`, providing a 1-frame lag on
    /// `prune_place_events` so sibling bridges settled after `voxel_place`
    /// (such as `debris`) still see the current call's body events.
    last_prune_seq: u64,
    warnings: crate::diagnostics::RequestWarnings,
    #[cfg(test)]
    look_over_calls: usize,
    #[cfg(test)]
    body_reconcile_visits: usize,
}

impl RuntimeVoxelPlaceBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            places: BTreeMap::new(),
            next: 1,
            solids: 0,
            workers: None,
            admitted: 0.0,
            borrowed: BorrowedResult::default(),
            gone: Vec::new(),
            owing: Vec::new(),
            projector: WaterSurfaceProjector::of_places(),
            frames: Vec::new(),
            early: Vec::new(),
            appearance: None,
            bodies: None,
            last_prune_seq: 0,
            warnings: crate::diagnostics::RequestWarnings::default(),
            #[cfg(test)]
            look_over_calls: 0,
            #[cfg(test)]
            body_reconcile_visits: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn look_over_calls(&self) -> usize {
        self.look_over_calls
    }

    #[cfg(test)]
    pub(crate) fn body_reconcile_visits(&self) -> usize {
        self.body_reconcile_visits
    }

    pub(crate) fn bind_diagnostics_sink(
        &mut self,
        sink: runtime_diagnostics::RuntimeDiagnosticsSink,
    ) {
        self.warnings.bind(sink);
    }

    pub(crate) fn bind_appearance(&mut self, appearance: &mut RuntimeAppearanceBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.appearance = Some(appearance as *mut RuntimeAppearanceBridge);
    }

    pub(crate) fn bind_bodies(&mut self, bodies: &mut RuntimeVoxelBodiesBridge) {
        // As `bind_appearance`.
        self.bodies = Some(bodies as *mut RuntimeVoxelBodiesBridge);
    }

    /// Update awake/transitioned bodies from Dynamics once per due settle.
    pub(crate) fn sync_bodies(&mut self) {
        // SAFETY: as `bind_bodies` says; the places read them during a call and
        // as it ends, when nothing else does, and keep none.
        if let Some(bodies) = self.bodies.map(|bodies| unsafe { &mut *bodies }) {
            bodies.sync_place_bodies();
        }
    }

    fn prune_body_events(&mut self) {
        let Some(bodies) = self.bodies.map(|bodies| unsafe { &mut *bodies }) else {
            return;
        };
        let min_seq = self
            .places
            .values()
            .filter(|place| place.bodies_initialized)
            .map(|place| place.bodies_seq)
            .min()
            .unwrap_or_else(|| bodies.place_seq());
        let prune_to = self.last_prune_seq.min(min_seq);
        if prune_to > 0 {
            bodies.prune_place_events(prune_to);
        }
        self.last_prune_seq = min_seq;
    }

    fn appearance_mut(
        &mut self,
    ) -> Result<&mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
        let appearance = self
            .appearance
            .ok_or_else(|| refused("voxel places have no Engine appearance owner"))?;
        // SAFETY: as `bind_appearance` says; callbacks do not retain it.
        Ok(unsafe { &mut *appearance })
    }

    /// A call begins: it admits `update`'s steps (none without an update), and
    /// reads what the workers have published since the last.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.frames.clear();
        self.early.clear();
        self.projector.begin_call();
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        let warnings = &mut self.warnings;
        self.places
            .values_mut()
            .for_each(|place| place.read(warnings));
    }

    /// Finds the chunks of a place's session that changed, and the bodies that
    /// came to stand still in it or no longer do, and hands them over.
    pub(crate) fn look_over(&mut self, place: u64) {
        let Some(corner) = (self.places.get(&place)).and_then(|place| self.corner(place).ok())
        else {
            return;
        };
        let Some(place) = self.places.get_mut(&place) else {
            return;
        };
        // A session that went leaves its places as they were last read.
        let Ok(publication) = self.spatial.cursor_identity(place.session) else {
            return;
        };
        let (mut chunks, mut surfaces) = (BTreeMap::new(), None);
        if place.publication != Some(publication) {
            if let Ok(scene) = self.spatial.scene(place.session) {
                place.publication = Some(publication);
                let drawn = Surfaces::of(scene.mesh_options());
                let force_full = drawn != place.surfaces;
                if force_full {
                    // Every chunk is read again, by how it is drawn now.
                    place.seen.clear();
                    place.mesh_state = None;
                    place.surfaces = drawn.clone();
                    surfaces = Some(drawn);
                }
                chunks = place.look(&scene, force_full);
            }
        }
        let fine = place.area.fine();
        let floats = |bounds: [[f64; 3]; 2]| {
            let Some((pockets, water)) = place.water.both() else {
                return false;
            };
            bodies::beside(bounds).any(|at| {
                let at = at.map(|along| (along * fine) as f32);
                (water.readings.sample(pockets, at)).is_some_and(|sample| sample.wet)
            })
        };
        let water = place.water.of().map(Arc::downgrade);
        let flowed = water.as_ref().map(Weak::as_ptr) != place.bathed.as_ref().map(Weak::as_ptr);
        // SAFETY: as `bind_bodies` says; the places read bodies synchronously
        // during a call/settle and retain no references.
        let bodies_bridge = self.bodies.map(|bodies| unsafe { &*bodies });
        let (bodies, visited) = match bodies_bridge {
            None => (BTreeMap::new(), 0),
            Some(bodies_bridge) => {
                let current_seq = bodies_bridge.place_seq();
                if !place.bodies_initialized || place.bodies_corner != corner {
                    let result = bodies::look_all(
                        &mut place.bodies,
                        &place.area,
                        corner,
                        bodies_bridge.all_still(),
                        flowed,
                        floats,
                    );
                    place.bodies_initialized = true;
                    place.bodies_seq = current_seq;
                    place.bodies_corner = corner;
                    result
                } else {
                    let events = bodies_bridge.place_events_since(place.bodies_seq);
                    if !flowed && events.is_empty() {
                        (BTreeMap::new(), 0)
                    } else {
                        let mut candidates = BTreeSet::new();
                        for &(_, id) in events {
                            candidates.insert(id);
                        }
                        if flowed {
                            candidates.extend(
                                place
                                    .bodies
                                    .iter()
                                    .filter(|(_, seen)| !seen.held())
                                    .map(|(&id, _)| id),
                            );
                        }
                        let result = bodies::look_candidates(
                            &mut place.bodies,
                            &place.area,
                            corner,
                            candidates,
                            |id| bodies_bridge.still_body(id),
                            flowed,
                            floats,
                        );
                        place.bodies_seq = current_seq;
                        result
                    }
                }
            }
        };
        #[cfg(test)]
        {
            self.look_over_calls += 1;
            self.body_reconcile_visits += visited;
        }
        let _ = visited;
        place.bathed = water;
        place.changes.absorb(VoxelChanges {
            chunks,
            surfaces,
            bodies: bodies.into_iter().collect(),
            ..VoxelChanges::default()
        });
        place.hand_over();
    }

    /// As a call finishes: hand over the chunks and bodies it or a worker
    /// changed, and the time it admitted where something flows.
    pub(crate) fn settle(
        &mut self,
        fields: &mut RuntimeWaterFieldBridge,
        oceans: &RuntimeOceanBridge,
    ) {
        let seconds = std::mem::take(&mut self.admitted);
        for owing in self.owing.drain(..) {
            owing.pay(fields);
        }
        if self.places.is_empty() {
            self.prune_body_events();
            return;
        }
        let handles: Vec<u64> = self.places.keys().copied().collect();
        let mut due_handles = Vec::new();
        for &handle in &handles {
            let due = |place: &mut Place| match place.runs_with {
                None => place.is_due(seconds),
                Some(_) => place.meets && place.is_due(0.0),
            };
            if self.places.get_mut(&handle).is_some_and(due) {
                due_handles.push(handle);
            }
        }
        if !due_handles.is_empty() {
            self.sync_bodies();
            for handle in due_handles {
                self.look_over(handle);
            }
            self.prune_body_events();
        }
        for handle in handles {
            let place = self.places.get_mut(&handle).expect("listed above");
            let publication = self.spatial.cursor_identity(place.session).ok();
            place.late = publication.is_some() && place.publication != publication;
        }
        self.settle_water(fields, oceans);
        for place in self.places.values_mut() {
            match place.runs_with {
                None => place.flow(seconds, true),
                Some(_) if place.meets => place.flow(0.0, true),
                Some(_) => {}
            }
        }
    }

    /// Has places take their time from a fire from now on, those that take it
    /// from no other yet, and the rest of its own from the updates again.
    pub(crate) fn run_with(&mut self, fire: u64, places: &[u64]) {
        for (handle, place) in &mut self.places {
            let named = places.contains(handle);
            match place.runs_with {
                None if named => (place.runs_with, place.meets) = (Some(fire), true),
                Some(of) if of == fire && !named => place.runs_with = None,
                _ => {}
            }
        }
    }

    /// Reads the places that a fire was given since it last ran as they are now,
    /// and waits for them.
    pub(crate) fn meet(&mut self, fire: u64) {
        let new = |(_, place): &(&u64, &Place)| place.runs_with == Some(fire) && place.meets;
        let handles: Vec<u64> = (self.places.iter().filter(new))
            .map(|(handle, _)| *handle)
            .collect();
        for handle in handles {
            self.look_over(handle);
            let place = self.places.get_mut(&handle).expect("listed above");
            place.meets = false;
            place.flow(0.0, false);
            place.catch_up(&mut self.warnings);
        }
    }

    /// Runs the places that take their time from a fire, and waits for them.
    pub(crate) fn run_on(&mut self, fire: u64, seconds: f64) {
        let with_it = |(_, place): &(&u64, &Place)| place.runs_with == Some(fire);
        let handles: Vec<u64> = (self.places.iter().filter(with_it))
            .map(|(handle, _)| *handle)
            .collect();
        if handles.is_empty() {
            return;
        }
        self.sync_bodies();
        for handle in &handles {
            let place = self.places.get_mut(handle).expect("listed above");
            if place.is_due(seconds) {
                self.look_over(*handle);
            }
        }
        self.prune_body_events();
        for handle in &handles {
            (self.places.get_mut(handle).expect("listed above")).flow(seconds, false);
        }
        for handle in &handles {
            (self.places.get_mut(handle).expect("listed above")).catch_up(&mut self.warnings);
        }
    }

    fn place(&self, handle: NativeVoxelPlaceHandle) -> Result<&Place, CsharpEngineServicesError> {
        self.places
            .get(&handle.value)
            .ok_or_else(|| refused("the voxel place does not live"))
    }

    /// Where a place's corner is in its session's frame now.
    fn corner(&self, place: &Place) -> Result<[f64; 3], CsharpEngineServicesError> {
        let [x, y, z] = place.area.min;
        let scene = self.spatial.scene(place.session)?;
        let grid = scene.voxel_world().grid();
        let corner = grid.voxel_min_world(VoxelCoord::new(x, y, z));
        Ok([corner.x, corner.y, corner.z])
    }

    fn create(
        &mut self,
        request: &NativeVoxelPlaceCreateRequest,
    ) -> Result<NativeVoxelPlaceHandle, CsharpEngineServicesError> {
        let open = unsafe {
            borrowed_slice(
                request.open_slots,
                request.open_slots_len,
                "voxel place open slots",
            )?
        };
        let scene = self.spatial.scene(request.session)?;
        let voxel = scene.voxel_size();
        let chunk_size = scene.chunk_size();
        let subdivide = request.subdivide.max(1);
        let mut coarsen = 1_u32;
        if subdivide == 1 && request.cell == 0 && voxel < TARGET_FINE_METRES {
            while voxel * f64::from(coarsen) < TARGET_FINE_METRES && coarsen < space::MAX_COARSEN {
                let next = coarsen * 2;
                if !chunk_size.is_multiple_of(next) {
                    break;
                }
                coarsen = next;
            }
        }
        let fine = voxel * f64::from(coarsen) / f64::from(subdivide);
        let side = match request.cell {
            0 => [4_u32, 8, 16]
                .into_iter()
                .min_by(|a, b| {
                    let off = |s: u32| (f64::from(s) * fine / DEFAULT_CELL_METRES).ln().abs();
                    off(*a).total_cmp(&off(*b))
                })
                .unwrap_or(16),
            cell => cell,
        };
        if !CELL_VOXELS.contains(&side) {
            return Err(refused(format!(
                "a voxel place's cell is 4 to 16 fine voxels a side, not {side}"
            )));
        }
        let size = [request.size_x, request.size_y, request.size_z];
        if size.contains(&0) {
            return Err(refused(
                "a voxel place is at least one voxel along each axis",
            ));
        }
        // Whole cells of whole voxels (and aligned to `coarsen` so blocks never
        // straddle chunk boundaries).
        let align = i64::from(coarsen);
        let min = [request.min.x, request.min.y, request.min.z]
            .map(|along| along.div_euclid(align) * align);
        let pad = [
            (request.min.x - min[0]) as u32,
            (request.min.y - min[1]) as u32,
            (request.min.z - min[2]) as u32,
        ];
        let step = if coarsen > 1 {
            side * coarsen
        } else {
            side / greatest_common_divisor(side, subdivide)
        };
        let area = Area {
            min,
            size: [0, 1, 2].map(|k| (size[k] + pad[k]).next_multiple_of(step) as usize),
            subdivide: subdivide as usize,
            coarsen: coarsen as usize,
            side: side as usize,
            chunk: i64::from(chunk_size),
            voxel,
        };
        let open: BTreeSet<u16> = open.iter().map(|slot| *slot as u16).collect();
        if self.workers.is_none() {
            self.workers = Some(Workers::spawn()?);
        }
        let workers = self.workers.as_ref().expect("spawned above");
        let value = self.next;
        self.next += 1;
        let shared = workers.register(value, area, open);
        let smoke = Line::new(shared.smoke.clone());
        let water = Line::new(shared.water.clone());
        self.places.insert(
            value,
            Place {
                session: request.session,
                runs_with: None,
                meets: false,
                area,
                shared,
                reading: None,
                changes: VoxelChanges::default(),
                asked: 0,
                since: BETWEEN_READINGS,
                hurries: false,
                puts: false,
                late: false,
                load: ReadingLoad::default(),
                publication: None,
                mesh_state: None,
                seen: BTreeMap::new(),
                surfaces: Surfaces::default(),
                bodies: BTreeMap::new(),
                bodies_initialized: false,
                bodies_seq: 0,
                bodies_corner: [f64::NAN; 3],
                bathed: None,
                flooded: (None, 0.0),
                weather: None,
                smokes: false,
                solids: BTreeMap::new(),
                solids_revision: 0,
                shown: None,
                kept: None,
                stands: BTreeMap::new(),
                breaks: Vec::new(),
                smoke,
                water,
            },
        );
        Ok(NativeVoxelPlaceHandle { value })
    }

    fn destroy(&mut self, handle: NativeVoxelPlaceHandle) -> Result<(), CsharpEngineServicesError> {
        if let Some(place) = self.places.remove(&handle.value) {
            self.gone
                .extend(place.shown.iter().flat_map(|shown| shown.taken()));
            if let Some(mut kept) = place.kept {
                let look = kept.look.take();
                let water = place.water.of().map(|water| &**water);
                self.owing.extend(kept.close(water));
                if let Some(look) = look {
                    self.stop_drawing_water(handle.value, look)?;
                }
            }
        }
        if let Some(workers) = &self.workers {
            workers.retire(handle.value);
        }
        self.prune_body_events();
        Ok(())
    }

    fn set_solids(
        &mut self,
        request: &NativeVoxelPlaceSolidsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let solids =
            unsafe { borrowed_slice(request.solids, request.solids_len, "voxel place solids")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed solids")? };
        let place = self.place(request.place)?;
        let area = place.area;
        let corner = self.corner(place)?;
        let mut changes: BTreeMap<u64, Option<Solid>> =
            removed.iter().map(|id| (*id, None)).collect();
        for solid in solids {
            let turn = EntityTransform {
                rotation: native_quat_value(solid.rotation),
                ..EntityTransform::IDENTITY
            };
            let axis = |along: Vec3| {
                let turned = turn.transform_point(along);
                [turned.x, turned.y, turned.z].map(f64::from)
            };
            let centre = metres(solid.center);
            let read = Solid {
                centre: [0, 1, 2].map(|axis| (centre[axis] - corner[axis]) / area.fine()),
                axes: [
                    axis(Vec3::new(1.0, 0.0, 0.0)),
                    axis(Vec3::new(0.0, 1.0, 0.0)),
                    axis(Vec3::new(0.0, 0.0, 1.0)),
                ],
                half: metres(solid.half_extents).map(|half| half / area.fine()),
                material: solid.material_slot as u16,
            };
            if !read
                .centre
                .iter()
                .chain(&read.half)
                .all(|value| value.is_finite())
            {
                return Err(refused(format!(
                    "solid {} of a voxel place is not finite",
                    solid.id
                )));
            }
            changes.insert(solid.id, Some(read));
        }
        let place = self
            .places
            .get_mut(&request.place.value)
            .expect("found above");
        for id in removed {
            place.solids.remove(id);
        }
        for (id, solid) in &changes {
            let Some(solid) = solid else { continue };
            // One that only moved is the one it was.
            let same =
                |was: &&(u64, Solid)| (was.1.half, was.1.material) == (solid.half, solid.material);
            let number = place.solids.get(id).filter(same).map(|was| was.0);
            let number = number.unwrap_or_else(|| {
                self.solids += 1;
                self.solids
            });
            place.solids.insert(*id, (number, *solid));
        }
        place.solids_revision += 1;
        place.changes.solids.extend(changes);
        Ok(())
    }
}

impl RuntimeVoxelPlaceBridge {
    fn set_weather(
        &mut self,
        request: &NativeVoxelPlaceWeatherRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.place(request.place)?;
        let NativeVoxelPlaceWeatherRequest {
            place,
            wind,
            warmth,
            rain,
        } = *request;
        // It would spread to all the air.
        if ![wind.x, wind.z, warmth, rain]
            .iter()
            .all(|of| of.is_finite())
        {
            return Err(refused("the weather of a voxel place is not finite"));
        }
        let weather = Weather {
            outside: flow_smoke::Weather {
                wind: [wind.x.into(), wind.z.into()],
                warmth: warmth.into(),
            },
            rain: f64::from(rain.max(0.0)) / MILLIMETRES_AN_HOUR,
        };
        let place = self.places.get_mut(&place.value).expect("found above");
        if place.weather.replace(weather) == Some(weather) {
            return Ok(());
        }
        if weather.rain > 0.0 {
            place.keep_water();
        }
        (place.smoke).change(|changes| changes.weather = Some(weather));
        (place.water).change(|changes| changes.weather = Some(weather));
        Ok(())
    }
}

fn metres(value: NativeVec3) -> [f64; 3] {
    [value.x, value.y, value.z].map(f64::from)
}

const fn greatest_common_divisor(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        greatest_common_divisor(b, a % b)
    }
}

pub(crate) fn api(bridge: &mut RuntimeVoxelPlaceBridge) -> NativeVoxelPlaceApi {
    NativeVoxelPlaceApi {
        context: (bridge as *mut RuntimeVoxelPlaceBridge).cast(),
        create,
        destroy,
        set_solids,
        set_weather,
        read,
        trace_shock,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeVoxelPlaceCreateRequest,
    result: *mut NativeVoxelPlaceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.create(&*request),
    )
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.destroy(place),
    )
}

unsafe extern "C" fn set_solids(
    context: *mut c_void,
    request: *const NativeVoxelPlaceSolidsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_solids(&*request),
    )
}

unsafe extern "C" fn set_weather(
    context: *mut c_void,
    request: *const NativeVoxelPlaceWeatherRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_weather(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativeVoxelPlaceReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.place(place).map(Place::readout),
    )
}

unsafe extern "C" fn trace_shock(
    context: *mut c_void,
    request: *const NativeVoxelPlaceShockRequest,
    result: *mut NativeVoxelPlaceShockResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.trace_shock(&*request),
    )
}

#[cfg(test)]
#[path = "voxel_place_tests.rs"]
mod tests;

#[cfg(test)]
mod scale_tests;
