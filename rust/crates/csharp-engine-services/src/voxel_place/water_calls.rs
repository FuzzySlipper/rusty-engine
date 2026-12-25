//! The calls of `engine.PlaceWater`, what the bridge keeps of a place's water
//! between them (what stands past the edge, what it is drawn with), and what
//! Dynamics asks. The water itself is the worker's ([`super::water`]).

use std::{
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    sync::Arc,
    time::Duration,
};

use csharp_engine_abi::*;
use engine_spatial::DynamicsWave;
use flow_water::{Outside, Pool, Sample, Saved, Source, Tank};
use render_model::{
    RenderDiff, RenderFrameDiff, RenderLayer, StandingWater, StaticMeshAsset, WaterBodyDescriptor,
    WaterBodyId,
};
use render_projection::WaterSurfacePlacement;

use crate::water_body::Told;

use super::{
    metres, refused,
    smoke::{voxels, SmokeSnapshot},
    space::Area,
    water::{Put, WaterChanges, WaterSnapshot},
    worker::Moment,
    Place, RuntimeVoxelPlaceBridge,
};
use crate::{
    admitted_work::Absorb,
    composition::borrowed_slice,
    ocean::RuntimeOceanBridge,
    operation_diagnostics::serve,
    water_field::{FieldWater, RuntimeWaterFieldBridge, Shore},
    CsharpEngineServicesError,
};

/// How far what stands past the edge rises or falls before the worker is told,
/// metres.
const LEVEL_STEP: f64 = 1.0e-3;
/// The share of what a field lets an opening have that this changes by before
/// the worker is told, and what is too little to tell of, m³.
const SHARE_STEP: f64 = 0.02;
const DROP: f64 = 1.0e-6;
/// How long a save waits for the worker to do what it was given.
const SAVE_WAIT: Duration = Duration::from_secs(10);

/// What the bridge looks after of a place's water.
#[derive(Default)]
pub(super) struct Kept {
    /// Outsides whose water is a field's or an ocean's.
    meets: BTreeMap<u64, Meets>,
    /// Those with a field that were taken away, each until the worker has the
    /// change of that number: water crosses there until then.
    parted: Vec<(u64, Meets)>,
    /// The accounts of outsides opened so far.
    accounts: u64,
    pub(super) look: Option<Look>,
}

/// An outside with a water field or an ocean in it.
struct Meets {
    /// In metres from the place's corner.
    centre: [f64; 3],
    half: [f64; 3],
    field: u64,
    ocean: u64,
    /// The field's own, so that none pays for another; 0 for an ocean.
    account: u64,
    /// The cells of the field it last met.
    shore: Option<Shore>,
    /// What was last handed to the worker.
    told: Option<Outside>,
    /// What of the water that crossed was poured into the field, m³.
    passed: f64,
    /// The pours it has yet to show, each with what was passed by then, and
    /// what was by the last it shows.
    sent: VecDeque<(u64, f64)>,
    had: f64,
    /// How much the field may ever have lost to it ([`Pool::most`]), by the
    /// changes that say so: the worker goes by the first until it has the next.
    most: VecDeque<(u64, f64)>,
}

/// What a field shares out among all the openings that draw on it, of every
/// place, m³: together they never have more than it does.
#[derive(Default)]
struct Supply {
    /// What it has, and what of that no opening was promised.
    has: f64,
    free: f64,
    /// What they would draw if each were alone.
    wants: f64,
}

/// What a place's water is drawn with: its surface, its side behind what can
/// be seen through, and what falls.
pub(super) struct Look {
    materials: [u64; 3],
    ids: [String; 3],
    /// The snapshot drawn last.
    drawn: Option<u64>,
    /// The same water, for an eye in it.
    told: Told,
}

impl Place {
    /// What is kept of its water, which begins with this.
    pub(super) fn keep_water(&mut self) -> &mut Kept {
        if self.kept.is_none() && !self.stands.is_empty() {
            let stands = self
                .stands
                .iter()
                .map(|(slot, stands)| (*slot, Some(*stands)));
            (self.water).change(|changes| changes.of.stands.extend(stands));
        }
        self.kept.get_or_insert_default()
    }

    /// Whether its water needs time.
    pub(super) fn floods(&self) -> bool {
        let runs = || self.water.of().is_some_and(|water| !water.rests);
        self.kept.is_some() && (self.water.waits() || runs())
    }

