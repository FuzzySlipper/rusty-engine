//! Blasts: the air of a voxel place, solved as a gas for the tenths of a second
//! that one lasts.
//!
//! # Model
//!
//! A charge is a ball of air with its energy put in. What it does then is what
//! air does (Euler's equations): a front runs out from it, comes back from
//! walls, turns corners and goes through doors, weaker as it spreads; a shut
//! room stays under pressure until something lets it out.
//!
//! - **Cells** are the pockets of [`voxel_pockets`], a few fine voxels wide, so
//!   a wall a voxel thick parts two rooms wherever it runs, and a hole is as
//!   wide as its voxels. What crosses an opening is found from the airs on both
//!   sides ([`gas`]), sloped across their cells, by the waves between them.
//! - **Walls** throw back what runs against them, and give way by what presses
//!   on them from the front less from behind ([`walls`]): a wall bends as its
//!   weight on a spring that stands the material's pressure, so a long push
//!   needs that much, and a short one as much more as it is shorter. The voxels
//!   that go are open to the air at once.
//! - Only the cells it has come to are kept, and only those that stir are
//!   stepped. Air that stays under pressure cools and goes back to rest.
//!
//! What one cell loses the next gains: mass and energy are kept but for what
//! leaves the place's edge and what cools.
//!
//! Places are in fine voxels from the place's lowest corner, y up; the rest is
//! in metres, seconds, kilograms and pascals.

#![forbid(unsafe_code)]

mod gas;
mod lanes;
mod net;
mod readings;
mod shares;
#[cfg(test)]
mod tests;
mod walls;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use core_threads::crew;
use gas::{cross, Amounts, Flux, Gas, Rows, GAMMA, OUTSIDE};
use lanes::{Lanes, LANES};
use net::{side, Net, Shape, Span, Spans, BEYOND};
pub use readings::{Crossed, Reading, Readings};
use shares::on_busy;
use voxel_pockets::{Node, Pockets, Voxels, AIR};
use walls::{Stands, Ways, WATER};

/// Joules in a kilogram of TNT.
pub const TNT: f64 = 4.2e6;

/// The share of the longest step that is still stable which one takes.
const COURANT: f64 = 0.8;
/// The axes in the order in which a step lets the air cross along them, for one
/// step after the other: each is as often the first, and one after another.
const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [2, 1, 0],
    [1, 2, 0],
    [0, 2, 1],
    [2, 0, 1],
    [1, 0, 2],
];
/// The pressure over the outside's from which air is strongly pressed, Pa.
const STRONG: f32 = 25_000.0;
/// Steps from one look at what has come to rest to the next.
const LOOKS: u32 = 7;
/// Steps after which walls are pressed on: they bend in many.
const PRESSES: u32 = 2;
/// What wakes a cell beside a waking one: pascals off its own, and metres a
/// second through the opening.
const WAKES: [f32; 2] = [200.0, 0.5];
/// Cells that stir before it takes more than that to wake others, and how wide
/// they are in metres: of cells half as wide it is twice as many. A quarter more
/// doubles what it takes. So a front is let go of on open ground where it is weak,
/// and in a house or a tunnel it runs to the end.
const MANY: (f64, f64) = (6_000.0, 0.5);
/// What a cell may do between two looks and be calm, Pa and m/s, and the seconds
/// that it is before it rests while others stir.
const RESTS: [f32; 2] = [50.0, 1.0];
const CALMS: f64 = 0.01;
/// The part of a sound that a wall takes in as it throws it back.
const TAKES: f32 = 0.1;
/// The part of its speed that air loses in a second to eddies within a cell.
const EDDIES: f64 = 3.0;
/// The jump in pressure that counts as a front's coming, Pa, and the smaller
/// one with which the charge it is of goes on to the next cell: less than what
/// wakes that.
const COMES: f32 = 300.0;
const CARRIES: f32 = 100.0;
/// How many times as long as sound takes to cross a cell the front of a charge
/// that has come to one cell may take to the next, where others have been. What
/// jumps later is an echo.
const FOLLOWS: f64 = 6.0;
/// The seconds without pressure after which a jump is of the charge that came
/// last, however weak that was as it came.
const APART: f32 = 0.25;
/// Charges that are told apart at a time.
const CHARGES: u32 = 64;
/// The seconds that a front takes to rise to its full pressure at most, cells
/// being as wide as they are. It came as it was half of that.
const RISES: f32 = 0.008;
/// Kelvin outside.
const WARM: f64 = 293.0;
/// How many times hotter than outside air glows.
const GLOWS: f32 = 1.8;
/// The pressure left in shut rooms that is not worth keeping, Pa, and the
/// seconds that what was felt is kept for after all is at rest.
const LEFT: f32 = 50.0;
const REMEMBERS: f64 = 3.0;
/// The highest pressure a charge starts with, Pa: a large one starts wider.
const FIERCEST: f64 = 2.0e7;
/// Bytes of a cell that is kept, with its links.
const NEARLY: usize = 1_300;
/// Pockets of air up to which the links and walls of all of a place are found
/// before any blast, and kept from one to the next. Those of a wider place are
/// found as a front comes to them: more than half of what its first moments take.
const LAID: usize = 65_536;
/// Cells along a side of the cubes of them that are laid one after the other.
const BLOCK: usize = 8;
/// Seconds between two times that walls are taken out, by the metre that a cell
/// is wide, and at least; and how many times as long until the rooms of the
/// cells about them are found again. With twice as many a second charge that
/// follows within a tenth of a second breaks a third more than it should.
const OPENS: [f64; 2] = [0.002, 0.001];
const WHOLE: f64 = 5.0;
/// Cells, and openings, that one thread steps at a time: some ten microseconds
/// of it. Which thread does not matter to what comes of it.
const TOGETHER: usize = 256;

/// What a material stands, for a wall of it one voxel thick. Twice as thick
/// stands four times as much.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Holds {
    /// Pascals more from one side than from the other. Infinite never breaks.
    pub pressure: f32,
    /// Kilograms a square metre.
    pub weight: f32,
}

impl Holds {
    pub const ALWAYS: Self = Self {
        pressure: f32::INFINITY,
        weight: 0.0,
    };

    fn breaks(&self) -> bool {
        self.pressure.is_finite()
    }
}

/// What a kind of voxel does as it is pressed on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Way {
    Stays,
    Breaks(Holds),
    /// All of its voxels are one piece.
    Goes,
    /// Throws the front back, but holds up no wall before it.
    Yields,
}

impl Way {
    fn holds(&self) -> Option<Holds> {
        match self {
            Self::Breaks(holds) => Some(*holds),
            _ => None,
        }
    }
}

/// A solid that is one piece, a door or a shutter: it holds where it is until
/// all that presses on it is more than it stands, and goes as a whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Which way its broad side looks, a metre long, and its square metres.
    pub normal: [f64; 3],
    pub area: f64,
    /// As it is, however many voxels thick.
    pub holds: Holds,
}

/// A piece that gave way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Burst {
    pub kind: u8,
    pub speed: [f32; 3],
    pub at: f64,
}

/// A voxel that gave way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Broken {
    pub voxel: [usize; 3],
    pub kind: u8,
    /// How it leaves, m/s.
    pub speed: [f32; 3],
    /// When, by [`Blast::now`].
    pub at: f64,
}

