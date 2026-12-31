//! Fire over cells: flames that rise, lean and lick along what they meet, light
//! that crosses gaps, and the skin of things that warms, dries, catches, burns
//! down and goes out.
//!
//! [`Fire`] keeps chunks of cells only near where something happens. Which
//! ground lies there it asks for ([`Fire::wants`]) and is given
//! ([`Fire::ground`]). A cell's rules look at that cell alone: fire goes from
//! one to another by flames and by light, never because a neighbour burns.
//!
//! Metres, seconds, joules, grams, kilograms of water, and kelvin over the
//! outside. Warm air, smoke and what lies deep in walls are not kept here: the
//! fire says what it gives them ([`Fire::take_given`]) and is told of the air
//! as it runs.

use std::collections::{BTreeMap, BTreeSet};

mod airs;
mod bodies;
mod cells;
mod kept;
mod matter;
mod step;
#[cfg(test)]
mod tests;

use airs::Sky;
pub use airs::{Airs, Gift, Given};
pub use bodies::{Origin, Skin, Stance};
use cells::{across, beside, beyond, numbers, rows, Chunks, Rows, Spot, FACES, LAST, UP};
pub use cells::{cell_of, chunk_of, index_of, Cell, CELLS, SIDE};
pub use matter::{Air, Matter, Remains, AMBIENT};

/// Seconds of one step.
pub const STEP: f64 = 0.1;
/// How long a ball of burning gas lasts.
const FIREBALL_STEPS: u32 = 10;

/// Columns of a chunk, a row for each z with a bit for each x, the lowest first.
pub type Columns = [u16; SIDE];

/// Kinds of a chunk's cells, x fastest, then y, then z. Nothing is 0.
pub type Kinds = Box<[u8; CELLS]>;

/// A chunk of ground as it is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ground {
    pub kinds: Kinds,
    /// What lies on each cell, if anything does.
    pub covers: Option<Kinds>,
    /// Fill fraction of each cell (0..=255 -> 0..=1) when pooled from finer
    /// voxels; `None` means every cell is full (`1.0`).
    pub filled: Option<Kinds>,
}

impl Ground {
    pub fn air() -> Self {
        Self {
            kinds: Box::new([0; CELLS]),
            covers: None,
            filled: None,
        }
    }
}

/// A flame that burns whatever is there, until it is taken away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Torch {
    /// In cells.
    pub at: [f32; 3],
    pub watts: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Caught,
    /// It went out with something left to burn.
    Out,
    /// Half of it is gone, and its kind is now `kind`.
    Charred,
    /// It burnt out, and its kind is now `kind`.
    Burnt,
    /// The cover on it burnt away.
    Bared,
    /// The heat cracked it, and it is gone.
    Broke,
}

/// Something that happened to a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub cell: Cell,
    /// The body whose cell it is, and which of its own; `cell` says nothing
    /// then.
    pub body: Option<(u64, [u32; 3])>,
    pub what: What,
    /// The cell's kind after it, or before it for [`What::Broke`], or for
    /// [`What::Bared`] the cover's.
    pub kind: u8,
}

/// Joules since the fire was made. What was released, lit torches included,
/// is what went to the rest and what is still in flames.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Account {
    pub released: f64,
    pub to_air: f64,
    pub to_solids: f64,
    /// Into the skin of what can burn.
    pub to_skins: f64,
    /// Light and flames that left the ground known.
    pub away: f64,
    /// Out of flames and hot air into the water thrown through them.
    pub to_water: f64,
    /// Grams.
    pub smoke: f64,
    pub steam: f64,
}

/// A cell on fire.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burning {
    pub cell: Cell,
    /// The body whose cell stands there, and which of its own it is.
    pub body: Option<(u64, [u32; 3])>,
    pub watts: f32,
    /// Of its skin.
    pub warmth: f32,
    /// What burns: the cover, if there is one.
    pub kind: u8,
}

/// The cells of a chunk that something happens in.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub chunk: Cell,
    hot: &'a Hot,
    slot: u32,
    fire: &'a Fire,
}

impl<'a> Look<'a> {
    /// The cells that may be warm, on fire or have flame in them, by index from
    /// the lowest up.
    pub fn cells(&self) -> impl Iterator<Item = usize> {
        let [stirred, flaming] = [&self.hot.stirred, &self.hot.flaming];
        let some: Rows = std::array::from_fn(|row| stirred[row] | flaming[row]);
        numbers(&some).collect::<Vec<_>>().into_iter()
    }

