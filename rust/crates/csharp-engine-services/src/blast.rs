//! Blasts (`engine.Blast`, #12403): the air of a voxel place as a gas, for the
//! moments that something goes off in it. Each has a worker of its own, which
//! runs [`flow_blast`] in admitted time and nothing while all is at rest. As a
//! call finishes, the bridge hands over the charges and the place as it is
//! now, and gives the place's smoke and water and the fires in it what the
//! front did there; a Dynamics world is thrown about as its next step begins.
//! Each charge that went off is heard (`svc_impact`'s bang).
//! Calls read what the worker last published.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use core_space::VoxelCoord;
use csharp_engine_abi::*;
use engine_spatial::{DynamicsBlast, DynamicsGust, DynamicsSolver};
use flow_blast::Readings;
use render_presentation::{bang_reach, AudioBus, AudioProjectionOp, AudioRolloff, Bang};
use svc_impact::{bang_loudness, SOUND_SPEED};

use crate::{
    acoustics,
    admitted_work::still_pending,
    audio::{audio_bus, RuntimeAudioBridge},
    composition::borrowed_slice,
    fire::RuntimeFireBridge,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    voxel_place::{Blown, Break, PlaceAir, RuntimeVoxelPlaceBridge},
    CsharpEngineServicesError,
};

mod threads;
mod worker;
use worker::{Changes, Charge, Snapshot, Worker};

/// Worker seconds a place's blasts may owe before admitted time is dropped.
const MAX_BACKLOG_SECONDS: f64 = 1.0;
/// Seconds that a place has stood as it is before it is handed over for a charge
/// that may come. A fire that eats at it changes it every few updates, and to
/// take it over each time would be work without end. One that goes off sooner,
/// just after a door has opened, waits up to 25 ms while it is taken over.
const STANDS: f64 = 0.25;
/// Metres a second that a fire does not mind.
const DRAUGHT: f32 = 5.0;
/// Charges that go off at once within so many metres are one bang.
const ONE_BANG_METRES: f64 = 4.0;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_BLAST", message)
}

fn vector([x, y, z]: [f32; 3]) -> NativeVec3 {
    NativeVec3 { x, y, z }
}

/// How a session's frame lies over a place's fine voxels.
#[derive(Debug, Clone, Copy)]
struct Frame {
    corner: [f64; 3],
    fine: f64,
}

impl Frame {
    fn voxels(&self, point: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| (point[axis] - self.corner[axis]) / self.fine)
    }

    fn metres(&self, at: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| self.corner[axis] + at[axis] * self.fine)
    }

    /// The fine voxel a point is in; none outside the place.
    fn voxel(&self, point: [f64; 3], size: [usize; 3]) -> Option<[usize; 3]> {
        let at = self.voxels(point);
        (0..3)
            .all(|axis| (0.0..size[axis] as f64).contains(&at[axis]))
            .then(|| at.map(|along| along as usize))
    }
}

fn metres(point: NativeVec3) -> [f64; 3] {
    [point.x, point.y, point.z].map(f64::from)
}

struct Blasts {
    session: NativeSpatialSessionHandle,
    place: u64,
    world: u64,
    /// How many times as hard as it is it throws that world's bodies.
    throws: f64,
    worker: Worker,
    latest: Arc<Snapshot>,
    /// What the worker published since the last call.
    fresh: Vec<Arc<Snapshot>>,
    /// What broke since the product last asked.
    breaks: Vec<Break>,
    /// The bus its charges are heard on and how loud; none if they are not.
    heard: Option<(AudioBus, f32)>,
    /// What went off since the last call, in fine voxels, and its joules.
    bangs: Vec<([f64; 3], f64)>,
    /// Joules of flames that charges left since the last call, by voxels of the
    /// session's.
    flames: Vec<([i64; 3], f32)>,
    /// Charges of this call. The worker may take what waits at any time, and what
    /// one call sets off goes off at once.
    charges: Vec<Charge>,
    /// The number of the latest change handed over.
    revision: u64,
    /// The place, and as it was last handed over.
    stands: PlaceAir,
    given: Option<PlaceAir>,
    /// The place as it was in the last call, and the seconds it has stood so.
    stood: Option<(PlaceAir, f64)>,
    /// Up to when the bodies had what was done to them.
    thrown: Option<Arc<Snapshot>>,
    /// Simulated seconds it was ever given to run.
    admitted: f64,
}

