//! A fire's worker: one thread that owns its cells and runs them in admitted
//! time ([`crate::admitted_work`]).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Range,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use csharp_engine_abi::NativeFireMatter;
use flow_fire::{chunk_of, index_of, Air, Cell, Fire, Torch, What, CELLS, SIDE, STEP};
use flow_smoke::BREATH;
use svc_volume::VoxelChunk;

use super::{
    ground::{Kinds, Land, Tile},
    refused,
};
use crate::{
    admitted_work::{self, Absorb},
    voxel_place::{Gift, PlaceAir},
    CsharpEngineServicesError,
};

/// The shares of the air's oxygen used up at which fire begins to choke and
/// goes out.
const CHOKES: [f32; 2] = [0.15, 0.4];

/// Something put in a box of cells at once, from its first up to but not with
/// its last.
#[derive(Debug, Clone, Copy)]
pub(super) enum Put {
    Flames(f32),
    Water(f32),
    Cover(u16, f32),
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Weather {
    pub(super) wind: [f32; 3],
    /// Kilograms a square metre and second.
    pub(super) rain: f32,
}

/// Changes made between two admitted intervals, in effect from the next.
#[derive(Debug, Default)]
pub(super) struct Changes {
    pub(super) matters: BTreeMap<u16, Option<NativeFireMatter>>,
    pub(super) weather: Option<Weather>,
    pub(super) torches: BTreeMap<u64, Option<Torch>>,
    pub(super) puts: Vec<([Cell; 2], Put)>,
    /// The session's chunks by their lowest voxels; none for one that is not
    /// there.
    pub(super) chunks: BTreeMap<[i64; 3], Option<Arc<VoxelChunk>>>,
    pub(super) tiles: BTreeMap<[i32; 2], Arc<Tile>>,
    /// The fire's chunks it asked for, now that their voxels and tiles are
    /// here.
    pub(super) answers: BTreeSet<Cell>,
    /// The air of the places it burns in, each with its number.
    pub(super) airs: Option<Vec<(u64, PlaceAir)>>,
    /// The number of the latest change among them.
    pub(super) revision: Option<u64>,
}

pub(super) type Pending = admitted_work::Pending<Changes>;
type Segment = admitted_work::Segment<Changes>;

impl Absorb for Changes {
    fn absorb(&mut self, later: Self) {
        self.matters.extend(later.matters);
        self.weather = later.weather.or(self.weather);
        self.torches.extend(later.torches);
        self.puts.extend(later.puts);
        self.chunks.extend(later.chunks);
        self.tiles.extend(later.tiles);
        self.answers.extend(later.answers);
        self.airs = later.airs.or(self.airs.take());
        self.revision = later.revision.or(self.revision);
    }

