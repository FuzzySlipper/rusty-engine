//! Smoke and heat in voxel places (`engine.Smoke`): what the product puts in
//! goes to the places' worker with their other changes, [`flow_smoke`] runs
//! there in admitted time, and calls read what it last published.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::Arc,
    time::{Duration, Instant},
};

use csharp_engine_abi::*;
use flow_smoke::{Blow, Leaving, Puff, Reading, Readings, Shaft, Smoke, Source, Thermal};
use voxel_pockets::{Change, Node, Pockets};

use super::{
    metres, refused, smoke_show,
    space::Area,
    water::WaterSnapshot,
    worker::{self, Flows, Moment},
    Place, RuntimeVoxelPlaceBridge,
};
use crate::{
    admitted_work::{Absorb, TIME_EPSILON},
    composition::borrowed_slice,
    operation_diagnostics::serve,
    CsharpEngineServicesError,
};

/// Seconds in which half the smoke settles where the product names none: soot
/// falls on a furnished room's surfaces at about this rate.
const DEFAULT_HALF_LIFE: f32 = 1200.0;
/// Square metres of what a gram of smoke from flames hides.
const HIDES: f64 = 8.7;
/// The same of steam, in fresh droplets some three thousandths of a millimetre
/// across.
pub(super) const MIST_HIDES: f64 = 1.0;

/// Simulated seconds between two times that smoke is told where water stands.
const TELLS: f64 = 0.1;

/// What a product changed since the worker last looked.
#[derive(Debug, Default)]
pub(super) struct SmokeChanges {
    thermals: BTreeMap<u16, Thermal>,
    half_life: Option<f32>,
    sources: BTreeMap<u64, Option<Source>>,
    shafts: BTreeMap<u64, Option<Shaft>>,
    puffs: Vec<Puff>,
    blows: Vec<Blow>,
    /// Where the place's water stands.
    water: Option<Arc<Moment<WaterSnapshot>>>,
    /// The voxels along a side of the cells it is drawn on; none hides it.
    pub(super) drawn_on: Option<Option<usize>>,
}

impl Absorb for SmokeChanges {
    fn absorb(&mut self, later: Self) {
        self.thermals.extend(later.thermals);
        self.half_life = later.half_life.or(self.half_life);
        self.sources.extend(later.sources);
        self.shafts.extend(later.shafts);
        self.puffs.extend(later.puffs);
        self.blows.extend(later.blows);
        self.water = later.water.or(self.water.take());
        self.drawn_on = later.drawn_on.or(self.drawn_on);
    }

    fn is_empty(&self) -> bool {
        self.thermals.is_empty()
            && self.half_life.is_none()
            && self.sources.is_empty()
            && self.shafts.is_empty()
            && self.puffs.is_empty()
            && self.blows.is_empty()
            && self.water.is_none()
            && self.drawn_on.is_none()
    }
}

impl SmokeChanges {
    pub(super) fn puff(&mut self, puffs: impl Iterator<Item = Puff>) {
        self.puffs.extend(puffs);
    }

    pub(super) fn blow(&mut self, blows: Vec<Blow>) {
        self.blows.extend(blows);
    }

    pub(super) fn flood(&mut self, water: &Arc<Moment<WaterSnapshot>>) {
        self.water = Some(water.clone());
    }
}

/// A place's smoke and heat as they last were.
#[derive(Debug, Clone, Default)]
pub(super) struct SmokeSnapshot {
    readings: Readings,
    leaving: Vec<Leaving>,
    rests: bool,
    time: f64,
    step: Duration,
    /// Worker seconds for a simulated one.
    pub(super) load: f64,
    pub(super) picture: smoke_show::Picture,
}

impl SmokeSnapshot {
    pub(super) fn air(&self, pockets: &Pockets, voxel: [usize; 3]) -> Reading {
        self.readings.air(pockets, voxel)
    }

    pub(super) fn air_in(&self, pocket: Node) -> Reading {
        self.readings.air_in(pocket)
    }
}

/// The same as its worker holds them.
pub(super) struct SmokeHeld {
    smoke: Smoke,
    thermals: BTreeMap<u16, Thermal>,
    /// How many of the place's materials `smoke` has been told of.
    told: usize,
    rests: bool,
    time: f64,
    step: Duration,
    /// What going over to other pockets took since the last step.
    edits: Duration,
    load: f64,
    drawing: smoke_show::Drawing,
}

