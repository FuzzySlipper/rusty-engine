//! The places' workers: a thread that reads every place's voxels, one that
//! runs the smoke of every place, and one that runs the water.
//!
//! Smoke and water each have their own queue of changes and admitted time for
//! a place ([`crate::admitted_work`]), so one that can't keep up drops only its
//! own. A change of the voxels goes to the reader at once, and to both queues
//! as the number of the reading that has it. Whichever comes to that number in
//! its queue goes over to that reading, or leaves the place until it is there:
//! so a change takes effect at the admitted boundary it was made at, however
//! long its reading took.
//!
//! What flows is a [`Flows`]: smoke is [`super::smoke`], water
//! [`super::water`].

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};

use flow_water::Gratings;
use svc_volume::VoxelChunk;
use voxel_pockets::{Change, Pockets};

use super::{
    bodies::Block,
    ground::Surfaces,
    refused,
    smoke::SmokeHeld,
    space::{Area, Read, Solid, Space},
    stands::Stands,
    water::WaterHeld,
};
use crate::{
    admitted_work::{Absorb, Bell, Lane, Segment},
    CsharpEngineServicesError,
};

/// What it is like outside a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Weather {
    pub(super) outside: flow_smoke::Weather,
    /// Metres a second.
    pub(super) rain: f64,
}

/// What of a place's voxels is not as it was.
#[derive(Debug, Default)]
pub(super) struct VoxelChanges {
    /// The session's chunks by their lowest voxel, and how it draws them where
    /// that is another now.
    pub(super) chunks: BTreeMap<[i64; 3], Arc<VoxelChunk>>,
    pub(super) surfaces: Option<Surfaces>,
    /// Solids by the product's id; none for one taken away.
    pub(super) solids: BTreeMap<u64, Option<Solid>>,
    /// Voxel bodies that stand still, by id; none for one that no longer does.
    pub(super) bodies: BTreeMap<u64, Option<Block>>,
    /// The number of the reading they make.
    pub(super) reading: u64,
}

impl Absorb for VoxelChanges {
    fn absorb(&mut self, later: Self) {
        self.chunks.extend(later.chunks);
        self.surfaces = later.surfaces.or(self.surfaces.take());
        self.solids.extend(later.solids);
        self.bodies.extend(later.bodies);
        self.reading = self.reading.max(later.reading);
    }

    fn is_empty(&self) -> bool {
        self.chunks.is_empty()
            && self.surfaces.is_none()
            && self.solids.is_empty()
            && self.bodies.is_empty()
    }
}

/// A place's voxels as they were last read, never changed after.
#[derive(Debug)]
pub(super) struct Reading {
    /// Its number: that of the changes it was made for.
    pub(super) number: u64,
    pub(super) area: Area,
    pub(super) pockets: Arc<Pockets>,
    /// What is other in the pockets than in the reading before; none where
    /// they are the same.
    pub(super) change: Option<Change>,
    /// The material slots of its solid voxels, that of kind 1 first, and those
    /// that let things through.
    pub(super) materials: Arc<[u16]>,
    pub(super) overflow: Option<(u16, u32)>,
    pub(super) open_slots: Arc<BTreeSet<u16>>,
    pub(super) chunks: Option<Arc<BTreeMap<[i64; 3], Arc<VoxelChunk>>>>,
    pub(super) gratings: Arc<Gratings>,
    pub(super) stands: Arc<Stands>,
    /// How often its voxels were read, the first time counted.
    pub(super) reads: u64,
    /// The cells the last time took, and how long that was.
    pub(super) cells: u32,
    pub(super) microseconds: u64,
}

/// What flows in a place, as its worker holds it.
pub(super) trait Flows: Sized + 'static {
    /// What a product changed since the worker last looked.
    type Changes: Absorb + std::fmt::Debug + Send;
    /// The same as calls read it.
    type Snapshot: std::fmt::Debug + Send + Sync;
    /// Seconds of the least time that brings anything new.
    const LEAST: f64;

    /// None of it yet, in cells of voxels with an `edge` in metres.
    fn new(pockets: &Pockets, edge: f64) -> Self;
    /// Whether such weather brings some.
    fn comes_with(weather: Weather) -> bool;
    fn set_weather(&mut self, pockets: &Pockets, weather: Weather);
    fn edit(&mut self, was: &Pockets, is: &Pockets, change: &Change);
    /// Called for each reading that it goes over to, too.
    fn change(&mut self, reading: &Reading, changes: Self::Changes);
    /// Runs admitted time, and says whether it did anything in it.
    fn run(&mut self, reading: &Reading, seconds: f64) -> bool;
    fn snapshot(&mut self, pockets: &Pockets) -> Self::Snapshot;
}

