use std::sync::Arc;

use crate::bank::{one_pole, sample, BANK_RATE};
use crate::{Chance, Place, SoundBank, SoundBanks};

/// The most hits a place starts in one step.
pub const MAX_PLACE_HITS: usize = 16;
/// Single hits one place plays at once; a louder one takes the place of the
/// quietest.
const LIVE_HITS: usize = 28;
const LIVE_LOOPS: usize = 3;
/// What every level is brought down by, so that a barrel's fall is near full.
const DRIVE: f32 = 0.12;
/// A place gets louder ever more slowly above this.
const SOFT_ABOVE: f32 = 0.35;
const SOFT_POWER: f32 = 0.6;
const SOFT_RELEASE: f32 = 0.12;
const CEILING: f32 = 0.9;
const BED_LEVEL: f32 = 0.26;
const SLIDE_LEVEL: f32 = 0.22;
const GROUND_LEVEL: f32 = 1.1;
/// A texture and the ground rise and fall over these, in seconds.
const BED_RISE: f32 = 0.004;
const BED_FALL: f32 = 0.07;
const SLIDE_RISE: f32 = 0.02;
const SLIDE_FALL: f32 = 0.06;
const GROUND_RISE: f32 = 0.012;
const GROUND_FALL: f32 = 0.16;
/// A texture this loud plays as dark as this, in hertz.
const DARK_AT: f32 = 6.0;
const DARK_HERTZ: f32 = 1100.0;
/// Rubble trickles over about this long, in seconds.
const CRUMB_SECONDS: f32 = 0.55;
const CRUMBS_A_SECOND: f32 = 14.0;
const CRUMBS_AT_MOST: f32 = 45.0;
const QUIET: f32 = 2.0e-4;

struct LiveHit {
    sound: Arc<[f32]>,
    /// In samples of the bank; below zero it has not begun.
    at: f32,
    rate: f32,
    level: f32,
    bright: f32,
    low: f32,
}

/// A texture that follows a level.
struct LiveLoop {
    material: u32,
    sound: Arc<[f32]>,
    at: f32,
    rate: f32,
    volume: f32,
    /// Where the level goes, which holds for a step, and where it is.
    wanted: f32,
    level: f32,
    low: f32,
    bright: f32,
    dull: f32,
}

struct Crumbs {
    material: u32,
    store: f32,
    due: f32,
}

/// Plays one place. It makes no memory while it plays: what it needs is
/// reserved as it is made.
pub struct PlaceVoice {
    banks: Arc<SoundBanks>,
    hits: Vec<LiveHit>,
    beds: Vec<LiveLoop>,
    slides: Vec<LiveLoop>,
    crumbs: Vec<Crumbs>,
    ground: f32,
    ground_level: f32,
    ground_low: [f32; 3],
    /// Seconds until the levels of the last step no longer hold.
    holds: f32,
    peak: f32,
    chance: Chance,
}

impl PlaceVoice {
    pub fn new(banks: Arc<SoundBanks>, seed: u32) -> Self {
        Self {
            banks,
            hits: Vec::with_capacity(LIVE_HITS),
            beds: Vec::with_capacity(LIVE_LOOPS),
            slides: Vec::with_capacity(LIVE_LOOPS),
            crumbs: Vec::with_capacity(LIVE_LOOPS),
            ground: 0.0,
            ground_level: 0.0,
            ground_low: [0.0; 3],
            holds: 0.0,
            peak: 0.0,
            chance: Chance::new(u64::from(seed)),
        }
    }