    fn is_empty(&self) -> bool {
        self.revision.is_none()
    }
}

/// Something that happened to a cell.
#[derive(Debug, Clone, Copy)]
pub(super) struct Event {
    pub(super) cell: Cell,
    pub(super) what: What,
    pub(super) slot: Option<u16>,
    /// Whether it stands on after it, and is open ground.
    pub(super) solid: bool,
    pub(super) ground: bool,
}

/// What a worker did since the bridge last looked.
#[derive(Debug, Default)]
pub(super) struct Done {
    pub(super) events: Vec<Event>,
    /// For places, each body of air and part of a wall once.
    pub(super) gifts: BTreeMap<u64, Vec<Gift>>,
    /// Chunks it let go of, and asks for again when it needs them.
    pub(super) forgot: BTreeSet<Cell>,
}

/// A cell on fire.
#[derive(Debug, Clone, Copy)]
pub(super) struct Spot {
    /// The middle of its voxel or the top of the ground, in cells.
    pub(super) at: [f32; 3],
    pub(super) watts: f32,
    pub(super) warmth: f32,
    pub(super) slot: u16,
}

/// The spots of one chunk, and all of them as one.
#[derive(Debug, Clone)]
pub(super) struct Cluster {
    pub(super) spots: Range<usize>,
    pub(super) at: [f32; 3],
    pub(super) watts: f32,
}

/// Cells of a chunk something happens in: kelvin of skin, how far they are in
/// fire, and watts of flame.
#[derive(Debug)]
pub(super) struct Seen {
    warm: [f32; CELLS],
    fire: [f32; CELLS],
    flame: [f32; CELLS],
}

/// A fire as its worker last left it, never changed after.
#[derive(Debug, Default)]
pub(super) struct Snapshot {
    pub(super) revision: u64,
    pub(super) ran: f64,
    pub(super) rests: bool,
    /// Whether rain falls or dries, which goes on without a fire.
    pub(super) weathers: bool,
    pub(super) spots: Vec<Spot>,
    pub(super) clusters: Vec<Cluster>,
    seen: BTreeMap<Cell, Box<Seen>>,
    pub(super) wants: BTreeSet<Cell>,
    pub(super) account: flow_fire::Account,
    pub(super) caught: u64,
    pub(super) burnt: u64,
    pub(super) chunks: u32,
    pub(super) step: Duration,
    pub(super) load: f64,
}

impl Snapshot {
    /// Kelvin of skin, whether it burns, and watts of flame of a cell.
    pub(super) fn at(&self, cell: Cell) -> (f32, bool, f32) {
        let index = index_of(cell);
        (self.seen.get(&chunk_of(cell))).map_or((0.0, false, 0.0), |seen| {
            (seen.warm[index], seen.fire[index] > 0.0, seen.flame[index])
        })
    }

    pub(super) fn awake(&self) -> u32 {
        self.seen.len() as u32
    }
}

/// What the bridge and the worker share.
#[derive(Debug, Default)]
pub(super) struct Shared {
    pub(super) pending: Mutex<Pending>,
    pub(super) published: Mutex<Arc<Snapshot>>,
    pub(super) done: Mutex<Done>,
    wake: Mutex<Wake>,
    signal: Condvar,
}

#[derive(Debug, Default)]
struct Wake {
    called: bool,
    stop: bool,
}

/// The worker thread. Dropping it stops the thread without waiting: a step it
/// is in finishes and is thrown away.
pub(super) struct Worker {
    pub(super) shared: Arc<Shared>,
}

impl Worker {
    /// `edge` is a cell's, in metres, and `chunk` the session's voxels along a
    /// chunk's side.
    pub(super) fn spawn(
        edge: f64,
        chunk: i64,
        seed: u64,
    ) -> Result<Self, CsharpEngineServicesError> {
        let shared = Arc::new(Shared::default());
        let own = shared.clone();
        std::thread::Builder::new()
            .name("rusty-fire".to_owned())
            .spawn(move || {
                crate::worker_priority::below_normal();
                Held::new(edge, chunk, seed).work(&own);
            })
            .map_err(|error| refused(format!("the fire worker did not start: {error}")))?;
        Ok(Self { shared })
    }

    pub(super) fn wake(&self) {
        self.shared.wake.lock().expect("fire wake").called = true;
        self.shared.signal.notify_one();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.wake.lock().expect("fire wake").stop = true;
        self.shared.signal.notify_one();
    }
}

/// A fire as its worker holds it.
struct Held {
    fire: Fire,
    land: Land,
    kinds: Kinds,
    known: BTreeSet<Cell>,
    weather: Weather,
    airs: Vec<(u64, PlaceAir)>,
    done: Done,
    revision: u64,
    ran: f64,
    caught: u64,
    burnt: u64,
    step: Duration,
    load: f64,
}

impl Held {
    fn new(edge: f64, chunk: i64, seed: u64) -> Self {
        Self {
            fire: Fire::new(edge, seed),
            land: Land {
                chunk,
                ..Land::default()
            },
            kinds: Kinds::default(),
            known: BTreeSet::new(),
            weather: Weather::default(),
            airs: Vec::new(),
            done: Done::default(),
            revision: 0,
            ran: 0.0,
            caught: 0,
            burnt: 0,
            step: Duration::ZERO,
            load: 0.0,
        }
    }