/// What the front of one charge has done in one spot, until another's came.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Front {
    /// The number that [`Blast::charge`] was given. Fronts that come as one are
    /// of the strongest charge among them.
    pub charge: u64,
    /// When it came, by [`Blast::now`]; infinite if it did not.
    pub came: f32,
    /// The way it was going then, a metre long.
    pub way: [f32; 3],
    /// The highest pressure since, Pa, and the push of all of it, Pa·s: over
    /// the outside's, and over what it found there if that was under pressure.
    pub peak: f32,
    pub push: f32,
    /// The fastest its air went since, m/s.
    pub gust: f32,
}

impl Front {
    pub const NONE: Self = Self {
        charge: 0,
        came: f32::INFINITY,
        way: [0.0; 3],
        peak: 0.0,
        push: 0.0,
        gust: 0.0,
    };
}

/// The pressure of some air over the outside's, Pa, and its speed.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Moment {
    over: f32,
    speed: [f32; 3],
}

impl Moment {
    const OUTSIDE: Self = Self {
        over: 0.0,
        speed: [0.0; 3],
    };

    fn of(gas: &Gas) -> Self {
        Self {
            over: gas.over(),
            speed: gas.speed,
        }
    }
}

/// What a blast has done in one spot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Felt {
    /// The last front that came, the one before it, and how many have.
    pub front: Front,
    pub before: Front,
    pub fronts: u32,
    /// When it was first and last under pressure, and how much as it came.
    first: f32,
    last: f32,
    half: f32,
    /// What the front found there: pressure, and the air's speed.
    found: f32,
    drift: [f32; 3],
    /// Charges, a bit each: those that have been here; those of them whose
    /// front has not been worth telling of; those that came with the last
    /// front; and those that have come to a cell beside this one.
    had: u64,
    owes: u64,
    with: u64,
    awaits: u64,
    /// When the latest was awaited, and when it came.
    since: f32,
    carried: f32,
    /// The lowest pressure since then, and the air's speed at it.
    least: f32,
    slack: [f32; 3],
    /// The air there as it was last felt, and the time before.
    is: Moment,
    was: Moment,
    /// The push a cubic metre there has ever had from the pressure about it,
    /// N·s, and a square metre from the wind, before what its shape makes of
    /// it.
    pub heave: [f64; 3],
    pub wind: [f64; 3],
    /// The push a square metre of solid there has ever had, less what it was
    /// drawn by, N·s.
    pub pressed: f64,
    /// The fastest its air went since that was last read, m/s.
    fastest: f32,
}

impl Felt {
    pub const NOTHING: Self = Self {
        front: Front::NONE,
        before: Front::NONE,
        fronts: 0,
        first: f32::NEG_INFINITY,
        last: f32::NEG_INFINITY,
        half: 0.0,
        found: 0.0,
        drift: [0.0; 3],
        had: 0,
        owes: 0,
        with: 0,
        awaits: 0,
        since: f32::NEG_INFINITY,
        carried: f32::NEG_INFINITY,
        least: 0.0,
        slack: [0.0; 3],
        is: Moment::OUTSIDE,
        was: Moment::OUTSIDE,
        heave: [0.0; 3],
        wind: [0.0; 3],
        pressed: 0.0,
        fastest: 0.0,
    };

    /// Has it look out for charges that came to a cell beside it, before which
    /// its air was as `then` says. One that was
    /// awaited or came more than `follows` seconds ago, and was too weak to come
    /// or to be told of, has no part in what they do.
    fn await_from(&mut self, charges: u64, then: Moment, now: f32, follows: f32) {
        let charges = charges & !self.had;
        if charges != 0 && now - self.since > follows {
            self.awaits = 0;
        }
        let new = charges & !self.awaits;
        if new != 0 {
            if self.awaits == 0 && (self.owes == 0 || now - self.carried >= follows) {
                (self.least, self.slack) = (then.over, then.speed);
            }
            self.awaits |= new;
            self.since = now;
        }
    }

    /// The charges whose front it had last.
    fn latest(&self) -> u64 {
        if self.owes == 0 {
            self.with
        } else {
            self.owes
        }
    }

    /// Says which charges have come to it by now. One takes at most `follows`
    /// seconds from the cell beside.
    fn arrive(&mut self, now: f32, follows: f32, charges: &Charges) -> u64 {
        if self.awaits | self.owes == 0 {
            return 0;
        }
        let Moment { over, speed } = self.is;
        let mut came = 0;
        let rises = now - self.first < RISES && over - self.found >= self.front.peak;
        if rises {
            // Fronts that come within one rise are one.
            (came, self.awaits) = (self.awaits, 0);
            self.with |= came;
            self.front.charge = charges.strongest(self.with);
        } else {
            if over < self.least {
                (self.least, self.slack) = (over, speed);
            }
            if self.awaits != 0 && over > self.least + CARRIES {
                (came, self.awaits) = (self.awaits, 0);
                if now - self.carried >= follows {
                    self.owes = 0;
                }
                self.owes |= came;
                self.carried = now;
            } else if self.had != 0 && now - self.since > follows {
                self.awaits = 0;
            }
            self.come(over, now, follows, charges);
        }
        self.had |= came;
        came
    }

    /// Follows its air for a step, and says which charges have come to it in
    /// that.
    fn feel(&mut self, gas: &Gas, now: f32, dt: f32, follows: f32, charges: &Charges) -> u64 {
        let over = gas.over();
        let [x, y, z] = gas.speed;
        let speed = (x * x + y * y + z * z).sqrt();
        self.was = std::mem::replace(&mut self.is, Moment::of(gas));
        let came = self.arrive(now, follows, charges);
        self.press(over, now);
        self.front.push += (over - self.found).max(0.0) * dt;
        self.front.gust = self.front.gust.max(speed);
        self.fastest = self.fastest.max(speed);
        self.pressed += f64::from(over * dt);
        let wind = f64::from(0.5 * gas.density * speed * dt);
        for (sum, along) in self.wind.iter_mut().zip(gas.speed) {
            *sum += wind * f64::from(along);
        }
        came
    }

    /// Takes down the pressure there is now, as that of its front.
    fn press(&mut self, over: f32, now: f32) {
        if over > COMES {
            self.last = now;
            let more = over - self.found;
            if now - self.first < RISES && more > self.front.peak {
                if more > 2.0 * self.half {
                    (self.front.came, self.half) = (now, more);
                }
                let [x, y, z] = [0, 1, 2].map(|k| self.is.speed[k] - self.drift[k]);
                let fast = (x * x + y * y + z * z).sqrt().max(1.0e-9);
                self.front.way = [x, y, z].map(|along| along / fast);
            }
            self.front.peak = self.front.peak.max(more);
        }
    }

    /// Begins the front of what has come, once it is worth telling of.
    fn come(&mut self, over: f32, now: f32, follows: f32, charges: &Charges) {
        let found = if self.least > COMES { self.least } else { 0.0 };
        // While another is awaited, a rise is not of one that came long ago.
        let soon = now - self.carried < follows || self.awaits == 0 && now - self.last > APART;
        if self.owes == 0 || !soon || over <= found + COMES {
            return;
        }
        if self.fronts > 0 {
            self.before = self.front;
            self.drift = self.slack;
        }
        self.fronts += 1;
        self.with = std::mem::take(&mut self.owes);
        self.front = Front {
            charge: charges.strongest(self.with),
            came: now,
            ..Front::NONE
        };
        (self.first, self.found, self.half) = (now, found, over - found);
    }
}

