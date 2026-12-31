//! One step of a fire.

use std::{
    collections::BTreeSet,
    sync::{Mutex, PoisonError},
};

use crate::{
    airs::{Airs, Sky},
    beside,
    cells::{
        beyond, chunk_of, index_of, numbers, only, piece, row_of, which, Draws, Rows, Walk, DOWN,
        FACES, LAST, SIDES, UP,
    },
    matter::{BOILS, EVAPORATION},
    Air, Cell, Change, Fire, Flame, Hot, Matter, Put, Remains, Spot, What, CELLS, SIDE, STEP,
};

const SECONDS: f32 = STEP as f32;
/// Metres a second that flames rise.
const RISE: f32 = 2.0;
/// The share of a rising flame that goes to each side as it flickers.
const FLICKER: f32 = 0.03;
/// Metres a flame reaches that carries a megawatt through a metre of width;
/// others go by the two thirds power, as line fires and wall flames do. What
/// it is to the power of one and a half.
const REACH: f32 = 8.0;
/// Watts a square metre that a surface inside a flame gets, and the watts
/// through a square metre of flame that are enough for it.
const LICKS: f32 = 45_000.0;
const THICK: f32 = 80_000.0;
/// The most of a flame one surface takes in a step.
const TAKES: f32 = 0.2;
/// How much less of that one in full fire gets: what its own flames give back
/// to it, [`Matter::sustains`] says.
const SHIELDS: f32 = 0.7;
/// Joules a square metre under which a flame is not worth following: it could
/// not keep what it touches as warm as wood catches at.
const FAINT: f32 = 1_500.0;
/// The share of a fire's heat that leaves it as light.
const SHINES: f32 = 0.3;
/// Rays of light a step, for the whole fire, and for one cell of a small one.
const RAYS: usize = 1500;
const RAYS_EACH: usize = 6;
/// The share of its light towards where it stands that a flame does send there.
const LOOKS_BACK: f32 = 0.1;
/// Metres light is followed.
const SIGHT: f32 = 24.0;
/// How much faster a front eats its way down the wind, for each metre a second.
const LEANS: f32 = 2.0;
/// How much faster than along its side a cell is crossed from a patch in it,
/// which spreads all round and has flames of its own.
const SPREADS: f32 = 3.0;
/// What a cell starts burning with, and below what it is out.
const SPARK: f32 = 0.1;
const DEAD: f32 = 0.02;
/// It goes out below this share of the warmth it catches at.
const HOLDS_ON: f32 = 0.9;
/// Metres a second under which a gust does nothing to a fire, and at which it
/// blows a full one out; and the share of the warmth it catches at that leaves.
const STILL: f32 = 8.0;
const LAYS: f32 = 60.0;
const COOLED: f32 = 0.6;
/// Joules a cubic metre of air takes to warm by a kelvin.
const AIR: f32 = 1_200.0;
/// The share of water thrown through a cell of air that can dry on the way, and
/// how much of what that air is over boiling it takes in a step: less than all,
/// for a place hears of it only a few steps later.
const SPRAY: f32 = 0.1;
const COOLS: f32 = 0.3;
/// Seconds in which a flame dies down for want of air.
const CHOKES: f32 = 2.0;
/// How far the warmths that cells of one kind catch at lie apart.
const UNLIKE: f32 = 0.16;
/// The same for the pieces of what cracks, and how large those are, in metres.
const UNLIKE_PIECES: f32 = 0.9;
const PIECE: f32 = 0.4;
/// Kelvin over the outside from which air warms what is by it.
const HOT_AIR: f32 = 20.0;
/// What counts as warm and as wet (too wet for a front to eat into), and steps
/// before a chunk where nothing is goes to sleep.
pub(crate) const WARM: f32 = 1.0;
const WET: f32 = 1e-4;
const DOZE: u32 = 10;
/// Kilograms a square metre and second that open ground dries by, and the most
/// rain leaves on it.
const DRIES: f32 = 1.5e-4;
const PUDDLES: f32 = 1.5;

/// Chunks and rays that a thread is worth waking for.
pub(crate) const CHUNKS_A_THREAD: usize = 12;
const RAYS_A_THREAD: usize = 200;

/// What of the flames in a chunk left it as they moved, or burnt out.
struct Gone {
    /// By the face they went through: the cell they came into, their joules
    /// and how far they reach.
    out: [Vec<(u16, f32, f32)>; FACES],
    /// Joules, by the parts of the chunk's air that got them.
    air: Vec<f64>,
}

/// What the flames in a chunk warm, and what is left of them, by cells.
#[derive(Default)]
struct Licked {
    strikes: Vec<(Spot, f32)>,
    left: Vec<(u16, f32)>,
}

/// Light on its way from the cell beside one that burns.
struct Ray {
    from: Cell,
    walk: Walk,
    joules: f32,
}

/// What happened to the skins in a chunk, by its cells.
#[derive(Default)]
struct Skins {
    /// How wet those are now that dried.
    wet: Vec<(u16, f32)>,
    /// Kilograms of water, by the cell whose air got it.
    steams: Vec<(Cell, f32)>,
    cracked: Vec<Spot>,
    changed: Vec<(u16, What)>,
}

/// The shares of a flame that a wind and its own rise take through each face in
/// a substep of `seconds`, before anything is in the way.
fn ways(wind: [f32; 3], edge: f32, seconds: f32) -> [f32; FACES] {
    let gone = |speed: f32| speed * seconds / edge;
    let mut free = [0.0; FACES];
    free[UP] = gone(RISE);
    for axis in [0, 2] {
        free[2 * axis + usize::from(wind[axis] > 0.0)] = gone(wind[axis].abs());
    }
    let all: f32 = free.iter().sum();
    free.map(|share| share / all.max(1.0))
}

/// The shares of a flame that go through each face, of what would if nothing
/// were in the way: up along what the wind presses it to, and out along what
/// is over it.
fn shares(free: [f32; FACES], open: [bool; FACES]) -> [f32; FACES] {
    let mut shares = free;
    for side in SIDES {
        if !open[side] {
            shares[UP] += std::mem::take(&mut shares[side]);
        }
    }
    let up = std::mem::take(&mut shares[UP]);
    let sides = SIDES.into_iter().filter(|side| open[*side]).count() as f32;
    let aside = match (open[UP], sides > 0.0) {
        (true, true) => up * FLICKER * 4.0,
        (true, false) => 0.0,
        (false, true) => up,
        (false, false) => return shares,
    };
    if open[UP] {
        shares[UP] = up - aside;
    }
    for side in SIDES.into_iter().filter(|side| open[*side]) {
        shares[side] += aside / sides;
    }
    shares
}

/// Good to the last bits of a number of its size, and the same everywhere.
fn cube_root(of: f32) -> f32 {
    // A third of the exponent comes within a few hundredths of it.
    let of = of.max(1e-20);
    let mut root = f32::from_bits(of.to_bits() / 3 + 0x2A51_4067);
    for _ in 0..2 {
        let cube = root * root * root;
        root *= (cube + 2.0 * of) / (2.0 * cube + of);
    }
    root
}