impl Blasts {
    /// Hands the worker a change, in effect from the next admitted time.
    fn change(&mut self, apply: impl FnOnce(&mut Changes)) {
        self.revision += 1;
        let revision = self.revision;
        let mut pending = self.worker.lane.queue();
        pending.change(|changes| {
            apply(changes);
            changes.revision = Some(revision);
        });
    }

    fn rests(&self) -> bool {
        self.latest.rests && self.latest.revision == self.revision && self.charges.is_empty()
    }

    /// Hands over the place where that is another now and matters, and the time
    /// a call admitted.
    fn admit(&mut self, seconds: f64) {
        let stood = (self.stood.take()).filter(|(stood, _)| stood.stands_as(&self.stands));
        let stood = stood.map_or(0.0, |(_, stood)| stood + seconds);
        self.stood = Some((self.stands.clone(), stood));
        let still = stood >= STANDS;
        let rests = self.rests();
        let given = (self.given.as_ref()).is_some_and(|given| {
            // While nothing goes off, what changes is handed over when it has
            // come to stand still, for the next charge to find it ready. Where
            // water stands matters only to that, but for its first coming.
            let stands = given.stands_as(&self.stands) || rests && !still;
            let floods = if self.charges.is_empty() {
                !rests || given.floods() == self.stands.floods()
            } else {
                given.floods_as(&self.stands)
            };
            given.pockets().is_some() && stands && floods
        });
        if !given && self.stands.pockets().is_some() {
            let place = self.stands.clone();
            self.given = Some(place.clone());
            self.change(|changes| changes.place = Some(place));
        }
        if !self.charges.is_empty() {
            let charges = std::mem::take(&mut self.charges);
            self.change(|changes| changes.charges.extend(charges));
        }
        let waits = self.latest.revision != self.revision;
        if seconds > 0.0 && !self.rests() {
            let load = runtime_replay::value("blast load", self.latest.load);
            let mut pending = self.worker.lane.queue();
            pending.admit(seconds, load, MAX_BACKLOG_SECONDS);
            self.admitted += seconds;
        } else if !waits {
            return;
        }
        self.worker.wake();
    }

    fn readout(&self) -> NativeBlastReadout {
        let latest = &self.latest;
        let dropped = {
            let pending = self.worker.lane.queue();
            pending.dropped
        };
        // The rest of an update in which all came to rest is not worked for.
        let owed = if self.rests() {
            0.0
        } else {
            self.admitted - latest.ran - dropped
        };
        let [awake, cells] = latest.cells.map(|cells| cells as u32);
        let work = latest.work.as_micros() as u64;
        NativeBlastReadout {
            at_rest: self.rests(),
            ready: latest.readings.is_some(),
            charges: latest.charges,
            duds: latest.duds,
            broken: latest.broken,
            awake,
            cells,
            cell_size: latest.cell as f32,
            joules: latest.account.joules,
            joules_left: latest.account.joules_left + latest.account.joules_cooled,
            time: latest.ran,
            pending_seconds: still_pending(owed),
            dropped_seconds: dropped,
            work_microseconds: runtime_replay::value("blast work", work),
            bytes: latest.bytes,
        }
    }

    /// The air in one of the place's voxels as it last was; none in solid.
    fn sample(&self, voxel: [usize; 3]) -> NativeBlastSample {
        let pockets = self.stands.pockets();
        let mut sample = NativeBlastSample {
            open: pockets.is_some_and(|pockets| pockets.pocket_at(voxel).is_some()),
            round: self.latest.round,
            ..NativeBlastSample::default()
        };
        // At rest the worker isn't told of what changes in the place.
        let readings = self.latest.readings.as_ref();
        let readings = readings.filter(|_| !self.latest.rests);
        let Some((readings, reading)) =
            readings.and_then(|readings| Some((readings, readings.at(voxel)?)))
        else {
            return sample;
        };
        let felt = &reading.felt;
        sample.open = true;
        sample.pressure = reading.pressure;
        sample.wind = vector(reading.speed);
        sample.heave = vector(felt.heave.map(|along| along as f32));
        sample.drag = vector(felt.wind.map(|along| along as f32));
        let told = |front: &flow_blast::Front| NativeBlastFront {
            charge: front.charge,
            since: (readings.now - f64::from(front.came)) as f32,
            direction: vector(front.way),
            peak: front.peak,
            impulse: front.push,
            gust: front.gust,
        };
        sample.fronts = felt.fronts;
        if felt.fronts > 0 {
            sample.front = told(&felt.front);
        }
        if felt.fronts > 1 {
            sample.before = told(&felt.before);
        }
        sample
    }
}