    /// Gives the fields past its edge what ran out to them, and takes from them
    /// what came in.
    fn pay(&mut self, corner: [f64; 3], fields: &mut RuntimeWaterFieldBridge) {
        let Some(kept) = &mut self.kept else { return };
        let water = self.water.of().map(|water| &**water);
        for owing in (kept.parted.iter_mut()).filter_map(|(_, was)| was.owing(water)) {
            owing.pay(fields);
        }
        let done = self.water.done();
        (kept.parted).retain(|(last, _)| *last > done);
        for meets in kept.meets.values_mut().filter(|meets| meets.field != 0) {
            let [min, max] = meets.reaches(corner);
            meets.shore = fields.shore(meets.field, min, max).or(meets.shore);
            if let Some(owing) = meets.owing(water) {
                meets.sent.push_back((owing.pay(fields), meets.passed));
            }
        }
    }

    /// Adds what its openings may still draw from fields, and what they would.
    fn ask(&mut self, fields: &RuntimeWaterFieldBridge, supplies: &mut BTreeMap<u64, Supply>) {
        let Some(kept) = &mut self.kept else { return };
        let parted = kept.parted.iter_mut().map(|(_, was)| (false, was));
        let all = kept.meets.values_mut().map(|meets| (true, meets));
        for (stays, meets) in all.chain(parted).filter(|(_, meets)| meets.field != 0) {
            let supply = supplies.entry(meets.field).or_insert_with(|| {
                let has = fields.has(meets.field);
                Supply {
                    has,
                    free: has,
                    wants: 0.0,
                }
            });
            supply.free -= meets.promised(self.water.done());
            let shore = meets.shore.filter(|_| stays);
            let stands = shore.and_then(|shore| fields.stands_at(meets.field, shore));
            supply.wants += stands.map_or(0.0, |water| meets.wants(&water));
        }
    }

    /// Tells the worker the heights that fields and seas stand at past the
    /// place's edge, and how much of the fields' water it may have.
    fn meet(
        &mut self,
        corner: [f64; 3],
        fields: &RuntimeWaterFieldBridge,
        oceans: &RuntimeOceanBridge,
        supplies: &mut BTreeMap<u64, Supply>,
    ) {
        let Some(kept) = &mut self.kept else { return };
        let mut changed = BTreeMap::new();
        for (id, meets) in &mut kept.meets {
            let [min, max] = meets.reaches(corner);
            let stands = if meets.field != 0 {
                // None where the field is not there.
                let shore = fields.shore(meets.field, min, max);
                let stands = shore.and_then(|shore| fields.stands_at(meets.field, shore));
                stands.map(|water| {
                    let wants = meets.wants(&water);
                    let supply = supplies.entry(meets.field).or_default();
                    let gets = supply.share(wants, meets.promised(self.water.done()));
                    let pool = Pool {
                        bed: (water.bed - corner[1]) as f32,
                        area: water.area,
                        had: meets.had,
                        most: gets - meets.passed,
                    };
                    (water.level, Some(pool))
                })
            } else {
                let [_, commits] = oceans.call();
                let sea = oceans.at(meets.ocean, commits);
                let centre = [0, 1, 2].map(|axis| corner[axis] + meets.centre[axis]);
                let across = 2.0 * meets.half[0].max(meets.half[2]);
                sea.and_then(|sea| sea.wave(centre, across, &mut None))
                    .map(|wave| (wave.surface, None))
            };
            // None where there is no water, as past the shore of an ocean.
            let stands = stands.map(|(level, pool)| meets.outside(level - corner[1], pool));
            let same = match (&stands, &meets.told) {
                (Some(stands), Some(told)) => same(stands, told, meets.passed),
                (None, None) => true,
                _ => false,
            };
            if !same {
                meets.told = stands;
                if meets.field != 0 {
                    let most = stands.and_then(|stands| Some(stands.pool?.most));
                    // By the change that this makes.
                    let most = (self.water.revision + 1, most.unwrap_or(-meets.passed));
                    meets.most.push_back(most);
                }
                changed.insert(*id, stands);
            }
        }
        if !changed.is_empty() {
            (self.water).change(|changes| changes.of.outsides.extend(changed));
        }
    }

    fn water_readout(&self) -> NativePlaceWaterReadout {
        let (pending_seconds, dropped_seconds) = self.water.owes();
        let waits = NativePlaceWaterReadout {
            at_rest: !self.floods(),
            pending_seconds,
            dropped_seconds,
            ..NativePlaceWaterReadout::default()
        };
        let Some(water) = self.water.of() else {
            return waits;
        };
        let account = &water.account;
        NativePlaceWaterReadout {
            volume: water.volume,
            given: account.given,
            taken: account.taken,
            left: account.left,
            lost: account.lost,
            broken: water.broken,
            moving: water.moving,
            streams: water.readings.streams.len() as u32,
            time: water.time,
            step_microseconds: runtime_replay::value("flood step", water.step.as_micros() as u64),
            load: runtime_replay::value("flood load", water.load),
            surface_microseconds: runtime_replay::value(
                "flood surface",
                water.surface.as_micros() as u64,
            ),
            triangles: water.triangles,
            ..waits
        }
    }
}