/// The charges that went off last: the number each was given, and its joules.
#[derive(Debug, Clone)]
struct Charges {
    known: [(u64, f64); CHARGES as usize],
    next: u32,
}

impl Charges {
    /// The number of the strongest of some.
    fn strongest(&self, some: u64) -> u64 {
        (0..CHARGES)
            .filter(|bit| some >> bit & 1 != 0)
            .map(|bit| self.known[bit as usize])
            .fold((0, f64::NEG_INFINITY), |most, one| {
                if one.1 > most.1 {
                    one
                } else {
                    most
                }
            })
            .0
    }
}

/// Joules and kilograms, since the blast began.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Account {
    /// What charges put in.
    pub joules: f64,
    pub mass: f64,
    /// What went out past the place's edge, or came to rest in still air, more
    /// than came in.
    pub joules_left: f64,
    pub mass_left: f64,
    /// What cooled.
    pub joules_cooled: f64,
}

/// What the air pressed off some cells' walls, as [`Blast::gave`] has it, and on
/// what is one piece: its kind, the axis and N.
#[derive(Debug, Default)]
struct Pressed {
    gave: Vec<([usize; 3], usize, usize, f64)>,
    leans: Vec<(u8, usize, f64)>,
}

/// What some cells came to as a step ended.
#[derive(Debug, Default)]
struct Settled {
    rate: f64,
    /// Those that charges came to, and which.
    came: Vec<(u32, u64)>,
}

/// The air of a place while blasts run through it.
#[derive(Debug, Clone)]
pub struct Blast {
    voxels: Voxels,
    pockets: Arc<Pockets>,
    ways: Ways,
    /// The kinds that are one piece each.
    pieces: BTreeMap<u8, Stands>,
    net: Net,
    /// Whether all is as still as before any blast.
    calm: bool,
    awake: Vec<u32>,
    /// Which cells the front came to in a step.
    roused: Vec<u32>,
    /// Walls that gave way and are still in the air's way: their first voxel,
    /// the side of the air it was on, how many go and how fast.
    gave: Vec<([usize; 3], usize, usize, f64)>,
    /// Pieces that did, and how fast they go.
    goes: Vec<(u8, [f32; 3])>,
    /// Cells whose voxels changed since they were read, and kinds of voxel that
    /// do something else since.
    touched: Vec<u32>,
    other: Vec<u8>,
    /// Cells that were read again without those about them.
    alone: Vec<u32>,
    /// Which cells have changed, or their walls, since [`Self::lay`].
    bare: Vec<bool>,
    charges: Charges,
    /// Cells that charges came to in a step, and which.
    came: Vec<(u32, u64)>,
    broken: Vec<Broken>,
    burst: Vec<Burst>,
    account: Account,
    now: f64,
    /// Seconds of its step that a cell would at most stand, inverted.
    rate: f64,
    /// Seconds for which walls are yet to be pressed on.
    pressing: f64,
    steps: u32,
    /// Those taken before all was last at rest: a blast always starts alike.
    before: u32,
    looked: f64,
    glowed: f64,
    opened: f64,
    whole: f64,
    rested: f64,
    /// The seconds in which pressure that is shut in goes down to a third.
    cools: f64,
}

/// Standard doorway width in metres that `voxel-pockets` throat parting keeps
/// separated regardless of fine voxel size.
const DOORWAY_METRES: f64 = 1.0;

impl Blast {
    /// The still air of `voxels`, which are `edge` metres wide, in cells of
    /// `side` voxels: some 0.5 m for a charge of a kilogram.
    pub fn new(voxels: Voxels, side: usize, edge: f64) -> Self {
        let widest = ((DOORWAY_METRES * 0.5 / edge).ceil() as usize)
            .clamp(voxel_pockets::DEFAULT_WIDEST.min(side), side);
        let pockets = Arc::new(Pockets::read_with_widest(&voxels, side, widest));
        Self::of(voxels, pockets, edge)
    }

    /// The same where the cells of just these voxels have been read before.
    pub fn of(voxels: Voxels, pockets: Arc<Pockets>, edge: f64) -> Self {
        let bare = vec![true; pockets.cell_count()];
        Self {
            pockets,
            voxels,
            ways: Ways::new(),
            pieces: BTreeMap::new(),
            net: Net::new(edge),
            calm: true,
            awake: Vec::new(),
            roused: Vec::new(),
            gave: Vec::new(),
            goes: Vec::new(),
            touched: Vec::new(),
            other: Vec::new(),
            alone: Vec::new(),
            bare,
            charges: Charges {
                known: [(0, 0.0); CHARGES as usize],
                next: 0,
            },
            came: Vec::new(),
            broken: Vec::new(),
            burst: Vec::new(),
            account: Account::default(),
            now: 0.0,
            rate: 0.0,
            pressing: 0.0,
            steps: 0,
            before: 0,
            looked: 0.0,
            glowed: 0.0,
            opened: 0.0,
            whole: 0.0,
            rested: 0.0,
            cools: 2.0,
        }
    }

    /// Says what a kind of voxel stands, for walls the blast comes to from now.
    pub fn set_holds(&mut self, kind: u8, holds: Holds) {
        let way = match holds.breaks() {
            true => Way::Breaks(holds),
            false => Way::Stays,
        };
        self.set_way(kind, way);
    }

    /// Says what a kind of voxel does as it is pressed on.
    fn set_way(&mut self, kind: u8, way: Way) {
        let was = std::mem::replace(&mut self.ways.kinds[usize::from(kind)], way);
        if was != way {
            self.other.push(kind);
        }
    }

    /// Has the walls of kinds that stand something else now be found again. The
    /// air that stirs knows its own already.
    fn find_others(&mut self) {
        let kinds = std::mem::take(&mut self.other);
        if kinds.is_empty() {
            return;
        }
        let cells = self.cells_with(&kinds).into_iter();
        let near = cells.flat_map(|cell| self.about(cell).chain([cell]));
        let near: BTreeSet<u32> = near.collect();
        for cell in &near {
            self.bare[*cell as usize] = true;
        }
        let still = |slot: &u32| !self.net.stirs[*slot as usize];
        let still: Vec<u32> = self.slots_in(near).into_iter().filter(still).collect();
        self.net.unlay(&self.voxels, &still);
    }

    /// The cells with solid voxels of some kinds.
    fn cells_with(&self, kinds: &[u8]) -> Vec<u32> {
        let has = |cell: &u32| {
            let mut parts = self.pockets.parts(*cell).iter();
            parts.any(|part| kinds.contains(&part.material))
        };
        let cells: Vec<u32> = (0..self.pockets.cell_count() as u32).collect();
        let found = crew::build(&cells, 4 * TOGETHER, |cell| has(cell).then_some(*cell));
        found.into_iter().flatten().collect()
    }

    /// The solid voxels of a kind.
    fn voxels_of(&self, kind: u8) -> Vec<[usize; 3]> {
        let side = self.pockets.side();
        let cells = self.cells_with(&[kind]).into_iter();
        let voxels = cells.flat_map(|cell| {
            let corner = self.pockets.cell_place(cell).map(|along| along * side);
            (0..side.pow(3)).map(move |at| {
                let past = [at % side, at / side % side, at / (side * side)];
                [0, 1, 2].map(|k| corner[k] + past[k])
            })
        });
        let own = |at: &[usize; 3]| self.voxels.get(*at) == kind && !self.is_water(*at);
        voxels.filter(own).collect()
    }