impl Flows for SmokeHeld {
    type Changes = SmokeChanges;
    type Snapshot = SmokeSnapshot;
    const LEAST: f64 = flow_smoke::STEP;

    fn new(_: &Pockets, edge: f64) -> Self {
        let mut smoke = Smoke::new(edge);
        smoke.set_half_life(half_life(DEFAULT_HALF_LIFE));
        Self {
            smoke,
            thermals: BTreeMap::new(),
            told: 0,
            rests: true,
            time: 0.0,
            step: Duration::ZERO,
            edits: Duration::ZERO,
            load: 0.0,
            drawing: smoke_show::Drawing::default(),
        }
    }

    fn comes_with(_: worker::Weather) -> bool {
        false
    }

    fn set_weather(&mut self, pockets: &Pockets, weather: worker::Weather) {
        self.smoke.set_weather(pockets, weather.outside);
    }

    fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change) {
        let started = Instant::now();
        self.smoke.edit(was, is, change);
        self.edits += started.elapsed();
    }

    fn change(&mut self, reading: &worker::Reading, changes: SmokeChanges) {
        let (pockets, materials) = (&reading.pockets, &reading.materials);
        for (index, slot) in materials.iter().enumerate() {
            let changed = changes.thermals.get(slot);
            let known = (index >= self.told)
                .then(|| self.thermals.get(slot))
                .flatten();
            if let Some(thermal) = changed.or(known) {
                self.smoke.set_material(pockets, index as u8 + 1, *thermal);
            }
        }
        self.told = materials.len();
        self.thermals.extend(changes.thermals);
        if let Some(seconds) = changes.half_life {
            self.smoke.set_half_life(half_life(seconds));
        }
        if let Some(water) = changes.water {
            // The water may go by an earlier reading, whose pockets are others
            // where a cell was read since.
            let since: Vec<u32> = pockets.read_since(&water.reading.pockets).collect();
            let wet = water.of.iter().flat_map(|water| water.readings.wet());
            // What falls through a pocket fills none of it.
            let stands = wet.filter(|wet| wet.falling <= 0.5);
            let shares = stands.map(|wet| (wet.node, f64::from(wet.share)));
            self.smoke.set_water(pockets, shares, &since);
        }
        for (id, source) in changes.sources {
            self.smoke.set_source(pockets, id, source);
        }
        for (id, shaft) in changes.shafts {
            self.smoke.set_shaft(id, shaft);
        }
        if let Some(per) = changes.drawn_on {
            self.drawing.draw_on(per);
        }
        if !changes.puffs.is_empty() {
            self.smoke.puff(pockets, &changes.puffs);
        }
        if !changes.blows.is_empty() {
            self.smoke.blow(pockets, &changes.blows);
        }
        self.rests = self.smoke.rests(pockets);
    }

    fn run(&mut self, reading: &worker::Reading, seconds: f64) -> bool {
        let pockets = &reading.pockets;
        self.time += seconds;
        let started = Instant::now();
        let steps = self.smoke.run(pockets, seconds);
        if steps == 0 {
            return false;
        }
        let spent = started.elapsed();
        self.step = spent / steps;
        let spent = spent + std::mem::take(&mut self.edits);
        let ran = f64::from(steps) * flow_smoke::STEP;
        self.load = spent.as_secs_f64() / ran + self.drawing.load();
        self.rests = self.smoke.rests(pockets);
        true
    }

    fn snapshot(&mut self, pockets: &Pockets) -> SmokeSnapshot {
        let readings = self.smoke.readings();
        SmokeSnapshot {
            picture: self
                .drawing
                .picture(&readings, pockets, self.time, self.rests),
            leaving: self.smoke.leaving(pockets),
            readings,
            rests: self.rests,
            time: self.time,
            step: self.step,
            load: self.load,
        }
    }
}

/// Never, where it takes forever.
fn half_life(seconds: f32) -> Option<f64> {
    seconds.is_finite().then(|| f64::from(seconds))
}