/// What crossed to a field that it has not been given, m³; below 0 for what
/// came from it.
pub(super) struct Owing {
    field: u64,
    shore: Shore,
    volume: f64,
}

impl Owing {
    /// Says which of the field's pours it is.
    pub(super) fn pay(self, fields: &mut RuntimeWaterFieldBridge) -> u64 {
        fields.pour(self.field, self.shore, self.volume)
    }
}

impl Supply {
    /// What of it an opening may have that would draw so much, and was
    /// promised so much before. When there is too little for all, each has its
    /// part, but no more of it than the others were not promised: they may be
    /// drawing it now.
    fn share(&mut self, wants: f64, promised: f64) -> f64 {
        let all = if self.wants > self.has {
            (self.has / self.wants).max(0.0)
        } else {
            1.0
        };
        let more = (wants * all - promised).min(self.free.max(0.0));
        self.free -= more.max(0.0);
        promised + more
    }
}

impl Kept {
    /// What its fields are owed as the place goes.
    pub(super) fn close(self, water: Option<&WaterSnapshot>) -> Vec<Owing> {
        let parted = self.parted.into_iter().map(|(_, was)| was);
        let meets = self.meets.into_values().chain(parted);
        meets.filter_map(|mut meets| meets.owing(water)).collect()
    }
}

impl Meets {
    /// Nothing yet, on an account of its own.
    fn new(account: u64) -> Self {
        Self {
            centre: [0.0; 3],
            half: [0.0; 3],
            field: 0,
            ocean: 0,
            account,
            shore: None,
            told: None,
            passed: 0.0,
            sent: VecDeque::new(),
            had: 0.0,
            most: VecDeque::new(),
        }
    }

    /// The box it covers of a field, along x and z.
    fn reaches(&self, corner: [f64; 3]) -> [[f64; 2]; 2] {
        [-1.0, 1.0]
            .map(|way| [0, 2].map(|axis| corner[axis] + self.centre[axis] + way * self.half[axis]))
    }

    /// What it would draw from a field that stands so, m³: all that is there.
    fn wants(&mut self, water: &FieldWater) -> f64 {
        while let Some((_, had)) = self.sent.pop_front_if(|sent| sent.0 <= water.pours) {
            self.had = had;
        }
        let on_its_way = self.passed - self.had;
        ((water.level - water.bed) * water.area + on_its_way).max(0.0)
    }

    /// What it may still draw, m³, by all that its worker may go by, which has
    /// done the changes up to this one.
    fn promised(&mut self, done: u64) -> f64 {
        while self.most.get(1).is_some_and(|(change, _)| *change <= done) {
            self.most.pop_front();
        }
        let most = self.most.iter().map(|(_, most)| *most);
        most.reduce(f64::max).map_or(0.0, |most| most + self.passed)
    }

    /// Takes what crossed since the last time as passed on.
    fn owing(&mut self, water: Option<&WaterSnapshot>) -> Option<Owing> {
        let shore = self.shore.filter(|_| self.field != 0)?;
        let crossed = water?.crossed.get(&self.account).copied()?;
        let volume = crossed - std::mem::replace(&mut self.passed, crossed);
        (volume != 0.0).then_some(Owing {
            field: self.field,
            shore,
            volume,
        })
    }

    fn outside(&self, level: f64, pool: Option<Pool>) -> Outside {
        let corner =
            |way: f64| [0, 1, 2].map(|axis| (self.centre[axis] + way * self.half[axis]) as f32);
        Outside {
            min: corner(-1.0),
            max: corner(1.0),
            level,
            account: self.account,
            pool,
            goes_on: false,
        }
    }
}

/// Whether two readings of what stands past the edge say the same of it: what
/// the later has had more of water from the place, it stands higher by. So
/// much was passed on to it and drawn from it.
fn same(one: &Outside, other: &Outside, passed: f64) -> bool {
    let still = |of: &Outside| of.level - of.pool.map_or(0.0, |pool| pool.had / pool.area);
    let ground = |of: &Outside| of.pool.map(|pool| (pool.bed, pool.area));
    let [most, told] = [one, other].map(|of| of.pool.map_or(0.0, |pool| pool.most + passed));
    (still(one) - still(other)).abs() < LEVEL_STEP
        && ground(one) == ground(other)
        && (most - told).abs() <= (SHARE_STEP * most).max(DROP)
}

