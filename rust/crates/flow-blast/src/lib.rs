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
#[cfg(test)]
mod tests;
mod walls;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use gas::{cross, Gas, Rows, GAMMA, OUTSIDE};
use lanes::LANES;
use net::{side, Link, Net, BEYOND};
pub use readings::{Crossed, Reading, Readings};
use voxel_pockets::{Node, Pockets, Voxels, AIR};
use walls::{Stands, Strains, Ways, WATER};

/// Joules in a kilogram of TNT.
pub const TNT: f64 = 4.2e6;

/// The share of the longest step that is still stable which one takes.
const COURANT: f64 = 0.8;
/// Steps from one look at what has come to rest to the next.
const LOOKS: u32 = 16;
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
const NEARLY: usize = 600;
/// Seconds between two times that walls are taken out, by the metre that a cell
/// is wide, and at least; and how many times as long until the rooms of the
/// cells about them are found again. With twice as many a second charge that
/// follows within a tenth of a second breaks a third more than it should.
const OPENS: [f64; 2] = [0.002, 0.001];
const WHOLE: f64 = 5.0;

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
    /// The push a cubic metre there has ever had from the pressure about it,
    /// N·s, and a square metre from the wind, before what its shape makes of
    /// it.
    pub heave: [f64; 3],
    pub wind: [f64; 3],
    /// The push a square metre of solid there has ever had, less what it was
    /// drawn by, N·s.
    pub pressed: f64,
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
        heave: [0.0; 3],
        wind: [0.0; 3],
        pressed: 0.0,
    };

    /// Has it look out for charges that came to a cell beside it. One that was
    /// awaited or came more than `follows` seconds ago, and was too weak to come
    /// or to be told of, has no part in what they do.
    fn await_from(&mut self, charges: u64, gas: &Gas, now: f32, follows: f32) {
        let charges = charges & !self.had;
        if charges != 0 && now - self.since > follows {
            self.awaits = 0;
        }
        let new = charges & !self.awaits;
        if new != 0 {
            if self.awaits == 0 && (self.owes == 0 || now - self.carried >= follows) {
                (self.least, self.slack) = (gas.over(), gas.speed);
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

    /// Follows its air for a step, and says which charges have come to it in
    /// that. One takes at most `follows` seconds from the cell beside.
    fn feel(&mut self, gas: &Gas, now: f32, dt: f32, follows: f32, charges: &Charges) -> u64 {
        let over = gas.over();
        let [x, y, z] = gas.speed;
        let speed = (x * x + y * y + z * z).sqrt();
        let mut came = 0;
        if self.awaits | self.owes != 0 {
            let rises = now - self.first < RISES && over - self.found >= self.front.peak;
            if rises {
                // Fronts that come within one rise are one.
                (came, self.awaits) = (self.awaits, 0);
                self.with |= came;
                self.front.charge = charges.strongest(self.with);
            } else {
                if over < self.least {
                    (self.least, self.slack) = (over, gas.speed);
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
        }
        if over > COMES {
            self.last = now;
            let more = over - self.found;
            if now - self.first < RISES && more > self.front.peak {
                if more > 2.0 * self.half {
                    (self.front.came, self.half) = (now, more);
                }
                let [x, y, z] = [0, 1, 2].map(|k| gas.speed[k] - self.drift[k]);
                let fast = (x * x + y * y + z * z).sqrt().max(1.0e-9);
                self.front.way = [x, y, z].map(|along| along / fast);
            }
            self.front.peak = self.front.peak.max(more);
        }
        self.front.push += (over - self.found).max(0.0) * dt;
        self.front.gust = self.front.gust.max(speed);
        self.pressed += f64::from(over * dt);
        let wind = f64::from(0.5 * gas.density * speed * dt);
        for (sum, along) in self.wind.iter_mut().zip(gas.speed) {
            *sum += wind * f64::from(along);
        }
        came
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

/// The air of a place while blasts run through it.
#[derive(Debug, Clone)]
pub struct Blast {
    voxels: Voxels,
    pockets: Arc<Pockets>,
    ways: Ways,
    /// The kinds that are one piece each.
    pieces: BTreeMap<u8, Stands>,
    net: Net,
    awake: Vec<u32>,
    /// Which cells the front came to in a step.
    roused: Vec<u32>,
    /// Walls that gave way and are still in the air's way: their first voxel,
    /// the side of the air it was on, how many go and how fast.
    gave: Vec<([usize; 3], usize, usize, f64)>,
    /// Pieces that did, and how fast they go.
    goes: Vec<(u8, [f32; 3])>,
    /// Cells that were read again without those about them.
    alone: Vec<u32>,
    charges: Charges,
    /// Cells that charges came to in a step, and which.
    came: Vec<(u32, u64)>,
    broken: Vec<Broken>,
    burst: Vec<Burst>,
    account: Account,
    now: f64,
    /// Seconds of its step that a cell would at most stand, inverted.
    rate: f64,
    steps: u32,
    looked: f64,
    glowed: f64,
    opened: f64,
    whole: f64,
    rested: f64,
    /// The seconds in which pressure that is shut in goes down to a third.
    cools: f64,
}

impl Blast {
    /// The still air of `voxels`, which are `edge` metres wide, in cells of
    /// `side` voxels: some 0.5 m for a charge of a kilogram.
    pub fn new(voxels: Voxels, side: usize, edge: f64) -> Self {
        Self {
            pockets: Arc::new(Pockets::read(&voxels, side)),
            voxels,
            ways: Ways::new(),
            pieces: BTreeMap::new(),
            net: Net::new(edge),
            awake: Vec::new(),
            roused: Vec::new(),
            gave: Vec::new(),
            goes: Vec::new(),
            alone: Vec::new(),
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
            steps: 0,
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
        self.ways.kinds[usize::from(kind)] = match holds.breaks() {
            true => Way::Breaks(holds),
            false => Way::Stays,
        };
    }

    /// Has water stand in these voxels and in no others, where there is no
    /// solid. A front does not go into it, and a wall that stands before it
    /// breaks as one before air does.
    pub fn set_water(&mut self, under: &[[usize; 3]]) {
        let wet: HashSet<usize> = (under.iter())
            .filter(|at| self.voxels.is_air(**at) || self.is_water(**at))
            .map(|at| self.voxels.index(*at))
            .collect();
        let was = std::mem::replace(&mut self.ways.water, wet);
        let now = &self.ways.water;
        let changed: Vec<_> = (was.difference(now).map(|at| (*at, AIR)))
            .chain(now.difference(&was).map(|at| (*at, WATER)))
            .collect();
        let mut touched = Vec::new();
        for (index, kind) in changed {
            touched.push(self.write(self.voxels.place(index), kind));
        }
        self.read(touched, true);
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
        self.ways.kinds[usize::from(kind)] = Way::Stays;
        match piece {
            Some(piece) => {
                self.ways.kinds[usize::from(kind)] = Way::Goes;
                (self.pieces.entry(kind))
                    .and_modify(|stands| stands.piece = piece)
                    .or_insert(Stands::new(piece));
            }
            None => {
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
        self.awake.is_empty() && self.net.airs.len() == 1
    }

    /// Cells that stir, and that are kept.
    pub fn cells(&self) -> [usize; 2] {
        [self.awake.len(), self.net.slots().count()]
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
        let size = self.voxels.size();
        let voxel = [0, 1, 2].map(|k| (at[k].max(0.0) as usize).min(size[k] - 1));
        let Some(first) = self.pockets.pocket_at(voxel) else {
            return false;
        };
        if self.rests() {
            (self.now, self.looked, self.glowed) = (0.0, 0.0, 0.0);
            (self.opened, self.rested) = (0.0, 0.0);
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
        for &slot in &slots {
            self.rouse(slot);
        }
        let rooms = |net: &Net| -> f64 { slots.iter().map(|s| net.airs[*s as usize].room).sum() };
        let all = rooms(&self.net);
        for &slot in &slots {
            let air = &mut self.net.airs[slot as usize];
            air.amounts[0] += joules / TNT / all;
            air.amounts[4] += joules / all;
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
            self.net.felt[slot].await_from(which, &self.net.gas[slot], self.now as f32, follows);
            self.net.gas[slot] = Gas::of(&self.net.airs[slot].amounts);
        }
        if self.awake.len() == slots.len() {
            self.glowed = self.now;
        }
        self.account.joules += joules;
        self.account.mass += joules / TNT;
        self.pace();
        true
    }

    /// Wakes a cell, with all it opens to and its walls.
    fn rouse(&mut self, slot: u32) {
        let air = &mut self.net.airs[slot as usize];
        if std::mem::replace(&mut air.awake, true) {
            return;
        }
        air.stirred = self.now;
        self.net.stale = true;
        self.awake.push(slot);
        self.net.wire(&self.pockets, &self.voxels, &self.ways, slot);
    }

    /// Finds how long a step may be.
    fn pace(&mut self) {
        let rates = self.awake.iter().map(|slot| rate(&self.net, *slot));
        self.rate = rates.fold(0.0, f64::max);
    }

    /// Runs the air on.
    pub fn run(&mut self, seconds: f64) {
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
        if self.net.airs.len() > 1 && self.awake.is_empty() {
            self.cool();
            if self.net.slots().any(|slot| self.presses(slot)) {
                self.rested = self.now;
            } else if self.now - self.rested > REMEMBERS {
                self.net = Net::new(self.net.edge);
            }
        }
    }

    fn step(&mut self, dt: f64) {
        self.now += dt;
        self.steps = self.steps.wrapping_add(1);
        self.flow(dt);
        for slot in std::mem::take(&mut self.roused) {
            self.rouse(slot);
        }
        self.gain(dt);
        let opens = (OPENS[0] * self.cell()).max(OPENS[1]);
        if !(self.gave.is_empty() && self.goes.is_empty()) && self.now - self.opened >= opens {
            self.opened = self.now;
            self.give_way();
        }
        if !self.alone.is_empty() && self.now - self.whole >= WHOLE * opens {
            self.read(Vec::new(), true);
        }
        if self.steps.is_multiple_of(LOOKS) {
            self.look();
        }
    }

    /// Lets the air cross between cells.
    fn flow(&mut self, dt: f64) {
        if self.net.stale {
            self.net.span();
        }
        let run = (dt / self.cell()) as f32;
        let many = (MANY.0 * (MANY.1 / self.cell()).max(1.0)) as f32;
        let more = (self.awake.len() as f32 / many - 1.0).max(0.0);
        let wakes = WAKES[0] * (4.0 * more).exp2();
        let dt = dt as f32;
        let mut rows = Rows::default();
        let Net {
            gas,
            gains,
            links,
            spans,
            ..
        } = &mut self.net;
        for (axis, spans) in spans.iter().enumerate() {
            for spans in spans.chunks(LANES) {
                for (lane, span) in spans.iter().enumerate() {
                    let mut before = OUTSIDE;
                    let row = span.row.map(|slot| &gas[slot as usize]);
                    let [_, low, high, _] = span.row;
                    let edge = low == BEYOND || high == BEYOND;
                    match links[span.link as usize] {
                        Some(Link {
                            mouth: Some(speed), ..
                        }) if edge => {
                            before.speed[axis] = speed;
                            let row = if low == BEYOND {
                                [&before, &before, row[2], row[3]]
                            } else {
                                [row[0], row[1], &before, &before]
                            };
                            rows.put(lane, axis, row);
                        }
                        _ => rows.put(lane, axis, row),
                    }
                }
                let out = cross(&rows, run);
                for (lane, span) in spans.iter().enumerate() {
                    let much = span.area * dt;
                    let [x, y, z] = out.push(lane, axis);
                    let over = out.over.0[lane];
                    let mut crossed =
                        [out.mass.0[lane], x, y, z, out.energy.0[lane], 0.0, 0.0, 0.0];
                    crossed[5 + axis] = over;
                    let crossed = crossed.map(|amount| amount * much);
                    let [_, mut low, mut high, _] = span.row;
                    let speed = out.speed.0[lane];
                    if let Some(stirs) = span.half {
                        // Air at rest is woken, or takes in what is too weak.
                        let still = if stirs { &mut high } else { &mut low };
                        let pressed = (over - gas[*still as usize].over()).abs();
                        let blows = more == 0.0 && speed.abs() > WAKES[1];
                        let stirred = pressed > wakes || blows;
                        if *still != BEYOND && stirred {
                            self.roused.push(*still);
                        } else {
                            *still = BEYOND;
                        }
                    }
                    for (gain, amount) in gains[low as usize].iter_mut().zip(crossed) {
                        *gain -= amount;
                    }
                    for (gain, amount) in gains[high as usize].iter_mut().zip(crossed) {
                        *gain += amount;
                    }
                    if let Some(link) = &mut links[span.link as usize] {
                        link.crossed += f64::from(speed * much);
                        if let Some(mouth) = &mut link.mouth {
                            // The air before a hole, as deep as a cell, is
                            // pushed on; what comes in is drawn from all about.
                            let out = if link.low == BEYOND { -1.0 } else { 1.0 };
                            let drawn = (-out * *mouth).max(0.0);
                            let push = over / OUTSIDE.density + 0.5 * drawn * drawn;
                            *mouth += out * push * run;
                        }
                    }
                }
            }
        }
        let past = &mut gains[BEYOND as usize];
        self.account.mass_left += f64::from(past[0]);
        self.account.joules_left += f64::from(past[4]);
        *past = [0.0; 8];
    }

    /// Gives the cells what crossed to them, and their walls what presses on
    /// them.
    fn gain(&mut self, dt: f64) {
        self.rate = 0.0;
        let short = dt as f32;
        let follows = self.follows();
        for at in 0..self.awake.len() {
            let slot = self.awake[at];
            let which = slot as usize;
            let gas = self.net.gas[which];
            let mut gains = std::mem::take(&mut self.net.gains[which]);
            let air = &mut self.net.airs[which];
            let mut presses = [gas.over(); 6];
            for axis in 0..3 {
                let [low, high] = [side(axis, false), side(axis, true)];
                let speed = gas.speed[axis];
                if air.wall[low] > 0.0 {
                    presses[low] = gas.against(-speed);
                }
                if air.wall[high] > 0.0 {
                    presses[high] = gas.against(speed);
                }
                let force = presses[low] * air.wall[low] - presses[high] * air.wall[high]
                    + gas.over() * air.lean[axis];
                gains[1 + axis] += force * short;
                gains[5 + axis] += force * short;
            }
            let thinned = 1.0 / air.room;
            for (amount, gain) in air.amounts.iter_mut().zip(gains) {
                *amount += f64::from(gain) * thinned;
            }
            // Walls still the air beside them. What it loses is heat.
            let walled: f32 = air.wall.iter().sum();
            let stills = 0.5 * TAKES * OUTSIDE.sound * walled;
            let keeps = 1.0 - ((f64::from(stills) * thinned + EDDIES) * dt).min(0.5);
            for along in &mut air.amounts[1..4] {
                *along *= keeps;
            }
            let gas = Gas::of(&air.amounts);
            self.net.gas[which] = gas;
            for leans in &air.leans {
                let (axis, high) = (leans.side / 2, leans.side % 2 == 1);
                let push = f64::from(presses[leans.side] * leans.area);
                if let Some(stands) = self.pieces.get_mut(&leans.kind) {
                    stands.force[axis] += if high { push } else { -push };
                }
            }
            air.fastest = air.fastest.max(gas.fast());
            if !air.walls.is_empty() {
                let mut walls = std::mem::take(&mut air.walls);
                for wall in &mut walls {
                    // What presses from behind is that air's to look at.
                    if !wall.heeds(f64::from(presses[wall.side])) {
                        continue;
                    }
                    let behind = wall.behind.and_then(|node| self.net.slot(node));
                    let behind = behind.map_or(0.0, |slot| self.net.gas[slot as usize].over());
                    let side = wall.side;
                    let net = f64::from(presses[side] - behind);
                    wall.press(net, dt, |voxel, layers, speed| {
                        self.gave.push((voxel, side, layers, speed));
                    });
                }
                self.net.airs[which].walls = walls;
            }
            let felt = &mut self.net.felt[which];
            let came = felt.feel(&gas, self.now as f32, short, follows, &self.charges);
            if came != 0 {
                self.came.push((slot, came));
            }
            for (heave, gain) in felt.heave.iter_mut().zip(&gains[5..]) {
                *heave += f64::from(*gain) * thinned;
            }
            self.rate = self.rate.max(rate(&self.net, slot));
        }
        for (kind, stands) in &mut self.pieces {
            if let Some(speed) = stands.press(dt) {
                self.goes.push((*kind, speed));
            }
        }
        for (slot, came) in std::mem::take(&mut self.came) {
            for beside in self.net.beside(slot) {
                self.net.felt[beside as usize].await_from(
                    came,
                    &self.net.gas[beside as usize],
                    self.now as f32,
                    follows,
                );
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
            let all = self.voxels.materials().iter().enumerate();
            let own: Vec<_> = (all.filter(|(_, is)| **is == kind))
                .filter(|(at, _)| !self.ways.water.contains(at))
                .map(|(at, _)| self.voxels.place(at))
                .collect();
            touched.extend(own.into_iter().map(|at| self.write(at, AIR)));
        }
        self.read(touched, false);
    }

    /// Changes voxels of the place while a blast may be running through it.
    pub fn change(&mut self, voxels: impl IntoIterator<Item = ([usize; 3], u8)>) {
        let mut touched = Vec::new();
        for (at, kind) in voxels {
            let dries = self.ways.water.remove(&self.voxels.index(at));
            if dries || self.voxels.get(at) != kind {
                touched.push(self.write(at, kind));
            }
        }
        self.read(touched, true);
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
        let change = if about {
            pockets.edit(&self.voxels, touched)
        } else {
            pockets.edit_alone(&self.voxels, touched)
        };
        if self.net.airs.len() == 1 {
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
        self.awake
            .retain(|slot| self.net.airs[*slot as usize].awake);
        let mut wakes = Vec::new();
        for (to, shares) in shares {
            let known = |from: &Option<Node>| from.and_then(|from| was.get(&from));
            let most = (shares.iter())
                .filter(|(from, _)| known(from).is_some())
                .max_by(|one, other| one.1.total_cmp(&other.1));
            let Some((most, _)) = most else {
                continue;
            };
            let felt = known(most).expect("known").1;
            let all: f64 = shares.iter().map(|(_, voxels)| voxels).sum();
            let mut amounts = [0.0; 5];
            for (from, voxels) in &shares {
                let had = known(from).map_or(OUTSIDE.amounts(), |(air, _)| air.amounts);
                for (amount, had) in amounts.iter_mut().zip(had) {
                    *amount += had * voxels / all;
                }
            }
            let slot = self.net.slot_for(&self.pockets, to);
            self.net.airs[slot as usize].amounts = amounts;
            self.net.gas[slot as usize] = Gas::of(&amounts);
            self.net.felt[slot as usize] = felt;
            // Calm air stays at rest whatever becomes of its walls.
            let stirred = |from: &Option<Node>| known(from).is_some_and(|(air, _)| air.awake);
            if self.presses(slot) || shares.iter().any(|(from, _)| stirred(from)) {
                wakes.push(slot);
            }
        }
        for &slot in &wakes {
            self.rouse(slot);
        }
        // What is beside them has other walls and openings now: a way out, it may
        // be, for air that was shut in.
        let read: std::collections::HashSet<u32> = change.cells.iter().copied().collect();
        let beside: Vec<u32> = (self.net.slots())
            .filter(|slot| self.net.airs[*slot as usize].awake || self.presses(*slot))
            .filter(|slot| {
                let cell = self.net.airs[*slot as usize].node.expect("in use").cell;
                !read.contains(&cell) && self.about(cell).any(|next| read.contains(&next))
            })
            .collect();
        for &slot in &beside {
            if self.net.airs[slot as usize].awake {
                self.net
                    .rewire(&self.pockets, &self.voxels, &self.ways, slot);
            } else {
                self.rouse(slot);
            }
        }
        // Through what has opened come the charges of the other side.
        let follows = self.follows();
        for slot in wakes.into_iter().chain(beside) {
            for beside in self.net.beside(slot) {
                for (from, to) in [(slot, beside), (beside, slot)] {
                    let (from, to) = (from as usize, to as usize);
                    let latest = self.net.felt[from].latest();
                    self.net.felt[to].await_from(
                        latest,
                        &self.net.gas[to],
                        self.now as f32,
                        follows,
                    );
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
        let reach = (walls::THROUGH + 1).div_ceil(self.pockets.side());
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
        self.cool();
        self.glow();
        let (now, mut stirs) = (self.now, false);
        for &slot in &self.awake {
            let gas = &self.net.gas[slot as usize];
            let air = &mut self.net.airs[slot as usize];
            let was = std::mem::replace(&mut air.was, gas.pressure);
            if (gas.pressure - was).abs() > RESTS[0]
                || gas.speed.iter().any(|along| along.abs() > RESTS[1])
            {
                (air.stirred, stirs) = (now, true);
            }
        }
        if stirs {
            self.rested = now;
        }
        let Self {
            net,
            awake,
            voxels,
            account,
            ..
        } = self;
        awake.retain(|&slot| {
            let (air, gas) = (&net.airs[slot as usize], &net.gas[slot as usize]);
            let calm = now - air.stirred > CALMS && gas.over().abs() < RESTS[0];
            let rests = !stirs || calm && air.leans.is_empty();
            if rests {
                account.joules_left += net.rest(voxels, slot, stirs);
            }
            !rests
        });
        if awake.is_empty() {
            net.strains = Strains::default();
        }
    }

    /// Takes the heat out that the pressure over the outside's stands for.
    fn cool(&mut self) {
        let goes = -(-(self.now - self.looked) / self.cools).exp_m1();
        self.looked = self.now;
        for slot in 1..self.net.airs.len() {
            if self.net.airs[slot].node.is_some() {
                let over = f64::from(self.net.gas[slot].over());
                self.lose(slot, goes * over);
            }
        }
    }

    /// Takes the heat out of stirring air that glows, the sooner the hotter.
    fn glow(&mut self) {
        let part = (self.now - self.glowed) / self.cools;
        self.glowed = self.now;
        for at in 0..self.awake.len() {
            let slot = self.awake[at] as usize;
            let gas = &self.net.gas[slot];
            let cold = OUTSIDE.pressure * gas.density / OUTSIDE.density;
            let glows = (gas.pressure / cold).powi(3) - GLOWS.powi(3);
            if glows > 0.0 {
                let goes = -(-part * f64::from(glows)).exp_m1();
                self.lose(slot, goes * f64::from(gas.pressure - cold));
            }
        }
    }

    /// Cools a cell's air by so many pascals.
    fn lose(&mut self, slot: usize, pressure: f64) {
        let air = &mut self.net.airs[slot];
        let joules = pressure / (GAMMA - 1.0);
        air.amounts[4] -= joules;
        self.account.joules_cooled += joules * air.room;
        self.net.gas[slot] = Gas::of(&air.amounts);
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
        self.net.slots().fold([0.0; 2], |[joules, mass], slot| {
            let air = &self.net.airs[slot as usize];
            let gains = &self.net.gains[slot as usize];
            [
                joules + (air.amounts[4] - still[4]) * air.room + f64::from(gains[4]),
                mass + (air.amounts[0] - still[0]) * air.room + f64::from(gains[0]),
            ]
        })
    }
}

/// How many times a second the air of a cell is crossed, on its axes together.
fn rate(net: &Net, slot: u32) -> f64 {
    let (air, gas) = (&net.airs[slot as usize], &net.gas[slot as usize]);
    let sound = gas.sound;
    let crossed: f32 = (0..3)
        .map(|axis| {
            let wide = |side: usize| air.open[side] + air.wall[side];
            wide(2 * axis).max(wide(2 * axis + 1)) * (gas.speed[axis].abs() + sound)
        })
        .sum();
    f64::from(crossed) / air.room
}