/// How many cells of a row are worked out at once.
const LANES: usize = 4;

/// A row with each cell's a cell further down, or up.
fn before_lane(row: &[f32; SIDE]) -> [f32; SIDE] {
    std::array::from_fn(|x| if x < LAST { row[x + 1] } else { 0.0 })
}

fn after_lane(row: &[f32; SIDE]) -> [f32; SIDE] {
    std::array::from_fn(|x| if x > 0 { row[x - 1] } else { 0.0 })
}

/// How flames go on that are of the same air and as open.
struct WayOn {
    /// The number of the air, and which faces are open.
    of: (u16, [bool; FACES]),
    /// What of them goes by each face, and what stays.
    shares: [f32; FACES],
    stays: f32,
    /// Metres they go.
    far: f32,
}

/// The cells of a row that are set, from the lowest up.
fn bits(mut cells: u16) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (cells != 0).then(|| {
            let x = cells.trailing_zeros() as usize;
            cells &= cells - 1;
            x
        })
    })
}

fn mark(rows: &mut Rows, index: usize) {
    rows[index / SIDE] |= 1 << (index % SIDE);
}

fn has(rows: &Rows, index: usize) -> bool {
    rows[index / SIDE] >> (index % SIDE) & 1 != 0
}

impl Hot {
    pub(crate) fn on_fire(&self) -> impl Iterator<Item = usize> + '_ {
        numbers(&self.burning).filter(|index| self.fire[*index] > 0.0)
    }

    pub(crate) fn catches(&mut self, index: usize, fire: f32) {
        self.fire[index] = fire;
        mark(&mut self.burning, index);
        mark(&mut self.stirred, index);
    }

    fn strike(&mut self, index: usize, joules: f32) {
        self.gain[index] += joules;
        mark(&mut self.stirred, index);
    }

    fn creeps(&mut self, index: usize, kelvin: f32) {
        self.creep[index] = self.creep[index].max(kelvin);
        mark(&mut self.stirred, index);
    }

    /// Takes the flames out of their cells, to go on or stay.
    fn lift_flames(&mut self) {
        std::mem::swap(&mut self.flames, &mut self.before);
        self.held = std::mem::replace(&mut self.flaming, [0; SIDE * SIDE]);
        self.came = [0; SIDE * SIDE];
        for row in 0..SIDE * SIDE {
            let held = self.held[row];
            if held == 0 {
                continue;
            }
            let before = &mut self.before[row];
            // Some have less than none, by rounding.
            let some = which(&before.joules, |joules| joules > 0.0);
            if some == held && self.trailed[row] == 0 {
                continue;
            }
            self.held[row] = some;
            self.trails[row] = only(&before.reach, !some);
            self.trailed[row] = which(&self.trails[row], |reach| reach > 0.0);
            before.joules = only(&before.joules, some);
            before.reach = only(&before.reach, some);
        }
    }

    /// What earlier flames left of their reach is there before anything comes
    /// to a row, so that a sum rounds as it always has.
    fn trail_first(&mut self, row: usize) {
        if self.trailed[row] != 0 && self.flaming[row] == 0 {
            self.flames[row].reach = self.trails[row];
        }
    }

    /// `reach` is for all of the joules.
    fn comes(&mut self, index: usize, joules: f32, reach: f32) {
        let row = index / SIDE;
        self.trail_first(row);
        let flame = &mut self.flames[row];
        flame.joules[index % SIDE] += joules;
        flame.reach[index % SIDE] += reach;
        if joules > 0.0 {
            mark(&mut self.came, index);
        }
        mark(&mut self.flaming, index);
    }

    /// The same for flames on their way, that are to reach so much further.
    fn comes_far(&mut self, row: usize, x: usize, joules: f32, reach: f32) {
        if joules > 0.0 {
            self.trail_first(row);
            let flame = &mut self.flames[row];
            flame.joules[x] += joules;
            flame.reach[x] += joules * reach;
            self.came[row] |= 1 << x;
            self.flaming[row] |= 1 << x;
        }
    }

    /// The same for a row of them: those of the cells `some`.
    fn comes_row(&mut self, row: usize, joules: &[f32; SIDE], reach: &[f32; SIDE], some: u16) {
        if some == 0 {
            return;
        }
        self.trail_first(row);
        let flame = &mut self.flames[row];
        for x in 0..SIDE {
            flame.joules[x] += joules[x];
            flame.reach[x] += joules[x] * reach[x];
        }
        self.came[row] |= some;
        self.flaming[row] |= some;
    }

    /// Flames that meet are as long as they were on average: most are parts of
    /// one that went two ways.
    fn meet_flames(&mut self) {
        for row in 0..SIDE * SIDE {
            let held = self.held[row];
            if self.flaming[row] | held == 0 {
                continue;
            }
            self.trail_first(row);
            let (flame, before) = (&mut self.flames[row], &mut self.before[row]);
            for x in 0..SIDE {
                let came = flame.joules[x];
                let reach = flame.reach[x] / came;
                // Where none came: of what stays, or as it was left there.
                let stays = flame.reach[x] + before.reach[x];
                flame.reach[x] = if came > 0.0 { reach } else { stays };
                flame.joules[x] = came + before.joules[x];
            }
            if held != 0 {
                *before = Flame::NONE;
                self.flaming[row] |= held;
            }
        }
    }
}

impl Fire {
    fn awake_slots(&self) -> Vec<u32> {
        let mut slots = self.chunks.slots();
        slots.retain(|slot| self.chunks.get(*slot).hot.is_some());
        slots
    }

    /// Rain falls and dries where nothing else happens.
    pub(crate) fn weather(&mut self) {
        let change = if self.rain > 0.0 { self.rain } else { -DRIES };
        self.damp = (self.damp + change * SECONDS).clamp(0.0, PUDDLES);
    }

    pub(crate) fn step(&mut self, sky: &mut Sky) {
        self.steams.clear();
        self.stand_bodies();
        self.settle_puts(sky);
        let substeps = ((RISE * SECONDS / self.edge).ceil() as u32).clamp(1, 8);
        let dt = SECONDS / substeps as f32;
        let min_goes = 0.3 / substeps as f32;
        for substep in 0..substeps {
            self.move_flames_substep(dt, min_goes, sky);
            self.light_torches(dt, substeps, substep, sky);
            self.lick(dt, sky);
        }
        self.burn(sky);
        self.skins(sky);
        self.sleep();
        self.steps += 1;
    }

    /// Makes a chunk ready for something to happen in it, with the rain it
    /// missed.
    pub(crate) fn wake(&mut self, slot: u32) {
        self.catch_up(slot);
        self.chunks.get_mut(slot).hot();
    }

    /// Gives a chunk that sleeps the rain it missed.
    pub(crate) fn catch_up(&mut self, slot: u32) {
        let plot = self.chunks.get_mut(slot);
        if plot.hot.is_some() {
            return;
        }
        let more = self.damp - std::mem::replace(&mut plot.damp, self.damp);
        if more != 0.0 {
            self.rain_on(slot, more);
        }
    }

