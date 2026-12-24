//! The places' worker: one thread that owns every place's voxels, the pockets
//! read from them, and what flows through those.
//!
//! Each place has its queue of changes and admitted time
//! ([`crate::admitted_work`]). The worker takes a place's whole queue and runs
//! it in order: voxels and solids that changed are read, what flows there is
//! carried over to the new pockets, and then the time runs.
//!
//! What flows is a field of [`Held`] beside `space`, its changes one of
//! [`Changes`], and what calls read of it one of [`Snapshot`]: `smoke` of
//! each ([`super::smoke`]), and `water` ([`super::water`]).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};

use flow_water::Gratings;
use svc_volume::VoxelChunk;
use voxel_pockets::Pockets;

use super::{
    bodies::Block,
    ground::Surfaces,
    refused,
    smoke::{SmokeChanges, SmokeHeld, SmokeSnapshot},
    space::{Area, Read, Solid, Space},
    stands::Stands,
    water::{WaterChanges, WaterHeld, WaterSnapshot},
};
use crate::{
    admitted_work::{self, Absorb, Bell, FRAME},
    CsharpEngineServicesError,
};

/// What it is like outside a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Weather {
    pub(super) outside: flow_smoke::Weather,
    /// Metres a second.
    pub(super) rain: f64,
}

/// Changes made between two admitted intervals, in effect from the next.
#[derive(Debug, Default)]
pub(super) struct Changes {
    /// The session's chunks by their lowest voxel, and how it draws them where
    /// that is another now.
    pub(super) chunks: BTreeMap<[i64; 3], Arc<VoxelChunk>>,
    pub(super) surfaces: Option<Surfaces>,
    /// Solids by the product's id; none for one taken away.
    pub(super) solids: BTreeMap<u64, Option<Solid>>,
    /// Voxel bodies that stand still, by id; none for one that no longer does.
    pub(super) bodies: BTreeMap<u64, Option<Block>>,
    pub(super) weather: Option<Weather>,
    pub(super) smoke: SmokeChanges,
    pub(super) water: WaterChanges,
    /// The number of the latest change among them.
    pub(super) revision: Option<u64>,
}

/// What a place's worker is to do, and what each batch of it left.
type Lane = admitted_work::Lane<Changes, Arc<Snapshot>>;
type Segment = admitted_work::Segment<Changes>;

impl Absorb for Changes {
    fn absorb(&mut self, later: Self) {
        self.chunks.extend(later.chunks);
        self.surfaces = later.surfaces.or(self.surfaces.take());
        self.solids.extend(later.solids);
        self.bodies.extend(later.bodies);
        self.weather = later.weather.or(self.weather);
        self.smoke.absorb(later.smoke);
        self.water.absorb(later.water);
        self.revision = later.revision.or(self.revision);
    }

    fn is_empty(&self) -> bool {
        self.revision.is_none()
    }
}

/// A place as its worker last left it, never changed after.
#[derive(Debug, Clone, Default)]
pub(super) struct Snapshot {
    /// None until the place has been read.
    pub(super) pockets: Option<Arc<Pockets>>,
    /// The material slots of its solid voxels, that of kind 1 first, and those
    /// that let things through.
    pub(super) materials: Arc<[u16]>,
    pub(super) gratings: Arc<Gratings>,
    pub(super) stands: Arc<Stands>,
    pub(super) counts: Counts,
    /// None until there was any in it.
    pub(super) smoke: Option<Arc<SmokeSnapshot>>,
    pub(super) water: Option<Arc<WaterSnapshot>>,
    /// The latest change it has, and the simulated seconds run.
    pub(super) revision: u64,
    pub(super) ran: f64,
    /// How often its voxels were read, the first time counted.
    pub(super) reads: u64,
    /// The cells the last reading took, and its time.
    pub(super) cells_read: u32,
    pub(super) read_microseconds: u64,
}

/// What a reading comes to.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Counts {
    pub(super) pockets: u32,
    pub(super) openings: u32,
    pub(super) bytes: u64,
}

impl Counts {
    fn of(pockets: &Pockets) -> Self {
        let cells = 0..pockets.cell_count() as u32;
        Self {
            pockets: cells.map(|cell| pockets.pockets(cell).len() as u32).sum(),
            openings: pockets.openings().count() as u32,
            bytes: pockets.bytes() as u64,
        }
    }
}

/// What the bridge and the worker share for one place.
#[derive(Debug)]
pub(super) struct Shared {
    area: Area,
    open: BTreeSet<u16>,
    pub(super) lane: Lane,
}

impl Shared {
    fn new(area: Area, open: BTreeSet<u16>, bell: Arc<Bell>) -> Self {
        Self {
            area,
            open,
            lane: Lane::new(bell, FRAME),
        }
    }
}

/// A place as its worker holds it.
struct Held {
    space: Space,
    weather: Option<Weather>,
    smoke: Option<SmokeHeld>,
    water: Option<WaterHeld>,
    snapshot: Snapshot,
}

impl Held {
    fn new(shared: &Shared) -> Self {
        Self {
            space: Space::new(shared.area, shared.open.clone()),
            weather: None,
            smoke: None,
            water: None,
            snapshot: Snapshot::default(),
        }
    }