    pub fn on_fire(&self) -> impl Iterator<Item = usize> + '_ {
        self.hot.on_fire()
    }

    /// The cells on fire.
    pub fn burning(self) -> impl Iterator<Item = Burning> + 'a {
        let Self {
            hot, slot, fire, ..
        } = self;
        let plot = fire.chunks.get(slot);
        hot.on_fire().filter_map(move |index| {
            let kind = plot.burns(index);
            let matter = fire.matter[usize::from(kind)]?;
            let spot = Spot {
                slot,
                index: index as u16,
            };
            Some(Burning {
                cell: fire.chunks.cell(spot),
                body: fire.body_at(spot),
                watts: matter.power * hot.fire[index] * fire.edge * fire.edge,
                warmth: hot.warm[index],
                kind,
            })
        })
    }

    /// Kelvin over the outside of a cell's skin, how far it is in fire, and
    /// joules of flame that go through it in a step.
    pub fn at(&self, index: usize) -> [f32; 3] {
        let Hot { warm, fire, .. } = self.hot;
        [warm[index], fire[index], self.hot.flame(index)]
    }
}

/// What moves or cools, there only near a fire. Few cells of a chunk have any
/// of it: the rows say where some may be, and nothing is anywhere else.
#[derive(Debug, Clone)]
struct Hot {
    /// Cells that have warmth, fire, a gain or a creep; those on fire; and
    /// those with flame in them.
    stirred: Rows,
    burning: Rows,
    flaming: Rows,
    /// Of the skin.
    warm: [f32; CELLS],
    /// How far a cell is in fire, up to 1.
    fire: [f32; CELLS],
    /// Joules the skin got this step.
    gain: [f32; CELLS],
    /// Kelvin a step that a front eating its way through adds: once in, it
    /// goes on without what lit it.
    creep: [f32; CELLS],
    flames: Flames,
    /// Cells that some of them came into since they last moved.
    came: Rows,
    /// The flames before they moved, and in which cells: as they go, what of
    /// them stays where it is. None but then.
    before: Flames,
    held: Rows,
    /// The reach that flames had which are no longer in a cell, and in which
    /// cells: the next that come there get it on top of their own. A fire in
    /// narrow gaps lives by it.
    trails: Box<[[f32; SIDE]; SIDE * SIDE]>,
    trailed: Rows,
}

/// By rows of a chunk's cells, for that is how flames go.
type Flames = Box<[Flame; SIDE * SIDE]>;

/// The flames in a row of cells.
#[derive(Debug, Clone, Copy)]
#[repr(align(64))]
struct Flame {
    joules: [f32; SIDE],
    /// How far they still reach: metres to the power of one and a half, which
    /// goes as the watts in a flame's width.
    reach: [f32; SIDE],
}

impl Flame {
    const NONE: Self = Self {
        joules: [0.0; SIDE],
        reach: [0.0; SIDE],
    };
}

impl Hot {
    /// Not where one is asked for: every call there would make room on the stack
    /// for all of it.
    #[cold]
    #[inline(never)]
    fn none() -> Box<Self> {
        Box::new(Self {
            stirred: [0; SIDE * SIDE],
            burning: [0; SIDE * SIDE],
            flaming: [0; SIDE * SIDE],
            warm: [0.0; CELLS],
            fire: [0.0; CELLS],
            gain: [0.0; CELLS],
            creep: [0.0; CELLS],
            flames: Box::new([Flame::NONE; SIDE * SIDE]),
            came: [0; SIDE * SIDE],
            before: Box::new([Flame::NONE; SIDE * SIDE]),
            held: [0; SIDE * SIDE],
            trails: Box::new([[0.0; SIDE]; SIDE * SIDE]),
            trailed: [0; SIDE * SIDE],
        })
    }

    /// Joules of flame in a cell.
    fn flame(&self, index: usize) -> f32 {
        self.flames[index / SIDE].joules[index % SIDE]
    }

    fn flame_mut(&mut self, index: usize) -> &mut f32 {
        &mut self.flames[index / SIDE].joules[index % SIDE]
    }
}