    /// What the place does over the next `seconds`, from `later` seconds on.
    pub fn play(&mut self, place: &Place, later: f32, seconds: f32) {
        for hit in &place.hits {
            self.strike(
                hit.material,
                hit.voice,
                hit.size,
                hit.level,
                hit.bright,
                later + hit.after,
            );
        }
        // A step's levels hold for its length, and a little over, so that the
        // next step's take over without a gap.
        self.holds = later + 1.5 * seconds;
        let banks = &self.banks;
        for live in self.beds.iter_mut().chain(&mut self.slides) {
            live.wanted = 0.0;
        }
        for bed in &place.beds {
            let sound = |bank: &SoundBank| bank.bed().clone();
            if let Some(live) = follow(&mut self.beds, banks, bed.material, sound, bed.size, 1.0) {
                live.wanted = BED_LEVEL * bed.level;
            }
        }
        for slide in &place.slides {
            let sound = |bank: &SoundBank| bank.slide().clone();
            let (size, faster) = (slide.size, slide.speed.powf(0.3).clamp(0.6, 1.6));
            if let Some(live) = follow(&mut self.slides, banks, slide.material, sound, size, faster)
            {
                live.wanted = SLIDE_LEVEL * slide.level;
                live.bright = slide.bright;
            }
        }
        self.ground = GROUND_LEVEL * place.ground;
        for &(material, energy) in &place.crumbs {
            let store = 0.02 * energy;
            let same = |crumbs: &&mut Crumbs| crumbs.material == material;
            if let Some(crumbs) = self.crumbs.iter_mut().find(same) {
                crumbs.store += store;
            } else if self.crumbs.len() < LIVE_LOOPS {
                self.crumbs.push(Crumbs {
                    material,
                    store,
                    due: 0.0,
                });
            }
        }
    }

    fn strike(
        &mut self,
        material: u32,
        voice: u32,
        size: f32,
        level: f32,
        bright: f32,
        later: f32,
    ) {
        let Some(bank) = self.banks.get(material) else {
            return;
        };
        let (sound, rate) = bank.hit(size, voice);
        let live = LiveHit {
            sound: sound.clone(),
            at: -later * BANK_RATE,
            rate: rate * self.chance.between(0.95, 1.05),
            level: level * bank.material().volume * self.chance.between(0.85, 1.1),
            bright,
            low: 0.0,
        };
        if self.hits.len() < LIVE_HITS {
            self.hits.push(live);
            return;
        }
        let left = |hit: &LiveHit| {
            hit.level * (1.0 - hit.at.max(0.0) / hit.sound.len().max(1) as f32).powi(3)
        };
        if let Some(quietest) =
            (self.hits.iter_mut()).min_by(|one, other| left(one).total_cmp(&left(other)))
        {
            if left(quietest) < live.level {
                *quietest = live;
            }
        }
    }

    /// Whether there is nothing more to hear.
    pub fn is_quiet(&self) -> bool {
        self.hits.is_empty()
            && self.holds <= 0.0
            && self.crumbs.is_empty()
            && self.beds.is_empty()
            && self.slides.is_empty()
            && self.ground_level < QUIET
    }

    /// Hits and textures that play now.
    pub fn sounding(&self) -> usize {
        self.hits.len() + self.beds.len() + self.slides.len()
    }

    /// The next samples, `step` seconds of the place's own time apart.
    pub fn render(&mut self, out: &mut [f32], step: f32) {
        out.fill(0.0);
        let seconds = out.len() as f32 * step;
        self.trickle(seconds);
        for hit in &mut self.hits {
            render_hit(hit, out, step);
        }
        self.hits.retain(|hit| hit.at < hit.sound.len() as f32);
        let holds = self.holds > 0.0;
        self.holds -= seconds;
        for live in &mut self.beds {
            render_loop(live, out, step, holds, BED_RISE, BED_FALL, true);
        }
        for live in &mut self.slides {
            render_loop(live, out, step, holds, SLIDE_RISE, SLIDE_FALL, false);
        }
        self.beds.retain(|live| holds || live.level > QUIET);
        self.slides.retain(|live| holds || live.level > QUIET);
        self.rumble(out, step, holds);
        self.level(out, step);
    }

    /// Lets go of a little of what the last blows broke off.
    fn trickle(&mut self, seconds: f32) {
        for at in 0..self.crumbs.len() {
            let crumbs = &mut self.crumbs[at];
            crumbs.store *= (-seconds / CRUMB_SECONDS).exp();
            crumbs.due += (CRUMBS_A_SECOND * crumbs.store.powf(0.45)).min(CRUMBS_AT_MOST) * seconds;
            let (material, store) = (crumbs.material, crumbs.store);
            while self.crumbs[at].due > 1.0 {
                self.crumbs[at].due -= 1.0;
                let size = 0.022 * (0.4 * self.chance.between(-1.8, 1.8)).exp();
                let Some(hardness) = self
                    .banks
                    .get(material)
                    .map(|bank| bank.material().hardness)
                else {
                    continue;
                };
                let level =
                    0.33 * self.chance.between(0.4, 1.3) * (0.5 + 0.3 * store.powf(0.3)).min(1.6);
                let voice = (self.chance.unit() * 1024.0) as u32;
                let later = self.chance.unit() * 0.02;
                self.strike(material, voice, size, level, 1.7 * hardness, later);
            }
        }
        self.crumbs.retain(|crumbs| crumbs.store > 0.02);
    }