    /// Runs what waited.
    fn run(&mut self, segments: VecDeque<Segment>) {
        let mut changed = false;
        let (mut smoked, mut flowed) = (false, false);
        for segment in segments {
            if !segment.changes.is_empty() {
                self.change(segment.changes);
                changed = true;
            }
            self.snapshot.ran += segment.seconds;
            if let (Some(smoke), Some(pockets)) = (&mut self.smoke, &self.snapshot.pockets) {
                smoked |= smoke.run(pockets, segment.seconds);
            }
            if let Some(water) = &mut self.water {
                flowed |= water.run(segment.seconds);
            }
        }
        let Some(pockets) = &self.snapshot.pockets else {
            return;
        };
        if let (Some(smoke), true) = (&mut self.smoke, changed || smoked) {
            self.snapshot.smoke = Some(Arc::new(smoke.snapshot(pockets)));
        }
        if let (Some(water), true) = (&mut self.water, changed || flowed) {
            self.snapshot.water = Some(Arc::new(water.snapshot(pockets)));
        }
    }

    fn change(&mut self, changes: Changes) {
        self.snapshot.revision = changes.revision.unwrap_or(self.snapshot.revision);
        if let Some(surfaces) = changes.surfaces {
            self.space.draw_by(surfaces);
        }
        self.read(changes.chunks, changes.solids, changes.bodies);
        let Some(pockets) = &self.snapshot.pockets else {
            return;
        };
        self.weather = changes.weather.or(self.weather);
        // What is new there is told of it too.
        let mut told = changes.weather;
        if !changes.smoke.is_empty() && self.smoke.is_none() {
            self.smoke = Some(SmokeHeld::new(self.space.area().fine()));
            told = self.weather;
        }
        if let Some(smoke) = &mut self.smoke {
            if let Some(weather) = told {
                smoke.set_weather(pockets, weather.outside);
            }
            smoke.change(pockets, self.space.materials(), changes.smoke);
        }
        let mut told = changes.weather;
        let rains = told.is_some_and(|weather| weather.rain > 0.0);
        if (rains || !changes.water.is_empty()) && self.water.is_none() {
            self.water = Some(WaterHeld::new(pockets, self.space.area().fine()));
            told = self.weather;
        }
        if let Some(water) = &mut self.water {
            if let Some(weather) = told {
                water.set_rain(pockets, weather.rain);
            }
            water.change(pockets, self.space.materials(), changes.water);
        }
    }

    /// Reads the cells that are not as they were, and carries what flows over
    /// to them.
    fn read(
        &mut self,
        chunks: BTreeMap<[i64; 3], Arc<VoxelChunk>>,
        solids: BTreeMap<u64, Option<Solid>>,
        bodies: BTreeMap<u64, Option<Block>>,
    ) {
        let started = Instant::now();
        let (pockets, read) = self.space.change(chunks, solids, bodies);
        self.snapshot.gratings = self.space.gratings().clone();
        self.snapshot.stands = self.space.stands().clone();
        if self.snapshot.materials.len() != self.space.materials().len() {
            self.snapshot.materials = self.space.materials().into();
        }
        let cells = match &read {
            Read::Same => return,
            Read::First => pockets.cell_count(),
            Read::Changed(change) => change.cells.len(),
        };
        let was = self.snapshot.pockets.replace(pockets.clone());
        if let (Some(was), Read::Changed(change)) = (was, &read) {
            if let Some(smoke) = &mut self.smoke {
                smoke.edit(&was, &pockets, change);
            }
            if let Some(water) = &mut self.water {
                water.edit(&was, &pockets, change);
            }
        }
        let snapshot = &mut self.snapshot;
        snapshot.counts = Counts::of(&pockets);
        snapshot.reads += 1;
        snapshot.cells_read = cells as u32;
        snapshot.read_microseconds = started.elapsed().as_micros() as u64;
    }
}

#[derive(Default)]
struct Registry {
    places: Mutex<BTreeMap<u64, Arc<Shared>>>,
    bell: Arc<Bell>,
}

/// The worker thread. Dropping it stops the thread without waiting: a reading
/// it is making finishes and is thrown away.
pub(super) struct Worker {
    registry: Arc<Registry>,
}

impl Worker {
    pub(super) fn spawn() -> Result<Self, CsharpEngineServicesError> {
        let registry = Arc::new(Registry::default());
        let shared = registry.clone();
        std::thread::Builder::new()
            .name("rusty-voxel-place".to_owned())
            .spawn(move || {
                crate::worker_priority::below_normal();
                run(&shared);
            })
            .map_err(|error| refused(format!("the voxel place worker did not start: {error}")))?;
        Ok(Self { registry })
    }

    pub(super) fn register(&self, place: u64, area: Area, open: BTreeSet<u16>) -> Arc<Shared> {
        let shared = Arc::new(Shared::new(area, open, self.registry.bell.clone()));
        let mut places = self.registry.places.lock().expect("voxel places");
        places.insert(place, shared.clone());
        shared
    }

    pub(super) fn retire(&self, place: u64) {
        let mut places = self.registry.places.lock().expect("voxel places");
        places.remove(&place);
        drop(places);
        self.wake();
    }

    pub(super) fn wake(&self) {
        self.registry.bell.ring();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.registry.bell.stop();
    }
}

fn run(registry: &Registry) {
    let mut held: BTreeMap<u64, Held> = BTreeMap::new();
    while registry.bell.wait() {
        let places = registry.places.lock().expect("voxel places").clone();
        held.retain(|place, _| places.contains_key(place));
        for (place, shared) in places {
            if registry.bell.stopped() {
                return;
            }
            let Some(segments) = shared.lane.take() else {
                continue;
            };
            let held = held.entry(place).or_insert_with(|| Held::new(&shared));
            held.run(segments);
            shared.lane.publish(Arc::new(held.snapshot.clone()));
        }
    }
}