    fn work(mut self, shared: &Shared) {
        loop {
            let mut wake = shared.wake.lock().expect("fire wake");
            while !(wake.called || wake.stop) {
                wake = shared.signal.wait(wake).expect("fire wake");
            }
            if wake.stop {
                return;
            }
            wake.called = false;
            drop(wake);
            let segments = shared.pending.lock().expect("fire pending").take();
            if segments.is_empty() {
                continue;
            }
            self.run(segments);
            let snapshot = Arc::new(self.snapshot());
            let mut done = shared.done.lock().expect("fire done");
            let own = std::mem::take(&mut self.done);
            done.events.extend(own.events);
            done.forgot.extend(own.forgot);
            for (place, gifts) in own.gifts {
                done.gifts.entry(place).or_default().extend(gifts);
            }
            // Under the same lock, so that a call never sees a chunk both
            // wanted and not yet forgotten.
            *shared.published.lock().expect("fire slot") = snapshot;
        }
    }

    /// Runs what waited.
    fn run(&mut self, segments: VecDeque<Segment>) {
        for segment in segments {
            if !segment.changes.is_empty() {
                self.change(segment.changes);
            }
            self.ran += segment.seconds;
            let started = Instant::now();
            let steps = self.burn(segment.seconds);
            if steps > 0 {
                self.step = started.elapsed() / steps;
                self.load = self.step.as_secs_f64() / STEP;
            }
        }
    }

    fn change(&mut self, changes: Changes) {
        self.revision = changes.revision.unwrap_or(self.revision);
        let told_apart = self.kinds.len();
        for (slot, matter) in changes.matters {
            let kind = self.kinds.of(slot);
            let matter = matter.map(|matter| self.kinds.matter(&matter));
            self.fire.set_matter(kind, matter);
        }
        if let Some(weather) = changes.weather {
            self.weather = weather;
            self.fire.set_rain(weather.rain);
        }
        self.airs = changes.airs.unwrap_or(std::mem::take(&mut self.airs));

        // What has to be read again: what lies on changed ground, or all of it
        // once more slots are told apart.
        let side = self.land.chunk;
        let touched = |chunk: &Cell| {
            let one = BTreeSet::from([*chunk]);
            changes.tiles.contains_key(&[chunk[0], chunk[2]])
                || (changes.chunks.keys()).any(|lowest| super::ground::meets(*lowest, side, &one))
        };
        let all = self.kinds.len() != told_apart;
        let mut read = changes.answers;
        read.extend(self.known.iter().filter(|chunk| all || touched(chunk)));
        self.land.chunks.extend(changes.chunks);
        self.land.tiles.extend(changes.tiles);
        for chunk in read {
            self.fire
                .ground(chunk, self.land.ground(chunk, &self.kinds));
            self.known.insert(chunk);
        }

        for (id, torch) in changes.torches {
            self.fire.set_torch(id, torch);
        }
        for ([min, max], put) in changes.puts {
            match put {
                Put::Flames(joules) => self.fire.flare(min, max, joules),
                Put::Water(water) => self.fire.wet(min, max, water),
                Put::Cover(slot, amount) => {
                    let kind = self.kinds.of(slot);
                    self.fire.cover(min, max, kind, amount);
                }
            }
        }
    }

    /// Runs time, and says how many steps of it were due.
    fn burn(&mut self, seconds: f64) -> u32 {
        let outside = Air {
            wind: self.weather.wind,
            ..Air::OUTSIDE
        };
        let airs = &self.airs;
        let air = |cell: Cell| {
            let at = cell.map(i64::from);
            let Some(air) = airs.iter().find_map(|(_, air)| air.at(at)) else {
                return outside;
            };
            let spent = air.burnt / BREATH as f32;
            Air {
                warmth: air.warmth,
                smoke: air.smoke,
                fresh: ((CHOKES[1] - spent) / (CHOKES[1] - CHOKES[0])).clamp(0.0, 1.0),
                wind: air.flow,
            }
        };
        let steps = self.fire.run(seconds, &air);
        self.give();
        for change in self.fire.take_changes() {
            self.caught += u64::from(change.what == What::Caught);
            self.burnt += u64::from(matches!(change.what, What::Burnt | What::Bared));
            let kind = self.fire.kind(change.cell).map_or(0, |[kind, _]| kind);
            self.done.events.push(Event {
                cell: change.cell,
                what: change.what,
                slot: self.kinds.slot(change.kind),
                solid: kind != 0,
                ground: self.land.voxel(change.cell).is_none(),
            });
        }
        if steps > 0 {
            let fire = &self.fire;
            let forgot = &mut self.done.forgot;
            let before = self.known.len();
            self.known.retain(|chunk| {
                let keeps = fire.knows(*chunk);
                if !keeps {
                    forgot.insert(*chunk);
                }
                keeps
            });
            if self.known.len() != before {
                self.land.keep(&self.known);
            }
        }
        steps
    }

