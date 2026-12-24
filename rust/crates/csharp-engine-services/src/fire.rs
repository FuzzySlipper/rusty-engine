//! Fire (`engine.Fire`, #12372): each fire's cells live on a worker of their
//! own, which runs [`flow_fire`] in admitted time. As a call finishes, the
//! bridge hands over what the product changed, the chunks of the session that
//! the fire asked for or that changed since, and the air of the places it burns
//! in; the heat and smoke it gave go to those places. Calls read what the
//! worker last published.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    sync::{Arc, Weak},
};

use core_space::{ChunkCoord, VoxelCoord};
use csharp_engine_abi::*;
use engine_spatial::VoxelCollisionScene;
use flow_fire::{Cell, Torch, What, SIDE};
use svc_volume::VoxelChunk;

use crate::{
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::SpatialCollisionSource,
    voxel_place::{Gift, PlaceAir, RuntimeVoxelPlaceBridge},
    CsharpEngineServicesError,
};

mod ground;
mod worker;
use ground::Tile;
use worker::{Changes, Event, Put, Snapshot, Weather, Worker, COLUMNS};

/// Worker seconds a fire may owe before admitted time is dropped.
const MAX_BACKLOG_SECONDS: f64 = 1.0;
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
/// 0, 0, 0 is, and a cell's side in metres.
#[derive(Debug, Clone, Copy)]
struct Frame {
    corner: [f64; 3],
    edge: f64,
}

impl Frame {
    fn cells(&self, point: NativeVec3) -> [f64; 3] {
        let point = [point.x, point.y, point.z].map(f64::from);
        [0, 1, 2].map(|axis| (point[axis] - self.corner[axis]) / self.edge)
    }

    fn point(&self, at: [f32; 3]) -> NativeVec3 {
        let [x, y, z] =
            [0, 1, 2].map(|axis| (self.corner[axis] + f64::from(at[axis]) * self.edge) as f32);
        NativeVec3 { x, y, z }
    }

