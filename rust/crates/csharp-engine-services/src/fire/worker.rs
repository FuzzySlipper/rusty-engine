//! A fire's worker: one thread that owns its cells and runs them in admitted
//! time ([`crate::admitted_work`]). A module without threads has the calls run
//! them ([`Here`]).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use core_space::LocalVoxelCoord;
use csharp_engine_abi::{NativeFireCapturedPart, NativeFireMatter, NativeVoxelBodyReference};
use flow_fire::{
    cell_of, chunk_of, index_of, Cell, Fire, Look, Origin, Skin, Stance, Torch, What, SIDE, STEP,
};
use svc_volume::VoxelChunk;

use super::{
    ground::{self, Kinds, Land, Tile, PLAIN},
    kept::{Keepsake, Kept},
    refused,
    skies::Skies,
};
use crate::{
    admitted_work::{self, Absorb, Bell},
    voxel_place::{Gift, PlaceAir, Wet},
    CsharpEngineServicesError,
};

/// Worker seconds a fire may owe before admitted time is dropped.
const MAX_BACKLOG_SECONDS: f64 = 1.0;
/// Of the time on the clock, what the calls give a fire at most where they run
/// it, and how long one of them goes on with steps that are short.
const SHARE_OF_CALLS: f64 = 0.25;
const CALL: Duration = Duration::from_millis(4);
/// How long a call waits for a worker: longer than one may owe.
const PATIENCE: Duration = Duration::from_secs(10);

/// Millimetres that stay on what stood in water: as much as anything holds.
const SOAKS: f32 = 1_000.0;
/// Target fire cell edge in metres below which session voxels are pooled by
/// powers of two into fire cells. Sessions at >= 0.125 m stay 1:1.
const TARGET_CELL_METRES: f64 = 0.12;
const MAX_COARSEN: u32 = 8;

/// Session voxels pooled along each side of one fire cell (power of two).
pub(super) fn fire_coarsen(voxel_size: f64, chunk_size: u32) -> u32 {
    let mut coarsen = 1_u32;
    while voxel_size * f64::from(coarsen) < TARGET_CELL_METRES * (1.0 - 1e-6)
        && coarsen < MAX_COARSEN
    {
        let next = coarsen * 2;
        if !chunk_size.is_multiple_of(next) {
            break;
        }
        coarsen = next;
    }
    coarsen
}

/// Something put in a box of cells at once, from its first up to but not with
/// its last.
#[derive(Debug, Clone, Copy)]
pub(super) enum Put {
    Flames(f32),
    Water(f32),
    Cover(u16, f32),
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Weather {
    pub(super) wind: [f32; 3],
    /// Kilograms a square metre and second.
    pub(super) rain: f32,
}

/// What a body is of.
#[derive(Debug, Clone)]
pub(super) enum Cells {
    Voxels(Arc<VoxelChunk>, Blocks),
    /// A solid of a place: so many cells along its sides, all of one slot.
    Solid([u32; 3], u16),
}

/// How a body's cells stand for the fire's: either pooled by `side³` body cells
/// into one fire cell (`side >= 1, split == 1`) when the body's cells are finer,
/// or subdivided into `split³` fire cells per body cell (`side == 1, split > 1`)
/// when the body's cells are coarser than the fire's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Blocks {
    /// Body cells pooled along each side of one fire cell.
    pub(super) side: u32,
    /// Fire cells subdividing each side of one coarse body cell.
    pub(super) split: u32,
    /// Where in its block the body's first cell is: a piece's cells stay in the
    /// blocks they were in (`[0; 3]` when `split > 1`).
    pub(super) phase: [u32; 3],
}

impl Blocks {
    /// The fire-body cell of a body cell, or the first fire-body cell of one
    /// that a piece starts with.
    pub(super) fn of(&self, cell: [u32; 3]) -> [u32; 3] {
        if self.split > 1 {
            cell.map(|along| along * self.split)
        } else {
            [0, 1, 2].map(|axis| (self.phase[axis] + cell[axis]) / self.side)
        }
    }

    /// Those of a piece that starts at a cell.
    pub(super) fn from(&self, first: [u32; 3]) -> Self {
        if self.split > 1 {
            *self
        } else {
            let phase = [0, 1, 2].map(|axis| (self.phase[axis] + first[axis]) % self.side);
            Self { phase, ..*self }
        }
    }

    /// The body cells covered by a fire-body cell in a body so large, from the
    /// first to before the last.
    pub(super) fn cells(&self, block: [u32; 3], dims: [u32; 3]) -> [[u32; 3]; 2] {
        if self.split > 1 {
            let cell = [0, 1, 2].map(|axis| (block[axis] / self.split).min(dims[axis]));
            let end = [0, 1, 2].map(|axis| (cell[axis] + 1).min(dims[axis]));
            return [cell, end];
        }
        let at = |axis: usize, along: u32| {
            (along * self.side).clamp(self.phase[axis], self.phase[axis] + dims[axis])
                - self.phase[axis]
        };
        [
            [0, 1, 2].map(|axis| at(axis, block[axis])),
            [0, 1, 2].map(|axis| at(axis, block[axis] + 1)),
        ]
    }
}

