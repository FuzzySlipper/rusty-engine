//! Air as a gas: what it is in one spot, and what crosses between two.

use crate::lanes::{Lanes, LANES};

/// The ratio of its specific heats.
pub(crate) const GAMMA: f64 = 1.4;
const G: f32 = GAMMA as f32;
/// Air at rest outside.
pub(crate) const OUTSIDE: Gas = Gas {
    density: 1.204,
    speed: [0.0; 3],
    pressure: 101_325.0,
    // The root of 1.4 times the pressure in a kilogram.
    sound: 343.25,
};
/// The thinnest and the least pressed that air may get.
const THIN: f64 = 1.0e-3;
const FAINT: f64 = 10.0;

/// In a cubic metre: kilograms, their momentum, and joules, those of the air's
/// own pressure too.
pub(crate) type Amounts = [f64; 5];

#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(align(32))]
pub(crate) struct Gas {
    pub density: f32,
    pub speed: [f32; 3],
    pub pressure: f32,
    /// The speed of sound in it.
    pub sound: f32,
}

impl Gas {
    pub fn of(amounts: &Amounts) -> Self {
        let density = amounts[0].max(THIN);
        let thinned = 1.0 / density;
        let [x, y, z] = [amounts[1], amounts[2], amounts[3]];
        let moving = 0.5 * thinned * (x * x + y * y + z * z);
        let pressure = ((GAMMA - 1.0) * (amounts[4] - moving)).max(FAINT);
        Self {
            density: density as f32,
            speed: [x, y, z].map(|along| (along * thinned) as f32),
            pressure: pressure as f32,
            sound: ((GAMMA * pressure * thinned) as f32).sqrt(),
        }
    }

    pub fn amounts(&self) -> Amounts {
        let density = f64::from(self.density);
        let [x, y, z] = self.speed.map(f64::from);
        let moving = 0.5 * density * (x * x + y * y + z * z);
        [
            density,
            x * density,
            y * density,
            z * density,
            f64::from(self.pressure) / (GAMMA - 1.0) + moving,
        ]
    }

    /// Pascals over the outside's.
    pub fn over(&self) -> f32 {
        self.pressure - OUTSIDE.pressure
    }

    /// The pressure over the outside's on a wall that it runs against at so
    /// many metres a second, or away from below 0.
    pub fn against(&self, towards: f32) -> f32 {
        let half = 0.25 * (G + 1.0) * towards;
        let runs = if towards > 0.0 {
            half + (half * half + self.sound * self.sound).sqrt()
        } else {
            (self.sound + half).max(0.0)
        };
        let pressure = self.pressure + self.density * towards * runs;
        pressure.max(FAINT as f32) - OUTSIDE.pressure
    }
}

/// The airs in a row across openings of one axis: the cell before the low one,
/// the two that it is between, and the one behind. Speeds are along the axis
/// and the two across it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Rows {
    density: [Lanes; 4],
    speed: [[Lanes; 4]; 3],
    pressure: [Lanes; 4],
    sound: [Lanes; 4],
}

impl Rows {
    /// Those of [`LANES`] openings.
    #[inline(always)]
    pub fn of(axis: usize, rows: [[&Gas; 4]; LANES]) -> Self {
        const ACROSS: [[usize; 3]; 3] = [[0, 1, 2], [1, 2, 0], [2, 0, 1]];
        let [along, one, other] = ACROSS[axis];
        let [a, b, c, d] = rows;
        // Written out: a closure for each number would be called, and a vector
        // read right after its parts were written waits for them.
        macro_rules! at {
            ($at:literal, $($of:tt)+) => {
                Lanes([a[$at].$($of)+, b[$at].$($of)+, c[$at].$($of)+, d[$at].$($of)+])
            };
        }
        macro_rules! all {
            ($($of:tt)+) => {
                [at!(0, $($of)+), at!(1, $($of)+), at!(2, $($of)+), at!(3, $($of)+)]
            };
        }
        Self {
            density: all!(density),
            speed: [all!(speed[along]), all!(speed[one]), all!(speed[other])],
            pressure: all!(pressure),
            sound: all!(sound),
        }
    }
}

/// What crosses a square metre in a second at each opening: kilograms, their
/// momentum along the axis and across it, joules; the pressure there, and the
/// speed. Pressure counts from the outside's, in the momentum too.
#[derive(Debug, Clone, Default)]
pub(crate) struct Crossings {
    pub mass: Lanes,
    pub momentum: [Lanes; 3],
    pub energy: Lanes,
    pub over: Lanes,
    pub speed: Lanes,
}