    /// Wets, or dries, what is open to the sky in a chunk.
    fn rain_on(&mut self, slot: u32, water: f32) {
        let rained = self.rained(slot, water);
        let plot = self.chunks.get_mut(slot);
        for (index, wet) in rained {
            plot.wet[index] = wet;
        }
    }

    /// How wet that makes which cells.
    pub(crate) fn rained(&self, slot: u32, water: f32) -> Vec<(usize, f32)> {
        let side = crate::SIDE;
        let above = self.chunks.slot(beside(self.chunks.at(slot), UP));
        let roofed: Vec<bool> = (0..side * side)
            .map(|column| {
                above.is_some_and(|above| {
                    let kinds = &self.chunks.get(above).kinds;
                    (0..side)
                        .any(|y| kinds[column % side + side * (y + side * (column / side))] != 0)
                })
            })
            .collect();
        let plot = self.chunks.get(slot);
        let mut rained = Vec::new();
        let further_up = plot.roofed.unwrap_or_default();
        for (column, roofed) in roofed.into_iter().enumerate() {
            if roofed || further_up[column / side] >> (column % side) & 1 != 0 {
                continue;
            }
            let index = |y| column % side + side * (y + side * (column / side));
            let Some(top) = (0..side).rev().map(index).find(|at| plot.kinds[*at] != 0) else {
                continue;
            };
            let burns = plot.burns(top);
            if let Some(matter) = &self.matter[usize::from(burns)] {
                rained.push((top, (plot.wet[top] + water).clamp(0.0, matter.holds)));
            }
        }
        rained
    }

    fn settle_puts(&mut self, sky: &mut Sky) {
        let mut sprayed = BTreeSet::new();
        for (cell, put) in std::mem::take(&mut self.waits) {
            let Some(spot) = self.chunks.spot(cell) else {
                // Nothing burns yet where it does not know what is there.
                if !matches!(put, Put::Gust(_)) {
                    self.wants.insert(chunk_of(cell));
                    self.waits.push((cell, put));
                }
                continue;
            };
            let index = usize::from(spot.index);
            let solid = self.solid(spot);
            match put {
                Put::Flame(joules, steps) => {
                    let now = joules / steps as f32;
                    self.account.released += f64::from(now);
                    self.kindle(spot, now, SECONDS, 1, 0, sky);
                    if steps > 1 {
                        self.waits.push((cell, Put::Flame(joules - now, steps - 1)));
                    }
                }
                Put::Water(water) if !solid => {
                    let hot = self.chunks.get_mut(spot.slot).hot.as_mut();
                    let joules = hot.map_or(0.0, |hot| std::mem::take(hot.flame_mut(index)));
                    let over = (sky.at(cell).warmth - BOILS).max(0.0) * AIR * self.edge.powi(3);
                    // However often it is sprayed in a step.
                    let cools = f32::from(u8::from(sprayed.insert(cell))) * COOLS * over;
                    let dries = water * self.edge * self.edge * SPRAY * EVAPORATION;
                    let takes = dries.min(joules + cools);
                    self.account.to_water += f64::from(takes);
                    self.give(cell, [joules - takes, 0.0, 0.0, 0.0], sky);
                    self.steam(cell, takes / EVAPORATION, sky);
                }
                Put::Gust(speed) if speed < STILL => {}
                Put::Gust(_) if !solid => {
                    let hot = self.chunks.get_mut(spot.slot).hot.as_mut();
                    let joules = hot.map_or(0.0, |hot| std::mem::take(hot.flame_mut(index)));
                    self.give(cell, [joules, 0.0, 0.0, 0.0], sky);
                }
                Put::Gust(speed) => self.lay(spot, cell, speed / LAYS),
                Put::Water(water) => {
                    let burns = self.chunks.get(spot.slot).burns(index);
                    if let Some(matter) = self.matter[usize::from(burns)] {
                        self.wake(spot.slot);
                        let plot = self.chunks.get_mut(spot.slot);
                        plot.wet[index] = (plot.wet[index] + water).clamp(0.0, matter.holds);
                    }
                }
                Put::Skin(kept) => self.settle_skin(spot, &kept),
                Put::Cover(kind, amount) => {
                    let bare = (self.chunks.beside(spot, UP)).is_none_or(|over| !self.solid(over));
                    if solid && bare {
                        let plot = self.chunks.get_mut(spot.slot);
                        let has = plot.covers[index] == kind;
                        plot.coat[index] = amount + if has { plot.coat[index] } else { 0.0 };
                        plot.covers[index] = kind;
                        plot.touched |= !plot.bodies.contains_key(&spot.index);
                    }
                }
            }
        }
    }

    /// Takes a share of a full fire out of a cell. What has none left is too
    /// cool to catch by itself again.
    fn lay(&mut self, spot: Spot, cell: Cell, share: f32) {
        let index = usize::from(spot.index);
        let plot = self.chunks.get_mut(spot.slot);
        let burns = plot.burns(index);
        let (kind, Some(hot)) = (plot.kinds[index], &mut plot.hot) else {
            return;
        };
        if hot.fire[index] <= 0.0 {
            return;
        }
        hot.fire[index] -= share;
        if hot.fire[index] >= DEAD {
            return;
        }
        (hot.fire[index], hot.creep[index]) = (0.0, 0.0);
        if let Some(matter) = self.matter[usize::from(burns)] {
            hot.warm[index] = hot.warm[index].min(COOLED * matter.ignites);
        }
        self.happens(cell, What::Out, kind);
    }

    /// Adds new flame to a cell of air: what passes there already is so much
    /// longer for it.
    fn feed(&mut self, at: Spot, joules: f32, dt: f32) {
        self.wake(at.slot);
        let megawatts = joules / dt / self.edge / 1e6;
        let hot = self.chunks.get_mut(at.slot).hot();
        let index = usize::from(at.index);
        let passes = if has(&hot.came, index) {
            hot.flames[index / SIDE].reach[index % SIDE]
        } else {
            0.0
        };
        hot.comes(index, joules, 0.0);
        hot.flames[index / SIDE].reach[index % SIDE] = passes + REACH * megawatts;
    }

    /// Puts flame into a cell of air, or into the air by a solid one.
    fn kindle(
        &mut self,
        spot: Spot,
        joules: f32,
        dt: f32,
        substeps: u32,
        substep: u32,
        sky: &mut Sky,
    ) {
        let open = |spot: &Spot| !self.solid(*spot);
        let at = Some(spot).filter(open).or_else(|| {
            [UP, 0, 1, 4, 5, DOWN]
                .into_iter()
                .filter_map(|face| self.chunks.beside(spot, face))
                .find(open)
        });
        let Some(at) = at else {
            self.account.away += f64::from(joules);
            return;
        };
        // What it is held to is in it, standing off or not.
        let area = self.edge * self.edge;
        let below = self
            .chunks
            .beside(at, DOWN)
            .filter(|below| self.solid(*below));
        let touches = (joules / (dt * area * THICK)).min(1.0) * LICKS * area * dt;
        let below = below.map(|below| (below, touches.min(joules * TAKES)));
        self.feed(at, joules - below.map_or(0.0, |(_, takes)| takes), dt);
        if let Some((below, takes)) = below {
            self.strike(below, takes, sky);
            self.light_patch(below, dt, substeps, substep);
        }
    }