/// Set in the numbers that solids of places have among the bodies.
pub(super) const SOLID: u64 = 1 << 63;

/// What the fire did to a solid of a place, by its cells.
#[derive(Debug, Clone, Copy, Default)]
struct Harm {
    burning: usize,
    charred: usize,
    gone: usize,
    /// It was told that it is gone, and there is no more to tell.
    ended: bool,
    /// The kind a voxel was told to have charred to, until the product says that
    /// it has.
    became: Option<u8>,
}

/// The kind of each block, that of most of its cells that fire does something
/// to, and how much of the block those are.
fn blocked(kinds: &[u8], dims: [u32; 3], blocks: &Blocks, size: [u32; 3]) -> (Vec<u8>, Vec<f32>) {
    let [wide, high, deep] = dims;
    let count = size.iter().product::<u32>() as usize;
    // Few kinds come together in one, and most have one.
    let mut held: Vec<Vec<(u8, u32)>> = vec![Vec::new(); count];
    let mut at = 0;
    for z in 0..deep {
        for y in 0..high {
            for x in 0..wide {
                let kind = kinds[at];
                at += 1;
                if kind == 0 {
                    continue;
                }
                let [x, y, z] = blocks.of([x, y, z]);
                let held = &mut held[(x + size[0] * (y + size[1] * z)) as usize];
                match held.iter_mut().find(|(of, _)| *of == kind) {
                    Some((_, count)) => *count += 1,
                    None => held.push((kind, 1)),
                }
            }
        }
    }
    let whole = blocks.side.pow(3) as f32;
    held.iter()
        .map(|held| {
            let acts = held.iter().filter(|(kind, _)| *kind != PLAIN);
            let most = acts
                .clone()
                .max_by_key(|(kind, count)| (*count, u8::MAX - kind));
            let filled: u32 = acts.map(|(_, count)| count).sum();
            match most {
                Some((kind, _)) => (*kind, filled as f32 / whole),
                None => (if held.is_empty() { 0 } else { PLAIN }, 1.0),
            }
        })
        .unzip()
}

impl Harm {
    /// What happened to all of it, now that this did to one of the cells that
    /// it `fills`.
    fn tell(&mut self, what: What, fills: usize) -> Option<What> {
        let was = self.burning;
        match what {
            What::Caught => self.burning += 1,
            What::Out | What::Bared => self.burning = was.saturating_sub(1),
            What::Burnt => {
                self.burning = was.saturating_sub(1);
                self.gone += 1;
            }
            What::Broke => self.gone += 1,
            What::Charred => self.charred += 1,
        }
        if self.ended {
            return None;
        }
        let half = |cells: usize| 2 * cells >= fills;
        match what {
            What::Burnt | What::Broke if half(self.gone) => {
                self.ended = true;
                Some(what)
            }
            What::Charred => {
                (half(self.charred) && !half(self.charred - 1)).then_some(What::Charred)
            }
            What::Caught => (was == 0).then_some(What::Caught),
            _ => (was > 0 && self.burning == 0).then_some(What::Out),
        }
    }
}

/// What of the fire is to be captured, by the number of the change that says
/// so: bodies, and boxes of fire cells from the lowest to past the last with
/// their session-voxel block alignment.
#[derive(Debug, Clone, Default)]
pub(super) struct Ask {
    pub(super) revision: u64,
    pub(super) bodies: Vec<u64>,
    pub(super) boxes: Vec<([Cell; 2], Blocks)>,
}

/// What was captured, as the worker left the fire with it.
#[derive(Debug, Default)]
pub(super) struct Captured {
    pub(super) revision: u64,
    pub(super) time: f64,
    pub(super) parts: Vec<NativeFireCapturedPart>,
    pub(super) bytes: Vec<u8>,
}

/// What is put back: into a body, or into voxels from a corner on.
#[derive(Debug)]
pub(super) enum Back {
    Body(u64, Vec<Kept>),
    Voxels(Cell, Vec<Kept>),
}

/// Changes made between two admitted intervals, in effect from the next.
#[derive(Debug, Default)]
pub(super) struct Changes {
    pub(super) matters: BTreeMap<u16, Option<NativeFireMatter>>,
    pub(super) weather: Option<Weather>,
    pub(super) torches: BTreeMap<u64, Option<Torch>>,
    pub(super) puts: Vec<([Cell; 2], Put)>,
    /// Metres a second that something blows over cells on fire.
    pub(super) gusts: Vec<(Cell, f32)>,
    /// Joules that charges left there, once the gusts are over.
    pub(super) flames: Vec<(Cell, f32)>,
    /// The session's chunks by their lowest voxels; none for one that is not
    /// there.
    pub(super) chunks: BTreeMap<[i64; 3], Option<Arc<VoxelChunk>>>,
    pub(super) tiles: BTreeMap<[i32; 2], Arc<Tile>>,
    /// The fire's chunks it asked for, now that their voxels and tiles are
    /// here.
    pub(super) answers: BTreeSet<Cell>,
    /// Bodies that came to it, with what their cells were before, and what the
    /// cells of those it has are now, in order.
    pub(super) bodies: Vec<(u64, Cells, Origin)>,
    /// Where bodies stand now.
    pub(super) stances: BTreeMap<u64, Stance>,
    /// Bodies that are gone.
    pub(super) left: BTreeSet<u64>,
    /// The air of the places it burns in, each with its number.
    pub(super) airs: Option<Vec<(u64, PlaceAir)>>,
    pub(super) back: Vec<Back>,
    pub(super) ask: Option<Ask>,
    /// The number of the latest change among them.
    pub(super) revision: Option<u64>,
}

