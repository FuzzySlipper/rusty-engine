//! The fronts: where each is and how strong, at any hour of its life.

use crate::smooth;

/// What a front brings where it is at full strength.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Brings {
    /// Share of the sky it covers.
    pub cover: f64,
    /// 0 a sheet, 1 heaped, 2 towering.
    pub kind: f64,
    /// Metres above the world's zero.
    pub base: f64,
    pub top: f64,
    /// Light its cloud takes beyond what its thickness says, 0 to 1.
    pub darkness: f64,
    /// Cover of high ice, 0 to 1.
    pub high: f64,
    /// Millimetres an hour.
    pub rain: f64,
    /// Extinction a metre at the ground, and how high over it that stands.
    pub fog: f64,
    pub fog_height: f64,
    /// Metres a second on top of the fair wind, the way the front goes; less
    /// than 0 stills it.
    pub gust: f64,
    /// Kelvin.
    pub warmth: f64,
}

/// The sky and air between fronts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fair {
    pub cover: f64,
    pub kind: f64,
    pub base: f64,
    pub top: f64,
    pub high: f64,
    /// Metres a second over flat land.
    pub wind: [f64; 2],
    /// At the world's zero, in degrees.
    pub temperature: f64,
    /// How thick the fog of a clear, still night grows in the valleys: 1 as
    /// it does, 0 none.
    pub valley_fog: f64,
}

impl Default for Fair {
    fn default() -> Self {
        Self {
            cover: 0.22,
            kind: 1.0,
            base: 1500.0,
            top: 2300.0,
            high: 0.0,
            wind: [3.0, 0.0],
            temperature: 12.0,
            valley_fog: 1.0,
        }
    }
}

/// Where a front's centre is, and how strong it is there, 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub at: [f64; 2],
    pub strength: f64,
}

/// A disc of weather on its way.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub brings: Brings,
    pub radius: f64,
    /// The share of the radius it is at full strength in.
    pub core: f64,
    /// The hour of the first point, and the hours from one to the next.
    pub born: f64,
    pub step: f64,
    pub points: Vec<Point>,
}

/// A front at one hour.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Disc<'a> {
    pub brings: &'a Brings,
    pub at: [f64; 2],
    /// The way it goes, of length 1, or 0 where it stands.
    pub way: [f64; 2],
    pub strength: f64,
    pub radius: f64,
    pub core: f64,
}

impl Front {
    /// As it is at an hour, while it lives.
    pub(crate) fn disc(&self, hours: f64) -> Option<Disc<'_>> {
        let along = (hours - self.born) / self.step;
        let last = self.points.len().checked_sub(1)?;
        if !(0.0..=last as f64).contains(&along) {
            return None;
        }
        let before = (along as usize).min(last.saturating_sub(1));
        let (from, to) = (self.points[before], self.points[(before + 1).min(last)]);
        let part = along - before as f64;
        let between = |from: f64, to: f64| from + (to - from) * part;
        let strength = between(from.strength, to.strength);
        let gone = [0, 1].map(|axis| to.at[axis] - from.at[axis]);
        let far = gone[0].hypot(gone[1]);
        (strength > 0.0).then(|| Disc {
            brings: &self.brings,
            at: [0, 1].map(|axis| between(from.at[axis], to.at[axis])),
            way: gone.map(|along| if far > 0.0 { along / far } else { 0.0 }),
            strength,
            radius: self.radius,
            core: self.core,
        })
    }
}

impl Disc<'_> {
    /// How strongly it covers a place, 0 to 1.
    pub fn over(&self, at: [f64; 2]) -> f64 {
        let (x, z) = (at[0] - self.at[0], at[1] - self.at[1]);
        let away = x * x + z * z;
        if away >= self.radius * self.radius {
            return 0.0;
        }
        self.strength * smooth(1.0, self.core.min(0.999), away.sqrt() / self.radius)
    }

    /// Whether it reaches into a circle.
    pub fn reaches(&self, middle: [f64; 2], radius: f64) -> bool {
        let (x, z) = (middle[0] - self.at[0], middle[1] - self.at[1]);
        x.hypot(z) < self.radius + radius
    }
}

/// What the fronts say of a place, before the ground has had its way.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Supply {
    pub cover: f64,
    pub kind: f64,
    pub base: f64,
    pub top: f64,
    pub darkness: f64,
    pub high: f64,
    pub rain: f64,
    pub fog: f64,
    pub fog_height: f64,
    pub wind: [f64; 2],
    pub warmth: f64,
}

/// Metres a second below which no front stills the air.
const STILLEST: f64 = 0.5;

impl Supply {
    pub fn new(fair: &Fair, discs: &[Disc<'_>], at: [f64; 2]) -> Self {
        let mut all = Self {
            cover: fair.cover,
            kind: fair.kind,
            base: fair.base,
            top: fair.top,
            darkness: 0.0,
            high: fair.high,
            rain: 0.0,
            fog: 0.0,
            fog_height: 0.0,
            wind: fair.wind,
            warmth: 0.0,
        };
        let mut stilled = 0.0;
        for disc in discs {
            let over = disc.over(at);
            if over <= 0.0 {
                continue;
            }
            let brings = disc.brings;
            let part = over * brings.cover;
            let share = part / (part + all.cover * (1.0 - part)).max(1e-9);
            let toward = |from: f64, to: f64| from + (to - from) * share;
            all.kind = toward(all.kind, brings.kind);
            all.base = toward(all.base, brings.base);
            all.top = toward(all.top, brings.top);
            all.darkness = toward(all.darkness, brings.darkness);
            all.cover = 1.0 - (1.0 - all.cover) * (1.0 - part);
            all.high = 1.0 - (1.0 - all.high) * (1.0 - over * brings.high);
            all.rain = all.rain.max(brings.rain * over);
            all.fog = all.fog.max(brings.fog * over);
            all.fog_height = all.fog_height.max(brings.fog_height * over.sqrt());
            if brings.warmth.abs() * over > all.warmth.abs() {
                all.warmth = brings.warmth * over;
            }
            let gust = brings.gust * over;
            if gust < 0.0 {
                stilled -= gust;
            } else {
                all.wind = [0, 1].map(|axis| all.wind[axis] + disc.way[axis] * gust);
            }
        }
        let blows = all.wind[0].hypot(all.wind[1]);
        if stilled > 0.0 && blows > STILLEST {
            let left = (blows - stilled).max(STILLEST) / blows;
            all.wind = all.wind.map(|along| along * left);
        }
        all
    }
}
