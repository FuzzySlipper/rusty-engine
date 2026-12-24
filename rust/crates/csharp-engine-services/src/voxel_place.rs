//! Voxel places (#12336): boxes of a session's voxels whose rooms and
//! openings the Engine keeps, for what flows through them (smoke, heat,
//! water). A place's voxels, the pockets of air read from them
//! ([`voxel_pockets`]) and what flows there live on one worker thread the
//! bridge owns. As a call finishes, the bridge looks which chunks of the
//! session changed and which voxel bodies stand still in it, and hands over
//! those; the worker reads the cells that are
//! not as they were again, and the next call takes what it published.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{Arc, Weak},
};

use core_math::Vec3;
use core_space::{ChunkCoord, VoxelCoord};
use csharp_engine_abi::*;
use engine_spatial::{EntityTransform, VoxelBody, VoxelBodyId, VoxelCollisionScene};
use render_model::{RenderDiff, RenderFrameDiff};
use render_projection::WaterSurfaceProjector;
use svc_volume::VoxelChunk;

use crate::{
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
mod shock;
mod smoke;
mod smoke_show;
mod space;
mod stands;
mod water;
mod water_calls;
mod worker;
pub(crate) use air::{Gift, PlaceAir};
use ground::Surfaces;
pub(crate) use smoke::smoke_api;
use space::{Area, Solid};
pub(crate) use stands::{Blown, Whose};
use water::WaterSnapshot;
pub(crate) use water_calls::{water_api, PlaceMoment};
use worker::{Changes, Shared, Snapshot, Weather, Worker};

/// The cell size aimed for where the product names none, in metres.
const DEFAULT_CELL_METRES: f64 = 1.0;
/// Worker seconds a place may owe before admitted time is dropped.
const MAX_BACKLOG_SECONDS: f64 = 1.0;
/// In a metre a second.
const MILLIMETRES_AN_HOUR: f64 = 3.6e6;
/// Fine voxels along a cell's side.
const CELL_VOXELS: std::ops::RangeInclusive<u32> = 4..=voxel_pockets::MAX_SIDE as u32;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_VOXEL_PLACE", message)
}

struct Place {
    session: NativeSpatialSessionHandle,
    area: Area,
    shared: Arc<Shared>,
    latest: Arc<Snapshot>,
    /// The number of the latest change handed over.
    revision: u64,
    /// The session's publication last looked at, and its chunks there. A
    /// chunk is another once it is written to, for as long as this looks on.
    publication: Option<u64>,
    seen: BTreeMap<ChunkCoord, Weak<VoxelChunk>>,
    /// How the session drew its materials then.
    surfaces: Surfaces,
    bodies: BTreeMap<VoxelBodyId, bodies::Seen>,
    /// The water the bodies were last looked at with.
    bathed: Option<Weak<WaterSnapshot>>,
    /// Simulated seconds it was ever given to run.
    admitted: f64,
    /// What it was last told is outside.
    weather: Option<Weather>,
    /// Whether the product has put any smoke or heat in it.
    smokes: bool,
    /// The fog region its smoke shows in.
    shown: Option<smoke_show::Shown>,
    /// None until the product has named any water in it.
    water: Option<water_calls::Kept>,
}

impl Place {
    /// Hands the worker a change, in effect from the next admitted time.
    fn change(&mut self, apply: impl FnOnce(&mut Changes)) {
        self.revision += 1;
        let revision = self.revision;
        let mut pending = self.shared.lane.queue();
        pending.change(|changes| {
            apply(changes);
            changes.revision = Some(revision);
        });
    }

    /// The place's chunks in a scene that are not those last seen, by their
    /// lowest voxels. One that went stays as it was: its room is still there.
    fn look(&mut self, scene: &VoxelCollisionScene) -> BTreeMap<[i64; 3], Arc<VoxelChunk>> {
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
        changed
    }

    /// Simulated seconds that wait for the worker or are being run, and those
    /// it never will.
    fn owes(&self) -> (f64, f64) {
        let pending = self.shared.lane.queue();
        let waits = self.admitted - self.latest.ran - pending.dropped;
        (waits.max(0.0), pending.dropped)
    }

    fn readout(&self) -> NativeVoxelPlaceReadout {
        let Self { area, latest, .. } = self;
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
            reads: latest.reads,
            pending: latest.revision != self.revision,
            pockets: latest.counts.pockets,
            openings: latest.counts.openings,
            cells_read: latest.cells_read,
            read_microseconds: runtime_replay::value("place reading", latest.read_microseconds),
            bytes: latest.counts.bytes,
        }
    }
}

pub(crate) struct RuntimeVoxelPlaceBridge {
    spatial: SpatialCollisionSource,
    places: BTreeMap<u64, Place>,
    next: u64,
    worker: Option<Worker>,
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
}

impl RuntimeVoxelPlaceBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            places: BTreeMap::new(),
            next: 1,
            worker: None,
            admitted: 0.0,
            borrowed: BorrowedResult::default(),
            gone: Vec::new(),
            owing: Vec::new(),
            projector: WaterSurfaceProjector::of_places(),
            frames: Vec::new(),
            early: Vec::new(),
            appearance: None,
            bodies: None,
        }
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

    /// The voxel bodies that stand still ([`RuntimeVoxelBodiesBridge::still`]).
    fn still<'a>(&self) -> Vec<(VoxelBodyId, bool, &'a VoxelBody)> {
        // SAFETY: as `bind_bodies` says; the places read them during a call and
        // as it ends, when nothing else does, and keep none.
        let bodies = self.bodies.map(|bodies| unsafe { &mut *bodies });
        bodies.map_or_else(Vec::new, RuntimeVoxelBodiesBridge::still)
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
    /// reads what the worker has published since the last.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.frames.clear();
        self.early.clear();
        self.projector.begin_call();
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        for place in self.places.values_mut() {
            if let Some(latest) = place.shared.lane.read().pop() {
                place.latest = latest;
            }
        }
    }

    /// Hands a place's worker the chunks of its session that changed, and the
    /// bodies that came to stand still in it or no longer do.
    fn hand_over_voxels(&mut self, place: u64, still: &[(VoxelBodyId, bool, &VoxelBody)]) {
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
                if drawn != place.surfaces {
                    // Every chunk is read again, by how it is drawn now.
                    place.seen.clear();
                    place.surfaces = drawn.clone();
                    surfaces = Some(drawn);
                }
                chunks = place.look(&scene);
            }
        }
        let (latest, fine) = (&place.latest, place.area.fine());
        let floats = |bounds: [[f64; 3]; 2]| {
            let (Some(pockets), Some(water)) = (&latest.pockets, &latest.water) else {
                return false;
            };
            bodies::beside(bounds).any(|at| {
                let at = at.map(|along| (along * fine) as f32);
                (water.readings.sample(pockets, at)).is_some_and(|sample| sample.wet)
            })
        };
        let water = latest.water.as_ref().map(Arc::downgrade);
        let flowed = water.as_ref().map(Weak::as_ptr) != place.bathed.as_ref().map(Weak::as_ptr);
        let bodies = bodies::look(
            &mut place.bodies,
            &place.area,
            corner,
            still,
            flowed,
            floats,
        );
        place.bathed = water;
        let changed = !chunks.is_empty() || surfaces.is_some() || !bodies.is_empty();
        if changed || place.revision == 0 {
            place.change(|changes| {
                changes.chunks.extend(chunks);
                changes.surfaces = surfaces.or(changes.surfaces.take());
                changes.bodies.extend(bodies);
            });
        }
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
            return;
        }
        let mut wake = false;
        let still = self.still();
        let handles: Vec<u64> = self.places.keys().copied().collect();
        for handle in handles {
            self.hand_over_voxels(handle, &still);
        }
        self.settle_water(fields, oceans);
        for place in self.places.values_mut() {
            let waits = place.revision != place.latest.revision;
            let flows = seconds > 0.0 && (place.smokes(waits) || place.floods(waits));
            if flows {
                let latest = &place.latest;
                let load = latest.smoke.as_ref().map_or(0.0, |smoke| smoke.load)
                    + latest.water.as_ref().map_or(0.0, |water| water.load);
                let load = runtime_replay::value("place load", load);
                let mut pending = place.shared.lane.queue();
                pending.admit(seconds, load, MAX_BACKLOG_SECONDS);
                place.admitted += seconds;
            }
            wake |= waits || flows;
        }
        if let (true, Some(worker)) = (wake, &self.worker) {
            worker.wake();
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
        let subdivide = request.subdivide.max(1);
        let voxel = scene.voxel_size();
        let side = match request.cell {
            0 => ((DEFAULT_CELL_METRES * f64::from(subdivide) / voxel).round() as u32)
                .clamp(*CELL_VOXELS.start(), *CELL_VOXELS.end()),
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
        // Whole cells of whole voxels.
        let step = side / greatest_common_divisor(side, subdivide);
        let NativeVoxelAddress { x, y, z } = request.min;
        let area = Area {
            min: [x, y, z],
            size: size.map(|along| along.next_multiple_of(step) as usize),
            subdivide: subdivide as usize,
            side: side as usize,
            chunk: i64::from(scene.chunk_size()),
            voxel,
        };
        let open: BTreeSet<u16> = open.iter().map(|slot| *slot as u16).collect();
        if self.worker.is_none() {
            self.worker = Some(Worker::spawn()?);
        }
        let worker = self.worker.as_ref().expect("spawned above");
        let value = self.next;
        self.next += 1;
        let shared = worker.register(value, area, open);
        self.places.insert(
            value,
            Place {
                session: request.session,
                area,
                shared,
                latest: Arc::default(),
                revision: 0,
                publication: None,
                seen: BTreeMap::new(),
                surfaces: Surfaces::default(),
                bodies: BTreeMap::new(),
                bathed: None,
                admitted: 0.0,
                weather: None,
                smokes: false,
                shown: None,
                water: None,
            },
        );
        Ok(NativeVoxelPlaceHandle { value })
    }

    fn destroy(&mut self, handle: NativeVoxelPlaceHandle) -> Result<(), CsharpEngineServicesError> {
        if let Some(place) = self.places.remove(&handle.value) {
            self.gone
                .extend(place.shown.and_then(|shown| shown.taken()));
            if let Some(mut water) = place.water {
                let look = water.look.take();
                self.owing
                    .extend(water.close(place.latest.water.as_deref()));
                if let Some(look) = look {
                    self.stop_drawing_water(handle.value, look)?;
                }
            }
        }
        if let Some(worker) = &self.worker {
            worker.retire(handle.value);
        }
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
        place.change(|pending| pending.solids.extend(changes));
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
            place.water.get_or_insert_default();
        }
        place.change(|changes| changes.weather = Some(weather));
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