/// Between the bridge and the worker: what it is to do, and what each batch
/// of it left and did.
pub(super) type Lane = admitted_work::Lane<Changes, (Arc<Snapshot>, Done)>;
pub(super) type Segment = admitted_work::Segment<Changes>;

impl Absorb for Changes {
    fn absorb(&mut self, later: Self) {
        self.matters.extend(later.matters);
        self.weather = later.weather.or(self.weather);
        self.torches.extend(later.torches);
        self.puts.extend(later.puts);
        self.gusts.extend(later.gusts);
        self.flames.extend(later.flames);
        self.chunks.extend(later.chunks);
        self.tiles.extend(later.tiles);
        self.answers.extend(later.answers);
        for (id, ..) in &later.bodies {
            self.left.remove(id);
        }
        self.bodies.extend(later.bodies);
        self.stances.extend(later.stances);
        self.left.extend(later.left);
        self.airs = later.airs.or(self.airs.take());
        self.back.extend(later.back);
        self.ask = later.ask.or(self.ask.take());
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
    /// The body whose cell it is, and which of its own.
    pub(super) body: Option<(u64, [u32; 3])>,
    pub(super) what: What,
    pub(super) slot: Option<u16>,
    /// Whether it stands on after it, and is open ground.
    pub(super) solid: bool,
    pub(super) ground: bool,
}

/// What a worker did in a batch.
#[derive(Debug, Default)]
pub(super) struct Done {
    pub(super) events: Vec<Event>,
    /// For places.
    pub(super) gifts: BTreeMap<u64, Vec<Gift>>,
    /// Chunks it let go of, and asks for again when it needs them.
    pub(super) forgot: BTreeSet<Cell>,
    pub(super) captured: Option<Captured>,
}

/// A cell on fire.
#[derive(Debug, Clone, Copy)]
pub(super) struct Spot {
    /// The middle of its voxel or the top of the ground, in cells.
    pub(super) at: [f32; 3],
    /// The body whose cell it is, and which of its own.
    pub(super) body: Option<(u64, [u32; 3])>,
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

/// What the cells of a chunk look like: those that have something to show,
/// one after another, and where each row of them starts.
#[derive(Debug)]
struct Seen {
    rows: [(u16, u16); SIDE * SIDE],
    /// Kelvin of the skin over the outside, how far it is in fire and watts of
    /// flame through it.
    cells: Vec<[f32; 3]>,
}

impl Seen {
    fn new(look: &Look) -> Self {
        let mut rows = [(0, 0); SIDE * SIDE];
        let cells = look.cells().enumerate().map(|(number, index)| {
            let (bits, start) = &mut rows[index / SIDE];
            if *bits == 0 {
                *start = number as u16;
            }
            *bits |= 1 << (index % SIDE);
            let [warm, fire, joules] = look.at(index);
            [warm, fire, joules / STEP as f32]
        });
        Self {
            cells: cells.collect(),
            rows,
        }
    }

    fn at(&self, index: usize) -> [f32; 3] {
        let ((bits, start), along) = (self.rows[index / SIDE], index % SIDE);
        if bits >> along & 1 == 0 {
            return [0.0; 3];
        }
        let before = (bits & ((1 << along) - 1)).count_ones();
        self.cells[usize::from(start) + before as usize]
    }
}

/// What a fire looks like after a step.
#[derive(Debug, Default)]
pub(super) struct Picture {
    pub(super) spots: Vec<Spot>,
    pub(super) clusters: Vec<Cluster>,
    /// Where water dries, and grams a second.
    pub(super) steams: Vec<(Cell, f32)>,
    seen: BTreeMap<Cell, Seen>,
}

/// A fire as its worker last left it, never changed after.
#[derive(Debug, Default)]
pub(super) struct Snapshot {
    pub(super) revision: u64,
    pub(super) ran: f64,
    pub(super) rests: bool,
    /// Whether rain falls or dries, which goes on without a fire.
    pub(super) weathers: bool,
    pub(super) picture: Arc<Picture>,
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
        (self.picture.seen.get(&chunk_of(cell))).map_or((0.0, false, 0.0), |seen| {
            let [warm, fire, flame] = seen.at(index);
            (warm, fire > 0.0, flame)
        })
    }