/// The fine voxels whose middles a box in the session's frame holds, or the
/// one its middle is in; none of them past the area's edge.
pub(super) fn voxels(
    area: &Area,
    corner: [f64; 3],
    centre: NativeVec3,
    half: NativeVec3,
) -> [[usize; 3]; 2] {
    let (centre, half) = (metres(centre), metres(half));
    let mut corners = [[0; 3]; 2];
    for axis in 0..3 {
        let at = (centre[axis] - corner[axis]) / area.fine();
        let half = half[axis] / area.fine();
        let (mut low, mut high) = ((at - half - 0.5).ceil(), (at + half - 0.5).floor() + 1.0);
        if low >= high {
            (low, high) = (at.floor(), at.floor() + 1.0);
        }
        let most = (area.size[axis] * area.subdivide) as f64;
        corners[0][axis] = low.clamp(0.0, most) as usize;
        corners[1][axis] = high.clamp(0.0, most) as usize;
    }
    corners
}

impl Place {
    /// Whether smoke in it needs time.
    pub(super) fn smokes(&self) -> bool {
        let waits = self.smoke.waits();
        self.smokes && (waits || self.smoke.of().is_some_and(|smoke| !smoke.rests))
    }

    /// Tells its smoke where the water stands, while there is smoke to be told.
    pub(super) fn flood_smoke(&mut self, seconds: f64) {
        self.flooded.1 += seconds;
        let Some(moment) = self.water.latest.clone() else {
            return;
        };
        let Some(water) = &moment.of else { return };
        let known = self.flooded.0.as_ref();
        let same = known.is_some_and(|known| std::ptr::eq(known.as_ptr(), Arc::as_ptr(water)));
        let soon = known.is_some() && self.flooded.1 < TELLS - TIME_EPSILON;
        if same || soon || !self.smokes() {
            return;
        }
        self.flooded = (Some(Arc::downgrade(water)), 0.0);
        self.smoke.change(|pending| pending.of.flood(&moment));
    }

    /// Whether water stands over a point, in metres from the place's corner.
    fn is_under_water(&self, point: [f32; 3]) -> bool {
        let water = self.water.both();
        let found = water.and_then(|(pockets, water)| water.readings.sample(pockets, point));
        found.is_some_and(|found| found.wet)
    }

    fn sample(&self, corner: [f64; 3], point: NativeVec3) -> NativeSmokeSample {
        let point = metres(point);
        let fine = self.area.fine();
        let at = [0, 1, 2].map(|axis| ((point[axis] - corner[axis]) / fine).floor());
        let size = self
            .area
            .size
            .map(|along| (along * self.area.subdivide) as f64);
        if !(0..3).all(|axis| (0.0..size[axis]).contains(&at[axis])) {
            return NativeSmokeSample::default();
        }
        let voxel = at.map(|along| along as usize);
        let mut sample = NativeSmokeSample {
            inside: true,
            ..NativeSmokeSample::default()
        };
        let Some(moment) = &self.smoke.latest else {
            return sample;
        };
        let pockets = &moment.reading.pockets;
        sample.solid = pockets.part_at(voxel).is_some();
        let Some(smoke) = &moment.of else {
            return sample;
        };
        if sample.solid {
            sample.warmth = smoke.readings.solid(pockets, voxel).unwrap_or_default();
            return sample;
        }
        let inside = [0, 1, 2].map(|axis| (point[axis] - corner[axis]) as f32);
        if self.is_under_water(inside) {
            return sample;
        }
        let air = smoke.readings.air(pockets, voxel);
        let [x, y, z] = air.flow;
        NativeSmokeSample {
            smoke: air.smoke,
            steam: air.mist,
            warmth: air.warmth,
            flow: NativeVec3 { x, y, z },
            ..sample
        }
    }

    fn smoke_readout(&self) -> NativeSmokeReadout {
        let (pending_seconds, dropped_seconds) = self.smoke.owes();
        let waits = NativeSmokeReadout {
            at_rest: !self.smokes(),
            pending_seconds,
            dropped_seconds,
            ..NativeSmokeReadout::default()
        };
        let Some(smoke) = self.smoke.of() else {
            return waits;
        };
        let readings = &smoke.readings;
        let accounts = &readings.accounts;
        NativeSmokeReadout {
            smoke: readings.smoke,
            smoke_added: accounts.smoke.added,
            smoke_vented: accounts.smoke.vented,
            smoke_removed: accounts.smoke.removed,
            heat: readings.heat,
            heat_added: accounts.heat.added,
            heat_vented: accounts.heat.vented,
            heat_removed: accounts.heat.removed,
            steam: readings.steam,
            steam_added: accounts.steam.added,
            steam_vented: accounts.steam.vented,
            steam_removed: accounts.steam.removed,
            cells: readings.cells,
            time: smoke.time,
            step_microseconds: runtime_replay::value("smoke step", smoke.step.as_micros() as u64),
            load: runtime_replay::value("smoke load", smoke.load),
            drawn_cells: smoke.picture.cells(),
            draw_microseconds: runtime_replay::value(
                "smoke picture",
                smoke.picture.spent.as_micros() as u64,
            ),
            ..waits
        }
    }
}

