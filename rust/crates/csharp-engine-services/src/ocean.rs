//! Oceans (#12190): a sea's identity, conditions and coast as the product set
//! them, evaluated by `svc_ocean` at the world's own time. A worker prepares
//! the instants the coming calls will read; samples, rays and floating bodies
//! read them at the exact time they ask for.
//!
//! An ocean's sea time is the committed world's elapsed time, which is also
//! the Engine's presentation time, plus a constant chosen when it was created.
//! So it holds when the world is held, slows with it, and the renderer draws
//! the waves gameplay floats on.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::{atomic::Ordering, Arc},
};

use csharp_engine_abi::*;
use engine_spatial::DynamicsWave;
use runtime_diagnostics::RuntimeDiagnosticsSink;
use svc_ocean::{Coast, CoastBeyond, Moment, Sample, Sea, SeaConditions, SeaState};

use crate::{
    appearance::RuntimeAppearanceBridge,
    composition::borrowed_slice,
    diagnostics::RequestWarnings,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    CsharpEngineServicesError,
};

#[path = "ocean_dry.rs"]
mod dry;
#[path = "ocean_show.rs"]
mod show;
#[path = "ocean_worker.rs"]
mod worker;
use dry::{DrySpace, DryVolume};
use worker::{unprepared, Costs, Evaluation, Worker};

/// The shallowest open sea, metres: waves over none at all do not travel.
const SHALLOWEST: f64 = 0.1;

/// How many times a ray may meet the surface inside a dry space before it is
/// taken to stay in one, and how far past each it goes on, metres.
const DRY_CROSSINGS: usize = 16;
const PAST_A_SURFACE: f64 = 0.01;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_OCEAN", message)
}

struct Ocean {
    /// The spatial session the anchor resolves in (0: none, `origin` as given).
    session: u64,
    anchor: core_space::GlobalPosition,
    origin: [f64; 3],
    /// Sea time minus world time.
    epoch: f64,
    revision: u64,
    evaluation: Arc<Evaluation>,
    /// Conditions, and the seconds they take, that the sea has yet to turn to
    /// (`follow`).
    waiting: Option<(SeaConditions, f64)>,
    coast: Option<Arc<Coast>>,
    outer_coast: Option<Arc<Coast>>,
    costs: Arc<Costs>,
}

impl Ocean {
    /// Moves the sea to the conditions that wait, from the first moment a
    /// call for world times `began` to `commits` has not prepared; or at
    /// once, when they take no time. They wait on while the last change has
    /// not begun, and while the sea is in the middle of too many of them
    /// (`SeaState::change`).
    fn follow(&mut self, began: f64, commits: f64) {
        let Some((conditions, seconds)) = self.waiting else {
            return;
        };
        let [began, commits] = [began, commits].map(|time| time + self.epoch);
        let mut state = self.evaluation.newest().state.clone();
        let start = if seconds > 0.0 {
            unprepared(began, commits)
        } else {
            commits
        };
        if (seconds <= 0.0 || state.begun(commits)) && state.change(conditions, start, seconds) {
            self.evaluation.change(state);
            self.waiting = None;
            self.revision += 1;
        }
    }

    /// Where the anchor stands in the scene now.
    fn placement(&self, spatial: &SpatialCollisionSource) -> [f64; 3] {
        if self.session == 0 {
            return self.origin;
        }
        let origin = spatial
            .world_origin(NativeSpatialSessionHandle {
                value: self.session,
            })
            .unwrap_or(core_space::WorldOrigin::ZERO);
        let cell = origin.cell();
        std::array::from_fn(|axis| {
            (i128::from(self.anchor.cell()[axis]) - i128::from(cell[axis])) as f64
                + self.anchor.offset()[axis]
        })
    }
}

/// An ocean at one time, read in scene coordinates.
pub(crate) struct OceanMoment {
    moment: Moment,
    placement: [f64; 3],
}

pub(crate) struct RuntimeOceanBridge {
    spatial: SpatialCollisionSource,
    oceans: BTreeMap<u64, Ocean>,
    next: u64,
    worker: Option<Worker>,
    shown: show::Shown,
    /// The dry volumes that move with each appearance object, and those that
    /// stand in the scene.
    dry: BTreeMap<Option<u64>, Vec<DryVolume>>,
    /// The sibling bridge the dry volumes' objects are published in
    /// (`bind_appearance`).
    appearance: Option<*const RuntimeAppearanceBridge>,
    /// World time as this call began, and as it commits.
    began: f64,
    commits: f64,
    warnings: RequestWarnings,
    borrowed: BorrowedResult,
}