    /// Low noise for the ground under a great weight.
    fn rumble(&mut self, out: &mut [f32], step: f32, holds: bool) {
        let wanted = if holds { self.ground } else { 0.0 };
        if wanted <= 0.0 && self.ground_level < QUIET {
            self.ground_level = 0.0;
            return;
        }
        let over = if wanted > self.ground_level {
            GROUND_RISE
        } else {
            GROUND_FALL
        };
        let follow = 1.0 - (-step / over).exp();
        let (high, low) = (one_pole(150.0, step), one_pole(35.0, step));
        // White noise through these filters keeps this part of its level.
        let gain = 1.7 / (high * 0.5).sqrt();
        for value in out {
            self.ground_level += follow * (wanted - self.ground_level);
            let noise = self.chance.between(-1.0, 1.0);
            self.ground_low[0] += high * (noise - self.ground_low[0]);
            self.ground_low[1] += high * (self.ground_low[0] - self.ground_low[1]);
            self.ground_low[2] += low * (self.ground_low[1] - self.ground_low[2]);
            *value += gain * self.ground_level * (self.ground_low[1] - self.ground_low[2]);
        }
    }

    /// Brings the place to a level a bus can take: a wall is louder than a
    /// brick, and not a hundred times.
    fn level(&mut self, out: &mut [f32], step: f32) {
        let release = (-step / SOFT_RELEASE).exp();
        for value in out {
            let driven = *value * DRIVE;
            self.peak = driven.abs().max(self.peak * release);
            let gain = if self.peak > SOFT_ABOVE {
                (SOFT_ABOVE / self.peak).powf(SOFT_POWER)
            } else {
                1.0
            };
            *value = CEILING * (driven * gain / CEILING).tanh();
        }
    }
}

/// The texture of `material` that plays, begun if there is room.
fn follow<'a>(
    live: &'a mut Vec<LiveLoop>,
    banks: &SoundBanks,
    material: u32,
    sound: impl Fn(&SoundBank) -> Arc<[f32]>,
    size: f32,
    faster: f32,
) -> Option<&'a mut LiveLoop> {
    let bank = banks.get(material)?;
    let rate = faster * bank.texture_rate(size);
    if let Some(known) = live.iter().position(|live| live.material == material) {
        let live = &mut live[known];
        live.rate += 0.3 * (rate - live.rate);
        return Some(live);
    }
    if live.len() >= LIVE_LOOPS {
        return None;
    }
    live.push(LiveLoop {
        material,
        sound: sound(bank),
        at: 0.0,
        rate,
        volume: bank.material().volume,
        wanted: 0.0,
        level: 0.0,
        low: 0.0,
        bright: f32::MAX,
        dull: 0.0,
    });
    live.last_mut()
}

fn render_hit(hit: &mut LiveHit, out: &mut [f32], step: f32) {
    let forward = step * BANK_RATE;
    let smooth = one_pole(hit.bright.clamp(40.0, 18_000.0), step);
    let mut out = out.iter_mut();
    // Waits in its own time, whatever its rate.
    while hit.at < 0.0 {
        if out.next().is_none() {
            return;
        }
        hit.at += forward;
    }
    let forward = forward * hit.rate;
    for value in out {
        let raw = hit.level * sample(&hit.sound, hit.at);
        hit.low += smooth * (raw - hit.low);
        *value += hit.low;
        hit.at += forward;
    }
}