/// A chunk's cells.
#[derive(Debug, Clone)]
struct Plot {
    /// As last given, and as the fire has them.
    given: Ground,
    kinds: Kinds,
    /// Those that are something.
    solid: Rows,
    covers: Kinds,
    /// Shares of the cell and of what covers it that are left.
    left: Box<[f32; CELLS]>,
    coat: Box<[f32; CELLS]>,
    /// Kilograms of water a square metre.
    wet: Box<[f32; CELLS]>,
    hot: Option<Box<Hot>>,
    /// Cells that are bodies': whose, and which of its own.
    bodies: BTreeMap<u16, (u64, u32)>,
    /// Columns that something stands over above the chunk, out of the rain;
    /// none before anyone said.
    roofed: Option<Columns>,
    /// Anything here is not as the ground was given.
    touched: bool,
    /// The water rain had left on open ground when this last looked.
    damp: f32,
    calm: u32,
}

impl Plot {
    fn new(given: Ground) -> Self {
        let covers = given.covers.clone().unwrap_or_else(|| Box::new([0; CELLS]));
        Self {
            solid: rows(&given.kinds, |kind| kind != 0),
            kinds: given.kinds.clone(),
            covers,
            given,
            left: Box::new([1.0; CELLS]),
            coat: Box::new([1.0; CELLS]),
            wet: Box::new([0.0; CELLS]),
            hot: None,
            bodies: BTreeMap::new(),
            roofed: None,
            touched: false,
            damp: 0.0,
            calm: 0,
        }
    }

    fn hot(&mut self) -> &mut Hot {
        self.hot.get_or_insert_with(Hot::none)
    }

    /// What of the cell would burn: its cover first.
    fn burns(&self, index: usize) -> u8 {
        match self.covers[index] {
            0 => self.kinds[index],
            cover => cover,
        }
    }

    fn becomes(&mut self, index: usize, kind: u8) {
        self.kinds[index] = kind;
        let (row, bit) = (&mut self.solid[index / SIDE], 1 << (index % SIDE));
        *row = if kind == 0 { *row & !bit } else { *row | bit };
    }

    fn is_solid(&self, index: usize) -> bool {
        self.solid[index / SIDE] >> (index % SIDE) & 1 != 0
    }

    /// Puts another kind in a cell, new and dry.
    fn renew(&mut self, index: usize, kind: u8, cover: u8) {
        self.becomes(index, kind);
        self.covers[index] = cover;
        self.left[index] = 1.0;
        self.coat[index] = 1.0;
        self.wet[index] = 0.0;
        if let Some(hot) = &mut self.hot {
            hot.fire[index] = 0.0;
            hot.warm[index] = 0.0;
            hot.creep[index] = 0.0;
        }
    }
}

/// Threads that may help the fire's own with a step. Smoke, meshes and the game
/// want the other processors.
const HELPERS: usize = 3;

/// All of one fire, however many places it burns in.
#[derive(Debug, Clone)]
pub struct Fire {
    /// Metres along a cell's side.
    edge: f32,
    seed: u64,
    matter: Vec<Option<Matter>>,
    /// Kilograms of rain a square metre and second, and what lies on open
    /// ground nothing has happened on.
    rain: f32,
    damp: f32,
    torches: BTreeMap<u64, Torch>,
    /// Joules of flame, water and covers for ground that is not known yet.
    waits: Vec<(Cell, Put)>,
    chunks: Chunks<Plot>,
    bodies: BTreeMap<u64, bodies::Body>,
    wants: BTreeSet<Cell>,
    given: Given,
    /// Grams of water that dried in the last step, by the air it went to.
    steams: Vec<(Cell, f32)>,
    changes: Vec<Change>,
    account: Account,
    owed: f64,
    steps: u64,
    /// The fire is the same by any number.
    most_helpers: usize,
}

/// Something put into a cell from outside.
#[derive(Debug, Clone, Copy)]
enum Put {
    /// Joules, in so many steps from now on.
    Flame(f32, u32),
    Water(f32),
    Cover(u8, f32),
    /// Metres a second.
    Gust(f32),
    /// What was kept of it.
    Skin(Skin),
}