/// Changes made between two admitted intervals, in effect from the next.
#[derive(Debug, Default)]
pub(super) struct Changes<C> {
    /// The reading they were made on.
    pub(super) reading: u64,
    pub(super) weather: Option<Weather>,
    pub(super) of: C,
    /// The number of the latest among them.
    pub(super) revision: Option<u64>,
}

impl<C: Absorb> Absorb for Changes<C> {
    fn absorb(&mut self, later: Self) {
        self.reading = self.reading.max(later.reading);
        self.weather = later.weather.or(self.weather);
        self.of.absorb(later.of);
        self.revision = later.revision.or(self.revision);
    }

    fn is_empty(&self) -> bool {
        self.revision.is_none()
    }
}

/// What flows in a place, as its worker last left it, never changed after.
#[derive(Debug)]
pub(super) struct Moment<S> {
    /// The reading it goes by.
    pub(super) reading: Arc<Reading>,
    /// None until there was any.
    pub(super) of: Option<Arc<S>>,
    /// The latest change it has, and the simulated seconds run.
    pub(super) revision: u64,
    pub(super) ran: f64,
}

/// What the bridge and a worker share of what flows in a place.
pub(super) struct Stream<F: Flows> {
    pub(super) lane: Lane<Changes<F::Changes>, Arc<Moment<F::Snapshot>>>,
    /// The readings that the worker has yet to go over to, in order.
    readings: Mutex<VecDeque<Arc<Reading>>>,
}

impl<F: Flows> Stream<F> {
    fn new(bell: &Arc<Bell>) -> Self {
        Self {
            lane: Lane::new(bell.clone(), F::LEAST),
            readings: Mutex::default(),
        }
    }

    fn readings(&self) -> std::sync::MutexGuard<'_, VecDeque<Arc<Reading>>> {
        self.readings.lock().expect("a place's readings")
    }

    fn go_over_to(&self, reading: &Arc<Reading>) {
        self.readings().push_back(reading.clone());
        self.lane.wake();
    }
}

/// What the bridge and the workers share for one place.
pub(super) struct Shared {
    area: Area,
    open: BTreeSet<u16>,
    pub(super) voxels: Lane<VoxelChanges, Arc<Reading>>,
    pub(super) smoke: Arc<Stream<SmokeHeld>>,
    pub(super) water: Arc<Stream<WaterHeld>>,
}

/// A place's voxels as the reader holds them.
struct Voxels {
    area: Area,
    space: Space,
    last: Option<Arc<Reading>>,
}

impl Voxels {
    fn new(shared: &Shared) -> Self {
        Self {
            area: shared.area,
            space: Space::new(shared.area, shared.open.clone()),
            last: None,
        }
    }

    fn read(&mut self, changes: VoxelChanges) -> Arc<Reading> {
        let started = Instant::now();
        if let Some(surfaces) = changes.surfaces {
            self.space.draw_by(surfaces);
        }
        let (pockets, read) = (self.space).change(changes.chunks, changes.solids, changes.bodies);
        let last = self.last.as_ref();
        let known = last.map(|last| &last.materials);
        let known = known.filter(|known| known.len() == self.space.materials().len());
        let materials = known.cloned();
        let materials = materials.unwrap_or_else(|| self.space.materials().into());
        let (cells, change) = match read {
            Read::Same => (None, None),
            Read::First => (Some(pockets.cell_count()), None),
            Read::Changed(change) => (Some(change.cells.len()), Some(change)),
        };
        let reads = last.map_or(0, |last| last.reads);
        let (reads, cells, microseconds) = match (cells, last) {
            (None, Some(last)) => (reads, last.cells, last.microseconds),
            (cells, _) => {
                let spent = started.elapsed().as_micros() as u64;
                (reads + 1, cells.unwrap_or(0) as u32, spent)
            }
        };
        let reading = Arc::new(Reading {
            number: changes.reading,
            area: self.area,
            pockets,
            change,
            materials,
            overflow: self.space.overflow(),
            open_slots: self.space.open_slots(),
            chunks: self.space.chunks(),
            gratings: self.space.gratings().clone(),
            stands: self.space.stands().clone(),
            reads,
            cells,
            microseconds,
        });
        self.last = Some(reading.clone());
        reading
    }
}