/// A place's water and smoke as a call finds them, for what floats in it while
/// a world steps and for who walks there.
pub(crate) struct PlaceMoment {
    area: Area,
    corner: [f64; 3],
    water: Option<Arc<Moment<WaterSnapshot>>>,
    smoke: Option<Arc<Moment<SmokeSnapshot>>>,
}

impl PlaceMoment {
    /// Whether a point of the scene is in the place, whose water is then all
    /// there is.
    pub(crate) fn holds(&self, at: [f64; 3]) -> bool {
        (0..3).all(|axis| {
            let along = self.area.size[axis] as f64 * self.area.voxel;
            (0.0..along).contains(&(at[axis] - self.corner[axis]))
        })
    }

    /// Whether it is the very same moment.
    pub(crate) fn is(&self, other: &Self) -> bool {
        super::air::same(&self.water, &other.water)
            && super::air::same(&self.smoke, &other.smoke)
            && self.corner == other.corner
    }

    /// Grams of smoke in a cubic metre at a point; none outside the place, nor
    /// under water.
    pub(crate) fn smoke(&self, at: [f64; 3]) -> f32 {
        let moment = self.smoke.as_ref().filter(|_| self.holds(at));
        let both = moment.and_then(|moment| Some((&moment.reading.pockets, moment.of.as_ref()?)));
        let Some((pockets, smoke)) = both else {
            return 0.0;
        };
        if self.deep(at).is_some() {
            return 0.0;
        }
        let voxel =
            [0, 1, 2].map(|axis| ((at[axis] - self.corner[axis]) / self.area.fine()) as usize);
        smoke.air(pockets, voxel).smoke
    }

    /// Metres of water over a point that is under it.
    pub(crate) fn deep(&self, at: [f64; 3]) -> Option<f32> {
        let sample = self.sample(at);
        sample.wet.then_some(sample.depth)
    }

    /// The surface bends from one cell of the water to the next, and hardly
    /// within a part of one, in metres.
    pub(crate) fn plane_span(&self) -> f64 {
        const PART_OF_A_CELL: f64 = 0.5;
        let water = self.water.as_ref().and_then(|moment| moment.of.as_ref());
        water.map_or(0.0, |water| {
            PART_OF_A_CELL * f64::from(water.readings.cell())
        })
    }

    /// The water at a point or under it, none over dry ground.
    pub(crate) fn wave(&self, at: [f64; 3]) -> Option<DynamicsWave> {
        let moment = self.water.as_ref()?;
        let (pockets, water) = (&moment.reading.pockets, moment.of.as_ref()?);
        if !self.holds(at) {
            return None;
        }
        let point = [0, 1, 2].map(|axis| (at[axis] - self.corner[axis]) as f32);
        let Sample {
            wet,
            surface,
            pressure,
            velocity,
            ..
        } = water.readings.under(pockets, point)?;
        let (height, normal) = surface?;
        // Under a ceiling it lifts as water that deep does.
        let height = if wet { point[1] + pressure } else { height };
        Some(DynamicsWave {
            surface: self.corner[1] + f64::from(height),
            normal: normal.map(f64::from),
            velocity: velocity.map(f64::from),
            surface_speed: 0.0,
        })
    }
}

impl RuntimeVoxelPlaceBridge {
    /// A place as it stands, for what floats in it.
    pub(crate) fn at(&self, place: u64) -> Option<PlaceMoment> {
        let place = self.places.get(&place)?;
        Some(PlaceMoment {
            area: place.area,
            corner: self.corner(place).ok()?,
            water: place.water.latest.clone(),
            smoke: place.smoke.latest.clone(),
        })
    }

    /// Whether a place lives, for Dynamics water.
    pub(crate) fn lives(&self, place: u64) -> bool {
        self.places.contains_key(&place)
    }