    /// Holds a flame to a patch of a cell that a front can go on from by
    /// itself. The cell as a whole hardly warms by that.
    fn light_patch(&mut self, spot: Spot, dt: f32, substeps: u32, substep: u32) {
        let index = usize::from(spot.index);
        let plot = self.chunks.get(spot.slot);
        let Some(matter) = self.matter[usize::from(plot.burns(index))] else {
            return;
        };
        let creeps = matter.creeps * dt / self.edge;
        if creeps <= 0.0 || plot.wet[index] > WET {
            return;
        }
        // A step in as many as a patch takes to warm, on the whole.
        let steps = matter.skin * matter.ignites / (LICKS * dt);
        let cell = self.chunks.cell(spot);
        let draw_step = self.steps * u64::from(substeps) + u64::from(substep);
        if Draws::of(self.seed, draw_step, cell).draw() * steps < 1.0 {
            let hot = self.chunks.get_mut(spot.slot).hot();
            hot.creeps(index, matter.ignites * creeps * SPREADS);
        }
    }

    /// Gives to what a cell is part of, which is air or a wall.
    fn give(&mut self, cell: Cell, gift: [f32; 4], sky: &mut Sky) {
        self.account.to_air += f64::from(gift[0]);
        let chunk = sky.find(chunk_of(cell));
        sky.give(chunk, index_of(cell), gift);
    }

    /// Water that dried goes into the air of a cell.
    fn steam(&mut self, cell: Cell, kilograms: f32, sky: &mut Sky) {
        let grams = 1e3 * kilograms;
        if grams > 0.0 {
            self.account.steam += f64::from(grams);
            self.give(cell, [0.0, 0.0, 0.0, grams], sky);
            self.steams.push((cell, grams));
        }
    }

    fn light_torches(&mut self, dt: f32, substeps: u32, substep: u32, sky: &mut Sky) {
        let torches: Vec<_> = self.torches.values().copied().collect();
        for torch in torches {
            let cell = torch.at.map(|along| along.floor() as i32);
            match self.chunks.spot(cell) {
                Some(spot) => {
                    let joules = torch.watts * dt;
                    self.account.released += f64::from(joules);
                    self.kindle(spot, joules, dt, substeps, substep, sky);
                }
                None => {
                    self.wants.insert(chunk_of(cell));
                }
            }
        }
    }

    /// How many threads help with work for so many.
    pub(crate) fn helpers(&self, threads: usize) -> usize {
        threads.saturating_sub(1).min(self.most_helpers)
    }

    /// `work` with what is hot in each of the chunks `awake`, by several
    /// threads: it is out of its chunk meanwhile. What `work` says of each
    /// comes in their order, whoever did it.
    fn with_hot<T: Send>(
        &mut self,
        awake: &[u32],
        work: impl Fn(&Self, usize, &mut Hot) -> T + Sync,
    ) -> Vec<T> {
        let hot: Vec<_> = (awake.iter())
            .map(|slot| Mutex::new(self.chunks.get_mut(*slot).hot.take().expect("awake")))
            .collect();
        let numbers: Vec<usize> = (0..awake.len()).collect();
        let fire = &*self;
        let said = core_threads::share(
            self.helpers(awake.len() / CHUNKS_A_THREAD),
            &numbers,
            |at| {
                let mut hot = hot[*at].lock().unwrap_or_else(PoisonError::into_inner);
                work(fire, *at, &mut hot)
            },
        );
        for (slot, hot) in awake.iter().zip(hot) {
            let hot = hot.into_inner().unwrap_or_else(PoisonError::into_inner);
            self.chunks.get_mut(*slot).hot = Some(hot);
        }
        said
    }

    /// Flames go up and with the wind, along what is over them, and burn out
    /// by the way they went. Substeps when `RISE * SECONDS > edge` so fine
    /// cells still rise at physical speed rather than clamping to 1 cell/step.
    fn move_flames_substep(&mut self, dt: f32, min_goes: f32, sky: &mut Sky) {
        let awake = self.awake_slots();
        let here: Vec<usize> = (awake.iter())
            .map(|slot| sky.find(self.chunks.at(*slot)))
            .collect();
        let airs = sky.known();
        let gone = self.with_hot(&awake, |fire, at, hot| {
            hot.lift_flames();
            fire.move_from(awake[at], hot, &airs[here[at]], dt, min_goes)
        });
        // Whose flames they are, by the slot of the chunk they left.
        let slots = awake.iter().max().map_or(0, |slot| *slot as usize + 1);
        let mut left: Vec<Option<&Gone>> = vec![None; slots];
        for ((slot, here), gone) in awake.iter().zip(&here).zip(&gone) {
            for (part, joules) in gone.air.iter().enumerate() {
                self.account.to_air += joules;
                sky.warm_part(*here, part, *joules);
            }
            let at = self.chunks.at(*slot);
            let around = self.chunks.around(*slot);
            for (face, out) in gone.out.iter().enumerate() {
                if out.is_empty() {
                    continue;
                }
                match around[face] {
                    Some(slot) => self.wake(slot),
                    None => {
                        self.wants.insert(beside(at, face));
                        let away = out.iter().map(|(_, joules, _)| f64::from(*joules));
                        self.account.away += away.sum::<f64>();
                    }
                }
            }
            left[*slot as usize] = Some(gone);
        }
        let awake = self.awake_slots();
        self.with_hot(&awake, |fire, at, hot| {
            let around = fire.chunks.around(awake[at]);
            for (face, beside) in around.into_iter().enumerate() {
                let gone = beside.and_then(|slot| *left.get(slot as usize)?);
                // They came by the face across from the one they left by.
                for (index, joules, reach) in gone.iter().flat_map(|gone| &gone.out[face ^ 1]) {
                    let index = usize::from(*index);
                    hot.comes_far(index / SIDE, index % SIDE, *joules, *reach);
                }
            }
            hot.meet_flames();
        });
    }