type Batch<F> = VecDeque<Segment<Changes<<F as Flows>::Changes>>>;

/// What flows in a place, with what its worker knows of the place.
struct Held<F: Flows> {
    reading: Option<Arc<Reading>>,
    weather: Option<Weather>,
    flows: Option<F>,
    /// Of what ran since the last moment: whether any of it was a change, and
    /// whether anything came of the rest.
    changed: bool,
    flowed: bool,
    of: Option<Arc<F::Snapshot>>,
    revision: u64,
    ran: f64,
    /// What it was at when a reading wasn't there yet.
    left: Option<Batch<F>>,
}

impl<F: Flows> Held<F> {
    fn new() -> Self {
        Self {
            reading: None,
            weather: None,
            flows: None,
            changed: false,
            flowed: false,
            of: None,
            revision: 0,
            ran: 0.0,
            left: None,
        }
    }

    /// Runs what waited, and says what came of it; none, with the rest of it
    /// left, where a reading is not there yet.
    fn run(
        &mut self,
        mut batch: Batch<F>,
        edge: f64,
        readings: &Stream<F>,
    ) -> Option<Moment<F::Snapshot>> {
        while let Some(segment) = batch.front_mut() {
            if !segment.changes.is_empty() {
                if !self.go_over_to(segment.changes.reading, readings) {
                    self.left = Some(batch);
                    return None;
                }
                self.change(std::mem::take(&mut segment.changes), edge);
                self.changed = true;
            }
            self.ran += segment.seconds;
            if let (Some(flows), Some(reading)) = (&mut self.flows, &self.reading) {
                self.flowed |= flows.run(reading, segment.seconds);
            }
            batch.pop_front();
        }
        let reading = self.reading.clone()?;
        let other = std::mem::take(&mut self.changed) | std::mem::take(&mut self.flowed);
        if let (Some(flows), true) = (&mut self.flows, other) {
            self.of = Some(Arc::new(flows.snapshot(&reading.pockets)));
        }
        Some(Moment {
            reading,
            of: self.of.clone(),
            revision: self.revision,
            ran: self.ran,
        })
    }

    /// Goes over to the reading of a number, by all before it; false if that
    /// is not there yet.
    fn go_over_to(&mut self, number: u64, stream: &Stream<F>) -> bool {
        let at = |reading: &Option<Arc<Reading>>| reading.as_ref().map_or(0, |last| last.number);
        while at(&self.reading) < number {
            let next = stream.readings().pop_front();
            let Some(next) = next else { return false };
            let was = self.reading.replace(next.clone());
            if let (Some(flows), Some(was), Some(change)) = (&mut self.flows, was, &next.change) {
                flows.edit(&was.pockets, &next.pockets, change);
            }
        }
        true
    }

    fn change(&mut self, changes: Changes<F::Changes>, edge: f64) {
        self.revision = changes.revision.unwrap_or(self.revision);
        self.weather = changes.weather.or(self.weather);
        let Some(reading) = &self.reading else { return };
        let pockets = &reading.pockets;
        let mut told = changes.weather;
        if self.flows.is_none() && (told.is_some_and(F::comes_with) || !changes.of.is_empty()) {
            self.flows = Some(F::new(pockets, edge));
            // What is new there is told of it too.
            told = self.weather;
        }
        if let Some(flows) = &mut self.flows {
            if let Some(weather) = told {
                flows.set_weather(pockets, weather);
            }
            flows.change(reading, changes.of);
        }
    }
}

#[derive(Default)]
struct Registry {
    places: Mutex<BTreeMap<u64, Arc<Shared>>>,
    /// The reader's, the smoke's and the water's.
    bells: [Arc<Bell>; 3],
}

/// The worker threads. Dropping it stops them without waiting: what they are at
/// finishes and is thrown away.
pub(super) struct Workers {
    registry: Arc<Registry>,
}