    /// As a call finishes: what stands past the edges of flooded places is
    /// told their worker, and what of their water is not drawn yet is.
    pub(super) fn settle_water(
        &mut self,
        fields: &mut RuntimeWaterFieldBridge,
        oceans: &RuntimeOceanBridge,
    ) {
        let flooded: Vec<(u64, [f64; 3])> = (self.places.iter())
            .filter(|(_, place)| place.kept.is_some())
            .filter_map(|(handle, place)| Some((*handle, self.corner(place).ok()?)))
            .collect();
        for (handle, corner) in &flooded {
            (self.places.get_mut(handle).expect("listed above")).pay(*corner, fields);
        }
        let mut supplies = BTreeMap::new();
        for (handle, _) in &flooded {
            (self.places.get_mut(handle).expect("listed above")).ask(fields, &mut supplies);
        }
        let mut operations = Vec::new();
        for (handle, corner) in flooded {
            let place = self.places.get_mut(&handle).expect("listed above");
            place.meet(corner, fields, oceans, &mut supplies);
            let look = place.kept.as_mut().and_then(|kept| kept.look.as_mut());
            let Some(look) = look else { continue };
            let placement = WaterSurfacePlacement {
                origin: corner.map(|along| along as f32),
                layer: RenderLayer::Scene,
            };
            let water = place.water.of();
            let sequence = water.map(|water| water.sequence);
            let id = WaterBodyId::Place(handle);
            if look.drawn == sequence {
                operations.extend(look.told.place(id, placement.origin));
                operations.extend(self.projector.place(handle, placement));
                continue;
            }
            look.drawn = sequence;
            let body = water.and_then(|water| water.body.clone());
            let body = body.map(|body| WaterBodyDescriptor {
                origin: placement.origin,
                material: look.ids[0].clone(),
                water: StandingWater::Place(body),
            });
            operations.extend(look.told.tell(id, body));
            let mesh = water.and_then(|water| water.mesh.clone());
            let mesh = mesh.map(|mut mesh: StaticMeshAsset| {
                for part in &mut mesh.material_slots {
                    part.material.clone_from(&look.ids[part.slot as usize]);
                }
                mesh
            });
            operations.extend(self.projector.draw(handle, placement, mesh));
        }
        self.push_frame(operations);
    }

    fn push_frame(&mut self, operations: Vec<RenderDiff>) {
        if !operations.is_empty() {
            self.frames.push(RenderFrameDiff::from_ops(operations));
        }
    }

    /// Takes a place's water out of the picture.
    pub(super) fn stop_drawing_water(
        &mut self,
        handle: u64,
        mut look: Look,
    ) -> Result<(), CsharpEngineServicesError> {
        let removals = self.projector.remove(handle);
        self.early.extend(removals.early);
        let mut late = removals.late;
        late.extend(look.told.tell(WaterBodyId::Place(handle), None));
        self.push_frame(late);
        self.release(&look)
    }

    fn release(&mut self, look: &Look) -> Result<(), CsharpEngineServicesError> {
        let appearance = self.appearance_mut()?;
        for material in look.materials {
            appearance.release_for_engine_surface(material)?;
        }
        Ok(())
    }

    /// Hands a place's worker what `apply` makes of a request, with where the
    /// place's corner is.
    fn water(
        &mut self,
        place: NativeVoxelPlaceHandle,
        apply: impl FnOnce(&Area, [f64; 3], &mut Kept, &mut WaterChanges) -> Result<(), String>,
    ) -> Result<(), CsharpEngineServicesError> {
        let corner = self.corner(self.place(place)?)?;
        let place = self.places.get_mut(&place.value).expect("found above");
        let mut changes = WaterChanges::default();
        let area = place.area;
        apply(&area, corner, place.keep_water(), &mut changes).map_err(refused)?;
        place.puts |= !changes.puts.is_empty();
        place.water.change(|pending| pending.of.absorb(changes));
        Ok(())
    }