impl Fire {
    /// `edge` is a cell's, in metres. The same seed and the same calls give
    /// the same fire.
    pub fn new(edge: f64, seed: u64) -> Self {
        Self {
            edge: edge as f32,
            seed,
            matter: vec![None; usize::from(u8::MAX) + 1],
            rain: 0.0,
            damp: 0.0,
            torches: BTreeMap::new(),
            waits: Vec::new(),
            chunks: Chunks::default(),
            bodies: BTreeMap::new(),
            wants: BTreeSet::new(),
            given: Given::default(),
            steams: Vec::new(),
            changes: Vec::new(),
            account: Account::default(),
            owed: 0.0,
            steps: 0,
            most_helpers: HELPERS,
        }
    }

    /// How a kind of cell or cover burns; none does not.
    pub fn set_matter(&mut self, kind: u8, matter: Option<Matter>) {
        self.matter[usize::from(kind)] = matter;
    }

    /// Kilograms a square metre and second, on ground open to the sky.
    pub fn set_rain(&mut self, rain: f32) {
        self.rain = rain.max(0.0);
    }

    pub fn set_torch(&mut self, id: u64, torch: Option<Torch>) {
        match torch {
            Some(torch) => self.torches.insert(id, torch),
            None => self.torches.remove(&id),
        };
    }

    /// Fills a box of cells with flames at once.
    pub fn flare(&mut self, min: Cell, max: Cell, joules: f32) {
        let cells = boxed(min, max);
        let share = joules / cells.len().max(1) as f32;
        self.put(cells, Put::Flame(share, 1));
    }

    /// A ball of burning gas, with so many joules in each cell. It lasts a
    /// second, and so sets alight what a flash does not.
    pub fn fireball(&mut self, cells: impl IntoIterator<Item = (Cell, f32)>) {
        for (cell, joules) in cells {
            self.put(vec![cell], Put::Flame(joules, FIREBALL_STEPS));
        }
    }

    /// Wets the solid cells of a box, puts out the flames in it and cools its
    /// hot air.
    pub fn wet(&mut self, min: Cell, max: Cell, water: f32) {
        self.put(boxed(min, max), Put::Water(water));
    }

    /// Lets a gust over solid cells, each as fast as that is there: it takes
    /// their flames away, puts out what burns low and lays what burns high.
    pub fn gust(&mut self, gusts: impl IntoIterator<Item = (Cell, f32)>) {
        for (cell, speed) in gusts {
            for cell in [cell, beside(cell, UP)] {
                self.waits.push((cell, Put::Gust(speed)));
            }
        }
    }

    /// Lays a cover on solid cells of a box with air over them; more of the
    /// same comes on top. `amount` is in cells' worth of the cover.
    pub fn cover(&mut self, min: Cell, max: Cell, kind: u8, amount: f32) {
        self.put(boxed(min, max), Put::Cover(kind, amount));
    }

    fn put(&mut self, cells: Vec<Cell>, put: Put) {
        for cell in cells {
            if self.chunks.spot(cell).is_none() {
                self.wants.insert(chunk_of(cell));
            }
            self.waits.push((cell, put));
        }
    }