    /// Goes by rows: most flames of one are of the same air and as open, and
    /// lose and give alike.
    fn move_from(&self, slot: u32, hot: &mut Hot, airs: &Airs, dt: f32, min_goes: f32) -> Gone {
        let edge = self.edge;
        let mut gone = Gone {
            out: Default::default(),
            air: vec![0.0; airs.airs.len()],
        };
        let around = self.chunks.around(slot);
        let faint = FAINT * edge * edge * (dt / SECONDS);
        let mut ways_on: Vec<WayOn> = Vec::new();
        for row in 0..SIDE * SIDE {
            let held = hot.held[row];
            if held == 0 {
                continue;
            }
            let open = self.open_row(slot, &around, row);
            let parts = row_of(&airs.of, row);
            // Of each flame: metres it goes, and what of it stays and goes by
            // which face.
            let mut far = [0.0; SIDE];
            let mut stays = [0.0; SIDE];
            let mut shares_by = [[0.0; SIDE]; FACES];
            let mut flames = held;
            while flames != 0 {
                let x = flames.trailing_zeros() as usize;
                let opens = open.map(|cells| cells >> x & 1 != 0);
                let mut alike = flames;
                for (cells, open) in open.iter().zip(opens) {
                    alike &= if open { *cells } else { !*cells };
                }
                if airs.airs.len() > 1 {
                    let others = bits(alike).filter(|other| parts[*other] != parts[x]);
                    alike &= !others.fold(0, |others, other| others | 1 << other);
                }
                flames &= !alike;
                let known = ways_on.iter().rposition(|way| way.of == (parts[x], opens));
                let by = known.unwrap_or_else(|| {
                    let wind = airs.airs[usize::from(parts[x])].wind;
                    let shares = shares(ways(wind, edge, dt), opens);
                    let goes: f32 = shares.iter().sum();
                    // Wind draws a flame out, though by less than it goes
                    // faster.
                    let drawn = (RISE / (RISE + wind[0].hypot(wind[2]))).sqrt();
                    ways_on.push(WayOn {
                        of: (parts[x], opens),
                        shares,
                        stays: 1.0 - goes,
                        far: goes.max(min_goes) * edge * drawn,
                    });
                    ways_on.len() - 1
                });
                let way = &ways_on[by];
                let all = alike == held;
                let put = |row: &mut [f32; SIDE], value: f32| {
                    if all {
                        *row = [value; SIDE];
                    } else {
                        bits(alike).for_each(|x| row[x] = value);
                    }
                };
                put(&mut far, way.far);
                put(&mut stays, way.stays);
                for (row, share) in shares_by.iter_mut().zip(way.shares) {
                    if share != 0.0 {
                        put(row, share);
                    }
                }
            }

            let before = &mut hot.before[row];
            // What of each there still is, and what burnt.
            let mut kept = [0.0; SIDE];
            let mut spent = [0.0; SIDE];
            for first in (0..SIDE).step_by(LANES) {
                if held >> first & ((1 << LANES) - 1) == 0 {
                    continue;
                }
                let of = |all: &[f32; SIDE]| -> [f32; LANES] {
                    std::array::from_fn(|lane| all[first + lane])
                };
                let (joules, reach) = (of(&before.joules), of(&before.reach));
                let (far, stays) = (of(&far), of(&stays));
                let left: [f32; LANES] = std::array::from_fn(|lane| {
                    let left = 1.0 - far[lane] / cube_root(reach[lane] * reach[lane]);
                    let left = left.max(0.0);
                    left * left.sqrt()
                });
                let keeps: [f32; LANES] = std::array::from_fn(|lane| {
                    let keeps = joules[lane] * left[lane];
                    if keeps < faint {
                        0.0
                    } else {
                        keeps
                    }
                });
                for lane in 0..LANES {
                    let x = first + lane;
                    kept[x] = keeps[lane];
                    spent[x] = joules[lane] - keeps[lane];
                    before.joules[x] = keeps[lane] * stays[lane];
                    let reaches = reach[lane] * left[lane];
                    before.reach[x] = if keeps[lane] > 0.0 { reaches } else { 0.0 };
                }
            }
            for x in bits(held) {
                gone.air[usize::from(parts[x])] += f64::from(spent[x]);
            }
            let some = which(&kept, |kept| kept > 0.0);
            hot.held[row] = some;
            if some == 0 {
                continue;
            }
            let reach = before.reach;
            // A cell gets what comes along its row from the low side first, as
            // from the rows beside it. None goes down.
            for face in [1, 0, 3, 4, 5] {
                let share = &shares_by[face];
                let joules: [f32; SIDE] = std::array::from_fn(|x| kept[x] * share[x]);
                let goes = which(&joules, |joules| joules > 0.0);
                if goes == 0 {
                    continue;
                }
                // The row they come into, and which of them leave the chunk.
                let (to, leaves) = match face {
                    0 => {
                        hot.comes_row(row, &before_lane(&joules), &before_lane(&reach), goes >> 1);
                        (row, goes & 1)
                    }
                    1 => {
                        hot.comes_row(row, &after_lane(&joules), &after_lane(&reach), goes << 1);
                        (row, goes & 1 << LAST)
                    }
                    _ => match beyond(row * SIDE, face) {
                        (to, false) => {
                            hot.comes_row(to / SIDE, &joules, &reach, goes);
                            continue;
                        }
                        (to, true) => (to / SIDE, goes),
                    },
                };
                let to_cell = |x: usize| match face {
                    0 => LAST,
                    1 => 0,
                    _ => x,
                };
                let out =
                    bits(leaves).map(|x| ((to * SIDE + to_cell(x)) as u16, joules[x], reach[x]));
                gone.out[face].extend(out);
            }
        }
        gone
    }

    /// Flames warm what they touch.
    fn lick(&mut self, dt: f32, sky: &mut Sky) {
        let awake = self.awake_slots();
        let here: Vec<usize> = (awake.iter())
            .map(|slot| sky.find(self.chunks.at(*slot)))
            .collect();
        let numbers: Vec<usize> = (0..awake.len()).collect();
        let (fire, airs) = (&*self, sky.known());
        let licked = core_threads::share(
            self.helpers(awake.len() / CHUNKS_A_THREAD),
            &numbers,
            |at| fire.lick_from(awake[*at], &airs[here[*at]], dt),
        );
        for (slot, licked) in awake.into_iter().zip(licked) {
            for (solid, joules) in licked.strikes {
                self.strike(solid, joules, sky);
            }
            let hot = self.chunks.get_mut(slot).hot();
            for (index, joules) in licked.left {
                *hot.flame_mut(usize::from(index)) = joules;
            }
        }
    }

    fn lick_from(&self, slot: u32, airs: &Airs, dt: f32) -> Licked {
        let mut licked = Licked::default();
        let area = self.edge * self.edge;
        let open = self.open(slot);
        let hot = self.chunks.get(slot).hot.as_ref().expect("awake");
        let mut flames = hot.flaming;
        for (row, flames) in flames.iter_mut().enumerate() {
            *flames &= !open.iter().fold(u16::MAX, |all, rows| all & rows[row]);
        }
        for index in numbers(&flames) {
            let joules = hot.flame(index);
            let touches = (joules / (dt * area * THICK)).min(1.0);
            let most = (LICKS * touches * area * dt).min(joules * TAKES);
            let mut left = joules;
            for (face, open) in open.iter().enumerate() {
                if open[index / SIDE] >> (index % SIDE) & 1 != 0 {
                    continue;
                }
                let spot = Spot {
                    slot,
                    index: index as u16,
                };
                let solid = self.chunks.beside(spot, face).expect("solid");
                // A flame stands off the ground it rises from until wind
                // lays it down.
                let each = if face == DOWN {
                    let wind = airs.at(index).wind;
                    let blows = wind[0].hypot(wind[2]);
                    most * (blows / (blows + RISE)).powi(2)
                } else {
                    most
                };
                // The gas that comes out of a burning surface holds flames
                // off.
                let burns = (self.chunks.get(solid.slot).hot.as_ref())
                    .map_or(0.0, |hot| hot.fire[usize::from(solid.index)]);
                let each = each * (1.0 - SHIELDS * burns);
                licked.strikes.push((solid, each));
                left -= each;
            }
            licked.left.push((index as u16, left.max(0.0)));
        }
        licked
    }