impl Workers {
    pub(super) fn spawn() -> Result<Self, CsharpEngineServicesError> {
        // Dropped, and so stopped, if one of them does not start.
        let workers = Self {
            registry: Arc::new(Registry::default()),
        };
        workers.start("rusty-voxel-place", read)?;
        workers.start("rusty-place-smoke", |registry| {
            crate::worker_priority::below_normal();
            flow(registry, &registry.bells[1], |place| &place.smoke);
        })?;
        workers.start("rusty-place-water", |registry| {
            crate::worker_priority::below_normal();
            flow(registry, &registry.bells[2], |place| &place.water);
        })?;
        Ok(workers)
    }

    fn start(&self, name: &str, work: fn(&Registry)) -> Result<(), CsharpEngineServicesError> {
        let registry = self.registry.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || work(&registry))
            .map_err(|error| refused(format!("the thread {name} did not start: {error}")))?;
        Ok(())
    }

    pub(super) fn register(&self, place: u64, area: Area, open: BTreeSet<u16>) -> Arc<Shared> {
        let [reader, smoke, water] = &self.registry.bells;
        let shared = Arc::new(Shared {
            area,
            open,
            voxels: Lane::new(reader.clone(), 0.0),
            smoke: Arc::new(Stream::new(smoke)),
            water: Arc::new(Stream::new(water)),
        });
        let mut places = self.registry.places.lock().expect("voxel places");
        places.insert(place, shared.clone());
        shared
    }

    pub(super) fn retire(&self, place: u64) {
        let mut places = self.registry.places.lock().expect("voxel places");
        places.remove(&place);
        drop(places);
        self.registry.bells.iter().for_each(|bell| bell.ring());
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.registry.bells.iter().for_each(|bell| bell.stop());
    }
}

/// Does `work` for each place whenever the bell rings, with what it holds of
/// that place.
fn serve<H>(registry: &Registry, bell: &Bell, mut work: impl FnMut(&Shared, &mut Option<H>)) {
    let mut held: BTreeMap<u64, Option<H>> = BTreeMap::new();
    while bell.wait() {
        let places = registry.places.lock().expect("voxel places").clone();
        held.retain(|place, _| places.contains_key(place));
        for (place, shared) in places {
            if bell.stopped() {
                return;
            }
            work(&shared, held.entry(place).or_default());
        }
    }
}

fn read(registry: &Registry) {
    serve(registry, &registry.bells[0], |place, held| {
        for segment in place.voxels.take().into_iter().flatten() {
            let voxels = held.get_or_insert_with(|| Voxels::new(place));
            let reading = voxels.read(segment.changes);
            place.smoke.go_over_to(&reading);
            place.water.go_over_to(&reading);
            place.voxels.publish(reading);
        }
    });
}