fn render_loop(
    live: &mut LiveLoop,
    out: &mut [f32],
    step: f32,
    holds: bool,
    rise: f32,
    fall: f32,
    darkens: bool,
) {
    if live.sound.is_empty() {
        return;
    }
    let wanted = if holds { live.wanted } else { 0.0 };
    let over = if wanted > live.level { rise } else { fall };
    let follow = 1.0 - (-step / over).exp();
    let dark = one_pole(DARK_HERTZ, step);
    let smooth = one_pole(live.bright.clamp(40.0, 18_000.0), step);
    let forward = step * BANK_RATE * live.rate;
    let length = live.sound.len() as f32;
    for value in out {
        live.level += follow * (wanted - live.level);
        live.dull += smooth * (sample(&live.sound, live.at) - live.dull);
        let raw = live.dull;
        live.low += dark * (raw - live.low);
        let part = if darkens {
            (live.level / (BED_LEVEL * DARK_AT)).min(1.0)
        } else {
            0.0
        };
        *value += live.volume * live.level * (raw + part * (1.5 * live.low - raw));
        live.at += forward;
        if live.at >= length {
            live.at -= length;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BedLevel, Hit, ImpactMaterial, SlideLevel};

    const STEP: f32 = 1.0 / 48_000.0;

    fn banks() -> Arc<SoundBanks> {
        let banks = SoundBanks::new(
            vec![(ImpactMaterial::BRICK, Vec::new())],
            &SoundBanks::default(),
        );
        while banks.make_next() {}
        Arc::new(banks)
    }

    fn place(level: f32) -> Place {
        Place {
            id: 1,
            at: [0.0; 3],
            hits: vec![Hit {
                material: 0,
                voice: 3,
                size: 0.2,
                level,
                bright: 3000.0,
                after: 0.005,
            }],
            beds: Vec::new(),
            slides: Vec::new(),
            ground: 0.0,
            crumbs: Vec::new(),
        }
    }

    fn power(voice: &mut PlaceVoice, seconds: f32) -> f32 {
        let mut out = vec![0.0; (seconds / STEP) as usize];
        out.chunks_mut(128)
            .for_each(|part| voice.render(part, STEP));
        assert!(out.iter().all(|value| value.abs() <= CEILING));
        (out.iter().map(|value| value * value).sum::<f32>() / out.len() as f32).sqrt()
    }

    #[test]
    fn a_hit_begins_when_it_should_dies_away_and_is_done() {
        let mut voice = PlaceVoice::new(banks(), 1);
        assert!(voice.is_quiet());
        voice.play(&place(2.0), 0.0, 1.0 / 60.0);
        assert_eq!(power(&mut voice, 0.0045), 0.0);
        assert!(power(&mut voice, 0.05) > 0.01);
        power(&mut voice, 2.0);
        assert!(voice.is_quiet());
    }

    #[test]
    fn a_harder_blow_is_louder_and_a_collapse_stays_under_the_ceiling() {
        let loudness = |level| {
            let mut voice = PlaceVoice::new(banks(), 1);
            voice.play(&place(level), 0.0, 1.0 / 60.0);
            power(&mut voice, 0.1)
        };
        assert!(loudness(4.0) > 1.8 * loudness(1.0));
        let mut voice = PlaceVoice::new(banks(), 1);
        let mut wall = place(6.0);
        wall.hits = vec![wall.hits[0]; MAX_PLACE_HITS];
        wall.beds = vec![BedLevel {
            material: 0,
            size: 0.2,
            level: 60.0,
        }];
        wall.slides = vec![SlideLevel {
            material: 0,
            size: 0.2,
            speed: 3.0,
            level: 5.0,
            bright: 9000.0,
        }];
        wall.ground = 3.0;
        wall.crumbs = vec![(0, 5000.0)];
        for _ in 0..30 {
            voice.play(&wall, 0.0, 1.0 / 60.0);
            assert!(power(&mut voice, 1.0 / 60.0) > 0.05);
            assert!(voice.sounding() <= LIVE_HITS + 2 * LIVE_LOOPS);
        }
        // It trickles on, and then it is over.
        assert!(power(&mut voice, 0.5) > 1e-3);
        power(&mut voice, 8.0);
        assert!(voice.is_quiet());
    }

    #[test]
    fn a_material_nobody_named_is_silent() {
        let mut voice = PlaceVoice::new(banks(), 1);
        let mut unknown = place(3.0);
        unknown.hits[0].material = 9;
        voice.play(&unknown, 0.0, 1.0 / 60.0);
        assert_eq!(power(&mut voice, 0.1), 0.0);
    }
}
