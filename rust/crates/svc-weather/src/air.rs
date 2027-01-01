//! The air at a place and an hour.

use crate::{
    front::{bounds, Disc, Fair, Front, Leg, Supply},
    ground::{rain_share, Ground, Here, COLD},
    smooth, sun,
};

/// Hours looked back over for the cold air of a night, and for the wet
/// ground.
const NIGHT_HOURS: usize = 12;
const WET_HOURS: usize = 16;
/// Hours at the far end of those over which rain is let go of.
const FORGOTTEN: f64 = 4.0;
/// How much warmer air is for each metre lower.
const LAPSE: f64 = 0.0065;
/// The fog of a deep pool of cold air, extinction a metre.
const POOL_FOG: f64 = 0.004;

/// The weather at a place and an hour, as the hills left it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Air {
    /// Share of the sky low and middle cloud covers.
    pub cover: f64,
    /// 0 a sheet, 1 heaped, 2 towering.
    pub kind: f64,
    /// Metres above the world's zero.
    pub base: f64,
    pub top: f64,
    pub darkness: f64,
    /// Cover of high ice.
    pub high: f64,
    /// Millimetres an hour of water, snow or not, and snow's share of it.
    pub rain: f64,
    pub snow: f64,
    /// What falls here for 1 of the same fronts over flat land.
    pub rain_share: f64,
    /// Extinction a metre at the ground, and the height above the world's
    /// zero the fog reaches.
    pub fog: f64,
    pub fog_top: f64,
    /// Metres a second near the ground.
    pub wind: [f64; 2],
    /// Kelvin the air is over the fair air at this height.
    pub warmth: f64,
    /// In degrees, at the ground.
    pub temperature: f64,
    /// How wet the ground is, 0 to 1.
    pub wet: f64,
}

/// A game's fronts and land.
#[derive(Clone, Copy)]
pub struct Weather<'a> {
    pub fair: &'a Fair,
    pub fronts: &'a [Front],
    /// Flat without.
    pub ground: Option<&'a Ground>,
}

/// The fronts at an hour, and their ways in the hours before it.
pub(crate) struct Past<'a> {
    hours: f64,
    now: Vec<Disc<'a>>,
    legs: Vec<Leg<'a>>,
    /// The hours of cold a place has had that no front touched.
    clear: f64,
}

/// What a place's hours are cut into; kept from one place to the next.
#[derive(Default)]
pub(crate) struct Cuts<'a> {
    at: Vec<f64>,
    legs: Vec<([f64; 2], Leg<'a>)>,
    discs: Vec<Disc<'a>>,
}

impl<'a> Past<'a> {
    fn of(fair: &Fair, fronts: impl Iterator<Item = &'a Front> + Clone, hours: f64) -> Self {
        let supply = Supply::new(fair, &[], [0.0; 2]);
        let cuts: Vec<f64> = whole(hours).collect();
        let clear = cuts.windows(2).fold(0.0, |cold, ends| {
            let sun = sun((ends[0] + ends[1]) / 2.0);
            chilled(cold, &supply, sun, by_night(ends, hours))
        });
        Self {
            hours,
            now: (fronts.clone())
                .filter_map(|front| front.disc(hours))
                .collect(),
            legs: fronts
                .flat_map(|front| front.legs(looked_at(hours)))
                .collect(),
            clear,
        }
    }

    /// Those that reach into a circle.
    pub fn near(&self, middle: [f64; 2], radius: f64) -> Self {
        Self {
            now: (self.now.iter())
                .filter(|disc| disc.reaches(middle, radius))
                .copied()
                .collect(),
            legs: (self.legs.iter())
                .filter(|leg| leg.reaches(middle, radius))
                .copied()
                .collect(),
            ..*self
        }
    }
}

fn looked_at(hours: f64) -> [f64; 2] {
    [hours - WET_HOURS as f64, hours]
}