impl RuntimeVoxelPlaceBridge {
    /// Hands a place's worker a change of its smoke, in effect from the next
    /// admitted time.
    pub(super) fn smoke(
        &mut self,
        place: NativeVoxelPlaceHandle,
        apply: impl FnOnce(&Area, [f64; 3], &mut SmokeChanges) -> Result<(), String>,
    ) -> Result<(), CsharpEngineServicesError> {
        let corner = self.corner(self.place(place)?)?;
        let place = self.places.get_mut(&place.value).expect("found above");
        let mut changes = SmokeChanges::default();
        apply(&place.area, corner, &mut changes).map_err(refused)?;
        place.smokes = true;
        place.puts |= !changes.puffs.is_empty();
        place.smoke.change(|pending| pending.of.absorb(changes));
        Ok(())
    }

    fn set_smoke_materials(
        &mut self,
        request: &NativeSmokeMaterialsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let materials =
            unsafe { borrowed_slice(request.materials, request.materials_len, "smoke materials")? };
        self.smoke(request.place, |_, _, changes| {
            for material in materials {
                let (conductivity, capacity) = (material.conductivity, material.heat_capacity);
                // Both are divided by.
                if !(conductivity > 0.0 && capacity > 0.0) {
                    return Err(format!(
                        "smoke material {} passes and holds some heat, not {conductivity} and {capacity}",
                        material.material_slot
                    ));
                }
                let thermal = Thermal {
                    conductivity: conductivity.into(),
                    capacity: capacity.into(),
                };
                changes.thermals.insert(material.material_slot as u16, thermal);
            }
            Ok(())
        })
    }

    fn set_smoke_policy(
        &mut self,
        request: &NativeSmokePolicyRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.smoke(request.place, |_, _, changes| {
            changes.half_life = Some(match request.half_life {
                0.0 => DEFAULT_HALF_LIFE,
                seconds if seconds > 0.0 => seconds,
                other => return Err(format!("smoke does not halve in {other} seconds")),
            });
            Ok(())
        })
    }