impl RuntimeOceanBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            oceans: BTreeMap::new(),
            next: 1,
            worker: None,
            shown: show::Shown::default(),
            dry: BTreeMap::new(),
            appearance: None,
            began: 0.0,
            commits: 0.0,
            warnings: RequestWarnings::default(),
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink);
    }

    pub(crate) fn bind_appearance(&mut self, appearance: &RuntimeAppearanceBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.appearance = Some(appearance as *const RuntimeAppearanceBridge);
    }

    /// Every dry space where its object is published now.
    fn dry_spaces(&self) -> Vec<DrySpace<'_>> {
        // SAFETY: bind_appearance points at the sibling owner retained by
        // EngineServiceSet; it is only read during this synchronous call.
        let appearance = self.appearance.map(|bridge| unsafe { &*bridge });
        self.dry
            .iter()
            .filter_map(|(object, volumes)| DrySpace::of(*object, volumes, appearance))
            .collect()
    }

    /// A call begins at world time `began` and admits `seconds`.
    pub(crate) fn begin_call(&mut self, began: f64, seconds: f64) {
        self.began = began;
        self.commits = began + seconds;
        for ocean in self.oceans.values_mut() {
            ocean.follow(self.began, self.commits);
        }
    }

    /// As a call finishes: the worker prepares what the next calls will read.
    pub(crate) fn settle(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        for (&handle, ocean) in &self.oceans {
            worker.prepare(
                handle,
                &ocean.evaluation,
                self.began + ocean.epoch,
                self.commits + ocean.epoch,
            );
        }
    }

    /// Wait until the worker has made every keyframe asked of it.
    #[cfg(test)]
    pub(crate) fn wait_for_keyframes(&self) {
        while (self.oceans.values()).any(|ocean| ocean.evaluation.next().is_some()) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// Whether an ocean lives, for Dynamics water.
    pub(crate) fn lives(&self, ocean: u64) -> bool {
        self.oceans.contains_key(&ocean)
    }

    /// World time as this call began and as it commits.
    pub(crate) fn call(&self) -> [f64; 2] {
        [self.began, self.commits]
    }

    /// A live ocean at a world time.
    pub(crate) fn at(&self, ocean: u64, world_time: f64) -> Option<OceanMoment> {
        let ocean = self.oceans.get(&ocean)?;
        Some(OceanMoment {
            moment: ocean.evaluation.moment(
                ocean.coast.clone(),
                ocean.outer_coast.clone(),
                world_time + ocean.epoch,
            ),
            placement: ocean.placement(&self.spatial),
        })
    }

    fn live(&self, handle: NativeOceanHandle) -> Result<&Ocean, CsharpEngineServicesError> {
        self.oceans
            .get(&handle.value)
            .ok_or_else(|| refused("the ocean does not live"))
    }

    fn live_mut(
        &mut self,
        handle: NativeOceanHandle,
    ) -> Result<&mut Ocean, CsharpEngineServicesError> {
        self.oceans
            .get_mut(&handle.value)
            .ok_or_else(|| refused("the ocean does not live"))
    }

    /// The conditions as the sea takes them. A NaN would spread through every
    /// wave to every body afloat, so it is refused; a value past what it
    /// documents is brought to the nearest that is not, with one warning.
    fn admit(
        &mut self,
        conditions: &NativeOceanConditions,
    ) -> Result<SeaConditions, CsharpEngineServicesError> {
        let NativeOceanConditions {
            level,
            wind,
            fetch,
            swell_height,
            swell_period,
            swell_direction,
            chop,
        } = *conditions;
        let values = [
            level,
            wind.x,
            wind.y,
            fetch,
            swell_height,
            swell_period,
            swell_direction.x,
            swell_direction.y,
            chop,
        ];
        if !values.iter().all(|value| value.is_finite()) {
            return Err(refused("an ocean's conditions are finite"));
        }
        if fetch < 0.0
            || swell_height < 0.0
            || chop < 0.0
            || (swell_height > 0.0 && swell_period < 1.0)
        {
            self.warnings.warn("CSHARP_OCEAN_CONDITIONS", || {
                "an ocean's fetch, swell height or chop was negative, or its swell period under a second; it went on with the nearest value it documents".to_owned()
            });
        }
        let wide = f64::from;
        Ok(SeaConditions {
            level: wide(level),
            wind: [wide(wind.x), wide(wind.y)],
            fetch: wide(fetch.max(0.0)),
            swell_height: wide(swell_height.max(0.0)),
            swell_period: wide(swell_period.max(1.0)),
            swell_direction: [wide(swell_direction.x), wide(swell_direction.y)],
            chop: wide(chop.max(0.0)),
        })
    }

    fn create(
        &mut self,
        request: &NativeOceanCreateRequest,
    ) -> Result<NativeOceanHandle, CsharpEngineServicesError> {
        let conditions = self.admit(&request.conditions)?;
        let origin = [request.origin.x, request.origin.y, request.origin.z].map(f64::from);
        if !(request.depth.is_finite()
            && request.start_seconds.is_finite()
            && origin.iter().all(|value| value.is_finite()))
        {
            return Err(refused("an ocean's depth, origin and start are finite"));
        }
        if f64::from(request.depth) < SHALLOWEST {
            self.warnings.warn("CSHARP_OCEAN_DEPTH", || {
                format!("an ocean's depth was under {SHALLOWEST} m; it went on as {SHALLOWEST} m")
            });
        }
        let anchor = core_space::GlobalPosition::new(
            [
                request.anchor.cell_x,
                request.anchor.cell_y,
                request.anchor.cell_z,
            ],
            [
                request.anchor.offset_x,
                request.anchor.offset_y,
                request.anchor.offset_z,
            ],
        )
        .map_err(|_| refused("an ocean's anchor is a finite world position"))?;
        let session = request.session.session;
        if session.value != 0 && self.spatial.world_origin(session).is_none() {
            return Err(refused(
                "the ocean's anchor names a spatial session that does not live",
            ));
        }
        let sea = Sea {
            seed: request.seed,
            depth: f64::from(request.depth).max(SHALLOWEST),
        };
        let costs = Arc::new(Costs::default());
        let ocean = Ocean {
            session: session.value,
            anchor,
            origin,
            epoch: request.start_seconds - self.commits,
            revision: 0,
            evaluation: Arc::new(Evaluation::new(
                SeaState::new(sea, conditions),
                costs.clone(),
            )),
            waiting: None,
            coast: None,
            outer_coast: None,
            costs,
        };
        let value = self.next;
        self.next += 1;
        self.oceans.insert(value, ocean);
        self.worker.get_or_insert_with(Worker::spawn);
        self.prepare(value);
        Ok(NativeOceanHandle { value })
    }

    /// Starts the worker on an ocean's new waves without waiting for the call
    /// to finish.
    fn prepare(&self, handle: u64) {
        if let (Some(worker), Some(ocean)) = (&self.worker, self.oceans.get(&handle)) {
            worker.prepare(
                handle,
                &ocean.evaluation,
                self.began + ocean.epoch,
                self.commits + ocean.epoch,
            );
        }
    }

    fn destroy(&mut self, handle: NativeOceanHandle) -> Result<(), CsharpEngineServicesError> {
        self.oceans.remove(&handle.value);
        if let Some(worker) = &self.worker {
            worker.retire(handle.value);
        }
        Ok(())
    }

    fn set_conditions(
        &mut self,
        request: NativeOceanConditionsRequest,
    ) -> Result<NativeOceanReadout, CsharpEngineServicesError> {
        let conditions = self.admit(&request.conditions)?;
        if !request.seconds.is_finite() {
            return Err(refused("an ocean changes over a finite time"));
        }
        let (began, commits) = (self.began, self.commits);
        let ocean = self.live_mut(request.ocean)?;
        ocean.waiting = Some((conditions, f64::from(request.seconds)));
        ocean.follow(began, commits);
        self.prepare(request.ocean.value);
        self.readout(request.ocean)
    }

    fn build_coast(
        request: &NativeOceanCoastRequest,
    ) -> Result<Option<Arc<Coast>>, CsharpEngineServicesError> {
        let bed = unsafe { borrowed_slice(request.bed, request.bed_len, "ocean bed")? };
        let shelter =
            unsafe { borrowed_slice(request.shelter, request.shelter_len, "ocean shelter")? };
        let share = unsafe { borrowed_slice(request.share, request.share_len, "ocean share")? };
        let (width, length) = (request.width as usize, request.length as usize);
        let samples = width * length;
        if samples == 0 {
            return Ok(None);
        }
        let fits = |values: &[f32]| values.is_empty() || values.len() == samples;
        if bed.len() != samples || !fits(shelter) || !fits(share) {
            return Err(refused(format!(
                "a coast of {width} by {length} samples has {samples} bed heights, and as many shelters and shares or none, not {}, {} and {}",
                bed.len(),
                shelter.len(),
                share.len()
            )));
        }
        let place = [request.corner.x, request.corner.y, request.spacing];
        if !(place.iter().all(|value| value.is_finite()) && request.spacing > 0.0)
            || !bed
                .iter()
                .chain(shelter)
                .chain(share)
                .all(|value| value.is_finite())
        {
            return Err(refused(
                "a coast's corner, bed, shelter and share are finite and its spacing above 0",
            ));
        }
        let shelter = if shelter.is_empty() {
            vec![0.0; samples]
        } else {
            shelter.to_vec()
        };
        let beyond = match request.beyond {
            NativeOceanCoastBeyond::OpenSea => CoastBeyond::OpenSea,
            NativeOceanCoastBeyond::ClampEdge => CoastBeyond::ClampEdge,
        };
        Ok(Some(Arc::new(Coast {
            share: share.iter().map(|share| share.clamp(0.0, 1.0)).collect(),
            beyond,
            ..Coast::new(
                [f64::from(request.corner.x), f64::from(request.corner.y)],
                f64::from(request.spacing),
                [width, length],
                bed.to_vec(),
                shelter,
            )
        })))
    }

    fn set_coast(
        &mut self,
        request: &NativeOceanCoastRequest,
    ) -> Result<NativeOceanReadout, CsharpEngineServicesError> {
        let coast = Self::build_coast(request)?;
        self.live_mut(request.ocean)?.coast = coast;
        self.readout(request.ocean)
    }

    fn set_outer_coast(
        &mut self,
        request: &NativeOceanCoastRequest,
    ) -> Result<NativeOceanReadout, CsharpEngineServicesError> {
        let coast = Self::build_coast(request)?;
        self.live_mut(request.ocean)?.outer_coast = coast;
        self.readout(request.ocean)
    }

    fn set_dry_volumes(
        &mut self,
        request: &NativeOceanDryVolumesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let volumes =
            unsafe { borrowed_slice(request.volumes, request.volumes_len, "ocean dry volumes")? };
        let volumes = volumes
            .iter()
            .map(DryVolume::admit)
            .collect::<Result<Vec<_>, _>>()?;
        let object = request.has_object.then_some(request.object_id);
        if volumes.is_empty() {
            self.dry.remove(&object);
        } else {
            self.dry.insert(object, volumes);
        }
        Ok(())
    }

    fn sample(
        &mut self,
        request: &NativeOceanSampleRequest,
    ) -> Result<NativeOceanSamplesResult, CsharpEngineServicesError> {
        let points = unsafe { borrowed_slice(request.points, request.points_len, "ocean points")? };
        let water = self.committed(request.ocean, request.ahead)?;
        let spaces = self.dry_spaces();
        let samples: Vec<NativeOceanSample> = points
            .iter()
            .map(|point| {
                let point = [point.x, point.y, point.z].map(f64::from);
                water.sample(point, spaces.iter().any(|space| space.holds(point)))
            })
            .collect();
        let result = NativeOceanSamplesResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    /// An ocean `ahead` seconds past the time this call commits.
    fn committed(
        &self,
        ocean: NativeOceanHandle,
        ahead: f32,
    ) -> Result<OceanMoment, CsharpEngineServicesError> {
        if !ahead.is_finite() {
            return Err(refused("an ocean is read at a finite time"));
        }
        self.at(ocean.value, self.commits + f64::from(ahead))
            .ok_or_else(|| refused("the ocean does not live"))
    }

    fn cast_ray(
        &self,
        request: NativeOceanRayRequest,
    ) -> Result<NativeOceanRayHit, CsharpEngineServicesError> {
        let water = self.committed(request.ocean, request.ahead)?;
        let origin = [request.origin.x, request.origin.y, request.origin.z].map(f64::from);
        let along = [
            request.direction.x,
            request.direction.y,
            request.direction.z,
        ]
        .map(f64::from);
        let length = along.iter().map(|value| value * value).sum::<f64>().sqrt();
        if !(length.is_finite()
            && length > 0.0
            && request.distance.is_finite()
            && origin.iter().all(|value| value.is_finite()))
        {
            return Err(refused(
                "an ocean ray has a finite origin and distance and a direction",
            ));
        }
        let along = along.map(|value| value / length);
        let from: [f64; 3] = std::array::from_fn(|axis| origin[axis] - water.placement[axis]);
        let scene =
            |point: [f64; 3]| std::array::from_fn(|axis| point[axis] + water.placement[axis]);
        let spaces = self.dry_spaces();
        // There is no surface inside a dry space: the ray goes on through it.
        let (mut begun, mut hit) = (0.0, None);
        for _ in 0..DRY_CROSSINGS {
            let start = std::array::from_fn(|axis| from[axis] + along[axis] * begun);
            let left = f64::from(request.distance) - begun;
            let Some(mut found) = water.moment.ray(start, along, left) else {
                break;
            };
            found.distance += begun;
            if !spaces.iter().any(|space| space.holds(scene(found.point))) {
                hit = Some(found);
                break;
            }
            begun = found.distance + PAST_A_SURFACE;
        }
        Ok(
            hit.map_or_else(NativeOceanRayHit::default, |hit| NativeOceanRayHit {
                hit: true,
                from_below: hit.from_below,
                distance: hit.distance as f32,
                point: vec3(scene(hit.point)),
                normal: vec3(hit.sample.normal),
                velocity: vec3(hit.sample.velocity),
            }),
        )
    }

    fn readout(
        &self,
        handle: NativeOceanHandle,
    ) -> Result<NativeOceanReadout, CsharpEngineServicesError> {
        let ocean = self.live(handle)?;
        let placement = ocean.placement(&self.spatial);
        let time = self.commits + ocean.epoch;
        let now = ocean.evaluation.at(time);
        let count = |value: &std::sync::atomic::AtomicU64| value.load(Ordering::Relaxed);
        let coast_bytes = |coast: &Option<Arc<Coast>>| {
            coast.as_ref().map_or(0, |coast| {
                (coast.bed.len() + coast.shelter.len() + coast.sill.len() + coast.share.len())
                    * std::mem::size_of::<f32>()
            })
        };
        let coast = coast_bytes(&ocean.coast) + coast_bytes(&ocean.outer_coast);
        Ok(NativeOceanReadout {
            origin: vec3(placement),
            time,
            revision: ocean.revision,
            change: ocean.evaluation.newest().state.blend(time) as f32,
            level: (placement[1] + now.state.level(time)) as f32,
            significant_height: runtime_replay::value(
                "sea height",
                now.significant_height(time) as f32,
            ),
            keyframes: count(&ocean.costs.keyframes),
            keyframe_microseconds: count(&ocean.costs.keyframe_microseconds),
            waited_keyframes: count(&ocean.costs.waited_keyframes),
            waited_microseconds: count(&ocean.costs.waited_microseconds),
            resident_bytes: (ocean.evaluation.resident_bytes() + coast) as u64,
        })
    }
}

impl OceanMoment {
    /// The water where something that spans `span` metres floats at a scene
    /// place, or `None` where the sea has none.
    pub(crate) fn wave(
        &self,
        place: [f64; 3],
        span: f64,
        rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        let point: [f64; 3] = std::array::from_fn(|axis| place[axis] - self.placement[axis]);
        let start = rest.unwrap_or([point[0], point[2]]);
        let sample = self.moment.sample_near(point, start, span);
        *rest = Some(sample.rest);
        (sample.depth > 0.0).then_some(DynamicsWave {
            surface: sample.surface + self.placement[1],
            normal: sample.normal,
            velocity: sample.velocity,
            surface_speed: sample.surface_speed,
        })
    }

    /// The water at a scene point, which may be in a dry space.
    fn sample(&self, point: [f64; 3], dry: bool) -> NativeOceanSample {
        let lift = self.placement[1];
        let Sample {
            surface,
            normal,
            velocity,
            depth,
            bed,
            compression,
            residual,
            share,
            ..
        } = self.moment.sample(std::array::from_fn(|axis| {
            point[axis] - self.placement[axis]
        }));
        let wet = depth > 0.0 && !dry;
        NativeOceanSample {
            submerged: wet && point[1] - lift < surface && point[1] - lift > surface - depth,
            wet,
            dry,
            bed_known: bed.is_some(),
            surface: (surface + lift) as f32,
            share: share as f32,
            bed: (bed.unwrap_or(surface - depth) + lift) as f32,
            depth: depth.max(0.0) as f32,
            normal: vec3(normal),
            velocity: vec3(velocity),
            compression: compression as f32,
            residual: residual as f32,
            time: self.moment.time,
        }
    }
}

fn vec3(value: [f64; 3]) -> NativeVec3 {
    NativeVec3 {
        x: value[0] as f32,
        y: value[1] as f32,
        z: value[2] as f32,
    }
}

fn preset(preset: NativeOceanPreset) -> NativeOceanConditions {
    let conditions = match preset {
        NativeOceanPreset::ShelteredBay => SeaConditions::sheltered_bay(),
        NativeOceanPreset::OpenSwell => SeaConditions::open_swell(),
        NativeOceanPreset::RoughSea => SeaConditions::rough_sea(),
    };
    let vec2 = |value: [f64; 2]| NativeVec2 {
        x: value[0] as f32,
        y: value[1] as f32,
    };
    NativeOceanConditions {
        level: conditions.level as f32,
        wind: vec2(conditions.wind),
        fetch: conditions.fetch as f32,
        swell_height: conditions.swell_height as f32,
        swell_period: conditions.swell_period as f32,
        swell_direction: vec2(conditions.swell_direction),
        chop: conditions.chop as f32,
    }
}

pub(crate) fn api(bridge: &mut RuntimeOceanBridge) -> NativeOceanApi {
    NativeOceanApi {
        context: (bridge as *mut RuntimeOceanBridge).cast(),
        preset_conditions,
        create,
        destroy,
        set_conditions,
        set_coast,
        set_outer_coast,
        sample,
        cast_ray,
        set_dry_volumes,
        read,
        preset_look: show::preset_look,
        show: show::show,
        hide: show::hide,
    }
}

unsafe extern "C" fn preset_conditions(
    context: *mut c_void,
    kind: NativeOceanPreset,
    result: *mut NativeOceanConditions,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |_: &mut RuntimeOceanBridge| {
        Ok::<_, CsharpEngineServicesError>(preset(kind))
    })
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeOceanCreateRequest,
    result: *mut NativeOceanHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeOceanBridge| {
        bridge.create(&*request)
    })
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.destroy(ocean),
    )
}