/// What a blast did between two snapshots, for a solver.
struct Thrown<'a> {
    frame: Frame,
    size: [usize; 3],
    now: &'a Readings,
    was: Option<&'a Readings>,
    throws: f64,
}

impl DynamicsBlast for Thrown<'_> {
    fn reach(&self) -> [[f64; 3]; 2] {
        let reach = self.now.reach();
        reach.map(|corner| self.frame.metres(corner.map(|along| along as f64)))
    }

    fn grain(&self) -> f64 {
        self.frame.fine
    }

    fn gust(&self, place: [f64; 3]) -> Option<DynamicsGust> {
        let Some(voxel) = self.frame.voxel(place, self.size) else {
            return Some(DynamicsGust::default());
        };
        let (now, was) = self.now.felt_since(self.was, voxel)?;
        let since = |is: [f64; 3], was: [f64; 3]| {
            [0, 1, 2].map(|axis| (is[axis] - was[axis]) * self.throws)
        };
        Some(DynamicsGust {
            heave: since(now.heave, was.heave),
            wind: since(now.wind, was.wind),
            speed: f64::from(now.front.gust),
            pressed: (now.pressed - was.pressed) * self.throws,
        })
    }
}

pub(crate) struct RuntimeBlastBridge {
    spatial: SpatialCollisionSource,
    /// The sibling VoxelPlace bridge (`bind_places`).
    places: Option<*mut RuntimeVoxelPlaceBridge>,
    blasts: BTreeMap<u64, Blasts>,
    next: u64,
    /// Simulated seconds this call admitted.
    admitted: f64,
    /// What fronts did to the air and water of voxel places.
    blown: Vec<(u64, Blown)>,
    /// Bangs so far.
    bangs: u32,
    borrowed: BorrowedResult,
}