    fn set_smoke_sources(
        &mut self,
        request: &NativeSmokeSourcesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let sources =
            unsafe { borrowed_slice(request.sources, request.sources_len, "smoke sources")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed sources")? };
        self.smoke(request.place, |area, corner, changes| {
            changes.sources.extend(removed.iter().map(|id| (*id, None)));
            for source in sources {
                let given = [source.watts, source.smoke, source.radiant, source.steam];
                finite(
                    "source",
                    source.id,
                    source.center,
                    source.half_extents,
                    &given,
                )?;
                let [min, max] = voxels(area, corner, source.center, source.half_extents);
                let source = (
                    source.id,
                    Some(Source {
                        min,
                        max,
                        watts: source.watts.into(),
                        smoke: source.smoke.max(0.0).into(),
                        radiant: source.radiant.clamp(0.0, 1.0).into(),
                        burnt: 0.0,
                        steam: source.steam.max(0.0).into(),
                    }),
                );
                changes.sources.extend([source]);
            }
            Ok(())
        })
    }

    fn set_smoke_shafts(
        &mut self,
        request: &NativeSmokeShaftsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let shafts = unsafe { borrowed_slice(request.shafts, request.shafts_len, "smoke shafts")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed shafts")? };
        self.smoke(request.place, |area, corner, changes| {
            changes.shafts.extend(removed.iter().map(|id| (*id, None)));
            for shaft in shafts {
                finite(
                    "shaft",
                    shaft.id,
                    shaft.from,
                    shaft.to,
                    &[shaft.area, shaft.fan],
                )?;
                let end = |at: NativeVec3| {
                    let at = metres(at);
                    [0, 1, 2].map(|axis| (at[axis] - corner[axis]) / area.fine())
                };
                let shaft = (
                    shaft.id,
                    Some(Shaft {
                        from: end(shaft.from),
                        to: end(shaft.to),
                        area: shaft.area.max(0.0).into(),
                        fan: (shaft.fan != 0.0).then(|| shaft.fan.into()),
                    }),
                );
                changes.shafts.extend([shaft]);
            }
            Ok(())
        })
    }

    fn puff_smoke(
        &mut self,
        request: &NativeSmokePuffsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let puffs = unsafe { borrowed_slice(request.puffs, request.puffs_len, "smoke puffs")? };
        self.smoke(request.place, |area, corner, changes| {
            for (index, puff) in puffs.iter().enumerate() {
                let given = [puff.smoke, puff.joules, puff.steam];
                finite("puff", index as u64, puff.center, puff.half_extents, &given)?;
                let [min, max] = voxels(area, corner, puff.center, puff.half_extents);
                changes.puffs.push(Puff {
                    min,
                    max,
                    joules: puff.joules.into(),
                    smoke: puff.smoke.into(),
                    burnt: 0.0,
                    steam: puff.steam.max(0.0).into(),
                });
            }
            Ok(())
        })
    }

    fn sample_smoke(
        &mut self,
        request: &NativeSmokeSampleRequest,
    ) -> Result<NativeSmokeSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "smoke sample points")? };
        let place = self.place(request.place)?;
        let corner = self.corner(place)?;
        let samples: Vec<_> = (points.iter())
            .map(|point| place.sample(corner, *point))
            .collect();
        let result = NativeSmokeSamplesResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    fn read_smoke_room(
        &self,
        request: &NativeSmokeRoomRequest,
    ) -> Result<NativeSmokeRoom, CsharpEngineServicesError> {
        let place = self.place(request.place)?;
        let corner = self.corner(place)?;
        let Some(moment) = &place.smoke.latest else {
            return Ok(NativeSmokeRoom::default());
        };
        let (min, max) = (request.min, request.max);
        let half = |low: f32, high: f32| (high - low) * 0.5;
        let [low, high] = voxels(
            &place.area,
            corner,
            NativeVec3 {
                x: (min.x + max.x) * 0.5,
                y: (min.y + max.y) * 0.5,
                z: (min.z + max.z) * 0.5,
            },
            NativeVec3 {
                x: half(min.x, max.x),
                y: half(min.y, max.y),
                z: half(min.z, max.z),
            },
        );
        let still = Readings::default();
        let readings = (moment.of.as_ref()).map_or(&still, |smoke| &smoke.readings);
        let room = readings.room(&moment.reading.pockets, low, high);
        Ok(NativeSmokeRoom {
            volume: (room.voxels * place.area.fine().powi(3)) as f32,
            smoke: room.smoke as f32,
            steam: room.mist as f32,
            densest: room.densest,
            warmth: room.warmth as f32,
            warmest: room.warmest,
            flow: NativeVec3 {
                x: room.flow[0] as f32,
                y: room.flow[1] as f32,
                z: room.flow[2] as f32,
            },
            fastest: room.fastest,
        })
    }

    fn read_smoke_along(
        &self,
        request: &NativeSmokeLineRequest,
    ) -> Result<NativeSmokeLine, CsharpEngineServicesError> {
        let place = self.place(request.place)?;
        let corner = self.corner(place)?;
        let fine = place.area.fine();
        let end = |at: NativeVec3| {
            let at = metres(at);
            [0, 1, 2].map(|axis| (at[axis] - corner[axis]) / fine)
        };
        let [smoke, steam] = place.smoke.both().map_or([0.0; 2], |(pockets, smoke)| {
            let readings = &smoke.readings;
            readings.along(pockets, end(request.from), end(request.to))
        });
        Ok(NativeSmokeLine {
            smoke: smoke as f32,
            steam: steam as f32,
            seen: (-HIDES * smoke - MIST_HIDES * steam).exp() as f32,
        })
    }