    fn set_water_sources(
        &mut self,
        request: &NativePlaceWaterSourcesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let sources =
            unsafe { borrowed_slice(request.sources, request.sources_len, "water sources")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed sources")? };
        self.water(request.place, |area, corner, _, changes| {
            changes.sources.extend(removed.iter().map(|id| (*id, None)));
            for source in sources {
                finite(
                    "source",
                    source.id,
                    source.center,
                    source.half_extents,
                    source.rate,
                )?;
                let [min, max] = voxels(area, corner, source.center, source.half_extents);
                let rate = source.rate.into();
                changes
                    .sources
                    .insert(source.id, Some(Source { min, max, rate }));
            }
            Ok(())
        })
    }

    fn set_water_outsides(
        &mut self,
        request: &NativePlaceWaterOutsidesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let outsides =
            unsafe { borrowed_slice(request.outsides, request.outsides_len, "water outsides")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed outsides")? };
        // The change this makes, with which the worker is done with the old.
        let last = self.place(request.place)?.water.revision + 1;
        self.water(request.place, |_, corner, kept, changes| {
            for outside in outsides {
                finite(
                    "outside",
                    outside.id,
                    outside.center,
                    outside.half_extents,
                    outside.level,
                )?;
            }
            for id in removed {
                let was = kept.meets.remove(id);
                kept.parted.extend(was.map(|was| (last, was)));
                changes.outsides.insert(*id, None);
            }
            for outside in outsides {
                let centre = metres(outside.center);
                let field = outside.field.field.value;
                let was = match kept.meets.remove(&outside.id) {
                    Some(was) if was.field == field => was,
                    was => {
                        kept.parted.extend(was.map(|was| (last, was)));
                        kept.accounts += u64::from(field != 0);
                        Meets::new(if field != 0 { kept.accounts } else { 0 })
                    }
                };
                let meets = Meets {
                    centre: [0, 1, 2].map(|axis| centre[axis] - corner[axis]),
                    half: metres(outside.half_extents),
                    field,
                    ocean: outside.ocean.ocean.value,
                    told: None,
                    ..was
                };
                if meets.field != 0 || meets.ocean != 0 {
                    // Its height is read as the call finishes.
                    changes.outsides.insert(outside.id, None);
                    kept.meets.insert(outside.id, meets);
                } else {
                    let still = meets.outside(f64::from(outside.level) - corner[1], None);
                    let goes_on = outside.goes_on;
                    (changes.outsides).insert(outside.id, Some(Outside { goes_on, ..still }));
                }
            }
            Ok(())
        })
    }

    fn fill_water(
        &mut self,
        request: &NativePlaceWaterFillRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let boxes = unsafe { borrowed_slice(request.boxes, request.boxes_len, "water boxes")? };
        self.water(request.place, |area, corner, _, changes| {
            let mut tanks = Vec::with_capacity(boxes.len());
            for (index, tank) in boxes.iter().enumerate() {
                let (center, half) = (tank.center, tank.half_extents);
                finite("box", index as u64, center, half, 0.0)?;
                let [min, mut max] = voxels(area, corner, center, half);
                let level = f64::from(center.y) + f64::from(half.y) - corner[1];
                // The voxel its surface is in is filled so far.
                let top = (level / area.fine()).ceil().max(0.0) as usize;
                max[1] = max[1].max(top).min(area.size[1] * area.subdivide);
                let level = level as f32;
                tanks.push(Tank { min, max, level });
            }
            changes.puts.push(Put::Fill(tanks));
            Ok(())
        })
    }

    fn pour_water(
        &mut self,
        request: &NativePlaceWaterPourRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let pours = unsafe { borrowed_slice(request.pours, request.pours_len, "water pours")? };
        self.water(request.place, |area, corner, _, changes| {
            for (index, pour) in pours.iter().enumerate() {
                finite(
                    "pour",
                    index as u64,
                    pour.center,
                    pour.half_extents,
                    pour.volume,
                )?;
                let [min, max] = voxels(area, corner, pour.center, pour.half_extents);
                let volume = pour.volume.into();
                changes.puts.push(Put::Pour { min, max, volume });
            }
            Ok(())
        })
    }

    fn set_water_matters(
        &mut self,
        request: &NativePlaceWaterMattersRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let matters =
            unsafe { borrowed_slice(request.matters, request.matters_len, "water matters")? };
        let removed =
            unsafe { borrowed_slice(request.removed, request.removed_len, "removed matters")? };
        self.place(request.place)?;
        let place = self.places.get_mut(&request.place.value);
        let place = place.expect("found above");
        let mut stands: BTreeMap<u16, Option<f32>> =
            removed.iter().map(|slot| (*slot as u16, None)).collect();
        let set = matters.iter();
        stands.extend(set.map(|matter| (matter.material_slot as u16, Some(matter.pressure))));
        for (slot, stands) in &stands {
            match stands {
                Some(stands) => place.stands.insert(*slot, *stands),
                None => place.stands.remove(slot),
            };
        }
        // It is told with the first water that there is.
        if place.kept.is_some() {
            place
                .water
                .change(|changes| changes.of.stands.extend(stands));
        }
        Ok(())
    }

    fn read_water_breaks(
        &mut self,
        handle: NativeVoxelPlaceHandle,
    ) -> Result<NativeBlastBreaksResult, CsharpEngineServicesError> {
        let corner = self.corner(self.place(handle)?)?;
        let place = self.places.get_mut(&handle.value).expect("found above");
        let fine = place.area.fine();
        let breaks = std::mem::take(&mut place.breaks);
        let breaks: Vec<_> = breaks
            .iter()
            .map(|broke| broke.told(corner, fine))
            .collect();
        let result = NativeBlastBreaksResult {
            breaks: breaks.as_ptr(),
            breaks_len: breaks.len(),
        };
        self.borrowed.hold(breaks);
        Ok(result)
    }

    fn present_water(
        &mut self,
        request: &NativePlaceWaterPresentRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clear =
            unsafe { borrowed_slice(request.clear_slots, request.clear_slots_len, "clear slots")? };
        let handle = request.place.value;
        self.place(request.place)?;
        let mut look = None;
        if request.material.material.value != 0 {
            let materials = [
                request.material,
                request.side_material,
                request.falls_material,
            ]
            .map(|named| match named.material.value {
                0 => request.material.material.value,
                own => own,
            });
            let appearance = self.appearance_mut()?;
            let mut ids: [String; 3] = Default::default();
            for (at, material) in materials.into_iter().enumerate() {
                match appearance.hold_for_engine_surface(material) {
                    Ok(id) => ids[at] = id,
                    Err(error) => {
                        for held in &materials[..at] {
                            appearance.release_for_engine_surface(*held)?;
                        }
                        return Err(error);
                    }
                }
            }
            look = Some(Look {
                materials,
                ids,
                drawn: None,
                told: Told::default(),
            });
        }
        let clear = look
            .is_some()
            .then(|| clear.iter().map(|slot| *slot as u16).collect());
        let mut was = None;
        self.water(request.place, |_, _, kept, changes| {
            changes.drawn = Some(clear);
            was = std::mem::replace(&mut kept.look, look);
            if let (Some(was), Some(look)) = (&was, &mut kept.look) {
                look.told = was.told.clone();
            }
            Ok(())
        })?;
        let Some(was) = was else { return Ok(()) };
        if request.material.material.value == 0 {
            self.stop_drawing_water(handle, was)
        } else {
            self.release(&was)
        }
    }

    fn sample_water(
        &mut self,
        request: &NativePlaceWaterSampleRequest,
    ) -> Result<NativePlaceWaterSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "water sample points")? };
        let place = self
            .at(request.place.value)
            .ok_or_else(|| refused("the voxel place does not live"))?;
        let samples: Vec<_> = (points.iter())
            .map(|point| place.sample(metres(*point)))
            .collect();
        let result = NativePlaceWaterSamplesResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    fn read_water_room(
        &self,
        request: &NativePlaceWaterRoomRequest,
    ) -> Result<NativePlaceWaterRoom, CsharpEngineServicesError> {
        let place = self.place(request.place)?;
        let corner = self.corner(place)?;
        let Some((pockets, water)) = place.water.both() else {
            return Ok(NativePlaceWaterRoom::default());
        };
        let from = |at: NativeVec3| {
            let at = metres(at);
            [0, 1, 2].map(|axis| (at[axis] - corner[axis]) as f32)
        };
        let room = (water.readings).room(pockets, from(request.min), from(request.max));
        Ok(NativePlaceWaterRoom {
            volume: room.volume as f32,
            stands: room.level.is_some(),
            surface: room
                .level
                .map_or(0.0, |level| (corner[1] + f64::from(level)) as f32),
        })
    }