impl Crossings {
    /// What crosses openings of so many square metres in so many seconds, each
    /// by itself.
    #[inline(always)]
    pub fn through(&self, axis: usize, much: Lanes) -> [Flux; LANES] {
        const WHERE: [[usize; 3]; 3] = [[0, 1, 2], [2, 0, 1], [1, 2, 0]];
        let [x, y, z] = WHERE[axis];
        let (x, y, z) = (
            self.momentum[x] * much,
            self.momentum[y] * much,
            self.momentum[z] * much,
        );
        let (mass, energy) = (self.mass * much, self.energy * much);
        let (over, room) = (self.over * much, self.speed * much);
        macro_rules! one {
            ($k:literal) => {
                Flux([
                    mass.0[$k],
                    x.0[$k],
                    y.0[$k],
                    z.0[$k],
                    energy.0[$k],
                    over.0[$k],
                    room.0[$k],
                    0.0,
                ])
            };
        }
        [one!(0), one!(1), one!(2), one!(3)]
    }
}

/// What crosses an opening in a step: [`Amounts`], the pressure's part of the
/// momentum, and cubic metres.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(align(32))]
pub(crate) struct Flux(pub [f32; 8]);

/// How something changes across a cell, by the cells on both sides.
#[inline(always)]
fn slope(before: Lanes, here: Lanes, after: Lanes) -> Lanes {
    let (low, high) = (here - before, after - here);
    let least = (low.abs().min(high.abs()) * 2.0).min((low + high).abs() * 0.5);
    let none = Lanes::default();
    (low * high).over(none).pick(least.signed(low), none)
}

/// The air of the cell `at` on its side `to` an opening, half a step on:
/// density, speeds along the axis and across it, and pressure.
#[inline(always)]
fn face(rows: &Rows, at: usize, to: f32, half: f32) -> [Lanes; 5] {
    let row = |row: &[Lanes; 4]| (row[at], slope(row[at - 1], row[at], row[at + 1]));
    let ((d, ds), (p, ps)) = (row(&rows.density), row(&rows.pressure));
    let [(u, us), (v, vs), (w, ws)] = [
        row(&rows.speed[0]),
        row(&rows.speed[1]),
        row(&rows.speed[2]),
    ];
    let dense = d + ds * to - (u * ds + d * us) * half;
    let pressed = p + ps * to - (u * ps + p * us * G) * half;
    let part = Lanes::default() - u * half + to;
    let sound = (dense.over(d * 0.2)).and(pressed.over(p * 0.2));
    [
        sound.pick(dense, d),
        sound.pick(u + us * part - ps / d * half, u),
        sound.pick(v + vs * part, v),
        sound.pick(w + ws * part, w),
        sound.pick(pressed, p),
    ]
}

/// Finds what crosses at each opening: the airs sloped across their cells and
/// half a step on, and the waves between them as three. `run` is the part of a
/// cell that a metre a second crosses in the step.
#[inline(always)]
pub(crate) fn cross(rows: &Rows, run: f32) -> Crossings {
    let [dl, ul, vl, wl, pl] = face(rows, 1, 0.5, 0.5 * run);
    let [dr, ur, vr, wr, pr] = face(rows, 2, -0.5, 0.5 * run);
    let (cl, cr) = (rows.sound[1], rows.sound[2]);
    let down = (ul - cl).min(ur - cr);
    let up = (ul + cl).max(ur + cr);
    let (low, high) = (dl * (down - ul), dr * (up - ur));
    let parts = (pr - pl + low * ul - high * ur) / (low - high);
    let middle = pl + low * (parts - ul);
    // Which side's air it is that crosses.
    let none = Lanes::default();
    let right = none.over(parts);
    let (d, u, p) = (right.pick(dr, dl), right.pick(ur, ul), right.pick(pr, pl));
    let (v, w) = (right.pick(vr, vl), right.pick(wr, wl));
    let (front, share) = (right.pick(up, down), right.pick(high, low));
    let energy = p * (1.0 / (G - 1.0)) + d * (u * u + v * v + w * w) * 0.5;
    // Behind its front, or, if it outruns that, as it is.
    let whole = right.differs(none.over(front));
    let packed = share / (front - parts);
    let stirred = packed * (energy / d + (parts - u) * (parts + p / share));
    let (d, energy) = (whole.pick(packed, d), whole.pick(stirred, energy));
    let (speed, pressure) = (whole.pick(parts, u), whole.pick(middle, p));
    let mass = d * speed;
    let over = pressure - OUTSIDE.pressure;
    Crossings {
        mass,
        momentum: [mass * speed + over, mass * v, mass * w],
        energy: (energy + pressure) * speed,
        over,
        speed,
    }
}
