//! The smoke of black powder in the open air.
//!
//! A shot gives a few [`Cloud`]s, each a Gaussian of smoke: they jet from the
//! muzzle and are stopped by the air they take in, spread, lean and drift with
//! the wind, rise while they are warm, and settle over minutes. Clouds that
//! have grown into one another become one ([`Bank`]'s `most`), so a battle's
//! smoke costs no more than its first volleys'.
//!
//! Metres, seconds, grams of powder. How much smoke there is, is counted in
//! the square metres it hides: the light a cloud lets through along a line is
//! `exp(-hidden area over the line, by its square metre)`. Nothing solid stops
//! the smoke but the ground, a level one for each shot.

mod shape;
#[cfg(test)]
mod tests;

use shape::Spread;

/// Metres per second of the gas a gram of powder throws out, by the grams of
/// air and smoke it moves.
const THRUST: f32 = 0.6;
/// How wide a jet is where it has got to, as a share of the way there.
const WIDENING: f32 = 0.25;
const AIR_DENSITY: f32 = 1.2;
/// A shot's smoke along its jet: how far each part gets, as a share of its
/// head's way, and the share of the smoke in it.
const PARTS: [(f32, f32); 4] = [(1.0, 0.36), (0.7, 0.28), (0.43, 0.22), (0.18, 0.14)];
/// A jet slower than this is the air's, metres per second.
const SPENT: f32 = 0.25;
/// How long powder smoke is warmer than the air, seconds.
const COOLING: f32 = 5.0;
/// Over which height the wind's speed is told, metres.
const WIND_HEIGHT: f32 = 2.0;
/// How the wind grows with height: by this power of it.
const WIND_PROFILE: f32 = 0.2;
/// Spreading in still air, and by each metre per second of wind, in square
/// metres per second; upward by a share of it.
const SPREADING: (f32, f32) = (0.05, 0.1);
const SPREADING_UP: f32 = 0.55;
/// Eddies that carry smoke about without spreading it: metres from one to the
/// next, seconds in which they turn over, and their share of the speed.
const EDDY_SIZES: [(f32, f32, f32); 2] = [(12.0, 17.0, 0.5), (33.0, 47.0, 0.5)];
/// Their speed in still air and by each metre per second of wind, and the
/// share of that upward.
const EDDIES: (f32, f32) = (0.06, 0.1);
const EDDIES_UP: f32 = 0.4;
/// Clouds that hide less than this at their thickest are gone.
const LEAST: f32 = 0.004;
/// The light's logarithm past which none is left to count.
const ALL: f32 = 12.0;
/// Clouds younger than this keep their own shape, seconds.
const YOUNG: f32 = 6.0;
/// Clouds farther apart than this many of their widths stay apart.
const REACH: f32 = 3.0;
/// The longest step taken at once, seconds.
const STEP: f32 = 0.05;

/// A shot, or anything that throws powder smoke out in a jet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shot {
    /// The muzzle.
    pub at: [f32; 3],
    /// Any length; zero is a charge going off in the open.
    pub direction: [f32; 3],
    /// Of powder: 5 for a pistol, 10 for a musket, 1,000 for a twelve-pounder.
    pub grams: f32,
    /// How high the muzzle is over the ground.
    pub height: f32,
}

/// How smoke is counted and how the air has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Policy {
    /// The square metres the smoke of a gram of powder hides.
    pub hides: f32,
    /// In which half of it settles, seconds.
    pub half_life: f32,
    /// Clouds kept, but for young ones and those far from any other: past it,
    /// those that have grown together are made one.
    pub most: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            hides: 2.2,
            half_life: 420.0,
            most: 384,
        }
    }
}

/// A Gaussian of smoke.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cloud {
    pub at: [f32; 3],
    /// The square metres it hides in all.
    pub hides: f32,
    /// Its covariance: xx, yy, zz, xy, xz, yz, in square metres.
    pub spread: [f32; 6],
    /// The way its jet goes, until that is spent.
    pub direction: [f32; 3],
    /// Seconds.
    pub age: f32,
    /// The height of the ground under it.
    pub ground: f32,
    /// How fast it still rises, metres per second.
    pub rise: f32,
    /// The rate its jet is stopped at: the fourth power of its way over the
    /// time, in metres to the fourth per second; 0 once spent.
    pub jet: f32,
}

impl Cloud {
    /// The light's logarithm it takes from the way between two points.
    fn along(&self, from: [f32; 3], to: [f32; 3]) -> f32 {
        let own = shape::along(self.at, &Spread(self.spread), from, to);
        // What would be under the ground is on it.
        let mirrored = |[x, y, z]: [f32; 3]| [x, 2.0 * self.ground - y, z];
        let turned = shape::along(self.at, &Spread(self.spread), mirrored(from), mirrored(to));
        self.hides * (own + turned)
    }

