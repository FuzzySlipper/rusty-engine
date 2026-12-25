//! One step of a fire.

use std::collections::BTreeSet;

use crate::{
    beside,
    cells::{chunk_of, piece, Draws, Walk, DOWN, FACES, SIDES, UP},
    matter::{BOILS, EVAPORATION},
    Air, Cell, Change, Fire, Matter, Put, Remains, Spot, What, CELLS, STEP,
};

const SECONDS: f32 = STEP as f32;
/// Metres a second that flames rise.
const RISE: f32 = 2.0;
/// The share of a rising flame that goes to each side as it flickers.
const FLICKER: f32 = 0.03;
/// Metres a flame reaches that carries a megawatt through a metre of width;
/// others go by the two thirds power, as line fires and wall flames do.
const REACH: f32 = 4.0;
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
/// What counts as warm and as wet (too wet for a front to eat into), and steps
/// before a chunk where nothing is goes to sleep.
pub(crate) const WARM: f32 = 1.0;
const WET: f32 = 1e-4;
const DOZE: u32 = 10;
/// Kilograms a square metre and second that open ground dries by, and the most
/// rain leaves on it.
const DRIES: f32 = 1.5e-4;
const PUDDLES: f32 = 1.5;

/// The shares of a flame that a wind and its own rise take through each face in
/// a step, before anything is in the way.
fn ways(wind: [f32; 3], edge: f32) -> [f32; FACES] {
    let gone = |speed: f32| speed * SECONDS / edge;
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

impl Fire {
    /// Rain falls and dries where nothing else happens.
    pub(crate) fn weather(&mut self) {
        let change = if self.rain > 0.0 { self.rain } else { -DRIES };
        self.damp = (self.damp + change * SECONDS).clamp(0.0, PUDDLES);
    }

    pub(crate) fn step(&mut self, air: &impl Fn(Cell) -> Air) {
        self.steams.clear();
        self.stand_bodies();
        self.settle_puts(air);
        self.move_flames(air);
        self.light_torches();
        self.lick(air);
        self.burn(air);
        self.skins(air);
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
        let plot = self.chunks.get_mut(slot);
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
                plot.wet[top] = (plot.wet[top] + water).clamp(0.0, matter.holds);
            }
        }
    }

    fn settle_puts(&mut self, air: &impl Fn(Cell) -> Air) {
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
                    self.kindle(spot, now);
                    if steps > 1 {
                        self.waits.push((cell, Put::Flame(joules - now, steps - 1)));
                    }
                }
                Put::Water(water) if !solid => {
                    let hot = self.chunks.get_mut(spot.slot).hot.as_mut();
                    let joules = hot.map_or(0.0, |hot| std::mem::take(&mut hot.flame[index]));
                    let over = (air(cell).warmth - BOILS).max(0.0) * AIR * self.edge.powi(3);
                    // However often it is sprayed in a step.
                    let cools = f32::from(u8::from(sprayed.insert(cell))) * COOLS * over;
                    let dries = water * self.edge * self.edge * SPRAY * EVAPORATION;
                    let takes = dries.min(joules + cools);
                    self.account.to_water += f64::from(takes);
                    self.warm_air(cell, joules - takes);
                    self.steam(cell, takes / EVAPORATION);
                }
                Put::Gust(speed) if speed < STILL => {}
                Put::Gust(_) if !solid => {
                    let hot = self.chunks.get_mut(spot.slot).hot.as_mut();
                    let joules = hot.map_or(0.0, |hot| std::mem::take(&mut hot.flame[index]));
                    self.warm_air(cell, joules);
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
    fn feed(&mut self, at: Spot, joules: f32) {
        self.wake(at.slot);
        let megawatts = joules / SECONDS / self.edge / 1e6;
        let hot = self.chunks.get_mut(at.slot).hot();
        let index = usize::from(at.index);
        let passes = if hot.came[index] > 0.0 {
            hot.reach[index]
        } else {
            0.0
        };
        hot.flame[index] += joules;
        hot.reach[index] = passes + REACH.powf(1.5) * megawatts;
        hot.came[index] += joules;
    }

    /// Puts flame into a cell of air, or into the air by a solid one.
    fn kindle(&mut self, spot: Spot, joules: f32) {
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
        let touches = (joules / (SECONDS * area * THICK)).min(1.0) * LICKS * area * SECONDS;
        let below = below.map(|below| (below, touches.min(joules * TAKES)));
        self.feed(at, joules - below.map_or(0.0, |(_, takes)| takes));
        if let Some((below, takes)) = below {
            self.strike(below, takes);
            self.light_patch(below);
        }
    }

    /// Holds a flame to a patch of a cell that a front can go on from by
    /// itself. The cell as a whole hardly warms by that.
    fn light_patch(&mut self, spot: Spot) {
        let index = usize::from(spot.index);
        let plot = self.chunks.get(spot.slot);
        let Some(matter) = self.matter[usize::from(plot.burns(index))] else {
            return;
        };
        let creeps = matter.creeps * SECONDS / self.edge;
        if creeps <= 0.0 || plot.wet[index] > WET {
            return;
        }
        // A step in as many as a patch takes to warm, on the whole.
        let steps = matter.skin * matter.ignites / (LICKS * SECONDS);
        let cell = self.chunks.cell(spot);
        if Draws::of(self.seed, self.steps, cell).draw() * steps < 1.0 {
            let hot = self.chunks.get_mut(spot.slot).hot();
            hot.creep[index] = hot.creep[index].max(matter.ignites * creeps * SPREADS);
        }
    }

    fn warm_air(&mut self, cell: Cell, joules: f32) {
        if joules != 0.0 {
            self.account.to_air += f64::from(joules);
            self.given.airs.push((cell, [joules, 0.0, 0.0, 0.0]));
        }
    }

    /// Water that dried goes into the air of a cell.
    fn steam(&mut self, cell: Cell, kilograms: f32) {
        let grams = 1e3 * kilograms;
        if grams > 0.0 {
            self.account.steam += f64::from(grams);
            self.given.airs.push((cell, [0.0, 0.0, 0.0, grams]));
            self.steams.push((cell, grams));
        }
    }

    fn light_torches(&mut self) {
        let torches: Vec<_> = self.torches.values().copied().collect();
        for torch in torches {
            let cell = torch.at.map(|along| along.floor() as i32);
            match self.chunks.spot(cell) {
                Some(spot) => {
                    let joules = torch.watts * SECONDS;
                    self.account.released += f64::from(joules);
                    self.kindle(spot, joules);
                }
                None => {
                    self.wants.insert(chunk_of(cell));
                }
            }
        }
    }

    /// Every cell of air with flame in it, and the joules.
    fn flames(&self) -> Vec<(Spot, f32)> {
        let mut flames = Vec::new();
        for slot in self.chunks.slots() {
            let Some(hot) = &self.chunks.get(slot).hot else {
                continue;
            };
            for index in (0..CELLS).filter(|index| hot.flame[*index] > 0.0) {
                let spot = Spot {
                    slot,
                    index: index as u16,
                };
                flames.push((spot, hot.flame[index]));
            }
        }
        flames
    }

    /// Flames go up and with the wind, along what is over them, and burn out
    /// by the way they went.
    fn move_flames(&mut self, air: &impl Fn(Cell) -> Air) {
        let edge = self.edge;
        let flames: Vec<(Spot, f32, f32)> = (self.flames().into_iter())
            .map(|(spot, joules)| {
                let hot = self.chunks.get_mut(spot.slot).hot();
                let index = usize::from(spot.index);
                hot.flame[index] = 0.0;
                (spot, joules, std::mem::take(&mut hot.reach[index]))
            })
            .collect();
        for slot in self.chunks.slots() {
            if let Some(hot) = &mut self.chunks.get_mut(slot).hot {
                hot.came = [0.0; CELLS];
            }
        }
        // What stays where it was, and how far it reaches.
        let mut stay = Vec::with_capacity(flames.len());
        let mut into = Vec::with_capacity(flames.len());
        for (spot, joules, reach) in flames {
            let cell = self.chunks.cell(spot);
            let beyond = [0, 1, 2, 3, 4, 5].map(|face| self.chunks.beside(spot, face));
            let open = beyond.map(|spot| spot.is_none_or(|spot| !self.solid(spot)));
            let wind = air(cell).wind;
            let shares = shares(ways(wind, edge), open);
            // Wind draws a flame out, though by less than it goes faster.
            let drawn = (RISE / (RISE + wind[0].hypot(wind[2]))).sqrt();
            let goes: f32 = shares.iter().sum();
            let way = goes.max(0.3) * edge * drawn;
            let left = (1.0 - way / (reach * reach).cbrt()).max(0.0);
            let left = left * left.sqrt();
            let mut stays = joules * left;
            if stays < FAINT * edge * edge {
                stays = 0.0;
            }
            self.warm_air(cell, joules - stays);
            if stays == 0.0 {
                continue;
            }
            for face in 0..FACES {
                let part = stays * shares[face];
                if part <= 0.0 {
                    continue;
                }
                if let Some(to) = beyond[face] {
                    self.wake(to.slot);
                    let hot = self.chunks.get_mut(to.slot).hot();
                    let index = usize::from(to.index);
                    hot.flame[index] += part;
                    hot.came[index] += part;
                    hot.reach[index] += part * reach * left;
                    into.push(to);
                } else {
                    self.wants.insert(chunk_of(beside(cell, face)));
                    self.account.away += f64::from(part);
                }
            }
            stay.push((spot, stays * (1.0 - goes), reach * left));
        }
        // Flames that meet are as long as they were on average: most are parts
        // of one that went two ways.
        into.sort_unstable();
        into.dedup();
        for spot in into {
            let hot = self.chunks.get_mut(spot.slot).hot();
            let index = usize::from(spot.index);
            hot.reach[index] /= hot.came[index];
        }
        for (spot, joules, reach) in stay {
            let hot = self.chunks.get_mut(spot.slot).hot();
            let index = usize::from(spot.index);
            hot.flame[index] += joules;
            if hot.came[index] == 0.0 {
                hot.reach[index] = reach;
            }
        }
    }

    /// Flames warm what they touch.
    fn lick(&mut self, air: &impl Fn(Cell) -> Air) {
        let area = self.edge * self.edge;
        for (spot, joules) in self.flames() {
            // A flame stands off the ground it rises from until wind lays it
            // down.
            let wind = air(self.chunks.cell(spot)).wind;
            let blows = wind[0].hypot(wind[2]);
            let lies = (blows / (blows + RISE)).powi(2);
            let touches = (joules / (SECONDS * area * THICK)).min(1.0);
            let most = (LICKS * touches * area * SECONDS).min(joules * TAKES);
            let mut left = joules;
            for face in 0..FACES {
                let Some(solid) = self.chunks.beside(spot, face).filter(|to| self.solid(*to))
                else {
                    continue;
                };
                let each = if face == DOWN { most * lies } else { most };
                // The gas that comes out of a burning surface holds flames off.
                let burns = (self.chunks.get(solid.slot).hot.as_ref())
                    .map_or(0.0, |hot| hot.fire[usize::from(solid.index)]);
                let each = each * (1.0 - SHIELDS * burns);
                self.strike(solid, each);
                left -= each;
            }
            self.chunks.get_mut(spot.slot).hot().flame[usize::from(spot.index)] = left.max(0.0);
        }
    }

    /// Gives heat to a solid cell: to its skin if it can burn.
    fn strike(&mut self, spot: Spot, joules: f32) {
        let index = usize::from(spot.index);
        let burns = self.chunks.get(spot.slot).burns(index);
        if self.matter[usize::from(burns)].is_some() {
            self.account.to_skins += f64::from(joules);
            self.wake(spot.slot);
            self.chunks.get_mut(spot.slot).hot().gain[index] += joules;
        } else {
            self.account.to_solids += f64::from(joules);
            let cell = self.chunks.cell(spot);
            self.given.solids.push((cell, joules));
        }
    }

    /// Cells on fire use themselves up, and give flames, light and smoke.
    fn burn(&mut self, air: &impl Fn(Cell) -> Air) {
        let area = self.edge * self.edge;
        let mut lit = Vec::new();
        for slot in self.chunks.slots() {
            let plot = self.chunks.get(slot);
            let Some(hot) = &plot.hot else { continue };
            for index in (0..CELLS).filter(|index| hot.fire[*index] > 0.0) {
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
        for (spot, matter) in lit {
            let index = usize::from(spot.index);
            let cell = self.chunks.cell(spot);
            let mut faces: Vec<(usize, Option<Spot>)> = [UP, 0, 1, 4, 5, DOWN]
                .into_iter()
                .map(|face| (face, self.chunks.beside(spot, face)))
                .filter(|(_, to)| to.is_none_or(|to| !self.solid(to)))
                .collect();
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
                        Some(hot.flame[usize::from(to.index)])
                    });
                    ways[*face] = hot.unwrap_or(0.0);
                }
                faces.sort_by(|a, b| ways[b.0].total_cmp(&ways[a.0]));
            }
            let all: f32 = ways.iter().sum();
            let over = beside(cell, faces[0].0);
            let around = air(over);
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
            self.given.airs.push((over, [0.0, grams, joules, 0.0]));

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
                    Some(to) => self.feed(*to, part),
                    None => {
                        self.wants.insert(chunk_of(beside(cell, *face)));
                        self.account.away += f64::from(part);
                    }
                }
            }
            self.shine(cell, &faces, joules * SHINES, rays);
            self.creep(spot, matter.creeps * SECONDS / self.edge, around.wind);
            self.use_up(spot, matter, fire * SECONDS / matter.seconds);
        }
    }

    /// Sends a cell's light out, by as many rays as the fire can afford: a
    /// share of a ray is one that goes now and then, with more in it.
    fn shine(&mut self, cell: Cell, faces: &[(usize, Option<Spot>)], joules: f32, rays: f32) {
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
            let walk = Walk::new(from, way, SIGHT / self.edge);
            let hit = (self.chunks).meet(walk, beside(cell, face), |plot, at| plot.kinds[at] != 0);
            match hit {
                Some(spot) => self.strike(spot, each),
                None => self.account.away += f64::from(each),
            }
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
                hot.creep[index] = hot.creep[index].max(matter.ignites * share);
            }
        }
    }

    fn use_up(&mut self, spot: Spot, matter: Matter, share: f32) {
        let index = usize::from(spot.index);
        let cell = self.chunks.cell(spot);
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
        plot.left[index] = was - share;
        let left = plot.left[index];
        if let (Some(char), true) = (matter.chars, was > 0.5 && left <= 0.5) {
            plot.kinds[index] = char;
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
            plot.kinds[index] = kind;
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
    fn skins(&mut self, air: &impl Fn(Cell) -> Air) {
        let area = self.edge * self.edge;
        let mut cracked = Vec::new();
        let mut steams = Vec::new();
        for slot in self.chunks.slots() {
            if self.chunks.get(slot).hot.is_none() {
                continue;
            }
            if self.rain > 0.0 {
                self.rain_on(slot, self.rain * SECONDS);
            }
            for index in 0..CELLS {
                let spot = Spot {
                    slot,
                    index: index as u16,
                };
                let plot = self.chunks.get(slot);
                if plot.kinds[index] == 0 {
                    continue;
                }
                let hot = plot.hot.as_ref().expect("woken");
                let (warm, gain) = (hot.warm[index], hot.gain[index]);
                let (creep, burning) = (hot.creep[index], hot.fire[index] > 0.0);
                let burns = plot.burns(index);
                let Some(matter) = self.matter[usize::from(burns)] else {
                    if warm != 0.0 {
                        self.chunks.get_mut(slot).hot().warm[index] = 0.0;
                    }
                    continue;
                };
                // What nothing struck may still stand in hot air, and a wall or
                // a pane has a cool side too: the warmest warms it, and the
                // freshest lets it burn.
                let mut over: Option<Air> = None;
                let mut beyond = self.chunks.cell(spot);
                for face in 0..FACES {
                    if (self.chunks.beside(spot, face)).is_some_and(|to| self.solid(to)) {
                        continue;
                    }
                    let to = beside(self.chunks.cell(spot), face);
                    let by = air(to);
                    let fresh = over.map_or(by.fresh, |over| over.fresh.max(by.fresh));
                    let warmest =
                        over.filter(|over| over.warmth >= by.warmth)
                            .unwrap_or_else(|| {
                                beyond = to;
                                by
                            });
                    over = Some(Air { fresh, ..warmest });
                }
                let by = over.unwrap_or(Air::OUTSIDE);
                if gain == 0.0 && creep == 0.0 && warm < WARM && !burning && by.warmth < 20.0 {
                    if warm != 0.0 {
                        self.chunks.get_mut(slot).hot().warm[index] = 0.0;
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
                // Where a front eats its way in, the cell's warmth says how
                // far it has come, and that does not cool away.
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
                let cell = self.chunks.cell(spot);
                // A body's cells stay what they are wherever it goes.
                let (seed, own) = self.named(spot);
                let unlike = if !matter.breaks {
                    UNLIKE * (Draws::of(seed, 0, own).draw() - 0.5)
                } else if warm > matter.ignites * (1.0 - UNLIKE_PIECES / 2.0) {
                    let piece = piece(seed, own, self.pieces());
                    UNLIKE_PIECES * (Draws::of(seed, 1, piece).draw() - 0.5)
                } else {
                    0.0
                };
                let ignites = matter.ignites * (1.0 + unlike);
                let kind = plot.kinds[index];
                let plot = self.chunks.get_mut(slot);
                plot.wet[index] = wet - dries;
                if over.is_some() {
                    steams.push((beyond, dries * area));
                }
                let hot = plot.hot();
                hot.gain[index] = 0.0;
                if burning || wet > WET || by.fresh < 0.2 {
                    hot.creep[index] = 0.0;
                }
                hot.warm[index] = warm.max(-crate::AMBIENT);
                if matter.breaks {
                    if warm >= ignites {
                        cracked.push(spot);
                    }
                } else if burning && warm < ignites * HOLDS_ON {
                    hot.fire[index] = 0.0;
                    self.happens(cell, What::Out, kind);
                } else if !burning && warm >= ignites && !spent && over.is_some() && by.fresh > 0.2
                {
                    hot.fire[index] = SPARK;
                    self.happens(cell, What::Caught, kind);
                }
            }
        }
        for (cell, kilograms) in steams {
            self.steam(cell, kilograms);
        }
        self.crack(cracked);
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
                let (its, own) = self.named(next);
                let same = self.chunks.get(next.slot).kinds[usize::from(next.index)] == kind;
                if same && its == seed && piece(seed, own, self.pieces()) == of {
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
            let busy = |all: &[f32; CELLS], least: f32| all.iter().any(|some| *some > least);
            if busy(&hot.flame, 0.0) || busy(&hot.fire, 0.0) || busy(&hot.warm, WARM) {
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