    pub(super) fn awake(&self) -> u32 {
        self.picture.seen.len() as u32
    }
}

/// The worker thread. Dropping it stops the thread without waiting: a step it
/// is in finishes and is thrown away.
pub(super) struct Worker {
    pub(super) lane: Arc<Lane>,
    bell: Arc<Bell>,
    here: Option<Here>,
}

/// A fire that the calls run, for want of a thread: a step at a time, and then
/// none until it has had no more than its share of the time.
struct Here {
    held: Box<Held>,
    rests_until: Option<Instant>,
}

impl Worker {
    /// `voxel` is a session voxel's side in metres, and `chunk` the session's
    /// voxels along a chunk's side.
    pub(super) fn new(
        threads: bool,
        voxel: f64,
        chunk: i64,
        seed: u64,
    ) -> Result<Self, CsharpEngineServicesError> {
        let coarsen = fire_coarsen(voxel, chunk as u32);
        let edge = voxel * f64::from(coarsen);
        let bell = Arc::new(Bell::default());
        if !threads {
            return Ok(Self {
                lane: Arc::new(Lane::in_pieces(bell.clone(), STEP)),
                bell,
                here: Some(Here {
                    held: Box::new(Held::new(edge, chunk, coarsen, seed)),
                    rests_until: None,
                }),
            });
        }
        let lane = Arc::new(Lane::new(bell.clone(), STEP));
        let own = (lane.clone(), bell.clone());
        std::thread::Builder::new()
            .name("rusty-fire".to_owned())
            .spawn(move || {
                crate::worker_priority::below_normal();
                Held::new(edge, chunk, coarsen, seed).work(&own.0, &own.1);
            })
            .map_err(|error| refused(format!("the fire worker did not start: {error}")))?;
        Ok(Self {
            lane,
            bell,
            here: None,
        })
    }

    pub(super) fn wake(&self) {
        self.bell.ring();
    }

    /// Worker seconds it may owe before admitted time is dropped.
    pub(super) fn most_owed(&self) -> f64 {
        match self.here {
            None => MAX_BACKLOG_SECONDS,
            Some(_) => MAX_BACKLOG_SECONDS * SHARE_OF_CALLS,
        }
    }

    /// What the worker published, once it has done the changes up to one, or
    /// after some seconds in which it did not.
    pub(super) fn wait_for(&mut self, revision: u64) -> Vec<(Arc<Snapshot>, Done)> {
        if let Some(here) = &mut self.here {
            while here.held.turn(&self.lane) {}
            return self.lane.read();
        }
        let has = |(snapshot, _): &(Arc<Snapshot>, Done)| snapshot.revision >= revision;
        self.lane.read_until(PATIENCE, has)
    }

    /// As a call finishes: runs what waits, where no thread does.
    pub(super) fn go_on(&mut self) {
        let Some(here) = &mut self.here else {
            return;
        };
        let started = Instant::now();
        if here.rests_until.is_some_and(|until| started < until) {
            return;
        }
        while here.held.turn(&self.lane) && started.elapsed() < CALL {}
        let rest = started.elapsed().mul_f64(1.0 / SHARE_OF_CALLS - 1.0);
        here.rests_until = Some(Instant::now() + rest);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.bell.stop();
    }
}

/// A fire as its worker holds it.
struct Held {
    fire: Fire,
    coarsen: u32,
    land: Land,
    kinds: Kinds,
    known: BTreeSet<Cell>,
    /// Same chunks as `known`, keyed `[x, z, y]` for O(log N) column range
    /// lookups in `change` (tiles and roof invalidation).
    known_by_xz: BTreeSet<[i32; 3]>,
    /// The cells of the bodies in it, as last told.
    bodies: BTreeMap<u64, Cells>,
    /// Those that are solids of places and that the fire did something to.
    harms: BTreeMap<u64, Harm>,
    /// Per-body-cell harm tracking for coarse bodies subdivided (`split > 1`)
    /// into `split³` fire cells so each body voxel chars/burns once at half-mass.
    body_harms: BTreeMap<(u64, [u32; 3]), Harm>,
    torches: BTreeMap<u64, Torch>,
    /// Those under water.
    drowned: BTreeSet<u64>,
    weather: Weather,
    skies: Skies,
    /// None once it is no longer what the fire looks like.
    picture: Option<Arc<Picture>>,
    done: Done,
    ask: Option<Ask>,
    revision: u64,
    ran: f64,
    caught: u64,
    burnt: u64,
    step: Duration,
    /// All it worked since the last step.
    spent: Duration,
    load: f64,
}

impl Held {
    fn new(edge: f64, chunk: i64, coarsen: u32, seed: u64) -> Self {
        Self {
            fire: Fire::new(edge, seed),
            coarsen,
            land: Land::new(chunk, coarsen),
            kinds: Kinds::default(),
            known: BTreeSet::new(),
            known_by_xz: BTreeSet::new(),
            bodies: BTreeMap::new(),
            harms: BTreeMap::new(),
            body_harms: BTreeMap::new(),
            torches: BTreeMap::new(),
            drowned: BTreeSet::new(),
            weather: Weather::default(),
            skies: Skies::new(coarsen),
            picture: None,
            done: Done::default(),
            ask: None,
            revision: 0,
            ran: 0.0,
            caught: 0,
            burnt: 0,
            step: Duration::ZERO,
            spent: Duration::ZERO,
            load: 0.0,
        }
    }

    fn work(mut self, lane: &Lane, bell: &Bell) {
        while bell.wait() {
            self.turn(lane);
        }
    }