impl RuntimeBlastBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            places: None,
            blasts: BTreeMap::new(),
            next: 1,
            admitted: 0.0,
            blown: Vec::new(),
            bangs: 0,
            borrowed: BorrowedResult::default(),
        }
    }

    pub(crate) fn bind_places(&mut self, places: &mut RuntimeVoxelPlaceBridge) {
        // The composition owns both bridges for the generation and binds them
        // for the length of each synchronous call.
        self.places = Some(places as *mut RuntimeVoxelPlaceBridge);
    }

    /// A call begins: it admits `update`'s steps (none without an update), and
    /// reads what the workers have published since the last.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        for blast in self.blasts.values_mut() {
            blast.fresh.clear();
            for (snapshot, done) in blast.worker.lane.read() {
                blast.latest = snapshot.clone();
                blast.fresh.push(snapshot);
                blast.breaks.extend(done.breaks);
                blast.bangs.extend(done.bangs);
                blast.flames.extend(done.flames);
                self.blown.push((blast.place, done.blown));
            }
        }
    }

    /// As a call finishes: gives places and fires what the fronts did there,
    /// lets what went off be heard, and hands over the places as they are and the time the call admitted.
    pub(crate) fn settle(
        &mut self,
        places: &mut RuntimeVoxelPlaceBridge,
        fires: &mut RuntimeFireBridge,
        audio: &mut RuntimeAudioBridge,
    ) -> Result<(), CsharpEngineServicesError> {
        let seconds = std::mem::take(&mut self.admitted);
        for (place, blown) in std::mem::take(&mut self.blown) {
            places.blow(place, blown);
        }
        for blast in self.blasts.values_mut() {
            if let Some(place) = places.air(blast.place) {
                blast.stands = place;
            }
            if !blast.rests() {
                places.hurry(blast.place);
            }
            let readings: Vec<&Readings> = (blast.fresh.iter())
                .filter(|snapshot| !snapshot.rests)
                .filter_map(|snapshot| snapshot.readings.as_ref())
                .collect();
            if !readings.is_empty() {
                fires.gust(blast.place, |address| {
                    let voxel = blast.stands.voxel(address)?;
                    let fastest = (readings.iter())
                        .filter_map(|readings| Some(readings.at(voxel)?.fastest))
                        .fold(0.0, f32::max);
                    (fastest > DRAUGHT).then_some(fastest)
                });
            }
            fires.burn(blast.place, &std::mem::take(&mut blast.flames));
            let bangs = std::mem::take(&mut blast.bangs);
            // A session that went is heard no more.
            let heard = blast.heard.filter(|_| !bangs.is_empty());
            if let (Some((bus, volume)), Ok(frame)) = (heard, frame(&self.spatial, blast)) {
                let bangs = one_bang_each(
                    bangs
                        .iter()
                        .map(|(at, joules)| (frame.metres(*at), *joules)),
                );
                let bangs = bangs.into_iter().map(|(at, joules)| {
                    self.bangs = self.bangs.wrapping_add(1);
                    Bang {
                        id: self.bangs,
                        at: at.map(|along| along as f32),
                        joules: joules as f32,
                    }
                });
                let bangs = bangs.collect();
                audio.stage_op(AudioProjectionOp::Bangs { bus, volume, bangs })?;
            }
            blast.admit(seconds);
        }
        Ok(())
    }

    /// As a world's step begins: throws its bodies by what the fronts did since
    /// they last did.
    pub(crate) fn throw(&mut self, world: u64, solver: &mut DynamicsSolver) {
        for blast in self.blasts.values_mut() {
            let last = blast.thrown.as_ref();
            if blast.world != world || last.is_some_and(|last| Arc::ptr_eq(last, &blast.latest)) {
                continue;
            }
            let last = blast.thrown.replace(blast.latest.clone());
            if blast.latest.rests {
                continue;
            }
            // A session that went took its bodies with it.
            let Ok(frame) = frame(&self.spatial, blast) else {
                continue;
            };
            let Some(now) = &blast.latest.readings else {
                continue;
            };
            let last = last.filter(|last| last.round == blast.latest.round);
            let pockets = now.pockets();
            solver.blow(&Thrown {
                frame,
                size: pockets.dims().map(|cells| cells * pockets.side()),
                now,
                was: last.as_ref().and_then(|last| last.readings.as_ref()),
                throws: blast.throws,
            });
        }
    }

    fn blast(&self, handle: NativeBlastHandle) -> Result<&Blasts, CsharpEngineServicesError> {
        self.blasts
            .get(&handle.value)
            .ok_or_else(|| refused("the blast does not live"))
    }

    fn change(
        &mut self,
        handle: NativeBlastHandle,
        apply: impl FnOnce(&mut Changes),
    ) -> Result<(), CsharpEngineServicesError> {
        self.blast(handle)?;
        let blast = self.blasts.get_mut(&handle.value).expect("found above");
        blast.change(apply);
        Ok(())
    }

    fn create(
        &mut self,
        request: &NativeBlastCreateRequest,
    ) -> Result<NativeBlastHandle, CsharpEngineServicesError> {
        let place = request.place.value;
        // SAFETY: as `bind_places`; nothing else reaches the places while this
        // call into this bridge runs.
        let places = self.places.map(|places| unsafe { &*places });
        let found = places.and_then(|places| Some((places.session(place)?, places.air(place)?)));
        let Some((session, stands)) = found else {
            return Err(refused("the voxel place of a blast does not live"));
        };
        let value = self.next;
        self.next += 1;
        let blast = Blasts {
            session,
            place,
            world: request.world.value,
            throws: match f64::from(request.throws) {
                0.0 => 1.0,
                throws => throws,
            },
            worker: Worker::spawn(f64::from(request.cell_size))?,
            latest: Arc::default(),
            fresh: Vec::new(),
            breaks: Vec::new(),
            heard: (!request.silent).then(|| {
                let volume = if request.volume > 0.0 {
                    request.volume
                } else {
                    1.0
                };
                (audio_bus(request.bus), volume)
            }),
            bangs: Vec::new(),
            flames: Vec::new(),
            charges: Vec::new(),
            revision: 0,
            stands,
            given: None,
            stood: None,
            thrown: None,
            admitted: 0.0,
        };
        self.blasts.insert(value, blast);
        Ok(NativeBlastHandle { value })
    }

    fn destroy(&mut self, handle: NativeBlastHandle) -> Result<(), CsharpEngineServicesError> {
        self.blasts.remove(&handle.value);
        Ok(())
    }

    fn set_matters(
        &mut self,
        request: &NativeBlastMattersRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let matters =
            unsafe { borrowed_slice(request.matters, request.matters_len, "blast matters")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed matters")? };
        self.change(request.blast, |changes| {
            let removed = removed.iter().map(|slot| (*slot as u16, None));
            changes.matters.extend(removed);
            let set = matters.iter();
            let set = set.map(|matter| (matter.material_slot as u16, Some(*matter)));
            changes.matters.extend(set);
        })
    }

    fn detonate(
        &mut self,
        request: &NativeBlastChargesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let charges =
            unsafe { borrowed_slice(request.charges, request.charges_len, "blast charges")? };
        let frame = frame(&self.spatial, self.blast(request.blast)?)?;
        let mut read = Vec::with_capacity(charges.len());
        for charge in charges {
            let at = frame.voxels(metres(charge.position));
            // They would spread through the air as NaN and never come to rest.
            let joules = [charge.joules, f64::from(charge.flame)];
            if !at.iter().chain(&joules).all(|amount| amount.is_finite()) {
                return Err(refused("a charge is not finite"));
            }
            read.push(Charge {
                at,
                joules: charge.joules.max(0.0),
                smoke: f64::from(charge.smoke),
                flame: f64::from(charge.flame),
                id: charge.id,
            });
        }
        let blast = self.blasts.get_mut(&request.blast.value);
        blast.expect("found above").charges.extend(read);
        Ok(())
    }

    fn read_breaks(
        &mut self,
        handle: NativeBlastHandle,
    ) -> Result<NativeBlastBreaksResult, CsharpEngineServicesError> {
        let frame = frame(&self.spatial, self.blast(handle)?)?;
        let blast = self.blasts.get_mut(&handle.value).expect("found above");
        let breaks: Vec<_> = std::mem::take(&mut blast.breaks)
            .into_iter()
            .map(|broken| broken.told(frame.corner, frame.fine))
            .collect();
        let result = NativeBlastBreaksResult {
            breaks: breaks.as_ptr(),
            breaks_len: breaks.len(),
        };
        self.borrowed.hold(breaks);
        Ok(result)
    }

    fn sample(
        &mut self,
        request: &NativeBlastSampleRequest,
    ) -> Result<NativeBlastSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "blast sample points")? };
        let blast = self.blast(request.blast)?;
        let frame = frame(&self.spatial, blast)?;
        let size = blast.stands.size();
        let samples: Vec<_> = (points.iter())
            .map(|point| match frame.voxel(metres(*point), size) {
                Some(voxel) => blast.sample(voxel),
                None => NativeBlastSample {
                    round: blast.latest.round,
                    ..NativeBlastSample::default()
                },
            })
            .collect();
        let result = NativeBlastSamplesResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    fn hear(
        &mut self,
        request: &NativeBlastHearRequest,
    ) -> Result<NativeBlastHeardResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "blast hear points")? };
        let session = self.blast(request.blast)?.session;
        let joules = request.charge.joules as f32;
        let from = metres(request.charge.position);
        let (walls, air) = (self.spatial.walls(session)?, self.spatial.air(session)?);
        air.focus(from);
        let points: Vec<_> = points.iter().map(|point| metres(*point)).collect();
        let heard = acoustics::query(
            walls.read(),
            &air.latest(),
            from,
            bang_reach(joules),
            AudioRolloff::LinearDecibels,
            true,
            &points,
        );
        let loudest = bang_loudness(joules);
        let heard: Vec<_> = (heard.arrivals.iter())
            .map(|(arrival, from)| {
                let seconds = arrival.metres as f32 / SOUND_SPEED;
                let from = from.map(|along| along as f32);
                (loudest * arrival.gain, seconds, from)
            })
            .collect();
        // The air it searched is built as time allows.
        let heard = runtime_replay::value("blast heard", heard);
        let heard: Vec<_> = (heard.into_iter())
            .map(|(loudness, seconds, from)| NativeBlastHeard {
                loudness,
                seconds,
                arrives_from: vector(from),
            })
            .collect();
        let result = NativeBlastHeardResult {
            heard: heard.as_ptr(),
            heard_len: heard.len(),
        };
        self.borrowed.hold(heard);
        Ok(result)
    }
}