    /// Gives heat to a solid cell: to its skin if it can burn.
    fn strike(&mut self, spot: Spot, joules: f32, sky: &mut Sky) {
        let index = usize::from(spot.index);
        let burns = self.chunks.get(spot.slot).burns(index);
        if self.matter[usize::from(burns)].is_some() {
            self.account.to_skins += f64::from(joules);
            self.wake(spot.slot);
            self.chunks.get_mut(spot.slot).hot().strike(index, joules);
        } else {
            self.account.to_solids += f64::from(joules);
            let cell = self.chunks.cell(spot);
            let chunk = sky.find(chunk_of(cell));
            sky.give(chunk, index, [joules, 0.0, 0.0, 0.0]);
        }
    }

    /// Cells on fire use themselves up, and give flames, light and smoke.
    fn burn(&mut self, sky: &mut Sky) {
        let area = self.edge * self.edge;
        let mut lit = Vec::new();
        for slot in self.awake_slots() {
            let plot = self.chunks.get(slot);
            let hot = plot.hot.as_ref().expect("awake");
            for index in hot.on_fire() {
                if let Some(matter) = self.matter[usize::from(plot.burns(index))] {
                    let spot = Spot {
                        slot,
                        index: index as u16,
                    };
                    lit.push((spot, matter));
                }
            }
        }
        let rays = (RAYS as f32 / lit.len().max(1) as f32).min(RAYS_EACH as f32);
        let mut light = Vec::new();
        let mut faces: Vec<(usize, Option<Spot>)> = Vec::with_capacity(FACES);
        for (spot, matter) in lit {
            let index = usize::from(spot.index);
            let cell = self.chunks.cell(spot);
            faces.clear();
            let beyond = [UP, 0, 1, 4, 5, DOWN].map(|face| (face, self.chunks.beside(spot, face)));
            let open = |(_, to): &(_, Option<Spot>)| to.is_none_or(|to| !self.solid(to));
            faces.extend(beyond.into_iter().filter(open));
            // What came to stand on every side of it chokes it.
            if faces.is_empty() {
                self.chunks.get_mut(spot.slot).hot().fire[index] = 0.0;
                self.happens(cell, What::Out, self.chunks.get(spot.slot).kinds[index]);
                continue;
            }
            // It burns by its top, or on the sides that flames are at: a wall
            // on the side of the fire, until it is through.
            let mut ways = [0.0; FACES];
            if faces[0].0 != UP {
                for (face, to) in &faces {
                    let hot = to.and_then(|to| {
                        let hot = self.chunks.get(to.slot).hot.as_ref()?;
                        Some(hot.flame(usize::from(to.index)))
                    });
                    ways[*face] = hot.unwrap_or(0.0);
                }
                faces.sort_by(|a, b| ways[b.0].total_cmp(&ways[a.0]));
            }
            let all: f32 = ways.iter().sum();
            let over = beside(cell, faces[0].0);
            let around = sky.at(over);
            let hot = self.chunks.get_mut(spot.slot).hot();
            let fire = &mut hot.fire[index];
            let to = around.fresh.clamp(0.0, 1.0);
            let takes = if to < *fire {
                matter.grows.min(CHOKES)
            } else {
                matter.grows
            };
            *fire += (to - *fire) * (SECONDS / takes).min(1.0);
            let fire = *fire;
            if fire < DEAD {
                hot.fire[index] = 0.0;
                self.happens(cell, What::Out, self.chunks.get(spot.slot).kinds[index]);
                continue;
            }
            let joules = matter.power * area * fire * SECONDS;
            self.account.released += f64::from(joules);
            let grams = joules * matter.smoke;
            self.account.smoke += f64::from(grams);
            self.give(over, [0.0, grams, joules, 0.0], sky);

            for (face, to) in &faces {
                let share = match (faces[0].0 == UP, all > 0.0) {
                    (true, _) => f32::from(u8::from(*face == UP)),
                    (false, true) => ways[*face] / all,
                    (false, false) => 1.0 / faces.len() as f32,
                };
                let part = joules * (1.0 - SHINES) * share;
                if part <= 0.0 {
                    continue;
                }
                match to {
                    Some(to) => self.feed(*to, part, SECONDS),
                    None => {
                        self.wants.insert(chunk_of(beside(cell, *face)));
                        self.account.away += f64::from(part);
                    }
                }
            }
            self.shine(cell, &faces, joules * SHINES, rays, &mut light);
            self.creep(spot, matter.creeps * SECONDS / self.edge, around.wind);
            self.use_up(spot, matter, fire * SECONDS / matter.seconds);
        }
        // Past what has burnt away by now.
        let fire = &*self;
        let hits = core_threads::share(self.helpers(light.len() / RAYS_A_THREAD), &light, |ray| {
            (fire.chunks).meet(ray.walk, ray.from, |plot, at| plot.is_solid(at))
        });
        for (ray, hit) in light.iter().zip(hits) {
            match hit {
                Some(spot) => self.strike(spot, ray.joules, sky),
                None => self.account.away += f64::from(ray.joules),
            }
        }
    }

    /// Sends a cell's light out, by as many rays as the fire can afford: a
    /// share of a ray is one that goes now and then, with more in it.
    fn shine(
        &self,
        cell: Cell,
        faces: &[(usize, Option<Spot>)],
        joules: f32,
        rays: f32,
        light: &mut Vec<Ray>,
    ) {
        let mut draws = Draws::of(self.seed, self.steps, cell);
        let count = if rays >= 1.0 {
            rays.floor()
        } else if draws.draw() < rays {
            1.0
        } else {
            0.0
        };
        let each = joules / rays.max(1.0).floor() / rays.min(1.0);
        for _ in 0..count as usize {
            let face = faces[(draws.draw() * faces.len() as f32) as usize % faces.len()].0;
            let from = beside(cell, face).map(|along| along as f32 + draws.draw());
            let mut way = draws.direction();
            // A flame shows little of itself to what it stands on: that is
            // what feeds it, and is counted there.
            let (axis, out) = (face / 2, if face % 2 == 1 { 1.0 } else { -1.0 });
            if way[axis] * out < 0.0 && draws.draw() > LOOKS_BACK {
                way[axis] = -way[axis];
            }
            light.push(Ray {
                from: beside(cell, face),
                walk: Walk::new(from, way, SIGHT / self.edge),
                joules: each,
            });
        }
    }