    /// The slots of the air in some cells.
    fn slots_in(&self, cells: impl IntoIterator<Item = u32>) -> Vec<u32> {
        let nodes = cells.into_iter().flat_map(|cell| {
            let count = self.pockets.pockets(cell).len() as u16;
            (0..count).map(move |index| Node { cell, index })
        });
        nodes.filter_map(|node| self.net.slot(node)).collect()
    }

    /// Finds the links and walls of all air before a front comes to it, if the
    /// place is not too wide. Without it they are found as it does.
    pub fn lay(&mut self) {
        self.take_over();
        if !self.calm || self.pockets.totals().pockets > LAID {
            return;
        }
        let bare = self.bare.iter_mut().enumerate();
        let bare = bare.filter_map(|(cell, bare)| std::mem::take(bare).then_some(cell as u32));
        // What is near in the place is near in memory.
        let mut cells: Vec<u32> = bare.collect();
        let block = |cell: &u32| self.pockets.cell_place(*cell).map(|along| along / BLOCK);
        cells.sort_by_cached_key(|cell| (block(cell), *cell));
        let mut slots = Vec::new();
        for cell in cells {
            for index in 0..self.pockets.pockets(cell).len() as u16 {
                slots.push(self.net.slot_for(&self.pockets, Node { cell, index }));
            }
        }
        slots.retain(|slot| !self.net.airs[*slot as usize].laid);
        self.wire(&slots);
    }

    fn wire(&mut self, slots: &[u32]) {
        self.net
            .wire(&self.pockets, &self.voxels, &self.ways, slots);
    }

    /// Has water stand in these voxels and in no others, where there is no
    /// solid. A front does not go into it, and a wall that stands before it
    /// breaks as one before air does.
    pub fn set_water(&mut self, under: &[[usize; 3]]) {
        let stands = |at: &[usize; 3]| self.voxels.is_air(*at) || self.is_water(*at);
        let under = crew::build(under, TOGETHER, |at| {
            stands(at).then(|| self.voxels.index(*at))
        });
        let mut now: Vec<usize> = under.into_iter().flatten().collect();
        crew::sort(&mut now);
        now.dedup();
        let was = std::mem::take(&mut self.ways.water);
        let without = |some: &[usize], others: &[usize], kind: u8| {
            let only = crew::build(some, TOGETHER, |at| {
                others.binary_search(at).is_err().then_some((*at, kind))
            });
            only.into_iter().flatten().collect::<Vec<_>>()
        };
        let changed = [without(&was, &now, AIR), without(&now, &was, WATER)].concat();
        self.ways.water = now;
        let mut touched = Vec::new();
        for (index, kind) in changed {
            touched.push(self.write(self.voxels.place(index), kind));
        }
        self.touched.extend(touched);
    }

    pub fn is_water(&self, at: [usize; 3]) -> bool {
        self.ways.is_water(&self.voxels, at)
    }

    /// Writes a voxel and says which cell it is in.
    fn write(&mut self, at: [usize; 3], kind: u8) -> u32 {
        self.voxels.set(at, kind);
        let cell = at.map(|along| along / self.pockets.side());
        self.pockets.cell_at(cell)
    }

    /// Says that all voxels of a kind are one piece, or are none.
    pub fn set_piece(&mut self, kind: u8, piece: Option<Piece>) {
        match piece {
            Some(piece) => {
                self.set_way(kind, Way::Goes);
                (self.pieces.entry(kind))
                    .and_modify(|stands| stands.piece = piece)
                    .or_insert(Stands::new(piece));
            }
            None => {
                self.set_way(kind, Way::Stays);
                self.pieces.remove(&kind);
            }
        }
    }

    pub fn voxels(&self) -> &Voxels {
        &self.voxels
    }

    pub fn pockets(&self) -> &Pockets {
        &self.pockets
    }

    /// Simulated seconds since the place was read.
    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn account(&self) -> Account {
        self.account
    }

    /// Whether nothing stirs and no room is under pressure.
    pub fn rests(&self) -> bool {
        self.calm
    }

    /// Cells that stir, and all that a blast came to.
    pub fn cells(&self) -> [usize; 2] {
        [self.awake.len(), self.net.reached.len()]
    }

    /// The bytes of the place's voxels and what is known of them, and about
    /// those of the cells kept.
    pub fn bytes(&self) -> usize {
        self.voxels.materials().len() + self.pockets.totals().bytes + self.net.airs.len() * NEARLY
    }

    /// Steps taken so far.
    pub fn steps(&self) -> u32 {
        self.steps
    }

    /// The voxels that broke since this was last asked.
    pub fn take_broken(&mut self) -> Vec<Broken> {
        std::mem::take(&mut self.broken)
    }

    /// The pieces that gave way since this was last asked.
    pub fn take_burst(&mut self) -> Vec<Burst> {
        std::mem::take(&mut self.burst)
    }

    /// Metres along the side of its cells.
    pub fn cell(&self) -> f64 {
        self.net.edge * self.pockets.side() as f64
    }

    /// Sets off a charge of so many joules in the air at a place, in fine
    /// voxels. Fronts of it are told of by `number`. Says whether there was any
    /// air.
    pub fn charge(&mut self, at: [f64; 3], joules: f64, number: u64) -> bool {
        self.take_over();
        let size = self.voxels.size();
        let voxel = [0, 1, 2].map(|k| (at[k].max(0.0) as usize).min(size[k] - 1));
        let Some(first) = self.pockets.pocket_at(voxel) else {
            return false;
        };
        if self.rests() {
            (self.now, self.looked, self.glowed) = (0.0, 0.0, 0.0);
            (self.opened, self.whole, self.rested) = (0.0, 0.0, 0.0);
            (self.calm, self.before) = (false, self.steps);
            self.pressing = 0.0;
        }
        let room = (GAMMA - 1.0) * joules / FIERCEST;
        let least = 1.3 * self.pockets.side() as f64;
        let reach = (0.75 / std::f64::consts::PI * room).cbrt() / self.net.edge;
        let reach = reach.max(least);
        // The air about it that it is open to.
        let (mut ball, mut next) = (vec![first], 0);
        while next < ball.len() {
            let node = ball[next];
            next += 1;
            for opening in self.pockets.openings_of(node.cell) {
                let other = match [opening.low, opening.high] {
                    [Some(low), Some(high)] if low == node => high,
                    [Some(low), Some(high)] if high == node => low,
                    _ => continue,
                };
                let middle = self.pockets.pockets(other.cell)[usize::from(other.index)].middle;
                let off = [0, 1, 2].map(|k| f64::from(middle[k]) - at[k]);
                let near = off.iter().map(|along| along * along).sum::<f64>() < reach * reach;
                if near && !ball.contains(&other) {
                    ball.push(other);
                }
            }
        }
        let slots: Vec<u32> = (ball.iter())
            .map(|node| self.net.slot_for(&self.pockets, *node))
            .collect();
        self.rouse(slots.clone());
        let rooms = |net: &Net| -> f64 { slots.iter().map(|s| net.airs[*s as usize].room).sum() };
        let all = rooms(&self.net);
        for &slot in &slots {
            let amounts = &mut self.net.states[slot as usize].amounts;
            amounts[0] += joules / TNT / all;
            amounts[4] += joules / all;
        }
        // It has a number that no cell knows of.
        let which = 1 << self.charges.next;
        self.charges.known[self.charges.next as usize] = (number, joules);
        self.charges.next = (self.charges.next + 1) % CHARGES;
        for felt in &mut self.net.felt {
            for known in [
                &mut felt.had,
                &mut felt.owes,
                &mut felt.with,
                &mut felt.awaits,
            ] {
                *known &= !which;
            }
        }
        let follows = self.follows();
        for &slot in &slots {
            let slot = slot as usize;
            let then = Moment::of(&self.net.gas[slot]);
            self.net.felt[slot].await_from(which, then, self.now as f32, follows);
            self.net.gas[slot] = Gas::of(&self.net.states[slot].amounts);
        }
        if self.awake.len() == slots.len() {
            self.glowed = self.now;
        }
        self.account.joules += joules;
        self.account.mass += joules / TNT;
        self.pace();
        true
    }