    fn read_smoke_cells(
        &mut self,
        place: NativeVoxelPlaceHandle,
    ) -> Result<NativeSmokeCellsResult, CsharpEngineServicesError> {
        let place = self.place(place)?;
        let still = Readings::default();
        let readings = (place.smoke.of()).map_or(&still, |smoke| &smoke.readings);
        let volume = place.area.fine().powi(3);
        let mut cells = Vec::new();
        if let Some(moment) = &place.smoke.latest {
            let pockets = &moment.reading.pockets;
            cells.extend((0..pockets.cell_count() as u32).map(|cell| {
                let air = readings.cell(pockets, cell);
                let cubic = air.voxels * volume;
                NativeSmokeCell {
                    air: cubic as f32,
                    smoke: if cubic > 0.0 {
                        (air.smoke / cubic) as f32
                    } else {
                        0.0
                    },
                    warmth: air.warmth as f32,
                }
            }));
        }
        let result = NativeSmokeCellsResult {
            cells: cells.as_ptr(),
            cells_len: cells.len(),
        };
        self.borrowed.hold(cells);
        Ok(result)
    }
}

impl RuntimeVoxelPlaceBridge {
    fn read_smoke_leaving(
        &mut self,
        place: NativeVoxelPlaceHandle,
    ) -> Result<NativeSmokeLeavingResult, CsharpEngineServicesError> {
        let place = self.place(place)?;
        let corner = self.corner(place)?;
        let fine = place.area.fine();
        let vector = |all: [f64; 3]| {
            let [x, y, z] = all.map(|along| along as f32);
            NativeVec3 { x, y, z }
        };
        let leaving: Vec<_> = (place.smoke.of().iter())
            .flat_map(|smoke| &smoke.leaving)
            .map(|out| NativeSmokeLeaving {
                at: vector([0, 1, 2].map(|axis| corner[axis] + out.at[axis] * fine)),
                velocity: vector(out.velocity),
                smoke: out.smoke as f32,
                warmth: out.warmth as f32,
            })
            .collect();
        let result = NativeSmokeLeavingResult {
            leaving: leaving.as_ptr(),
            leaving_len: leaving.len(),
        };
        self.borrowed.hold(leaving);
        Ok(result)
    }
}

/// Numbers that are none would spread to all the air they meet.
fn finite(
    what: &str,
    id: u64,
    first: NativeVec3,
    second: NativeVec3,
    rest: &[f32],
) -> Result<(), String> {
    let all = [first.x, first.y, first.z, second.x, second.y, second.z];
    if all.iter().chain(rest).all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(format!("smoke {what} {id} is not finite"))
    }
}

pub(crate) fn smoke_api(bridge: &mut RuntimeVoxelPlaceBridge) -> NativeSmokeApi {
    NativeSmokeApi {
        context: (bridge as *mut RuntimeVoxelPlaceBridge).cast(),
        set_materials,
        set_policy,
        set_sources,
        set_shafts,
        puff,
        sample,
        read_room,
        read_along,
        read_cells,
        read_leaving,
        show: smoke_show::show,
        hide: smoke_show::hide,
        read,
    }
}

unsafe extern "C" fn set_materials(
    context: *mut c_void,
    request: *const NativeSmokeMaterialsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_smoke_materials(&*request),
    )
}

unsafe extern "C" fn set_policy(
    context: *mut c_void,
    request: *const NativeSmokePolicyRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_smoke_policy(&*request),
    )
}

unsafe extern "C" fn set_sources(
    context: *mut c_void,
    request: *const NativeSmokeSourcesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_smoke_sources(&*request),
    )
}

unsafe extern "C" fn set_shafts(
    context: *mut c_void,
    request: *const NativeSmokeShaftsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_smoke_shafts(&*request),
    )
}

unsafe extern "C" fn puff(
    context: *mut c_void,
    request: *const NativeSmokePuffsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.puff_smoke(&*request),
    )
}

unsafe extern "C" fn sample(
    context: *mut c_void,
    request: *const NativeSmokeSampleRequest,
    result: *mut NativeSmokeSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.sample_smoke(&*request),
    )
}

unsafe extern "C" fn read_room(
    context: *mut c_void,
    request: *const NativeSmokeRoomRequest,
    result: *mut NativeSmokeRoom,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_smoke_room(&*request),
    )
}

unsafe extern "C" fn read_along(
    context: *mut c_void,
    request: *const NativeSmokeLineRequest,
    result: *mut NativeSmokeLine,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_smoke_along(&*request),
    )
}

unsafe extern "C" fn read_cells(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeSmokeCellsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_smoke_cells(place),
    )
}

unsafe extern "C" fn read_leaving(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeSmokeLeavingResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_smoke_leaving(place),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    readout: *mut NativeSmokeReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.place(place).map(Place::smoke_readout),
    )
}