/// Brings charges that go off side by side together, each where most of it is.
fn one_bang_each(charges: impl Iterator<Item = ([f64; 3], f64)>) -> Vec<([f64; 3], f64)> {
    let mut bangs: Vec<([f64; 3], f64)> = Vec::new();
    for (at, joules) in charges.filter(|(_, joules)| *joules > 0.0) {
        let near = |bang: &&mut ([f64; 3], f64)| {
            let apart = [0, 1, 2].map(|axis| (bang.0[axis] - at[axis]).powi(2));
            apart.iter().sum::<f64>() < ONE_BANG_METRES.powi(2)
        };
        if let Some((middle, all)) = bangs.iter_mut().find(near) {
            *all += joules;
            let share = joules / *all;
            *middle = [0, 1, 2].map(|axis| middle[axis] + share * (at[axis] - middle[axis]));
        } else {
            bangs.push((at, joules));
        }
    }
    bangs
}

fn frame(
    spatial: &SpatialCollisionSource,
    blast: &Blasts,
) -> Result<Frame, CsharpEngineServicesError> {
    let scene = spatial.scene(blast.session)?;
    let [x, y, z] = blast.stands.min();
    let corner = (scene.voxel_world().grid()).voxel_min_world(VoxelCoord::new(x, y, z));
    Ok(Frame {
        corner: [corner.x, corner.y, corner.z],
        fine: blast.stands.fine(),
    })
}