    /// Runs the next batch of what waits; false when nothing does.
    fn turn(&mut self, lane: &Lane) -> bool {
        let Some(segments) = lane.take() else {
            return false;
        };
        self.run(segments);
        // As it is with everything that the batch did to it.
        self.done.captured = self.ask.take().map(|ask| self.capture(&ask));
        let done = std::mem::take(&mut self.done);
        lane.publish((Arc::new(self.snapshot()), done));
        true
    }

    /// Runs what waited.
    fn run(&mut self, segments: VecDeque<Segment>) {
        let started = Instant::now();
        let (mut steps, mut stepped) = (0, Duration::ZERO);
        for segment in segments {
            if !segment.changes.is_empty() {
                self.change(segment.changes);
            }
            self.ran += segment.seconds;
            let started = Instant::now();
            steps += self.burn(segment.seconds);
            stepped += started.elapsed();
        }
        if self.picture.is_none() {
            self.picture = Some(Arc::new(self.look()));
        }
        self.spent += started.elapsed();
        if steps > 0 {
            self.step = stepped / steps;
            let spent = std::mem::take(&mut self.spent);
            self.load = spent.as_secs_f64() / (f64::from(steps) * STEP);
        }
    }

    fn change(&mut self, changes: Changes) {
        self.revision = changes.revision.unwrap_or(self.revision);
        let told_apart = self.kinds.len();
        if !(changes.matters.is_empty() && changes.bodies.is_empty() && changes.left.is_empty()) {
            self.picture = None;
        }
        for (slot, matter) in changes.matters {
            let kind = self.kinds.of(slot);
            let matter = matter.map(|matter| self.kinds.matter(&matter));
            self.fire.set_matter(kind, matter);
        }
        if let Some(weather) = changes.weather {
            self.weather = weather;
            self.fire.set_rain(weather.rain);
        }
        if let Some(airs) = changes.airs {
            self.skies.change(airs);
        }

        // Bodies take over what the ground they are of was like before it is
        // told that they are gone from it.
        let mut taken_up = !(changes.bodies.is_empty() && changes.back.is_empty());
        for (id, cells, origin) in changes.bodies {
            self.set_body(id, &cells, origin);
            self.bodies.insert(id, cells);
        }

        // What has to be read again: what lies on changed ground, or all of it
        // once more slots are told apart. Direct span/column lookup avoids an
        // O(known * changed) scan.
        let side = self.land.chunk;
        let coarsen = self.coarsen;
        let all = self.kinds.len() != told_apart;
        if all {
            taken_up = true;
            for (id, cells) in std::mem::take(&mut self.bodies) {
                self.set_body(id, &cells, Origin::New);
                self.bodies.insert(id, cells);
            }
        }
        let mut read = changes.answers;
        if all {
            read.extend(self.known.iter().copied());
        } else {
            for lowest in changes.chunks.keys() {
                let [xs, ys, zs] = ground::spans(*lowest, side, coarsen);
                for z in zs {
                    for y in ys.clone() {
                        for x in xs.clone() {
                            let chunk = [x, y, z];
                            if self.known.contains(&chunk) {
                                read.insert(chunk);
                            }
                        }
                    }
                }
            }
            let ki = coarsen as i32;
            for &[tx, tz] in changes.tiles.keys() {
                let fx = tx.div_euclid(ki);
                let fz = tz.div_euclid(ki);
                for &[x, z, y] in self
                    .known_by_xz
                    .range([fx, fz, i32::MIN]..=[fx, fz, i32::MAX])
                {
                    read.insert([x, y, z]);
                }
            }
        }
        self.land.tiles.extend(changes.tiles);
        let other_tops = self.land.take(changes.chunks);
        if !read.is_empty() {
            self.picture = None;
        }
        for chunk in &read {
            (self.fire).ground(*chunk, self.land.ground(*chunk, &self.kinds));
        }
        for &chunk in &read {
            if self.known.insert(chunk) {
                self.known_by_xz.insert([chunk[0], chunk[2], chunk[1]]);
            }
        }
        let mut roof_update = read;
        for lowest in &other_tops {
            let [xs, ys, zs] = ground::spans(*lowest, side, coarsen);
            let top_y = *ys.end();
            for z in zs {
                for x in xs.clone() {
                    for &[cx, cz, cy] in self.known_by_xz.range([x, z, i32::MIN]..[x, z, top_y]) {
                        roof_update.insert([cx, cy, cz]);
                    }
                }
            }
        }
        for chunk in roof_update {
            self.fire.roof(chunk, self.land.roof(chunk));
        }

        for id in changes.left {
            self.fire.remove_body(id);
            self.bodies.remove(&id);
            self.harms.remove(&id);
            self.body_harms.retain(|&(bid, _), _| bid != id);
        }
        for (id, stance) in changes.stances {
            self.fire.stand(id, stance);
        }
        // Of what the fire did before.
        self.tell();
        self.ask = changes.ask.or(self.ask.take());
        if !changes.back.is_empty() {
            self.picture = None;
        }
        for back in changes.back {
            self.put_back(back);
        }
        // What is read before the next step has them burn where they are.
        if taken_up {
            self.fire.stand_bodies();
        }

        for (id, torch) in changes.torches {
            self.fire.set_torch(id, torch);
            self.drowned.remove(&id);
            match torch {
                Some(torch) => self.torches.insert(id, torch),
                None => self.torches.remove(&id),
            };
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
        self.fire.gust(changes.gusts);
        self.fire.fireball(changes.flames);
    }

    /// What the product says of voxels of several cells that the fire did
    /// something to. Charred as they were told, those of their cells burn on
    /// that had not charred yet; anything else is new.
    fn settle_harms(&mut self, id: u64, cells: &Cells) {
        let (Some(Cells::Voxels(was, _)), Cells::Voxels(is, blocks)) =
            (self.bodies.get(&id), cells)
        else {
            return;
        };
        if blocks.split == 1 {
            return;
        }
        let harmed = self
            .body_harms
            .range_mut((id, [0; 3])..=(id, [u32::MAX; 3]));
        let mut anew = Vec::new();
        for (&(_, cell), harm) in harmed {
            let [x, y, z] = cell;
            let of = |cells: &VoxelChunk| {
                cells
                    .get(LocalVoxelCoord::new(x, y, z))
                    .and_then(|value| value.material())
            };
            let slot = of(is);
            if of(was) == slot {
                continue;
            }
            let kind = slot.map_or(0, |slot| self.kinds.known(slot.raw()));
            let stay = harm.became.take() == Some(kind);
            if !stay {
                anew.push(cell);
            }
            let min = cell.map(|along| along * blocks.split);
            let max = min.map(|along| along + blocks.split);
            self.fire.retell_body(id, [min, max], kind, stay);
        }
        for cell in anew {
            self.body_harms.remove(&(id, cell));
        }
    }

    fn set_body(&mut self, id: u64, cells: &Cells, origin: Origin) {
        self.settle_harms(id, cells);
        let (cells, blocks) = match cells {
            Cells::Voxels(cells, blocks) => (cells, blocks),
            Cells::Solid(size, slot) => {
                let kinds = vec![self.kinds.known(*slot); size.iter().product::<u32>() as usize];
                self.fire.set_body(id, *size, kinds, origin);
                return;
            }
        };
        let [wide, high, deep] = cells.dims().to_array();
        let rows = (0..deep).flat_map(|z| (0..high).map(move |y| cells.row(y, z)));
        let mut kinds = Vec::with_capacity((wide * high * deep) as usize);
        for (value, count) in rows.flat_map(|row| row.runs()) {
            let slot = value.material().map(|slot| slot.raw());
            let kind = slot.map_or(0, |slot| self.kinds.known(slot));
            kinds.extend(std::iter::repeat_n(kind, count));
        }
        if blocks.split > 1 {
            let s = blocks.split;
            let size = [wide * s, high * s, deep * s];
            let mut expanded = vec![0_u8; size.iter().product::<u32>() as usize];
            let mut at = 0;
            for bz in 0..deep {
                for by in 0..high {
                    for bx in 0..wide {
                        let kind = kinds[at];
                        at += 1;
                        if kind == 0 {
                            continue;
                        }
                        for dz in 0..s {
                            for dy in 0..s {
                                let row_start = (bx * s
                                    + size[0] * (by * s + dy + size[1] * (bz * s + dz)))
                                    as usize;
                                expanded[row_start..row_start + s as usize].fill(kind);
                            }
                        }
                    }
                }
            }
            self.fire.set_body(id, size, expanded, origin);
            return;
        }
        if blocks.side == 1 {
            self.fire.set_body(id, [wide, high, deep], kinds, origin);
            return;
        }
        let size = blocks
            .of([wide - 1, high - 1, deep - 1])
            .map(|along| along + 1);
        let (kinds, filled) = blocked(&kinds, [wide, high, deep], blocks, size);
        self.fire.set_body(id, size, kinds, origin);
        self.fire.fill_body(id, filled);
    }

    /// A cell with the slots of its kinds; none where neither it nor a cover on
    /// it ever burns.
    fn kept(&self, own: [u32; 3], skin: &Skin) -> Option<Kept> {
        let [slot, cover] = [skin.kind, skin.cover].map(|kind| self.kinds.slot(kind));
        (slot.or(cover).is_some()).then_some(Kept {
            own,
            slot,
            cover,
            skin: *skin,
        })
    }

    fn capture(&self, ask: &Ask) -> Captured {
        let mut captured = Captured {
            revision: ask.revision,
            time: self.ran,
            ..Captured::default()
        };
        let whole = Blocks {
            side: 1,
            split: 1,
            phase: [0; 3],
        };
        let sums = |skins: &mut dyn Iterator<Item = &Skin>| {
            let mut part = NativeFireCapturedPart::default();
            for skin in skins.filter(|skin| skin.kind != 0) {
                part.cells += 1;
                part.burning += u32::from(skin.fire > 0.0);
                part.charred += u32::from(self.fire.is_char(skin.kind));
            }
            part
        };
        let mut write = |blocks, size, cells, mut part: NativeFireCapturedPart| {
            let first = captured.bytes.len();
            let keepsake = Keepsake {
                blocks,
                size,
                cells,
            };
            keepsake.write(&mut captured.bytes);
            part.first = first as u32;
            part.length = (captured.bytes.len() - first) as u32;
            captured.parts.push(part);
        };
        for id in &ask.bodies {
            let Some((size, skins)) = self.fire.body_cells(*id) else {
                continue;
            };
            let blocks = match self.bodies.get(id) {
                Some(Cells::Voxels(_, blocks)) => *blocks,
                _ => whole,
            };
            let [wide, high, _] = size;
            let cells = (skins.iter().enumerate())
                .filter(|(_, skin)| skin.kind != 0 && !skin.is_new())
                .filter_map(|(at, skin)| {
                    let at = at as u32;
                    self.kept([at % wide, at / wide % high, at / wide / high], skin)
                })
                .collect();
            let part = NativeFireCapturedPart {
                body: NativeVoxelBodyReference { value: *id },
                fuel: self.fire.fuel_of(*id, &skins),
                ..sums(&mut skins.iter())
            };
            write(blocks, size, cells, part);
        }
        for ([min, max], blocks) in &ask.boxes {
            let mut has_voxel = self.land.has_voxels();
            let mut found = self.fire.ground_cells(*min, *max);
            found.retain(|(cell, _)| has_voxel(*cell));
            let own = |cell: &Cell| [0, 1, 2].map(|axis| (cell[axis] - min[axis]) as u32);
            let size = own(max);
            let mut cells: Vec<Kept> = (found.iter())
                .filter_map(|(cell, skin)| self.kept(own(cell), skin))
                .collect();
            cells.sort_by_key(|cell| [cell.own[2], cell.own[1], cell.own[0]]);
            let fuel = |(cell, skin): &(Cell, Skin)| {
                f64::from(self.fire.fuel(skin, self.fire.ground_filled(*cell)))
            };
            let part = NativeFireCapturedPart {
                fuel: found.iter().map(fuel).sum(),
                ..sums(&mut found.iter().map(|(_, skin)| skin))
            };
            write(*blocks, size, cells, part);
        }
        captured
    }

    fn put_back(&mut self, back: Back) {
        let kinds = &mut self.kinds;
        let mut skins = |cells: Vec<Kept>| -> Vec<([u32; 3], Skin)> {
            let skin = |cell: Kept| {
                let skin = Skin {
                    kind: cell.slot.map_or(PLAIN, |slot| kinds.known(slot)),
                    cover: cell.cover.map_or(0, |cover| kinds.of(cover)),
                    ..cell.skin
                };
                (cell.own, skin)
            };
            cells.into_iter().map(skin).collect()
        };
        match back {
            Back::Body(id, cells) => self.fire.put_body(id, skins(cells)),
            Back::Voxels(corner, cells) => {
                let place = |own: [u32; 3]| [0, 1, 2].map(|axis| corner[axis] + own[axis] as i32);
                let cells = skins(cells).into_iter();
                self.fire
                    .put_ground(cells.map(|(own, skin)| (place(own), skin)));
            }
        }
    }

    /// Passes on what happened. Returns how much of it caught and burnt out.
    fn tell(&mut self) -> [u64; 2] {
        let (mut caught, mut burnt) = (0, 0);
        let mut fills: BTreeMap<u64, usize> = BTreeMap::new();
        for mut change in self.fire.take_changes() {
            caught += u64::from(change.what == What::Caught);
            burnt += u64::from(matches!(change.what, What::Burnt | What::Bared));
            if let Some((id, own)) = change.body.as_mut() {
                if *id & SOLID != 0 {
                    let harm = self.harms.entry(*id).or_default();
                    let fills = *(fills.entry(*id)).or_insert_with(|| self.fire.fills(*id));
                    let Some(what) = harm.tell(change.what, fills) else {
                        continue;
                    };
                    change.what = what;
                    *own = [0; 3];
                } else if let Some(Cells::Voxels(_, blocks)) = self.bodies.get(id) {
                    if blocks.split > 1 {
                        let cell = own.map(|along| along / blocks.split);
                        let harm = self.body_harms.entry((*id, cell)).or_default();
                        let Some(what) = harm.tell(change.what, blocks.split.pow(3) as usize)
                        else {
                            continue;
                        };
                        if what == What::Charred {
                            harm.became = Some(change.kind);
                        }
                        change.what = what;
                        *own = cell.map(|along| along * blocks.split);
                    }
                }
            }
            self.done.events.push(Event {
                cell: change.cell,
                body: change.body,
                what: change.what,
                slot: self.kinds.slot(change.kind),
                solid: match change.what {
                    What::Burnt => change.kind != 0,
                    What::Broke => false,
                    _ => true,
                },
                ground: change.body.is_none() && !self.land.has_voxel(change.cell),
            });
        }
        [caught, burnt]
    }

    /// Puts out what the water of places has come to, torches too.
    fn drown(&mut self) {
        let floods: Vec<(&PlaceAir, Wet)> = (self.skies.places.iter())
            .filter(|(_, air)| air.floods())
            .map(|(_, air)| (air, air.wet_cells()))
            .collect();
        if floods.is_empty() && self.drowned.is_empty() {
            return;
        }
        let k = i64::from(self.coarsen);
        let kf = self.coarsen as f32;
        for (id, torch) in &self.torches {
            let at = torch.at.map(|along| along * kf);
            let under = floods.iter().any(|(air, _)| air.drowns(at));
            if under && self.drowned.insert(*id) {
                self.fire.set_torch(*id, None);
            } else if !under && self.drowned.remove(id) {
                self.fire.set_torch(*id, Some(*torch));
            }
        }
        let mut soaked = Vec::new();
        for look in self.fire.looks() {
            let min = look.chunk.map(|along| i64::from(along) * SIDE as i64 * k);
            let [low, high] = [-k, SIDE as i64 * k].map(|by| min.map(|along| along + by));
            for (air, wet) in &floods {
                if !air.is_wet(wet, low, high) {
                    continue;
                }
                let cells = look.on_fire().map(|index| cell_of(look.chunk, index));
                soaked.extend(cells.filter(|cell| {
                    air.soaks_block(wet, cell.map(|along| i64::from(along) * k), self.coarsen)
                }));
            }
        }
        for cell in soaked {
            self.fire.wet(cell, cell.map(|along| along + 1), SOAKS);
        }
    }

    /// Runs time, and says how many steps of it were due.
    fn burn(&mut self, seconds: f64) -> u32 {
        self.drown();
        let (skies, wind) = (&self.skies, self.weather.wind);
        let steps = (self.fire).run(seconds, &mut |chunk| skies.airs(chunk, wind));
        if steps > 0 {
            self.picture = None;
            let given = self.fire.take_given();
            for (place, gifts) in self.skies.gifts(&given) {
                self.done.gifts.entry(place).or_default().extend(gifts);
            }
        }
        let [caught, burnt] = self.tell();
        self.caught += caught;
        self.burnt += burnt;
        if steps > 0 {
            let fire = &self.fire;
            let forgot = &mut self.done.forgot;
            let before = self.known.len();
            let known_by_xz = &mut self.known_by_xz;
            self.known.retain(|chunk| {
                let keeps = fire.knows(*chunk);
                if !keeps {
                    forgot.insert(*chunk);
                    known_by_xz.remove(&[chunk[0], chunk[2], chunk[1]]);
                }
                keeps
            });
            if self.known.len() != before {
                self.land.keep(&self.known);
            }
        }
        steps
    }

    fn look(&self) -> Picture {
        let mut spots: Vec<Spot> = Vec::new();
        let mut clusters: Vec<Cluster> = Vec::new();
        let mut last = None;
        let mut has_voxel = self.land.has_voxels();
        for burning in self.fire.all_burning() {
            let [x, y, z] = burning.cell;
            let height = || self.land.height(x, z);
            let mut is_voxel = || has_voxel(burning.cell);
            let top = if burning.body.is_some() || is_voxel() {
                y as f32 + 0.5
            } else {
                height().unwrap_or(y as f32 + 1.0)
            };
            let spot = Spot {
                at: [x as f32 + 0.5, top, z as f32 + 0.5],
                body: burning.body,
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
        let seen = (self.fire.looks()).map(|look| (look.chunk, Seen::new(&look)));
        Picture {
            spots,
            clusters,
            seen: seen.collect(),
            steams: self.fire.steaming().collect(),
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: self.revision,
            ran: self.ran,
            rests: self.fire.rests(),
            weathers: self.fire.weathers(),
            picture: self.picture.clone().unwrap_or_default(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use flow_fire::{Air, Airs, Ground, Matter, Remains, CELLS};

    #[test]
    fn a_picture_has_what_every_cell_of_the_fire_has() {
        let mut fire = Fire::new(0.25, 7);
        let timber = Matter {
            ignites: 330.0,
            skin: 2_500.0,
            sheds: 10.0,
            power: 200_000.0,
            seconds: 240.0,
            grows: 8.0,
            sustains: 0.6,
            creeps: 0.004,
            smoke: 1.5e-6,
            holds: 1.0,
            chars: None,
            remains: Remains::Air,
            breaks: false,
        };
        fire.set_matter(1, Some(timber));
        let torch = Torch {
            at: [7.5, 2.5, 7.5],
            watts: 90_000.0,
        };
        fire.set_torch(1, Some(torch));
        let mut shown = 0;
        for _ in 0..200 {
            for chunk in fire.wants().collect::<Vec<_>>() {
                let mut ground = Ground::air();
                for index in 0..CELLS {
                    let [x, y, _] = cell_of(chunk, index);
                    ground.kinds[index] = u8::from(y < 1 || (8..10).contains(&x) && y < 9);
                }
                fire.ground(chunk, ground);
            }
            fire.run(STEP, &mut |_| Airs::same(Air::OUTSIDE));
            for look in fire.looks() {
                let seen = Seen::new(&look);
                for index in 0..CELLS {
                    let [warm, fire, joules] = look.at(index);
                    let is = [warm, fire, joules / STEP as f32];
                    assert_eq!(seen.at(index), is, "{:?} {index}", look.chunk);
                    shown += usize::from(warm != 0.0 || fire > 0.0 || joules > 0.0);
                }
                assert!(seen.cells.len() < CELLS);
            }
        }
        assert!(shown > 10_000, "{shown}");
    }
}