    fn cell(&self, point: NativeVec3) -> Cell {
        self.cells(point).map(|along| along.floor() as i32)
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

struct Burns {
    session: NativeSpatialSessionHandle,
    worker: Worker,
    latest: Arc<Snapshot>,
    /// What happened since the last call.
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
    /// Simulated seconds it was ever given to run.
    admitted: f64,
}

impl Burns {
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

    /// Takes in what the worker did, and says what it gave places.
    fn take(&mut self) -> BTreeMap<u64, Vec<Gift>> {
        self.events.clear();
        let mut given: BTreeMap<u64, Vec<Gift>> = BTreeMap::new();
        for (snapshot, done) in self.worker.lane.read() {
            self.latest = snapshot;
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

    /// The tiles of open ground it waits for.
    fn wanted(&self) -> BTreeSet<[i32; 2]> {
        if !self.open {
            return BTreeSet::new();
        }
        let columns = self.latest.wants.iter().map(|[x, _, z]| [*x, *z]);
        columns.filter(|tile| !self.tiles.contains(tile)).collect()
    }

    /// Hands over the chunks it asked for, and those that were edited since.
    fn hand_over_ground(&mut self, scene: &VoxelCollisionScene, publication: u64) {
        let (world, own) = (scene.voxel_world(), SIDE as i64);
        let side = i64::from(scene.chunk_size());
        let answers: BTreeSet<Cell> = (self.latest.wants.iter())
            .filter(|[x, _, z]| !self.open || self.tiles.contains(&[*x, *z]))
            .filter(|chunk| !self.given.contains(*chunk))
            .copied()
            .collect();
        let edited = self.publication.replace(publication) != Some(publication);
        if answers.is_empty() && !edited {
            return;
        }
        self.given.extend(&answers);
        // Session chunks under those it was given before, and under the new.
        self.seen.retain(|at, _| {
            let lowest = world.grid().chunk_origin_voxel(*at).to_array();
            ground::meets(lowest, side, &self.given)
        });
        let mut looks: BTreeSet<ChunkCoord> = self.seen.keys().copied().collect();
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

    /// Hands over the air of its places, where that is another than before.
    fn hand_over_air(&mut self, places: &RuntimeVoxelPlaceBridge) {
        if self.latest.rests && self.latest.revision == self.revision {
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

    /// Hands over the time a call admitted.
    fn admit(&mut self, seconds: f64) {
        let waits = self.latest.revision != self.revision;
        let burns = seconds > 0.0 && (waits || !self.latest.rests || self.latest.weathers);
        if burns {
            let load = runtime_replay::value("fire load", self.latest.load);
            let mut pending = self.worker.lane.queue();
            pending.admit(seconds, load, MAX_BACKLOG_SECONDS);
            self.admitted += seconds;
        }
        if waits || burns {
            self.worker.wake();
        }
    }

    /// Watts of light on a square metre at a point, in cells: a cluster far off
    /// is one light.
    fn glare(&self, at: [f64; 3], edge: f64) -> f32 {
        let snapshot = &self.latest;
        let from = |from: [f32; 3], watts: f32| {
            let square: f64 = (0..3)
                .map(|axis| (f64::from(from[axis]) - at[axis]).powi(2))
                .sum();
            let square = (square.max(1.0) * edge * edge) as f32;
            SHINES * watts / (4.0 * std::f32::consts::PI * square)
        };
        let clusters = snapshot.clusters.iter();
        clusters
            .map(|cluster| {
                let near = (0..3).all(|axis| {
                    (f64::from(cluster.at[axis]) - at[axis]).abs() < f64::from(FAR) * SIDE as f64
                });
                if near {
                    let spots = snapshot.spots[cluster.spots.clone()].iter();
                    spots.map(|spot| from(spot.at, spot.watts)).sum()
                } else {
                    from(cluster.at, cluster.watts)
                }
            })
            .sum()
    }

    fn readout(&self) -> NativeFireReadout {
        let latest = &self.latest;
        let dropped = {
            let pending = self.worker.lane.queue();
            pending.dropped
        };
        let account = &latest.account;
        NativeFireReadout {
            at_rest: latest.rests && latest.revision == self.revision,
            burning: latest.spots.len() as u32,
            watts: latest.clusters.iter().map(|of| f64::from(of.watts)).sum(),
            caught: latest.caught,
            burnt: latest.burnt,
            released: account.released,
            to_air: account.to_air,
            to_solids: account.to_solids,
            to_skins: account.to_skins,
            away: account.away,
            smoke: account.smoke,
            chunks: latest.chunks,
            awake: latest.awake(),
            time: latest.ran,
            pending_seconds: (self.admitted - latest.ran - dropped).max(0.0),
            dropped_seconds: dropped,
            step_microseconds: runtime_replay::value("fire step", latest.step.as_micros() as u64),
            load: runtime_replay::value("fire load shown", latest.load),
        }
    }
}

pub(crate) struct RuntimeFireBridge {
    spatial: SpatialCollisionSource,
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
            fires: BTreeMap::new(),
            next: 1,
            admitted: 0.0,
            gifts: BTreeMap::new(),
            borrowed: BorrowedResult::default(),
        }
    }

    /// A call begins: it admits `update`'s steps (none without an update), and
    /// reads what the workers have published since the last.
    pub(crate) fn begin_call(&mut self, update: Option<NativeProductUpdateFacts>) {
        self.admitted = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        for fire in self.fires.values_mut() {
            for (place, gifts) in fire.take() {
                self.gifts.entry(place).or_default().extend(gifts);
            }
        }
    }

    /// As a call finishes: hands over the ground and air the fires need and the
    /// time it admitted, and gives places what burning gave them.
    pub(crate) fn settle(&mut self, places: &mut RuntimeVoxelPlaceBridge) {
        let seconds = std::mem::take(&mut self.admitted);
        for (place, gifts) in std::mem::take(&mut self.gifts) {
            places.give(place, &gifts);
        }
        for fire in self.fires.values_mut() {
            // A session that went leaves its fire the ground it knew.
            let session = fire.session;
            if let (Ok(scene), Ok(publication)) = (
                self.spatial.scene(session),
                self.spatial.cursor_identity(session),
            ) {
                fire.hand_over_ground(&scene, publication);
            }
            fire.hand_over_air(places);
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
            let gusts: Vec<(Cell, f32)> = (fire.latest.spots.iter())
                .filter_map(|spot| {
                    let cell = [spot.at[0], spot.at[1] - 1.0e-3, spot.at[2]];
                    let cell = cell.map(|along| along.floor() as i32);
                    let by = |to: &[i64; 3]| {
                        speed([0, 1, 2].map(|axis| i64::from(cell[axis]) + to[axis]))
                    };
                    let fastest = beside.iter().filter_map(by).fold(0.0, f32::max);
                    (fastest > 0.0).then_some((cell, fastest))
                })
                .collect();
            if !gusts.is_empty() {
                fire.change(|changes| changes.gusts.extend(gusts));
            }
        }
    }

    fn fire(&self, handle: NativeFireHandle) -> Result<&Burns, CsharpEngineServicesError> {
        self.fires
            .get(&handle.value)
            .ok_or_else(|| refused("the fire does not live"))
    }

    fn frame(&self, fire: &Burns) -> Result<Frame, CsharpEngineServicesError> {
        let scene = self.spatial.scene(fire.session)?;
        let corner = (scene.voxel_world().grid()).voxel_min_world(VoxelCoord::new(0, 0, 0));
        Ok(Frame {
            corner: [corner.x, corner.y, corner.z],
            edge: scene.voxel_size(),
        })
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
        let value = self.next;
        self.next += 1;
        let fire = Burns {
            session: request.session,
            worker: Worker::spawn(scene.voxel_size(), chunk, request.seed)?,
            latest: Arc::default(),
            events: Vec::new(),
            revision: 0,
            open: request.open_ground,
            tiles: BTreeSet::new(),
            given: BTreeSet::new(),
            seen: BTreeMap::new(),
            publication: None,
            places: Vec::new(),
            airs: Vec::new(),
            admitted: 0.0,
        };
        self.fires.insert(value, fire);
        Ok(NativeFireHandle { value })
    }

    fn destroy(&mut self, handle: NativeFireHandle) -> Result<(), CsharpEngineServicesError> {
        self.fires.remove(&handle.value);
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
        self.change(request.fire, |_, changes| {
            let removed = removed.iter().map(|slot| (*slot as u16, None));
            let set = (matters.iter()).map(|matter| (matter.material_slot as u16, Some(*matter)));
            changes.matters.extend(removed.chain(set));
        })?;
        Ok(())
    }

    fn set_weather(
        &mut self,
        request: &NativeFireWeatherRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let NativeVec3 { x, y, z } = request.wind;
        self.change(request.fire, |_, changes| {
            changes.weather = Some(Weather {
                wind: [x, y, z],
                rain: request.rain / 3600.0,
            });
        })?;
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
        let wanted = self.fire(fire)?.wanted().into_iter();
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
        let events = self.fire(fire)?.events.iter();
        let changes: Vec<_> = events
            .map(|event| {
                let [x, y, z] = event.cell.map(i64::from);
                NativeFireChange {
                    address: NativeVoxelAddress { x, y, z },
                    event: match event.what {
                        What::Caught => NativeFireEvent::Caught,
                        What::Out => NativeFireEvent::Out,
                        What::Charred => NativeFireEvent::Charred,
                        What::Burnt => NativeFireEvent::Burnt,
                        What::Bared => NativeFireEvent::Bared,
                    },
                    material_slot: event.slot.unwrap_or_default().into(),
                    solid: event.solid,
                    ground: event.ground,
                }
            })
            .collect();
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
        let fire = self.fire(fire)?;
        let frame = self.frame(fire)?;
        let spots: Vec<_> = (fire.latest.spots.iter())
            .map(|spot| NativeFireSpot {
                position: frame.point(spot.at),
                watts: spot.watts,
                warmth: spot.warmth,
                material_slot: spot.slot.into(),
            })
            .collect();
        let result = NativeFireSpotsResult {
            spots: spots.as_ptr(),
            spots_len: spots.len(),
        };
        self.borrowed.hold(spots);
        Ok(result)
    }

    fn sample(
        &mut self,
        request: &NativeFireSampleRequest,
    ) -> Result<NativeFireSamplesResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "fire sample points")? };
        let fire = self.fire(request.fire)?;
        let frame = self.frame(fire)?;
        let samples: Vec<_> = (points.iter())
            .map(|point| {
                let (warmth, burning, flame) = fire.latest.at(frame.cell(*point));
                NativeFireSample {
                    burning,
                    warmth,
                    flames: flame / (frame.edge * frame.edge) as f32,
                    glare: fire.glare(frame.cells(*point), frame.edge),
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

pub(crate) fn api(bridge: &mut RuntimeFireBridge) -> NativeFireApi {
    NativeFireApi {
        context: (bridge as *mut RuntimeFireBridge).cast(),
        create,
        destroy,
        set_matters,
        set_weather,
        set_torches,
        set_places,
        flare,
        wet,
        cover,
        read_wanted,
        set_ground,
        read_changes,
        read_burning,
        sample,
        read,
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
    flare(NativeFireFlaresRequest);
    wet(NativeFireSplashesRequest);
    cover(NativeFireCoversRequest);
    set_ground(NativeFireGroundRequest);
    sample(NativeFireSampleRequest) -> NativeFireSamplesResult;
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

unsafe extern "C" fn read(
    context: *mut c_void,
    fire: NativeFireHandle,
    readout: *mut NativeFireReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, readout, error, |bridge: &mut RuntimeFireBridge| {
        bridge.fire(fire).map(Burns::readout)
    })
}

#[cfg(test)]
#[path = "fire_tests.rs"]
mod tests;