    /// Adds up what the fire gave the air and the solids of places, for each
    /// body of air and part of a wall.
    fn give(&mut self) {
        let given = self.fire.take_given();
        let airs = given.airs.into_iter();
        let solids = (given.solids.into_iter()).map(|(cell, joules)| (cell, [joules, 0.0, 0.0]));
        let mut sums = BTreeMap::new();
        for (cell, [joules, grams, burnt]) in airs.chain(solids) {
            let at = cell.map(i64::from);
            let Some((place, part)) =
                (self.airs.iter()).find_map(|(place, air)| Some((*place, air.part(at)?)))
            else {
                continue;
            };
            let sum = sums.entry((place, part)).or_insert(Gift {
                at,
                joules: 0.0,
                smoke: 0.0,
                burnt: 0.0,
            });
            sum.joules += f64::from(joules);
            sum.smoke += f64::from(grams);
            sum.burnt += f64::from(burnt);
        }
        for ((place, _), gift) in sums {
            self.done.gifts.entry(place).or_default().push(gift);
        }
    }

    fn snapshot(&self) -> Snapshot {
        let mut spots: Vec<Spot> = Vec::new();
        let mut clusters: Vec<Cluster> = Vec::new();
        let mut last = None;
        for burning in self.fire.all_burning() {
            let [x, y, z] = burning.cell;
            let height = || self.land.height(x, z);
            let top = match self.land.voxel(burning.cell) {
                None => height().unwrap_or(y as f32 + 1.0),
                Some(_) => y as f32 + 0.5,
            };
            let spot = Spot {
                at: [x as f32 + 0.5, top, z as f32 + 0.5],
                watts: burning.watts,
                warmth: burning.warmth,
                slot: self.kinds.slot(burning.kind).unwrap_or_default(),
            };
            let chunk = chunk_of(burning.cell);
            if last.replace(chunk) != Some(chunk) {
                clusters.push(Cluster {
                    spots: spots.len()..spots.len(),
                    at: [0.0; 3],
                    watts: 0.0,
                });
            }
            let cluster = clusters.last_mut().expect("pushed above");
            cluster.spots.end += 1;
            cluster.watts += spot.watts;
            for axis in 0..3 {
                cluster.at[axis] += spot.at[axis] * spot.watts;
            }
            spots.push(spot);
        }
        for cluster in &mut clusters {
            let watts = cluster.watts.max(f32::MIN_POSITIVE);
            cluster.at = cluster.at.map(|along| along / watts);
        }
        let seen = self.fire.looks().map(|look| {
            let seen = Seen {
                warm: *look.warm,
                fire: *look.fire,
                flame: look.flame.map(|joules| joules / STEP as f32),
            };
            (look.chunk, Box::new(seen))
        });
        Snapshot {
            revision: self.revision,
            ran: self.ran,
            rests: self.fire.rests(),
            weathers: self.fire.weathers(),
            spots,
            clusters,
            seen: seen.collect(),
            wants: self.fire.wants().collect(),
            account: self.fire.account(),
            caught: self.caught,
            burnt: self.burnt,
            chunks: self.known.len() as u32,
            step: self.step,
            load: self.load,
        }
    }
}

/// The cells of a tile's columns.
pub(super) const COLUMNS: usize = SIDE * SIDE;