/// A circle that holds all of these places, a metre wider for what is lost in
/// rounding.
fn around(places: &[[f64; 2]]) -> ([f64; 2], f64) {
    let (least, most) = bounds(places.iter().copied());
    let middle = [0, 1].map(|axis| (least[axis] + most[axis]) / 2.0);
    let radius = (most[0] - middle[0]).hypot(most[1] - middle[1]) + 1.0;
    (middle, radius)
}

/// The whole hours looked back over from one, and the ends of that. They are
/// the clock's own, so a shower is cut alike whenever it is asked about.
fn whole(hours: f64) -> impl Iterator<Item = f64> {
    let first = hours - WET_HOURS as f64;
    let between = (1..=WET_HOURS).map(move |hour| first.floor() + hour as f64);
    (std::iter::once(first))
        .chain(between.filter(move |cut| (first..hours).contains(cut)))
        .chain([hours])
}

/// How long a stretch of hours lies in those the cold is counted over.
fn by_night(ends: &[f64], hours: f64) -> f64 {
    (ends[1] - ends[0].max(hours - NIGHT_HOURS as f64)).max(0.0)
}

impl<'a> Weather<'a> {
    /// The air at a place `hours` on the game's clock.
    pub fn air(&self, at: [f64; 2], hours: f64) -> Air {
        self.airs(&[at], hours).remove(0)
    }

    /// The same for many places at one hour, which is cheaper.
    pub fn airs(&self, places: &[[f64; 2]], hours: f64) -> Vec<Air> {
        // A game lends fronts for all the sky it shows, and asks about a few
        // places under it.
        let (middle, radius) = around(places);
        let near: Vec<&Front> = (self.fronts.iter())
            .filter(|front| front.comes_near(middle, radius, looked_at(hours)))
            .collect();
        let past = Past::of(self.fair, near.into_iter(), hours);
        let mut cuts = Cuts::default();
        (places.iter())
            .map(|at| self.within(&past, *at, &mut cuts))
            .collect()
    }