    fn read_water_streams(
        &mut self,
        place: NativeVoxelPlaceHandle,
    ) -> Result<NativePlaceWaterStreamsResult, CsharpEngineServicesError> {
        let place = self.place(place)?;
        let corner = self.corner(place)?;
        let to = |at: [f32; 3]| {
            let [x, y, z] = [0, 1, 2].map(|axis| (corner[axis] + f64::from(at[axis])) as f32);
            NativeVec3 { x, y, z }
        };
        let streams: Vec<_> = (place.water.of().iter())
            .flat_map(|water| &water.readings.streams)
            .map(|stream| NativePlaceWaterStream {
                from: to(stream.from),
                to: to(stream.to),
                flow: stream.flow,
                speed: stream.speed,
                strikes: stream.strikes,
            })
            .collect();
        let result = NativePlaceWaterStreamsResult {
            streams: streams.as_ptr(),
            streams_len: streams.len(),
        };
        self.borrowed.hold(streams);
        Ok(result)
    }

    fn save_water(
        &mut self,
        handle: NativeVoxelPlaceHandle,
    ) -> Result<NativePlaceWaterSavedResult, CsharpEngineServicesError> {
        self.place(handle)?;
        self.look_over(handle.value, &self.still());
        let place = self.places.get_mut(&handle.value).expect("found above");
        let mut saved = Vec::new();
        if place.kept.is_some() {
            // What was poured in by this call is only the worker's to count.
            // The place is as it was saved from here on, and what crossed by
            // then is what its fields are owed, should it go now.
            let breaks = &mut place.breaks;
            let each = |water: &WaterSnapshot| breaks.extend_from_slice(&water.breaks);
            if !place.water.catch_up(SAVE_WAIT, each) {
                return Err(refused(
                    "the voxel place's worker did not finish its changes",
                ));
            }
            if let Some((pockets, water)) = place.water.both() {
                saved.extend((water.readings.save(pockets).iter()).map(|saved| {
                    let Saved {
                        cell,
                        voxel,
                        volume,
                    } = *saved;
                    NativePlaceWaterSaved {
                        cell,
                        voxel,
                        volume,
                    }
                }));
            }
        }
        let result = NativePlaceWaterSavedResult {
            saved: saved.as_ptr(),
            saved_len: saved.len(),
        };
        self.borrowed.hold(saved);
        Ok(result)
    }