    /// Wakes cells, with all they open to and their walls.
    fn rouse(&mut self, mut slots: Vec<u32>) {
        slots.sort_unstable();
        slots.dedup();
        slots.retain(|slot| !self.net.stirs[*slot as usize]);
        for &slot in &slots {
            self.net.airs[slot as usize].stirred = self.now;
            self.net.wake(slot, true);
            let then = Moment::of(&self.net.gas[slot as usize]);
            let felt = &mut self.net.felt[slot as usize];
            (felt.is, felt.was) = (then, then);
        }
        self.awake.extend(&slots);
        slots.retain(|slot| !self.net.airs[*slot as usize].laid);
        self.wire(&slots);
    }

    /// Finds how long a step may be.
    fn pace(&mut self) {
        let rates = self.awake.iter().map(|slot| *slot as usize);
        let rates = rates.map(|slot| rate(&self.net.shapes[slot], &self.net.gas[slot]));
        self.rate = rates.fold(0.0, f64::max);
    }

    /// Runs the air on.
    pub fn run(&mut self, seconds: f64) {
        self.take_over();
        let until = self.now + seconds;
        while !self.awake.is_empty() && until - self.now > 1.0e-9 {
            let left = until - self.now;
            let steps = (left * self.rate / COURANT).ceil().max(1.0);
            self.step(left / steps);
        }
        self.now = until;
        if self.awake.is_empty() && !self.alone.is_empty() {
            self.read(Vec::new(), true);
        }
        if !self.calm && self.awake.is_empty() {
            let goes = self.cools_by(self.now);
            self.cool(goes);
            if self.net.reached.iter().any(|slot| self.presses(*slot)) {
                self.rested = self.now;
            } else if self.now - self.rested > REMEMBERS {
                self.calm = true;
                if self.net.airs.len() > LAID {
                    self.net = Net::new(self.net.edge);
                    self.bare.fill(true);
                }
                self.net.calm();
            }
        }
    }

    fn step(&mut self, dt: f64) {
        self.now += dt;
        self.steps = self.steps.wrapping_add(1);
        // Now one way, now the other, so that no axis is always the first.
        let steps = self.steps.wrapping_sub(self.before);
        let [axes @ .., last] = ORDERS[steps as usize % ORDERS.len()];
        for axis in axes {
            self.flow(axis, dt);
            self.gain(axis, dt, false);
        }
        self.flow(last, dt);
        let settled = self.gain(last, dt, true);
        self.settle(settled, dt);
        self.pressing += dt;
        if steps.is_multiple_of(PRESSES) {
            let time = std::mem::take(&mut self.pressing);
            self.press(time);
        }
        let opens = (OPENS[0] * self.cell()).max(OPENS[1]);
        if !(self.gave.is_empty() && self.goes.is_empty()) && self.now - self.opened >= opens {
            self.opened = self.now;
            self.give_way();
        }
        if !self.alone.is_empty() && self.now - self.whole >= WHOLE * opens {
            self.read(Vec::new(), true);
        }
        if steps.is_multiple_of(LOOKS) {
            self.look();
        }
    }

    /// Finds what crosses the openings on an axis in a step, and wakes what it
    /// comes to.
    fn flow(&mut self, axis: usize, dt: f64) {
        let run = (dt / self.cell()) as f32;
        let many = (MANY.0 * (MANY.1 / self.cell()).max(1.0)) as f32;
        let more = (self.awake.len() as f32 / many - 1.0).max(0.0);
        let wakes = WAKES[0] * (4.0 * more).exp2();
        let dt = dt as f32;
        let gas = &self.net.gas;
        let spans = &mut self.net.spans[axis];
        let mouths = spans.mouths();
        let halves = spans.halves(&self.net.stirs);
        let Spans {
            links,
            all,
            flux,
            rooms,
            busy,
            ..
        } = spans;
        let flows = (flux.chunks_mut(TOGETHER)).zip(rooms.chunks_mut(TOGETHER));
        let flows = all.chunks(TOGETHER).zip(flows);
        on_busy(flows, busy, |_, (spans, (flows, rooms))| {
            cross_all(gas, axis, run, dt, spans, flows, rooms);
        });
        // Before a hole the air past the edge moves too.
        for id in mouths {
            let which = id as usize;
            let (span, flow) = (&all[which], &mut flux[which]);
            let link = links[which].as_mut().expect("a link in use");
            let mouth = link.mouth.as_mut().expect("one with a mouth");
            if span.area == 0.0 {
                continue;
            }
            let mut before = OUTSIDE;
            before.speed[axis] = *mouth;
            let row = span.row.map(|slot| &gas[slot as usize]);
            let row = match link.low == BEYOND {
                true => [&before, &before, row[2], row[3]],
                false => [row[0], row[1], &before, &before],
            };
            let out = cross(&Rows::of(axis, [row; LANES]), run);
            let over = out.over.0[0];
            let was = std::mem::replace(flow, out.through(axis, Lanes([span.area * dt; LANES]))[0]);
            rooms[which] += f64::from(flow.0[6]) - f64::from(was.0[6]);
            // The air before a hole, as deep as a cell, is pushed on; what comes
            // in is drawn from all about.
            let out = if link.low == BEYOND { -1.0 } else { 1.0 };
            let drawn = (-out * *mouth).max(0.0);
            let push = over / OUTSIDE.density + 0.5 * drawn * drawn;
            *mouth += out * push * run;
        }
        // Air at rest is woken, or takes in what is too weak.
        for (id, low) in &halves {
            let (span, flow) = (&all[*id as usize], &flux[*id as usize].0);
            let still = if *low { span.row[2] } else { span.row[1] };
            let much = span.area * dt;
            let (over, speed) = (flow[5] / much, flow[6] / much);
            let pressed = (over - gas[still as usize].over()).abs();
            let blows = more == 0.0 && speed.abs() > WAKES[1];
            if still != BEYOND && (pressed > wakes || blows) {
                self.roused.push(still);
            }
        }
        let roused = std::mem::take(&mut self.roused);
        self.rouse(roused);
        let spans = &self.net.spans[axis];
        for (id, low) in halves {
            let (span, flow) = (&spans.all[id as usize], &spans.flux[id as usize].0);
            let (still, way) = if low {
                (span.row[2], 1.0)
            } else {
                (span.row[1], -1.0)
            };
            if !self.net.stirs[still as usize] {
                self.account.mass_left += way * f64::from(flow[0]);
                self.account.joules_left += way * f64::from(flow[4]);
            }
        }
    }