pub(crate) fn api(bridge: &mut RuntimeBlastBridge) -> NativeBlastApi {
    NativeBlastApi {
        context: (bridge as *mut RuntimeBlastBridge).cast(),
        create,
        destroy,
        set_matters,
        detonate,
        read_breaks,
        sample,
        hear,
        read,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: *const NativeBlastCreateRequest,
    result: *mut NativeBlastHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeBlastBridge| {
        bridge.create(&*request)
    })
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    blast: NativeBlastHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeBlastBridge| bridge.destroy(blast),
    )
}

unsafe extern "C" fn set_matters(
    context: *mut c_void,
    request: *const NativeBlastMattersRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeBlastBridge| bridge.set_matters(&*request),
    )
}

unsafe extern "C" fn detonate(
    context: *mut c_void,
    request: *const NativeBlastChargesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeBlastBridge| bridge.detonate(&*request),
    )
}

unsafe extern "C" fn read_breaks(
    context: *mut c_void,
    blast: NativeBlastHandle,
    result: *mut NativeBlastBreaksResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeBlastBridge| {
        bridge.read_breaks(blast)
    })
}

unsafe extern "C" fn sample(
    context: *mut c_void,
    request: *const NativeBlastSampleRequest,
    result: *mut NativeBlastSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeBlastBridge| {
        bridge.sample(&*request)
    })
}

unsafe extern "C" fn hear(
    context: *mut c_void,
    request: *const NativeBlastHearRequest,
    result: *mut NativeBlastHeardResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |bridge: &mut RuntimeBlastBridge| {
        bridge.hear(&*request)
    })
}

unsafe extern "C" fn read(
    context: *mut c_void,
    blast: NativeBlastHandle,
    readout: *mut NativeBlastReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeBlastBridge| bridge.blast(blast).map(Blasts::readout),
    )
}