    /// Chunks of ground it cannot go on without, by their place in chunks.
    pub fn wants(&self) -> impl Iterator<Item = Cell> + '_ {
        self.wants.iter().copied()
    }

    /// Whether it has a chunk of ground, so that an edit there matters.
    pub fn knows(&self, chunk: Cell) -> bool {
        self.chunks.slot(chunk).is_some()
    }

    pub fn known(&self) -> usize {
        self.chunks.len()
    }

    /// Gives a chunk of ground, for the first time or after an edit. Cells
    /// that are not as they were last given are new; the others stay as the
    /// fire has them, so that ground which has not heard of a burnt cell yet
    /// does not bring it back.
    pub fn ground(&mut self, chunk: Cell, ground: Ground) {
        self.wants.remove(&chunk);
        let Some(slot) = self.chunks.slot(chunk) else {
            let mut plot = Plot::new(ground);
            plot.damp = 0.0;
            self.chunks.put(chunk, plot);
            self.let_in();
            return;
        };
        let plot = self.chunks.get_mut(slot);
        if plot.given == ground {
            return;
        }
        let mut ousted = Vec::new();
        let cover = |ground: &Ground, index| ground.covers.as_ref().map_or(0, |all| all[index]);
        for index in 0..CELLS {
            let was = (plot.given.kinds[index], cover(&plot.given, index));
            let is = (ground.kinds[index], cover(&ground, index));
            let has = (plot.kinds[index], plot.covers[index]);
            if was == is || is == has && !plot.bodies.contains_key(&(index as u16)) {
                continue;
            }
            // Only the cell is another: what was laid on it by hand stays.
            let laid = if was.1 == is.1 && is.0 != 0 {
                plot.covers[index]
            } else {
                is.1
            };
            if !plot.bodies.contains_key(&(index as u16)) {
                plot.renew(index, is.0, laid);
            } else if is.0 != 0 {
                ousted.push((index as u16, is));
            }
        }
        plot.given = ground;
        for (index, (kind, cover)) in ousted {
            self.oust(Spot { slot, index }, kind, cover);
        }
        self.let_in();
    }

    /// Says over which columns of a chunk it knows something stands, however far
    /// above the chunk: no rain gets there.
    pub fn roof(&mut self, chunk: Cell, roofed: Columns) {
        let Some(slot) = self.chunks.slot(chunk) else {
            return;
        };
        let was = self.chunks.get(slot).roofed;
        if was.is_some_and(|was| was != roofed) {
            // The rain it slept through fell past the roof there was.
            self.catch_up(slot);
        }
        self.chunks.get_mut(slot).roofed = Some(roofed);
    }

    /// Runs time, in whole steps, and says how many; what is less than one
    /// waits for the next. `airs` gives the airs of a chunk, that it knows or
    /// not, and is asked for each at most once.
    pub fn run(&mut self, seconds: f64, airs: &mut dyn FnMut(Cell) -> Airs) -> u32 {
        let mut sky = Sky::new(airs);
        self.owed += seconds;
        let mut steps = 0;
        while self.owed >= STEP - 1e-9 {
            self.owed -= STEP;
            self.weather();
            if self.rests() {
                self.steams.clear();
                continue;
            }
            self.step(&mut sky);
            steps += 1;
        }
        for (chunk, gifts) in sky.into_given().0 {
            let given = self.given.0.entry(chunk).or_default();
            given.resize(given.len().max(gifts.len()), [0.0; 4]);
            for (all, more) in given.iter_mut().flatten().zip(gifts.iter().flatten()) {
                *all += more;
            }
        }
        steps
    }

    /// Whether nothing happens.
    pub fn rests(&self) -> bool {
        self.torches.is_empty()
            && self.waits.is_empty()
            && !self.bodies.values().any(|body| body.waits_hot)
            && !(self.chunks.slots().iter()).any(|slot| self.chunks.get(*slot).hot.is_some())
    }

    /// Whether the ground gets wetter or drier, fire or none.
    pub fn weathers(&self) -> bool {
        self.rain > 0.0 || self.damp > 0.0
    }

    /// What the air and the solids got since this was last asked: to be asked
    /// before their numbers are others.
    pub fn take_given(&mut self) -> Given {
        std::mem::take(&mut self.given)
    }

    /// What happened since this was last asked, in order.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Where water dries now, by cell of air, in grams a second.
    pub fn steaming(&self) -> impl Iterator<Item = (Cell, f32)> + '_ {
        (self.steams.iter()).map(|(cell, grams)| (*cell, grams / STEP as f32))
    }

    pub fn account(&self) -> Account {
        self.account
    }

    /// Joules in flames now.
    pub fn in_flames(&self) -> f64 {
        let hot = self.chunks.slots().into_iter();
        hot.filter_map(|slot| self.chunks.get(slot).hot.as_ref())
            .flat_map(|hot| numbers(&hot.flaming).map(|index| f64::from(hot.flame(index))))
            .sum()
    }

    /// The kind of a cell and of what covers it, as the fire has them.
    pub fn kind(&self, cell: Cell) -> Option<[u8; 2]> {
        let spot = self.chunks.spot(cell)?;
        let (plot, index) = (self.chunks.get(spot.slot), usize::from(spot.index));
        Some([plot.kinds[index], plot.covers[index]])
    }

    /// Of the skin of a cell.
    pub fn warmth(&self, cell: Cell) -> f32 {
        self.hot_at(cell)
            .map_or(0.0, |(hot, index)| hot.warm[index])
    }

    /// The share of what burns there that is left.
    pub fn left(&self, cell: Cell) -> f32 {
        self.chunks.spot(cell).map_or(1.0, |spot| {
            let (plot, index) = (self.chunks.get(spot.slot), usize::from(spot.index));
            if plot.covers[index] != 0 {
                plot.coat[index]
            } else {
                plot.left[index]
            }
        })
    }

    /// Fill fraction of a ground cell (`1.0` unless pooled from a partially
    /// filled block of finer voxels).
    pub fn ground_filled(&self, cell: Cell) -> f32 {
        self.chunks.spot(cell).map_or(1.0, |spot| {
            self.chunks
                .get(spot.slot)
                .given
                .filled
                .as_ref()
                .map_or(1.0, |filled| {
                    (f32::from(filled[usize::from(spot.index)]) / 255.0).max(f32::MIN_POSITIVE)
                })
        })
    }

    /// Watts of flame that go through a cell of air.
    pub fn flame(&self, cell: Cell) -> f32 {
        self.hot_at(cell)
            .map_or(0.0, |(hot, index)| hot.flame(index) / STEP as f32)
    }

    pub fn burning(&self, cell: Cell) -> bool {
        self.hot_at(cell)
            .is_some_and(|(hot, index)| hot.fire[index] > 0.0)
    }

    fn hot_at(&self, cell: Cell) -> Option<(&Hot, usize)> {
        let spot = self.chunks.spot(cell)?;
        let hot = self.chunks.get(spot.slot).hot.as_deref()?;
        Some((hot, usize::from(spot.index)))
    }

    /// Every cell on fire, by chunk.
    pub fn all_burning(&self) -> impl Iterator<Item = Burning> + '_ {
        self.looks().flat_map(Look::burning)
    }

    /// The chunks something happens in, with what their cells look like.
    pub fn looks(&self) -> impl Iterator<Item = Look<'_>> {
        self.chunks.slots().into_iter().filter_map(|slot| {
            Some(Look {
                chunk: self.chunks.at(slot),
                hot: self.chunks.get(slot).hot.as_deref()?,
                slot,
                fire: self,
            })
        })
    }

    /// What `look` makes of each of those chunks, in their order, by as many
    /// threads as share in a step.
    pub fn look_over<T: Send>(&self, look: impl Fn(Look<'_>) -> T + Sync) -> Vec<T> {
        let looks: Vec<_> = self.looks().collect();
        let helpers = self.helpers(looks.len() / step::CHUNKS_A_THREAD);
        core_threads::share(helpers, &looks, |chunk| look(*chunk))
    }

    /// Chunks something happens in, of those it knows.
    pub fn awake(&self) -> usize {
        let slots = self.chunks.slots().into_iter();
        slots
            .filter(|slot| self.chunks.get(*slot).hot.is_some())
            .count()
    }

    fn solid(&self, spot: Spot) -> bool {
        self.chunks.get(spot.slot).is_solid(usize::from(spot.index))
    }

    /// For each face, the cells of one row of a chunk that are open there.
    fn open_row(&self, slot: u32, around: &[Option<u32>; FACES], row: usize) -> [u16; FACES] {
        let own = &self.chunks.get(slot).solid;
        let next = |face: usize, row: usize| {
            around[face].map_or(0, |next| self.chunks.get(next).solid[row])
        };
        let [low, high] = [
            own[row] << 1 | next(0, row) >> LAST,
            own[row] >> 1 | next(1, row) << LAST,
        ];
        let [down, up, back, front] = [2, 3, 4, 5].map(|face| match beyond(row * SIDE, face) {
            (to, false) => own[to / SIDE],
            (to, true) => next(face, to / SIDE),
        });
        [low, high, down, up, back, front].map(|solid| !solid)
    }

    /// For each face, the cells of a chunk that are open there.
    fn open(&self, slot: u32) -> [Rows; FACES] {
        let own = &self.chunks.get(slot).solid;
        let around = self.chunks.around(slot);
        [0, 1, 2, 3, 4, 5].map(|face| {
            let next = around[face].map_or(&[0; SIDE * SIDE], |next| &self.chunks.get(next).solid);
            across(own, next, face).map(|row| !row)
        })
    }
}

fn boxed(min: Cell, max: Cell) -> Vec<Cell> {
    let mut cells = Vec::new();
    for z in min[2]..max[2] {
        for y in min[1]..max[1] {
            cells.extend((min[0]..max[0]).map(|x| [x, y, z]));
        }
    }
    cells
}