    pub(crate) fn past(&self, hours: f64) -> Past<'a> {
        Past::of(self.fair, self.fronts.iter(), hours)
    }

    pub(crate) fn within<'b>(&self, past: &Past<'b>, at: [f64; 2], cuts: &mut Cuts<'b>) -> Air {
        let here = self
            .ground
            .map_or_else(Here::flat, |ground| ground.here(at));
        let supply = Supply::new(self.fair, &past.now, at);
        let mut air = self.now(&here, &supply);
        let (cold, wet) = self.before(&here, past, at, cuts);
        air.wet = wet;
        let fog = self.fair.valley_fog * pooled_fog(here.pool(cold), cold);
        if fog > 0.0 {
            air.fog = air.fog.max(fog);
            air.fog_top = air.fog_top.max(here.height() + here.pool(cold));
        }
        air
    }

    /// All but what the hours before left behind.
    fn now(&self, here: &Here, supply: &Supply) -> Air {
        let wind = here.wind(supply.wind);
        let climb = here.climb(wind);
        let left = here.left(supply.wind);
        // Cloud stands over a climb and thins behind it.
        let cap = smooth(0.03, 0.2, climb) * (0.2 + 0.5 * supply.cover) * left;
        let thin = 1.0 - 0.75 * (1.0 - left) - 0.35 * smooth(0.03, 0.2, -climb);
        let cover = 1.0 - (1.0 - supply.cover * thin.clamp(0.1, 1.0)) * (1.0 - cap);
        // Air that sank to get here is warmer.
        let sunk = 5.0 * (1.0 - left) * smooth(0.0, 0.1, -climb);
        let warmth = supply.warmth + sunk;
        let temperature = self.fair.temperature + warmth - LAPSE * here.height();
        let share = rain_share(left, climb);
        // A bank of fog lies level: the hills stand out of it.
        let floor = here.height() + here.bowl().max(0.0) * 0.5;
        Air {
            cover,
            kind: supply.kind,
            base: supply.base - 500.0 * smooth(0.02, 0.2, climb) * left,
            top: supply.top + 700.0 * smooth(0.0, 0.25, climb),
            darkness: supply.darkness * (0.35 + 0.65 * left),
            high: supply.high,
            rain: supply.rain * share,
            snow: snow_share(temperature),
            rain_share: share,
            fog: supply.fog,
            fog_top: if supply.fog > 0.0 {
                floor + supply.fog_height
            } else {
                here.height()
            },
            wind,
            warmth,
            temperature,
            wet: 0.0,
        }
    }

    /// Hours' worth of clear, still night a place has had, and how wet its
    /// ground is. The hours are cut where a front comes over the place and
    /// where it goes, so each counts for as long as it was there.
    fn before<'b>(
        &self,
        here: &Here,
        past: &Past<'b>,
        at: [f64; 2],
        cuts: &mut Cuts<'b>,
    ) -> (f64, f64) {
        cuts.at.clear();
        cuts.legs.clear();
        for leg in &past.legs {
            if let Some(over) = leg.crosses(at, &mut cuts.at) {
                cuts.legs.push((over, *leg));
            }
        }
        if cuts.legs.is_empty() {
            return (past.clear, 0.0);
        }
        cuts.at.extend(whole(past.hours));
        cuts.at.sort_unstable_by(f64::total_cmp);
        let (mut cold, mut wet) = (0.0f64, 0.0f64);
        let ground = self.fair.temperature - LAPSE * here.height();
        for ends in cuts.at.windows(2) {
            let (then, lasts) = ((ends[0] + ends[1]) / 2.0, ends[1] - ends[0]);
            if lasts < 1e-6 {
                continue;
            }
            cuts.discs.clear();
            (cuts.discs).extend(
                (cuts.legs.iter())
                    .filter(|([comes, goes], _)| (*comes..*goes).contains(&then))
                    .map(|(_, leg)| leg.disc(then)),
            );
            let supply = Supply::new(self.fair, &cuts.discs, at);
            let sun = sun(then);
            let ago = past.hours - then;
            cold = chilled(cold, &supply, sun, by_night(ends, past.hours));
            let rain = if supply.rain > 0.0 {
                let share = rain_share(here.left(supply.wind), here.climb(here.wind(supply.wind)));
                let kept = smooth(WET_HOURS as f64, WET_HOURS as f64 - FORGOTTEN, ago);
                supply.rain * share * (1.0 - snow_share(ground + supply.warmth)) * kept
            } else {
                0.0
            };
            if rain > 0.0 || wet > 0.0 {
                wet = soaked(wet, rain, supply.wind[0].hypot(supply.wind[1]), sun, lasts);
            }
        }
        (cold, wet)
    }
}

fn snow_share(temperature: f64) -> f64 {
    smooth(2.5, 0.0, temperature)
}

/// The hours of cold after some more hours: still, clear ground sheds heat by
/// night, and takes it up by day.
fn chilled(cold: f64, supply: &Supply, sun: f64, hours: f64) -> f64 {
    let blows = supply.wind[0].hypot(supply.wind[1]);
    let still = 1.0 - smooth(3.5, 8.0, blows);
    let clear = 1.0 - smooth(0.3, 0.9, supply.cover);
    let cools = smooth(0.05, -0.15, sun) * still * clear - 1.6 * smooth(0.0, 0.5, sun);
    (cold + cools * hours).clamp(0.0, NIGHT_HOURS as f64)
}

/// How thick the fog is in cold air so deep after so many hours of cold: open
/// ground, where it lies no deeper than it was made, stays clear.
fn pooled_fog(pool: f64, cold: f64) -> f64 {
    let gathered = pool - COLD * cold;
    POOL_FOG * smooth(2.5, 6.0, cold) * smooth(10.0, 70.0, gathered)
}

/// The ground's wetness after some hours of this rain, wind and sun.
fn soaked(wet: f64, rain: f64, wind: f64, sun: f64, hours: f64) -> f64 {
    let fills = rain * 0.9;
    let dries = (0.06 + 0.4 * sun.max(0.0)) * (0.7 + 0.06 * wind);
    let rests = fills / (fills + dries);
    rests + (wet - rests) * (-(fills + dries) * hours).exp()
}