    /// Eats into the cells beside one on fire, and those a step up or down
    /// from them: `share` of the way through them.
    fn creep(&mut self, spot: Spot, share: f32, wind: [f32; 3]) {
        if share <= 0.0 {
            return;
        }
        for side in SIDES {
            let Some(next) = self.chunks.beside(spot, side) else {
                continue;
            };
            let over = self.chunks.beside(next, UP);
            let to = if over.is_some_and(|over| self.solid(over)) {
                over
            } else if self.solid(next) {
                Some(next)
            } else {
                self.chunks.beside(next, DOWN)
            };
            let Some(to) = to.filter(|to| self.solid(*to)) else {
                continue;
            };
            let index = usize::from(to.index);
            let burns = self.chunks.get(to.slot).burns(index);
            let along = wind[side / 2] * if side % 2 == 1 { 1.0 } else { -1.0 };
            let share = share * (1.0 + LEANS * along.max(0.0));
            if let Some(matter) = self.matter[usize::from(burns)] {
                self.wake(to.slot);
                let hot = self.chunks.get_mut(to.slot).hot();
                hot.creeps(index, matter.ignites * share);
            }
        }
    }

    fn use_up(&mut self, spot: Spot, matter: Matter, share: f32) {
        let index = usize::from(spot.index);
        let cell = self.chunks.cell(spot);
        let filled = self.filled_at(spot);
        let plot = self.chunks.get_mut(spot.slot);
        plot.touched |= !plot.bodies.contains_key(&spot.index);
        let cover = plot.covers[index];
        if cover != 0 {
            plot.coat[index] -= share;
            if plot.coat[index] <= 0.0 {
                plot.coat[index] = 1.0;
                plot.covers[index] = 0;
                plot.hot().fire[index] = 0.0;
                self.happens(cell, What::Bared, cover);
            }
            return;
        }
        let was = plot.left[index];
        plot.left[index] = was - share / filled;
        let left = plot.left[index];
        if let (Some(char), true) = (matter.chars, was > 0.5 && left <= 0.5) {
            plot.becomes(index, char);
            self.happens(cell, What::Charred, char);
        }
        if left <= 0.0 {
            let plot = self.chunks.get_mut(spot.slot);
            plot.left[index] = 0.0;
            plot.hot().fire[index] = 0.0;
            let kind = match matter.remains {
                Remains::Air => 0,
                Remains::Same => plot.kinds[index],
                Remains::Kind(kind) => {
                    plot.left[index] = 1.0;
                    kind
                }
            };
            plot.becomes(index, kind);
            self.happens(cell, What::Burnt, kind);
            if kind == 0 {
                self.part(spot);
            }
        }
    }

    fn happens(&mut self, cell: Cell, what: What, kind: u8) {
        let body = self.chunks.spot(cell).and_then(|spot| self.body_at(spot));
        self.changes.push(Change {
            cell,
            body,
            what,
            kind,
        });
    }

    /// Skins warm by what struck them and the air by them, dry, catch and
    /// cool.
    fn skins(&mut self, sky: &mut Sky) {
        let awake = self.awake_slots();
        if self.rain > 0.0 {
            for slot in &awake {
                self.rain_on(*slot, self.rain * SECONDS);
            }
        }
        // The air of each, and of those beside it.
        let near: Vec<[usize; FACES + 1]> = (awake.iter())
            .map(|slot| {
                let at = self.chunks.at(*slot);
                std::array::from_fn(|face| match face {
                    FACES => sky.find(at),
                    face => sky.find(beside(at, face)),
                })
            })
            .collect();
        let airs = sky.known();
        let skins = self.with_hot(&awake, |fire, at, hot| {
            fire.skins_of(awake[at], hot, near[at].map(|near| &airs[near]))
        });
        let mut cracked = Vec::new();
        let mut steams = Vec::new();
        for (slot, skins) in awake.into_iter().zip(skins) {
            for (index, wet) in skins.wet {
                self.chunks.get_mut(slot).wet[usize::from(index)] = wet;
            }
            for (index, what) in skins.changed {
                let kind = self.chunks.get(slot).kinds[usize::from(index)];
                self.happens(self.chunks.cell(Spot { slot, index }), what, kind);
            }
            steams.extend(skins.steams);
            cracked.extend(skins.cracked);
        }
        for (cell, kilograms) in steams {
            self.steam(cell, kilograms, sky);
        }
        self.crack(cracked);
    }

    /// `near` is the air of the chunks beside it, by its faces, and its own.
    fn skins_of(&self, slot: u32, hot: &mut Hot, near: [&Airs; FACES + 1]) -> Skins {
        let mut skins = Skins::default();
        let area = self.edge * self.edge;
        let open = self.open(slot);
        // What is closed in all round and as cold as ever stays so.
        let mut cells = hot.stirred;
        let hot_air = (near.iter().flat_map(|near| &near.airs)).any(|air| air.warmth >= HOT_AIR);
        let solid = &self.chunks.get(slot).solid;
        for (row, cells) in cells.iter_mut().enumerate() {
            if hot_air {
                *cells |= open.iter().fold(0, |any, rows| any | rows[row]);
            }
            *cells &= solid[row];
        }
        for index in numbers(&cells) {
            let plot = self.chunks.get(slot);
            let stirred = has(&hot.stirred, index);
            let [warm, gain, creep, fire] = if stirred {
                [&hot.warm, &hot.gain, &hot.creep, &hot.fire].map(|all| all[index])
            } else {
                [0.0; 4]
            };
            let burning = fire > 0.0;
            let Some(matter) = &self.matter[usize::from(plot.burns(index))] else {
                if stirred {
                    hot.warm[index] = 0.0;
                }
                continue;
            };
            // What nothing struck may still stand in hot air, and a wall or a
            // pane has a cool side too: the warmest warms it, and the freshest
            // lets it burn.
            let mut over: Option<Air> = None;
            let mut warmest = 0;
            for (face, rows) in open.iter().enumerate() {
                if rows[index / SIDE] >> (index % SIDE) & 1 == 0 {
                    continue;
                }
                let (next, leaves) = beyond(index, face);
                let by = near[if leaves { face } else { FACES }].at(next);
                over = Some(match over {
                    Some(over) if over.warmth >= by.warmth => Air {
                        fresh: over.fresh.max(by.fresh),
                        ..over
                    },
                    _ => {
                        warmest = face;
                        Air {
                            fresh: over.map_or(by.fresh, |over| over.fresh.max(by.fresh)),
                            ..*by
                        }
                    }
                });
            }
            let by = over.unwrap_or(Air::OUTSIDE);
            if gain == 0.0 && creep == 0.0 && warm < WARM && !burning && by.warmth < HOT_AIR {
                if stirred {
                    hot.warm[index] = 0.0;
                    hot.stirred[index / SIDE] &= !(1 << (index % SIDE));
                }
                continue;
            }
            let feeds = if burning {
                matter.feeds() * by.fresh
            } else {
                0.0
            };
            let [watts, slope] = by.warms(warm, matter.sheds);
            let joules = (watts + feeds) * SECONDS + gain / area;
            // Where a front eats its way in, the cell's warmth says how far it
            // has come, and that does not cool away.
            let cools = joules / (matter.skin + slope * SECONDS);
            let mut warm = warm
                + if creep > 0.0 {
                    cools.max(0.0) + creep
                } else {
                    cools
                };
            let wet = plot.wet[index];
            let mut dries = 0.0;
            if warm > BOILS && wet > 0.0 {
                dries = ((warm - BOILS) * matter.skin / EVAPORATION).min(wet);
                warm -= dries * EVAPORATION / matter.skin;
            }
            let spent = plot.left[index] <= 0.0 && plot.covers[index] == 0;
            let spot = Spot {
                slot,
                index: index as u16,
            };
            let ignites = || matter.ignites * (1.0 + self.unlike(spot, matter, warm));
            let what = if matter.breaks {
                if warm >= ignites() {
                    skins.cracked.push(spot);
                }
                None
            } else if burning {
                (warm < ignites() * HOLDS_ON).then_some(What::Out)
            } else {
                let may = !spent && over.is_some() && by.fresh > 0.2;
                (may && warm >= ignites()).then_some(What::Caught)
            };
            if over.is_some() && dries > 0.0 {
                let over = beside(self.chunks.cell(spot), warmest);
                skins.steams.push((over, dries * area));
            }
            if dries > 0.0 {
                skins.wet.push((index as u16, wet - dries));
            }
            hot.gain[index] = 0.0;
            if burning || wet > WET || by.fresh < 0.2 {
                hot.creep[index] = 0.0;
            }
            hot.warm[index] = warm.max(-crate::AMBIENT);
            mark(&mut hot.stirred, index);
            if let Some(what) = what {
                hot.catches(index, if what == What::Out { 0.0 } else { SPARK });
                skins.changed.push((index as u16, what));
            }
        }
        skins
    }