    /// The light's logarithm it takes from a way through its middle.
    fn thickest(&self) -> f32 {
        let widths = Spread(self.spread).widths();
        self.hides / (std::f32::consts::TAU * widths[0] * widths[1]).max(1e-6)
    }
}

/// All the smoke there is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bank {
    pub clouds: Vec<Cloud>,
    pub policy: Policy,
    /// How far the wind has taken the air there was when the first of them
    /// was let off, metres: what is drawn finer than a cloud goes with it.
    pub drifted: [f32; 3],
    /// Seconds since clouds were last joined.
    since_joined: f32,
}

impl Bank {
    pub fn discharge(&mut self, shot: Shot) {
        if shot.grams <= 0.0 {
            return;
        }
        let length = shape::length(shot.direction);
        let way = if length > 0.0 {
            shot.direction.map(|side| side / length)
        } else {
            [0.0; 3]
        };
        // A puff that takes in the air it goes through, whose momentum stays
        // what the gas had: its way grows by the fourth root of the time.
        let momentum = shot.grams * THRUST;
        let taken = AIR_DENSITY * 4.0 / 3.0 * std::f32::consts::PI * WIDENING.powi(3);
        let rate = 4.0 * momentum / taken;
        let first = 0.12 * shot.grams.cbrt() * 0.46;
        let rise = 0.16 * (shot.grams / 10.0).powf(0.25);
        for (reach, share) in PARTS {
            // One that has no way to go spreads as far as a jet would.
            let jet = rate * reach.powi(4);
            self.clouds.push(Cloud {
                at: shot.at,
                hides: shot.grams * self.policy.hides * share,
                spread: Spread::ball(first * reach).0,
                direction: way,
                age: 0.0,
                ground: shot.at[1] - shot.height,
                rise,
                jet,
            });
        }
    }

    /// `wind` is metres per second at two metres over the ground.
    pub fn step(&mut self, seconds: f32, wind: [f32; 2]) {
        if self.clouds.is_empty() {
            self.drifted = [0.0; 3];
            return;
        }
        let mut left = seconds;
        while left > 1e-6 {
            let step = left.min(STEP);
            for cloud in &mut self.clouds {
                cloud.step(step, wind);
            }
            left -= step;
        }
        self.drifted[0] += wind[0] * seconds;
        self.drifted[2] += wind[1] * seconds;
        let settled = 0.5f32.powf(seconds / self.policy.half_life.max(1.0));
        for cloud in &mut self.clouds {
            cloud.hides *= settled;
        }
        self.clouds
            .retain(|cloud| cloud.age < YOUNG || cloud.thickest() > LEAST);
        self.since_joined += seconds;
        if self.since_joined >= 0.5 {
            self.since_joined = 0.0;
            self.join();
        }
    }

    /// The share of light that gets from one point to another.
    pub fn seen(&self, from: [f32; 3], to: [f32; 3]) -> f32 {
        let mut taken = 0.0;
        for cloud in &self.clouds {
            taken += cloud.along(from, to);
            if taken > ALL {
                break;
            }
        }
        (-taken).exp()
    }

    /// Moves all of it: the coordinates' own origin has moved.
    pub fn shift(&mut self, by: [f32; 3]) {
        for (at, by) in self.drifted.iter_mut().zip(by) {
            *at += by;
        }
        for cloud in &mut self.clouds {
            for (at, by) in cloud.at.iter_mut().zip(by) {
                *at += by;
            }
            cloud.ground += by[1];
        }
    }

    /// Makes one of clouds that have grown together, those first whose joining
    /// changes least, until there are no more than are kept.
    fn join(&mut self) {
        let most = self.policy.most.max(1) as usize;
        while self.clouds.len() > most {
            self.clouds.sort_by(|a, b| a.at[0].total_cmp(&b.at[0]));
            let mut pairs: Vec<(f32, usize, usize)> = (0..self.clouds.len())
                .filter_map(|index| self.best_beside(index))
                .collect();
            pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut gone = vec![false; self.clouds.len()];
            let mut taken = gone.clone();
            for (_, one, other) in pairs.into_iter().take(self.clouds.len() - most) {
                if !taken[one] && !taken[other] {
                    self.clouds[one] = self.clouds[one].with(&self.clouds[other]);
                    (taken[one], taken[other], gone[other]) = (true, true, true);
                }
            }
            if !gone.contains(&true) {
                return;
            }
            let mut gone = gone.into_iter();
            self.clouds.retain(|_| !gone.next().unwrap_or(false));
        }
    }