    /// Gives the cells what crossed to them along an axis, and what their walls
    /// on it press. If that `ends` the step, walls still the air too, and what
    /// each cell feels is taken down.
    fn gain(&mut self, axis: usize, dt: f64, ends: bool) -> Vec<Settled> {
        let short = dt as f32;
        let (now, follows) = (self.now as f32, self.follows());
        let [low, high] = [side(axis, false), side(axis, true)];
        let charges = &self.charges;
        let Net {
            gas,
            states,
            shapes,
            presses,
            felt,
            spans,
            stirs,
            busy,
            ..
        } = &mut self.net;
        let Spans {
            ends: sides,
            flux,
            next,
            ..
        } = &spans[axis];
        let cells = (gas.chunks_mut(TOGETHER))
            .zip(states.chunks_mut(TOGETHER))
            .zip((presses.chunks_mut(TOGETHER)).zip(felt.chunks_mut(TOGETHER)));
        let knows = (stirs.chunks(TOGETHER))
            .zip(shapes.chunks(TOGETHER))
            .zip(sides.chunks(TOGETHER));
        on_busy(cells.zip(knows), busy, |block, (cells, knows)| {
            let ((gas, states), (presses, felt)) = cells;
            let mut settled = Settled::default();
            let ((stirs, shapes), sides) = knows;
            for (at, _) in stirs.iter().enumerate().filter(|(_, stirs)| **stirs) {
                let (gas, state) = (&mut gas[at], &mut states[at]);
                let (shape, presses) = (&shapes[at], &mut presses[at]);
                let comes = Spans::sum(&sides[at], false, flux, next);
                let goes = Spans::sum(&sides[at], true, flux, next);
                let mut gains: [f32; 6] = std::array::from_fn(|k| comes[k] - goes[k]);
                let (over, speed) = (gas.over(), gas.speed[axis]);
                let mut force = over * shape.lean[axis];
                if shape.wall[low] > 0.0 {
                    presses[low] = gas.against(-speed);
                    force += presses[low] * shape.wall[low];
                }
                if shape.wall[high] > 0.0 {
                    presses[high] = gas.against(speed);
                    force -= presses[high] * shape.wall[high];
                }
                gains[1 + axis] += force * short;
                gains[5] += force * short;
                for (amount, gain) in state.amounts.iter_mut().zip(gains) {
                    *amount += f64::from(gain) * shape.thinned;
                }
                state.heave[axis] += f64::from(gains[5]) * shape.thinned;
                if ends {
                    // Walls still the air beside them. What it loses is heat.
                    let stills = 0.5 * TAKES * OUTSIDE.sound * shape.walled;
                    let keeps = (f64::from(stills) * shape.thinned + EDDIES) * dt;
                    for along in &mut state.amounts[1..4] {
                        *along *= 1.0 - keeps.min(0.5);
                    }
                }
                *gas = Gas::of(&state.amounts);
                if ends {
                    let came = felt[at].feel(gas, now, short, follows, charges);
                    if came != 0 {
                        let slot = (block * TOGETHER + at) as u32;
                        settled.came.push((slot, came));
                    }
                    settled.rate = settled.rate.max(rate(shape, gas));
                }
            }
            settled
        })
    }

    /// Ends a step with what its cells came to.
    fn settle(&mut self, settled: Vec<Settled>, dt: f64) {
        let (short, follows) = (dt as f32, self.follows());
        self.rate = 0.0;
        for settled in settled {
            self.rate = self.rate.max(settled.rate);
            self.came.extend(settled.came);
        }
        // A front can turn a corner in one step: its charge goes as far.
        while let Some((slot, came)) = self.came.pop() {
            for beside in self.net.beside(slot) {
                let felt = &mut self.net.felt[beside as usize];
                let (awaited, fronts) = (felt.awaits, felt.fronts);
                felt.await_from(came, felt.was, self.now as f32, follows);
                if felt.awaits != awaited && self.net.stirs[beside as usize] {
                    let came = felt.arrive(self.now as f32, follows, &self.charges);
                    felt.press(felt.is.over, self.now as f32);
                    if felt.fronts != fronts {
                        felt.front.push = (felt.is.over - felt.found).max(0.0) * short;
                    }
                    if came != 0 {
                        self.came.push((beside, came));
                    }
                }
            }
        }
    }

    /// Presses on the walls for a while as the air does now.
    fn press(&mut self, dt: f64) {
        let net = &mut self.net;
        let mut airs = std::mem::take(&mut net.airs);
        let mut heeds = std::mem::take(&mut net.heeds);
        let own = &*net;
        let cells = (airs.chunks_mut(TOGETHER)).zip(heeds.chunks_mut(TOGETHER));
        let felt = (own.presses.chunks(TOGETHER)).zip(own.stirs.chunks(TOGETHER));
        let pressed = on_busy(
            cells.zip(felt),
            &own.busy,
            |_, (cells, (presses, stirs))| {
                let (airs, heeds) = cells;
                let mut pressed = Pressed::default();
                let cells = airs.iter_mut().zip(heeds).zip(presses.iter().zip(stirs));
                for ((air, heeds), (presses, stirs)) in cells {
                    let mut felt = presses.iter().zip(&*heeds);
                    if !stirs || felt.all(|(over, heeds)| over.abs() < *heeds) {
                        continue;
                    }
                    for leans in &air.leans {
                        let push = f64::from(presses[leans.side] * leans.area);
                        let push = if leans.side % 2 == 1 { push } else { -push };
                        pressed.leans.push((leans.kind, leans.side / 2, push));
                    }
                    for wall in &mut air.walls {
                        // What presses from behind is that air's to look at.
                        if presses[wall.side].abs() < wall.heeds() {
                            continue;
                        }
                        let behind = wall.behind.and_then(|node| own.slot(node));
                        let behind = behind.map_or(0.0, |slot| own.gas[slot as usize].over());
                        let side = wall.side;
                        let push = f64::from(presses[side] - behind);
                        wall.press(push, dt, |voxel, layers, speed| {
                            pressed.gave.push((voxel, side, layers, speed));
                        });
                    }
                    *heeds = air.heeds();
                }
                pressed
            },
        );
        (net.airs, net.heeds) = (airs, heeds);
        for pressed in pressed {
            self.gave.extend(pressed.gave);
            for (kind, axis, push) in pressed.leans {
                if let Some(stands) = self.pieces.get_mut(&kind) {
                    stands.force[axis] += push;
                }
            }
        }
        for (kind, stands) in &mut self.pieces {
            if let Some(speed) = stands.press(dt) {
                self.goes.push((*kind, speed));
            }
        }
    }

    /// The seconds that a front takes at most from one cell to the next.
    fn follows(&self) -> f32 {
        (FOLLOWS * self.cell() / f64::from(OUTSIDE.sound)) as f32
    }

    /// Takes out the walls that gave way.
    fn give_way(&mut self) {
        let mut touched = Vec::new();
        for (voxel, side, layers, speed) in std::mem::take(&mut self.gave) {
            let (axis, high) = (side / 2, side % 2 == 1);
            let mut way = [0.0; 3];
            way[axis] = if high { speed as f32 } else { -speed as f32 };
            for layer in 0..layers {
                let mut at = voxel;
                at[axis] = if high {
                    voxel[axis] + layer
                } else {
                    voxel[axis] - layer
                };
                let kind = self.voxels.get(at);
                if self.voxels.set(at, AIR) {
                    self.broken.push(Broken {
                        voxel: at,
                        kind,
                        speed: way,
                        at: self.now,
                    });
                    let cell = at.map(|along| along / self.pockets.side());
                    touched.push(self.pockets.cell_at(cell));
                }
            }
        }
        for (kind, speed) in std::mem::take(&mut self.goes) {
            self.pieces.remove(&kind);
            self.burst.push(Burst {
                kind,
                speed,
                at: self.now,
            });
            let own = self.voxels_of(kind);
            touched.extend(own.into_iter().map(|at| self.write(at, AIR)));
        }
        self.read(touched, false);
    }