unsafe extern "C" fn set_conditions(
    context: *mut c_void,
    request: NativeOceanConditionsRequest,
    readout: *mut NativeOceanReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.set_conditions(request),
    )
}

unsafe extern "C" fn set_coast(
    context: *mut c_void,
    request: *const NativeOceanCoastRequest,
    readout: *mut NativeOceanReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.set_coast(&*request),
    )
}

unsafe extern "C" fn set_outer_coast(
    context: *mut c_void,
    request: *const NativeOceanCoastRequest,
    readout: *mut NativeOceanReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.set_outer_coast(&*request),
    )
}

unsafe extern "C" fn sample(
    context: *mut c_void,
    request: *const NativeOceanSampleRequest,
    result: *mut NativeOceanSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeOceanBridge| {
        bridge.sample(&*request)
    })
}

unsafe extern "C" fn cast_ray(
    context: *mut c_void,
    request: NativeOceanRayRequest,
    result: *mut NativeOceanRayHit,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeOceanBridge| {
        bridge.cast_ray(request)
    })
}

unsafe extern "C" fn set_dry_volumes(
    context: *mut c_void,
    request: *const NativeOceanDryVolumesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.set_dry_volumes(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    readout: *mut NativeOceanReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.readout(ocean),
    )
}

#[cfg(test)]
#[path = "ocean_tests.rs"]
pub(crate) mod tests;