fn flow<F: Flows>(registry: &Registry, bell: &Bell, of: fn(&Shared) -> &Stream<F>) {
    serve(registry, bell, |place, held: &mut Option<Held<F>>| {
        let stream = of(place);
        let held = held.get_or_insert_with(Held::new);
        let left = held.left.take();
        let late = left.is_some();
        let Some(batch) = left.or_else(|| stream.lane.take()) else {
            return;
        };
        if let Some(moment) = held.run(batch, place.area.fine(), stream) {
            stream.lane.publish(Arc::new(moment));
            if late {
                // What came after it was not looked at.
                bell.ring();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{super::line::Line, *};
    use voxel_pockets::{Voxels as Fine, AIR};

    /// The bodies of air in the place at each second it ran.
    struct Seen(Vec<usize>);

    #[derive(Debug, Default)]
    struct Begin(bool);

    impl Absorb for Begin {
        fn absorb(&mut self, later: Self) {
            self.0 |= later.0;
        }

        fn is_empty(&self) -> bool {
            !self.0
        }
    }

    impl Flows for Seen {
        type Changes = Begin;
        type Snapshot = Vec<usize>;
        const LEAST: f64 = 0.0;

        fn new(_: &Pockets, _: f64) -> Self {
            Self(Vec::new())
        }

        fn comes_with(_: Weather) -> bool {
            false
        }

        fn set_weather(&mut self, _: &Pockets, _: Weather) {}

        fn edit(&mut self, was: &Pockets, is: &Pockets, _: &Change) {
            assert_eq!(is.totals().pockets, was.totals().pockets + 1);
        }

        fn change(&mut self, _: &Reading, _: Begin) {}

        fn run(&mut self, reading: &Reading, seconds: f64) -> bool {
            let ticks = seconds.round() as usize;
            self.0.extend(vec![reading.pockets.totals().pockets; ticks]);
            ticks > 0
        }

        fn snapshot(&mut self, _: &Pockets) -> Vec<usize> {
            self.0.clone()
        }
    }

    /// Readings of a block of stone, each with one more hole in it than the
    /// last.
    fn readings(count: usize) -> Vec<Arc<Reading>> {
        let mut voxels = Fine::filled([64, 8, 8], 1);
        let mut pockets = Arc::new(Pockets::read(&voxels, 8));
        (0..count)
            .map(|at| {
                let change = (at > 0).then(|| {
                    voxels.set([at * 8 - 4, 4, 4], AIR);
                    Arc::make_mut(&mut pockets).edit(&voxels, [at as u32 - 1])
                });
                Arc::new(Reading {
                    number: at as u64 + 1,
                    area: Area {
                        min: [0; 3],
                        size: [64, 8, 8],
                        subdivide: 1,
                        coarsen: 1,
                        side: 8,
                        chunk: 16,
                        voxel: 1.0,
                    },
                    pockets: pockets.clone(),
                    change,
                    materials: Arc::default(),
                    overflow: None,
                    open_slots: Arc::default(),
                    chunks: None,
                    gratings: Arc::default(),
                    stands: Arc::default(),
                    reads: 0,
                    cells: 0,
                    microseconds: 0,
                })
            })
            .collect()
    }

    /// However late the readings come, each is gone by from the time it was
    /// made at, and what waits for one is not lost.
    #[test]
    fn what_flows_waits_for_the_reading_its_changes_were_made_on() {
        let stream: Stream<Seen> = Stream::new(&Arc::default());
        let mut held: Held<Seen> = Held::new();
        let asks = |reading: u64| {
            let mut queue = stream.lane.queue();
            queue.change(|changes| {
                changes.reading = reading;
                changes.of.0 = true;
                changes.revision = Some(reading);
            });
            queue.admit(1.0, 0.0, 1.0);
        };
        let mut run = || {
            let batch = held.left.take().or_else(|| stream.lane.take());
            held.run(batch.expect("something waits"), 1.0, &stream)
        };
        let made = readings(4);
        asks(1);
        assert!(run().is_none());
        stream.go_over_to(&made[0]);
        let moment = run().expect("the first reading is there");
        assert_eq!((moment.revision, moment.ran), (1, 1.0));
        // Of the next three only two are read by then.
        (2..=4).for_each(asks);
        stream.go_over_to(&made[1]);
        stream.go_over_to(&made[2]);
        assert!(run().is_none());
        stream.go_over_to(&made[3]);
        let moment = run().expect("all of them are there");
        assert_eq!((moment.revision, moment.ran), (4, 4.0));
        assert_eq!(moment.reading.number, 4);
        assert_eq!(*moment.of.expect("it began"), [0, 1, 2, 3]);
    }

    /// A worker at twice the time it has gets it cut into batches. Once it ran
    /// them all nothing is pending, though their sum is not quite what was
    /// admitted.
    #[test]
    fn nothing_is_pending_once_time_cut_into_batches_ran() {
        const LOAD: f64 = 2.0;
        let stream: Arc<Stream<Seen>> = Arc::new(Stream::new(&Arc::default()));
        let mut line = Line::new(stream.clone());
        let mut held: Held<Seen> = Held::new();
        line.change(|changes| changes.of.0 = true);
        stream.go_over_to(&readings(1)[0]);
        let mut cut = 0;
        for _ in 0..100 {
            line.settle(Some(5.0 / 60.0), LOAD);
            assert!(line.owes().0 > 0.08);
            let mut batches = 0;
            while let Some(batch) = stream.lane.take() {
                let moment = held.run(batch, 1.0, &stream).expect("the reading is there");
                stream.lane.publish(Arc::new(moment));
                batches += 1;
            }
            cut += batches - 1;
            line.read(|_| {});
            assert_eq!(line.owes(), (0.0, 0.0));
        }
        assert!(cut >= 100, "{cut}");
    }
}