    /// How far the warmth a cell catches or cracks at is from its kind's, as a
    /// share. A body's cells stay what they are wherever it goes.
    fn unlike(&self, spot: Spot, matter: &Matter, warm: f32) -> f32 {
        let (seed, own) = self.named(spot);
        if !matter.breaks {
            UNLIKE * (Draws::of(seed, 0, own).draw() - 0.5)
        } else if warm > matter.ignites * (1.0 - UNLIKE_PIECES / 2.0) {
            let piece = piece(seed, own, self.pieces());
            UNLIKE_PIECES * (Draws::of(seed, 1, piece).draw() - 0.5)
        } else {
            0.0
        }
    }

    /// What draws for a cell start from: its body's number and its place there,
    /// if it is a body's.
    fn named(&self, spot: Spot) -> (u64, Cell) {
        match self.body_at(spot) {
            Some((id, own)) => (self.seed ^ id, own.map(|along| along as i32)),
            None => (self.seed, self.chunks.cell(spot)),
        }
    }

    /// Cells along what cracks off as one.
    fn pieces(&self) -> f32 {
        (PIECE / self.edge).max(1.0)
    }

    /// Lets the pieces fall out that cells are of.
    fn crack(&mut self, mut cracked: Vec<Spot>) {
        let mut queued: BTreeSet<Spot> = cracked.iter().copied().collect();
        while let Some(spot) = cracked.pop() {
            let index = usize::from(spot.index);
            let plot = self.chunks.get(spot.slot);
            let kind = plot.kinds[index];
            // Gone with one before it.
            if kind == 0 {
                continue;
            }
            let (seed, own) = self.named(spot);
            let of = piece(seed, own, self.pieces());
            for face in 0..FACES {
                let Some(next) = self.chunks.beside(spot, face) else {
                    continue;
                };
                if queued.contains(&next) {
                    continue;
                }
                let (its, own) = self.named(next);
                let same = self.chunks.get(next.slot).kinds[usize::from(next.index)] == kind;
                if same && its == seed && piece(seed, own, self.pieces()) == of {
                    queued.insert(next);
                    cracked.push(next);
                }
            }
            let cell = self.chunks.cell(spot);
            self.happens(cell, What::Broke, kind);
            let plot = self.chunks.get_mut(spot.slot);
            plot.touched |= !plot.bodies.contains_key(&spot.index);
            plot.renew(index, 0, 0);
            self.part(spot);
        }
    }

    /// Chunks where nothing has happened for a while stop being stepped, and
    /// those that are as the ground was given are forgotten.
    fn sleep(&mut self) {
        let damp = self.damp;
        for slot in self.chunks.slots() {
            let plot = self.chunks.get_mut(slot);
            let Some(hot) = &plot.hot else { continue };
            let busy = |rows: &Rows, all: &[f32; CELLS], least: f32| {
                numbers(rows).any(|index| all[index] > least)
            };
            if numbers(&hot.flaming).any(|index| hot.flame(index) > 0.0)
                || busy(&hot.stirred, &hot.warm, WARM)
                || hot.on_fire().next().is_some()
            {
                plot.calm = 0;
                self.ask_around(slot);
                continue;
            }
            plot.calm += 1;
            if plot.calm < DOZE {
                continue;
            }
            plot.hot = None;
            plot.damp = damp;
            // Water on a body goes along with it.
            let wetted = |(index, wet): (usize, &f32)| {
                (*wet - damp).abs() > WET
                    && *wet > WET
                    && !plot.bodies.contains_key(&(index as u16))
            };
            if !plot.touched && !plot.wet.iter().enumerate().any(wetted) {
                for id in self.bodies_in(slot) {
                    self.lift(id);
                }
                self.chunks.take(slot);
            }
        }
    }

    /// Ground next to where something happens is wanted before a flame gets
    /// there.
    fn ask_around(&mut self, slot: u32) {
        let at = self.chunks.at(slot);
        for face in 0..FACES {
            let beside = beside(at, face);
            if self.chunks.slot(beside).is_none() {
                self.wants.insert(beside);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ground, Plot};

    /// Else a fire in the gaps between bales and boards spreads half as wide in
    /// a minute, though one in the open is the same.
    #[test]
    fn a_flame_gets_what_the_one_before_it_left_of_its_reach() {
        let (row, x) = (40, 5);
        let mut plot = Plot::new(Ground::air());
        let hot = plot.hot();
        let step = |hot: &mut Hot, joules: f32, reach: f32| {
            hot.lift_flames();
            hot.comes_far(row, x, joules, reach);
            hot.meet_flames();
            let flame = &hot.flames[row];
            [flame.joules[x], flame.reach[x]]
        };
        assert_eq!(step(hot, 500.0, 3.0), [500.0, 3.0]);
        // What it touches takes all of it.
        *hot.flame_mut(row * SIDE + x) = 0.0;
        // Steps without one there, but for one beside it.
        for _ in 0..3 {
            hot.lift_flames();
            hot.comes_far(row, x + 1, 100.0, 1.0);
            hot.meet_flames();
            hot.lift_flames();
            hot.meet_flames();
        }
        assert_eq!(step(hot, 4.0, 2.0), [4.0, 2.0 + 3.0 / 4.0]);
        // Of two that come at once, the sum begins with what was left.
        *hot.flame_mut(row * SIDE + x) = 0.0;
        let (left, joules, reach) = (2.75_f32, 1.0_f32, 1.3_f32);
        hot.lift_flames();
        hot.comes_far(row, x, joules, reach);
        hot.comes_far(row, x, joules, reach);
        hot.meet_flames();
        let (each, both) = (joules * reach, joules + joules);
        let sum = left + each + each;
        assert_ne!(sum, each + each + left);
        assert_eq!(hot.flames[row].reach[x], sum / both);
    }
}