    /// Changes voxels of the place while a blast may be running through it, from
    /// when it next runs.
    pub fn change(&mut self, voxels: impl IntoIterator<Item = ([usize; 3], u8)>) {
        let mut touched = Vec::new();
        for (at, kind) in voxels {
            let water = self.ways.water.binary_search(&self.voxels.index(at));
            let dries = water.map(|at| self.ways.water.remove(at)).is_ok();
            if dries || self.voxels.get(at) != kind {
                touched.push(self.write(at, kind));
            }
        }
        self.touched.extend(touched);
    }

    /// Reads what [`Self::change`] and [`Self::set_water`] changed, all at once:
    /// a door that turns is a dozen changes to the same cells.
    fn take_over(&mut self) {
        let touched = std::mem::take(&mut self.touched);
        if !touched.is_empty() {
            self.read(touched, true);
        }
        self.find_others();
    }

    /// Reads cells again whose voxels changed, and gives the air that was in
    /// them to their new pockets. The rooms of those about them can wait until
    /// they are read with all that changes by then.
    fn read(&mut self, mut touched: Vec<u32>, about: bool) {
        if about {
            self.whole = self.now;
            touched.append(&mut self.alone);
        } else {
            self.alone.extend(&touched);
        }
        touched.sort_unstable();
        touched.dedup();
        if touched.is_empty() {
            return;
        }
        // Copies the list of cells if a reader still has the last one.
        let pockets = Arc::make_mut(&mut self.pockets);
        let cells = pockets.to_read_again(touched, about);
        let read = crew::build(&cells, 1, |cell| pockets.read_again(&self.voxels, *cell));
        let change = pockets.put(read);
        let faces = pockets.faces_of(&change);
        let faces = crew::build(&faces, 1, |face| pockets.read_face_again(*face));
        pockets.put_faces(faces);
        let near = change.cells.iter().flat_map(|cell| self.about(*cell));
        let near: BTreeSet<u32> = near.chain(change.cells.iter().copied()).collect();
        for cell in &near {
            self.bare[*cell as usize] = true;
        }
        if self.calm {
            // No air that is worth a share.
            for from in change.pockets.iter().filter_map(|moved| moved.from) {
                self.net.take(&self.voxels, from);
            }
            let near = self.slots_in(near);
            self.net.unlay(&self.voxels, &near);
            return;
        }
        let mut was = HashMap::new();
        let mut shares: BTreeMap<Node, Vec<(Option<Node>, f64)>> = BTreeMap::new();
        for moved in &change.pockets {
            if let Some(from) = moved.from {
                if let Some(air) = self.net.take(&self.voxels, from) {
                    was.insert(from, air);
                }
            }
            if let Some(to) = moved.to {
                (shares.entry(to).or_default()).push((moved.from, f64::from(moved.voxels)));
            }
        }
        self.awake.retain(|slot| self.net.stirs[*slot as usize]);
        let mut wakes = Vec::new();
        for (to, shares) in shares {
            let known = |from: &Option<Node>| from.and_then(|from| was.get(&from));
            let most = (shares.iter())
                .filter(|(from, _)| known(from).is_some())
                .max_by(|one, other| one.1.total_cmp(&other.1));
            let Some((most, _)) = most else {
                continue;
            };
            let felt = known(most).expect("known").felt;
            let all: f64 = shares.iter().map(|(_, voxels)| voxels).sum();
            let mut amounts = [0.0; 5];
            for (from, voxels) in &shares {
                let had = known(from).map_or(OUTSIDE.amounts(), |taken| taken.amounts);
                for (amount, had) in amounts.iter_mut().zip(had) {
                    *amount += had * voxels / all;
                }
            }
            let slot = self.net.slot_for(&self.pockets, to);
            let state = &mut self.net.states[slot as usize];
            (state.amounts, state.heave) = (amounts, felt.heave);
            self.net.gas[slot as usize] = Gas::of(&amounts);
            self.net.felt[slot as usize] = felt;
            // Calm air stays at rest whatever becomes of its walls.
            let stirred = |from: &Option<Node>| known(from).is_some_and(|taken| taken.awake);
            if self.presses(slot) || shares.iter().any(|(from, _)| stirred(from)) {
                wakes.push(slot);
            }
        }
        self.rouse(wakes.clone());
        // What is beside them has other walls and openings now: a way out, it may
        // be, for air that was shut in.
        let read: BTreeSet<u32> = change.cells.iter().copied().collect();
        let near = near.into_iter().filter(|cell| !read.contains(cell));
        let near = self.slots_in(near).into_iter();
        let (beside, calm): (Vec<u32>, Vec<u32>) =
            near.partition(|slot| self.net.stirs[*slot as usize] || self.presses(*slot));
        self.net.unlay(&self.voxels, &calm);
        let (stir, still): (Vec<u32>, Vec<u32>) =
            (beside.iter()).partition(|slot| self.net.stirs[**slot as usize]);
        self.net
            .rewire(&self.pockets, &self.voxels, &self.ways, &stir);
        self.net.unlay(&self.voxels, &still);
        self.rouse(still);
        // Through what has opened come the charges of the other side.
        let follows = self.follows();
        for slot in wakes.into_iter().chain(beside) {
            for beside in self.net.beside(slot) {
                for (from, to) in [(slot, beside), (beside, slot)] {
                    let (from, to) = (from as usize, to as usize);
                    let latest = self.net.felt[from].latest();
                    let then = Moment::of(&self.net.gas[to]);
                    self.net.felt[to].await_from(latest, then, self.now as f32, follows);
                }
            }
        }
        self.pace();
    }

    /// Whether a cell's air is under a pressure that is worth keeping.
    fn presses(&self, slot: u32) -> bool {
        self.net.gas[slot as usize].over().abs() > LEFT
    }