    fn restore_water(
        &mut self,
        request: &NativePlaceWaterRestoreRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let saved = unsafe { borrowed_slice(request.saved, request.saved_len, "saved water")? };
        self.water(request.place, |_, _, _, changes| {
            let saved = saved.iter().map(|saved| Saved {
                cell: saved.cell,
                voxel: saved.voxel,
                volume: saved.volume,
            });
            changes.puts.push(Put::Saved(saved.collect()));
            Ok(())
        })
    }
}

impl PlaceMoment {
    fn sample(&self, at: [f64; 3]) -> NativePlaceWaterSample {
        let mut sample = NativePlaceWaterSample {
            inside: self.holds(at),
            ..NativePlaceWaterSample::default()
        };
        let Some(moment) = self.water.as_ref().filter(|_| sample.inside) else {
            return sample;
        };
        let pockets = &moment.reading.pockets;
        let point = [0, 1, 2].map(|axis| at[axis] - self.corner[axis]);
        let voxel = point.map(|along| (along / self.area.fine()) as usize);
        sample.solid = pockets.part_at(voxel).is_some();
        let point = point.map(|along| along as f32);
        let Some(water) =
            (moment.of.as_ref()).and_then(|water| water.readings.sample(pockets, point))
        else {
            return sample;
        };
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let (height, normal) = water.surface.unwrap_or_default();
        let stands = water.surface.is_some();
        NativePlaceWaterSample {
            wet: water.wet,
            stands,
            surface: if stands {
                (self.corner[1] + f64::from(height)) as f32
            } else {
                0.0
            },
            normal: vec3(normal),
            depth: if water.wet { height - point[1] } else { 0.0 },
            pressure: water.pressure,
            falling: water.falling,
            velocity: vec3(water.velocity),
            ..sample
        }
    }
}

/// Numbers that are none would spread to all the water they meet.
fn finite(
    what: &str,
    id: u64,
    center: NativeVec3,
    half: NativeVec3,
    given: f32,
) -> Result<(), String> {
    let all = [center.x, center.y, center.z, half.x, half.y, half.z, given];
    if all.iter().all(|value| value.is_finite()) {
        Ok(())
    } else {
        Err(format!("place water {what} {id} is not finite"))
    }
}

pub(crate) fn water_api(bridge: &mut RuntimeVoxelPlaceBridge) -> NativePlaceWaterApi {
    NativePlaceWaterApi {
        context: (bridge as *mut RuntimeVoxelPlaceBridge).cast(),
        set_sources,
        set_outsides,
        fill,
        pour,
        set_matters,
        read_breaks,
        present,
        sample,
        read_room,
        read_streams,
        save,
        restore,
        read,
    }
}

unsafe extern "C" fn set_sources(
    context: *mut c_void,
    request: *const NativePlaceWaterSourcesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_water_sources(&*request),
    )
}

unsafe extern "C" fn set_outsides(
    context: *mut c_void,
    request: *const NativePlaceWaterOutsidesRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_water_outsides(&*request),
    )
}

unsafe extern "C" fn fill(
    context: *mut c_void,
    request: *const NativePlaceWaterFillRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.fill_water(&*request),
    )
}

unsafe extern "C" fn pour(
    context: *mut c_void,
    request: *const NativePlaceWaterPourRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.pour_water(&*request),
    )
}

unsafe extern "C" fn set_matters(
    context: *mut c_void,
    request: *const NativePlaceWaterMattersRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.set_water_matters(&*request),
    )
}

unsafe extern "C" fn read_breaks(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativeBlastBreaksResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_water_breaks(place),
    )
}

unsafe extern "C" fn present(
    context: *mut c_void,
    request: *const NativePlaceWaterPresentRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.present_water(&*request),
    )
}

unsafe extern "C" fn sample(
    context: *mut c_void,
    request: *const NativePlaceWaterSampleRequest,
    result: *mut NativePlaceWaterSamplesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.sample_water(&*request),
    )
}

unsafe extern "C" fn read_room(
    context: *mut c_void,
    request: *const NativePlaceWaterRoomRequest,
    result: *mut NativePlaceWaterRoom,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_water_room(&*request),
    )
}

unsafe extern "C" fn read_streams(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativePlaceWaterStreamsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.read_water_streams(place),
    )
}

unsafe extern "C" fn save(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativePlaceWaterSavedResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.save_water(place),
    )
}

unsafe extern "C" fn restore(
    context: *mut c_void,
    request: *const NativePlaceWaterRestoreRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.restore_water(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    place: NativeVoxelPlaceHandle,
    result: *mut NativePlaceWaterReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelPlaceBridge| bridge.place(place).map(Place::water_readout),
    )
}