    /// The cloud after `index`, sorted along x, that it is best joined with,
    /// and what that changes: the smoke moved by how far, in their widths.
    fn best_beside(&self, index: usize) -> Option<(f32, usize, usize)> {
        let one = &self.clouds[index];
        if one.age < YOUNG {
            return None;
        }
        let width = |cloud: &Cloud| Spread(cloud.spread).widths()[1];
        let mut best: Option<(f32, usize, usize)> = None;
        for (other, two) in self.clouds.iter().enumerate().skip(index + 1) {
            if two.at[0] - one.at[0] > REACH * width(one) {
                break;
            }
            let apart = [0, 1, 2].map(|axis| two.at[axis] - one.at[axis]);
            let far = shape::length(apart) / width(one).min(width(two));
            if two.age < YOUNG || far > REACH {
                continue;
            }
            let change = far * far * one.hides * two.hides / (one.hides + two.hides).max(1e-6);
            if best.is_none_or(|(least, ..)| change < least) {
                best = Some((change, index, other));
            }
        }
        best
    }
}

impl Cloud {
    fn step(&mut self, seconds: f32, wind: [f32; 2]) {
        let mut spread = Spread(self.spread);
        if self.jet > 0.0 {
            let direction = self.direction;
            let way = |age: f32| (self.jet * age).sqrt().sqrt();
            let (before, after) = (way(self.age), way(self.age + seconds));
            for (at, side) in self.at.iter_mut().zip(direction) {
                *at += side * (after - before);
            }
            // Its width is where its smoke's edge is, two deviations out.
            let wider = (0.5 * WIDENING).powi(2) * (after * after - before * before);
            spread.widen([wider; 3]);
            // And longer than wide: what left first is ahead.
            spread.stretch(direction, 1.6 * wider);
            if (after - before) < SPENT * seconds {
                self.jet = 0.0;
                self.direction = [0.0; 3];
            }
        }
        self.age += seconds;
        self.at[1] += self.rise * seconds;
        self.rise *= (-seconds / COOLING).exp();
        // The wind where it is, and how that changes over its height.
        let height = (self.at[1] - self.ground).max(0.3);
        let share = (height / WIND_HEIGHT).powf(WIND_PROFILE);
        let slope = WIND_PROFILE * share / height;
        let speed = wind[0].hypot(wind[1]);
        let eddies = self.eddies(EDDIES.0 + EDDIES.1 * speed);
        self.at[0] += (wind[0] * share + eddies[0]) * seconds;
        self.at[1] += EDDIES_UP * eddies[1] * seconds;
        self.at[2] += (wind[1] * share + eddies[2]) * seconds;
        spread.lean([wind[0] * slope * seconds, wind[1] * slope * seconds]);
        let wider = 2.0 * (SPREADING.0 + SPREADING.1 * speed) * seconds;
        spread.widen([wider, wider * SPREADING_UP, wider]);
        // Smoke on the ground spreads upward only, which lifts its middle.
        let tall = spread.0[1].max(0.0).sqrt();
        self.at[1] = self.at[1].max(self.ground + 0.35 * tall);
        self.spread = spread.0;
    }

    /// How eddies wider than it carry it, up to about `fast` metres per
    /// second: turning round, so that they bring smoke neither together nor
    /// apart, and told by its place and age alone.
    fn eddies(&self, fast: f32) -> [f32; 3] {
        let mut carried = [0.0; 3];
        for (metres, seconds, share) in EDDY_SIZES {
            let turn = std::f32::consts::TAU / metres;
            let late = self.age * std::f32::consts::TAU / seconds;
            let at = self.at.map(|side| side * turn);
            let round = |sine: f32, cosine: f32| share * fast * (sine.sin() + cosine.cos());
            carried[0] += round(at[2] + late, 1.7 * at[1] + 0.6 * late);
            carried[1] += round(at[0] - late, 1.3 * at[2] + 0.8 * late);
            carried[2] += round(1.3 * at[0] + 0.7 * late, 1.7 * at[1] - late);
        }
        carried
    }

    /// Both as one, of the same smoke, middle and spread.
    fn with(&self, other: &Cloud) -> Cloud {
        let hides = self.hides + other.hides;
        let share = if hides > 0.0 {
            other.hides / hides
        } else {
            0.5
        };
        let mix = |a: f32, b: f32| a + (b - a) * share;
        let mut at = self.at;
        let mut apart = [0.0; 3];
        for axis in 0..3 {
            apart[axis] = other.at[axis] - self.at[axis];
            at[axis] = mix(self.at[axis], other.at[axis]);
        }
        let mut spread = [0.0; 6];
        for (index, side) in spread.iter_mut().enumerate() {
            let (row, column) = shape::PLACES[index];
            *side = mix(self.spread[index], other.spread[index])
                + share * (1.0 - share) * apart[row] * apart[column];
        }
        Cloud {
            at,
            hides,
            spread,
            direction: [0.0; 3],
            age: mix(self.age, other.age),
            ground: mix(self.ground, other.ground),
            rise: mix(self.rise, other.rise),
            jet: 0.0,
        }
    }
}