    /// The cells on the sides of one that its walls reach into.
    fn about(&self, cell: u32) -> impl Iterator<Item = u32> + '_ {
        let at = self.pockets.cell_place(cell);
        let dims = self.pockets.dims();
        let reach = (walls::through(self.net.edge) + 1).div_ceil(self.pockets.side());
        (0..3).flat_map(move |axis| {
            let along = at[axis].saturating_sub(reach)..(at[axis] + reach + 1).min(dims[axis]);
            along
                .filter(move |along| *along != at[axis])
                .map(move |along| {
                    let mut next = at;
                    next[axis] = along;
                    self.pockets.cell_at(next)
                })
        })
    }

    /// Cools the air, and lets a cell rest once it has been calm for a while. One
    /// under pressure rests only with all the others: a room whose air goes out
    /// by a window hardly moves itself. So does one at a door: what is one piece
    /// is pressed from both sides.
    fn look(&mut self) {
        let now = self.now;
        let goes = self.cools_by(now);
        let glows = (now - std::mem::replace(&mut self.glowed, now)) / self.cools;
        let net = &mut self.net;
        let cells = (net.gas.chunks_mut(TOGETHER))
            .zip(net.states.chunks_mut(TOGETHER))
            .zip((net.airs.chunks_mut(TOGETHER)).zip(net.stirs.chunks(TOGETHER)));
        let looked = on_busy(cells, &net.busy, |_, ((gas, states), (airs, stirs))| {
            let (mut cooled, mut any) = (0.0, false);
            for (at, _) in stirs.iter().enumerate().filter(|(_, stirs)| **stirs) {
                let (gas, air) = (&mut gas[at], &mut airs[at]);
                let amounts = &mut states[at].amounts;
                cooled += air.room * lose(gas, amounts, goes * f64::from(gas.over()));
                cooled += air.room * glow(gas, amounts, glows);
                let was = std::mem::replace(&mut air.was, gas.pressure);
                if (gas.pressure - was).abs() > RESTS[0]
                    || gas.speed.iter().any(|along| along.abs() > RESTS[1])
                {
                    (air.stirred, any) = (now, true);
                }
            }
            (cooled, any)
        });
        let stirs = looked.iter().any(|(_, any)| *any);
        self.account.joules_cooled += looked.iter().map(|(cooled, _)| cooled).sum::<f64>();
        self.cool(goes);
        if stirs {
            self.rested = now;
        }
        let Self {
            net,
            awake,
            account,
            ..
        } = self;
        awake.retain(|&slot| {
            let (air, gas) = (&net.airs[slot as usize], &net.gas[slot as usize]);
            let calm = now - air.stirred > CALMS && gas.over().abs() < RESTS[0];
            let rests = !stirs || calm && air.leans.is_empty();
            if rests {
                account.joules_left += net.rest(slot, stirs);
            }
            !rests
        });
        if awake.is_empty() {
            net.unbend();
        }
    }

    /// The part of the heat that went since it was last asked.
    fn cools_by(&mut self, now: f64) -> f64 {
        let seconds = now - std::mem::replace(&mut self.looked, now);
        -(-seconds / self.cools).exp_m1()
    }

    /// Takes a part of the heat out of the still air a blast came to that the
    /// pressure over the outside's stands for.
    fn cool(&mut self, part: f64) {
        let net = &mut self.net;
        for slot in &net.reached {
            let at = *slot as usize;
            if !net.stirs[at] {
                let over = f64::from(net.gas[at].over());
                let joules = lose(&mut net.gas[at], &mut net.states[at].amounts, part * over);
                self.account.joules_cooled += net.airs[at].room * joules;
            }
        }
    }

    /// What is left of the fireball of a charge that went off at `from`: the
    /// first voxel of each cell of air that is so many kelvin warmer than
    /// outside and hangs together with the cell there, and the joules that
    /// took. Once a front has left, that is what the charge was. Those of two
    /// charges that touch are one.
    pub fn hot(&self, from: [usize; 3], kelvin: f64) -> Vec<([usize; 3], f64)> {
        let least = 1.0 + kelvin / WARM;
        let warm = |slot: u32| {
            let (air, gas) = (&self.net.airs[slot as usize], &self.net.gas[slot as usize]);
            let cold = f64::from(OUTSIDE.pressure * gas.density / OUTSIDE.density);
            let pressure = f64::from(gas.pressure);
            (pressure > least * cold)
                .then_some((air.first, (pressure - cold) / (GAMMA - 1.0) * air.room))
        };
        let Some(first) = (self.pockets.pocket_at(from)).and_then(|pocket| self.net.slot(pocket))
        else {
            return Vec::new();
        };
        let mut seen = vec![false; self.net.airs.len()];
        for known in [BEYOND, first] {
            seen[known as usize] = true;
        }
        let mut hot: Vec<_> = warm(first).into_iter().collect();
        let mut next = vec![first];
        while let Some(slot) = next.pop() {
            for beside in self.net.beside(slot) {
                if std::mem::replace(&mut seen[beside as usize], true) {
                    continue;
                }
                if let Some(found) = warm(beside) {
                    hot.push(found);
                    next.push(beside);
                }
            }
        }
        hot
    }

    /// Joules and kilograms in the air kept, more than still air has.
    pub fn holds(&self) -> [f64; 2] {
        let still = OUTSIDE.amounts();
        (self.net.reached.iter()).fold([0.0; 2], |[joules, mass], slot| {
            let air = &self.net.airs[*slot as usize];
            let amounts = &self.net.states[*slot as usize].amounts;
            [
                joules + (amounts[4] - still[4]) * air.room,
                mass + (amounts[0] - still[0]) * air.room,
            ]
        })
    }
}

/// Cools air by so many pascals, and gives the joules that a cubic metre lost.
fn lose(gas: &mut Gas, amounts: &mut Amounts, pressure: f64) -> f64 {
    let joules = pressure / (GAMMA - 1.0);
    amounts[4] -= joules;
    *gas = Gas::of(amounts);
    joules
}

/// Takes the heat out of air that glows, the sooner the hotter, in some time by
/// how long that takes. Gives the joules that a cubic metre lost.
fn glow(gas: &mut Gas, amounts: &mut Amounts, time: f64) -> f64 {
    let cold = OUTSIDE.pressure * gas.density / OUTSIDE.density;
    let glows = (gas.pressure / cold).powi(3) - GLOWS.powi(3);
    if glows <= 0.0 {
        return 0.0;
    }
    let goes = -(-time * f64::from(glows)).exp_m1();
    lose(gas, amounts, goes * f64::from(gas.pressure - cold))
}

/// How many times a second a cell is crossed. Air that is little pressed is
/// crossed by sound on one axis after the other, and what runs in it on all of
/// them. A strong front turns as it runs: where it is, sound counts on all too.
fn rate(shape: &Shape, gas: &Gas) -> f64 {
    let ([x, y, z], [u, v, w]) = (shape.wide, gas.speed.map(f32::abs));
    let (most, all) = (x.max(y).max(z), x + y + z);
    let strong = (gas.over() / STRONG).clamp(0.0, 1.0);
    let sound = gas.sound * (most + strong * (all - most));
    f64::from(sound + x * u + y * v + z * w) * shape.thinned
}

/// Finds what crosses openings between cells that all stir, on one axis.
fn cross_all(
    gas: &[Gas],
    axis: usize,
    run: f32,
    dt: f32,
    spans: &[Span],
    flows: &mut [Flux],
    rooms: &mut [f64],
) {
    let few = spans.chunks(LANES).zip(flows.chunks_mut(LANES));
    for ((spans, flows), rooms) in few.zip(rooms.chunks_mut(LANES)) {
        if spans.iter().all(|span| span.area == 0.0) {
            flows.fill(Flux::default());
            continue;
        }
        // The last few are as many again.
        let last = spans.len() - 1;
        let [a, b, c, d] = [
            &spans[0],
            &spans[1.min(last)],
            &spans[2.min(last)],
            &spans[3.min(last)],
        ];
        let row = |span: &Span| {
            let [before, low, high, behind] = span.row;
            [
                &gas[before as usize],
                &gas[low as usize],
                &gas[high as usize],
                &gas[behind as usize],
            ]
        };
        let rows = [row(a), row(b), row(c), row(d)];
        let much = Lanes([a.area, b.area, c.area, d.area]) * dt;
        let out = cross(&Rows::of(axis, rows), run).through(axis, much);
        for ((flow, room), out) in flows.iter_mut().zip(rooms).zip(out) {
            *flow = out;
            *room += f64::from(out.0[6]);
        }
    }
}
