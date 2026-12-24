use std::f32::consts::TAU;
use std::sync::{Arc, Mutex, OnceLock};

use crate::recordings::{OwnHit, RecordedHit};
use crate::{Chance, ImpactMaterial, CURVE_BANDS, DECAY_BANDS};

/// Samples per second of a bank's sounds.
pub const BANK_RATE: f32 = 48_000.0;
/// Sizes a bank has sounds of, an octave apart: 1 cm to 1.28 m. A thing
/// between two is played a little faster or slower.
const SIZES: usize = 8;
const SMALLEST: f32 = 0.01;
/// Sounds of each size, so that two bricks are not one brick twice.
const TAKES: usize = 6;
/// The blow a bank's sounds are made for, in metres per second; a softer one
/// is filtered.
const MADE_FOR: f32 = 5.0;
const TEXTURE_SEED: u64 = 5;
/// Body modes, evenly spaced by octave.
const BODY_MODES: usize = 30;
/// The size the measured things had, about.
const MEASURED_SIZE: f32 = 0.15;
const BED: Texture = Texture {
    seconds: 2.0,
    count: 420,
    piece: 10,
    spread: 0.45,
    keep: 1.0,
};
const SLIDE: Texture = Texture {
    seconds: 1.5,
    count: 2600,
    piece: 130,
    spread: 0.3,
    keep: 0.012,
};
/// The recorded hit's level over its first 50 ms, and the computed body's.
const RECORDED_LEVEL: f32 = 0.315;
const BODY_LEVEL: f32 = 0.45;
/// The lowest note of a hollow thing one metre across, in hertz, by recorded
/// drums, crates and bottles: the air in it and the walls round it together.
const AIR_PITCH: f32 = 90.0;
const AIR_NOTES: usize = 6;
/// How loud the air is beside the body, and how long it rings beside the body's
/// lowest band.
const AIR_LEVEL: f32 = 0.9;
const AIR_RING: f32 = 1.1;
/// What is left where a thing is all hollow: of its notes' pitch and ring, of
/// its body's pitch and of a blow's brightness.
const HOLLOW_PITCH: f32 = 0.5;
const HOLLOW_RING: f32 = 0.5;
const HOLLOW_BODY: f32 = 0.6;
const HOLLOW_BRIGHTNESS: f32 = 0.65;
/// How much louder a shell is than a block.
const HOLLOW_VOLUME: f32 = 1.4;
const LOWEST_BAND: f32 = 60.0;
const HIGHEST_BAND: f32 = 16_000.0;
/// Things quieter than this are over.
const SILENCE: f32 = 1.0e-3;

/// The sounds of one material, made once: single hits by size, a texture of
/// many hits, and one of sliding.
#[derive(Debug, Clone)]
pub struct SoundBank {
    material: ImpactMaterial,
    hits: Vec<Arc<[f32]>>,
    bed: Arc<[f32]>,
    slide: Arc<[f32]>,
}

struct Mode {
    hertz: f32,
    /// Seconds to a thousandth of its level.
    ring: f32,
    level: f32,
}

/// A loop of many hits of about the measured size, at an even level.
struct Texture {
    seconds: f32,
    count: usize,
    /// Hits put in at a time.
    piece: usize,
    spread: f32,
    /// Each hit is cut this short, in seconds.
    keep: f32,
}

/// A bank on its way. A mixer without a thread to spare makes it between its
/// blocks, so no piece takes more than a few milliseconds.
#[derive(Debug)]
struct Making {
    bank: SoundBank,
    /// The texture that is made: its sum, the hits in it, and what chooses the
    /// next.
    sum: Vec<f32>,
    count: usize,
    chance: Chance,
}

impl Making {
    fn new(material: ImpactMaterial) -> Self {
        Self {
            bank: SoundBank {
                material,
                hits: Vec::with_capacity(SIZES * TAKES),
                bed: Arc::new([]),
                slide: Arc::new([]),
            },
            sum: Vec::new(),
            count: 0,
            chance: Chance::new(TEXTURE_SEED),
        }
    }

    /// Makes a piece more: one hit, or some of a texture. True once it is all
    /// there.
    fn go_on(&mut self, own: &[Arc<OwnHit>]) -> bool {
        let at = self.bank.hits.len();
        if at < SIZES * TAKES {
            let hit = hit(&self.bank.material, own, class_size(at / TAKES), at);
            self.bank.hits.push(hit.into());
        } else if self.bank.bed.is_empty() {
            self.bank.bed = self.texture(&BED).unwrap_or_default();
        } else {
            self.bank.slide = self.texture(&SLIDE).unwrap_or_default();
        }
        !self.bank.slide.is_empty()
    }

    /// Puts a piece more into a texture, and gives it once it is whole.
    fn texture(&mut self, texture: &Texture) -> Option<Arc<[f32]>> {
        let (chance, sum) = (&mut self.chance, &mut self.sum);
        sum.resize((texture.seconds * BANK_RATE) as usize, 0.0);
        let to = texture.count.min(self.count + texture.piece);
        for at in self.count..to {
            let size = MEASURED_SIZE * 0.6 * (texture.spread * chance.between(-1.8, 1.8)).exp();
            let level = (1.3 * chance.between(-1.8, 1.8)).exp().powf(0.6);
            let (hit, rate) = self.bank.hit(size, at as u32);
            let start = (chance.unit() * sum.len() as f32) as usize;
            let kept = ((texture.keep * BANK_RATE) as usize).max(1);
            for step in 0..((hit.len() as f32 / rate) as usize).min(kept) {
                let fade = (1.0 - step as f32 / kept as f32).min(1.0);
                let index = (start + step) % sum.len();
                sum[index] += level * fade * sample(hit, step as f32 * rate);
            }
        }
        self.count = to;
        if to < texture.count {
            return None;
        }
        let power = sum.iter().map(|value| value * value).sum::<f32>() / sum.len() as f32;
        let gain = power.max(1e-12).sqrt().recip();
        sum.iter_mut().for_each(|value| *value *= gain);
        (self.count, self.chance) = (0, Chance::new(TEXTURE_SEED));
        Some(std::mem::take(&mut self.sum).into())
    }
}

impl SoundBank {
    /// Of a material, with `own` hits beside those it has.
    pub fn new(material: ImpactMaterial, own: &[Arc<OwnHit>]) -> Self {
        let mut making = Making::new(material);
        while !making.go_on(own) {}
        making.bank
    }

    pub fn material(&self) -> &ImpactMaterial {
        &self.material
    }

    /// The sound of a hit on a thing of `size`, and how fast to play it.
    pub(crate) fn hit(&self, size: f32, voice: u32) -> (&Arc<[f32]>, f32) {
        let size = size / self.material.higher;
        let class = (size.max(1e-4) / SMALLEST).log2().round();
        let class = class.clamp(0.0, (SIZES - 1) as f32) as usize;
        let rate = (class_size(class) / size.max(1e-4)).clamp(0.6, 1.7);
        (&self.hits[class * TAKES + voice as usize % TAKES], rate)
    }

    pub(crate) fn bed(&self) -> &Arc<[f32]> {
        &self.bed
    }

    pub(crate) fn slide(&self) -> &Arc<[f32]> {
        &self.slide
    }

    /// How fast to play a texture for things of `size`.
    pub(crate) fn texture_rate(&self, size: f32) -> f32 {
        // The bank's own hits, which it is made of, are higher already.
        (MEASURED_SIZE / size.max(1e-3)).sqrt().clamp(0.6, 1.8)
    }

    pub fn samples(&self) -> usize {
        self.hits.iter().map(|hit| hit.len()).sum::<usize>() + self.bed.len() + self.slide.len()
    }
}

/// The banks of a set of materials, made a piece at a time when somebody has
/// the time. One not made yet is silent.
#[derive(Debug, Default)]
pub struct SoundBanks {
    banks: Vec<(Made, OnceLock<Arc<SoundBank>>)>,
    /// The first that is not there, as far as it is.
    making: Mutex<Option<Making>>,
}

/// What a bank is made of: a material and the product's own hits in it.
type Made = (ImpactMaterial, Vec<Arc<OwnHit>>);

impl SoundBanks {
    /// Those of `known` that are the same are taken over.
    pub fn new(materials: Vec<Made>, known: &Self) -> Self {
        let made = |material: &Made| {
            let same = known.banks.iter().find(|(known, _)| known == material);
            same.and_then(|(_, bank)| bank.get().cloned())
        };
        let banks = (materials.into_iter())
            .map(|material| {
                let bank = made(&material).map_or_else(OnceLock::new, OnceLock::from);
                (material, bank)
            })
            .collect();
        Self {
            banks,
            making: Mutex::default(),
        }
    }

    /// Makes a piece more of what is not there, of a few milliseconds. False
    /// once all is.
    pub fn make_next(&self) -> bool {
        // Held while it looks, so that two makers are at the same one.
        let mut making = (self.making.lock()).unwrap_or_else(|poisoned| poisoned.into_inner());
        let next = self.banks.iter().find(|(_, bank)| bank.get().is_none());
        let Some(((material, own), bank)) = next else {
            return false;
        };
        let begun = making.get_or_insert_with(|| Making::new(*material));
        if begun.go_on(own) {
            if let Some(made) = making.take() {
                bank.get_or_init(|| Arc::new(made.bank));
            }
        }
        true
    }

    pub(crate) fn get(&self, material: u32) -> Option<&SoundBank> {
        self.banks.get(material as usize)?.1.get().map(Arc::as_ref)
    }
}

fn class_size(class: usize) -> f32 {
    SMALLEST * (1 << class) as f32
}

/// Between two samples of a sound; silence past its end.
pub(crate) fn sample(sound: &[f32], at: f32) -> f32 {
    let index = at as usize;
    let (Some(&left), right) = (sound.get(index), sound.get(index + 1)) else {
        return 0.0;
    };
    left + (right.copied().unwrap_or(0.0) - left) * (at - index as f32)
}

/// A value of evenly spaced bands at `hertz`.
fn banded(values: &[f32], hertz: f32) -> f32 {
    let whole = (HIGHEST_BAND / LOWEST_BAND).ln();
    let at = (hertz / LOWEST_BAND).max(1e-3).ln() / whole * values.len() as f32 - 0.5;
    let at = at.clamp(0.0, (values.len() - 1) as f32);
    let index = at as usize;
    let right = values[(index + 1).min(values.len() - 1)];
    values[index] + (right - values[index]) * (at - index as f32)
}

/// How much of `hertz` a blow of brightness `cutoff` excites.
fn excited(hertz: f32, cutoff: f32) -> f32 {
    (1.0 + (hertz / cutoff) * (hertz / cutoff)).recip()
}

/// The clear notes of a thing: what rings in metal, glass and dry wood.
fn notes(material: &ImpactMaterial, size: f32, chance: &mut Chance) -> Vec<Mode> {
    let mut ratio = 1.0;
    (0..material.modes)
        .map(|_| {
            let hertz = material.pitch / size * ratio * chance.between(0.88, 1.14);
            ratio *= 1.0 + (material.spread - 1.0) * chance.between(0.35, 1.6);
            Mode {
                hertz,
                ring: material.ring_seconds
                    * (hertz.max(60.0) / 1000.0).powf(-material.ring_falloff)
                    * chance.between(0.7, 1.3),
                level: chance.between(0.15, 1.0) * (hertz / 90.0).min(1.0),
            }
        })
        .collect()
}

/// The boom of the air in a hollow thing.
fn air(material: &ImpactMaterial, size: f32, chance: &mut Chance) -> Vec<Mode> {
    let mut hertz = AIR_PITCH / size * chance.between(0.9, 1.12);
    let ring = AIR_RING * material.decay[0] * (size / 0.5).clamp(0.2, 2.0).powf(0.3);
    (0..AIR_NOTES)
        .map(|at| {
            let mode = Mode {
                hertz,
                ring: ring / (1.0 + 0.35 * at as f32),
                level: chance.between(0.5, 1.0) / (1.0 + at as f32),
            };
            hertz *= chance.between(1.25, 1.6);
            mode
        })
        .collect()
}

/// The dull rest of a hit: many short modes shaped like the measured ones,
/// moved up for a small thing and down for a large one.
fn body(material: &ImpactMaterial, size: f32, chance: &mut Chance) -> Vec<Mode> {
    debug_assert_eq!(material.curve.len(), CURVE_BANDS);
    debug_assert_eq!(material.decay.len(), DECAY_BANDS);
    let lower = 1.0 + material.hollow * (HOLLOW_BODY - 1.0);
    let shift = (lower * (MEASURED_SIZE / size).powf(0.6)).clamp(0.45, 2.6);
    (0..BODY_MODES)
        .map(|at| {
            let part = at as f32 / (BODY_MODES - 1) as f32;
            let hertz = 70.0 * (13_000.0f32 / 70.0).powf(part) * chance.between(0.9, 1.1);
            Mode {
                hertz: hertz * shift,
                ring: 0.8 * banded(&material.decay, hertz) * shift.powf(-0.3).min(1.3),
                level: 10.0f32.powf(banded(&material.curve, hertz) / 20.0)
                    * chance.between(0.25, 1.5),
            }
        })
        .collect()
}

/// Brings modes to a common level of `level` for a blow of brightness `cutoff`,
/// and drops what nobody hears.
fn struck(modes: &mut Vec<Mode>, cutoff: f32, level: f32) {
    modes.retain_mut(|mode| {
        mode.level *= excited(mode.hertz, cutoff);
        mode.hertz < 17_000.0
    });
    let whole = modes
        .iter()
        .map(|mode| mode.level * mode.level)
        .sum::<f32>();
    let gain = level / whole.max(1e-12).sqrt();
    modes.retain_mut(|mode| {
        mode.level *= gain;
        mode.level > SILENCE
    });
}

/// One hit on a thing of `size`: what was recorded of such hits gives it its
/// first moments, and what is computed its pitch, its ring and its weight.
fn hit(material: &ImpactMaterial, own: &[Arc<OwnHit>], size: f32, seed: usize) -> Vec<f32> {
    let mut chance = Chance::new((seed as u64).wrapping_mul(104_729).wrapping_add(7));
    let hollow = material.hollow;
    let by = |to: f32| 1.0 + hollow * (to - 1.0);
    let material = &ImpactMaterial {
        pitch: material.pitch * by(HOLLOW_PITCH),
        ring_seconds: material.ring_seconds * by(HOLLOW_RING),
        hardness: material.hardness * by(HOLLOW_BRIGHTNESS),
        ..*material
    };
    let cutoff = material.hardness * MADE_FOR.powf(0.45) * (size / 0.1).powf(-0.35);
    let mut modes = notes(material, size, &mut chance);
    struck(&mut modes, cutoff, material.tone);
    let mut rest = body(material, size, &mut chance);
    struck(&mut rest, cutoff * 2.2, BODY_LEVEL);
    modes.append(&mut rest);
    if hollow > 0.0 {
        let mut air = air(material, size, &mut chance);
        struck(&mut air, cutoff, AIR_LEVEL * hollow);
        modes.append(&mut air);
    }

    let longest = modes.iter().map(|mode| mode.ring).fold(0.06, f32::max);
    let mut sound = vec![0.0f32; (longest.min(3.0) * BANK_RATE) as usize];
    for mode in &modes {
        ring(&mut sound, mode, chance.between(0.0, TAU));
    }
    thud(&mut sound, material.weight, size);
    sound
        .iter_mut()
        .for_each(|value| *value *= material.computed);
    recorded(&mut sound, material, own, size, cutoff, seed, &mut chance);
    let louder = by(HOLLOW_VOLUME);
    sound.iter_mut().for_each(|value| *value *= louder);
    let rise = (0.0005 * BANK_RATE) as usize;
    let fall = sound.len().min((0.01 * BANK_RATE) as usize);
    for (at, value) in sound.iter_mut().enumerate().take(rise) {
        *value *= at as f32 / rise as f32;
    }
    for (at, value) in sound.iter_mut().rev().enumerate().take(fall) {
        *value *= at as f32 / fall as f32;
    }
    sound
}

/// Adds a dying sine: each sample is made of the two before it.
fn ring(sound: &mut [f32], mode: &Mode, phase: f32) {
    let turn = f64::from(TAU * mode.hertz / BANK_RATE);
    let keep = (-6.91 / f64::from(mode.ring * BANK_RATE)).exp();
    let (near, far) = (2.0 * keep * turn.cos(), -keep * keep);
    let level = f64::from(mode.level);
    let phase = f64::from(phase);
    let mut before = level * (phase - turn).sin() / keep;
    let mut now = level * phase.sin();
    let length = sound.len().min((mode.ring * BANK_RATE) as usize + 1);
    for value in &mut sound[..length] {
        *value += now as f32;
        (before, now) = (now, near * now + far * before);
    }
}

/// Adds one of the recorded hits nearest in pitch to a thing of `size`,
/// brought nearer still by how fast it plays.
fn recorded(
    sound: &mut Vec<f32>,
    material: &ImpactMaterial,
    own: &[Arc<OwnHit>],
    size: f32,
    cutoff: f32,
    take: usize,
    chance: &mut Chance,
) {
    let wanted = (1.7 * material.pitch / size).min(0.8 * cutoff);
    let away = |hertz: f32| (hertz / wanted).log2().abs();
    let own = own.iter().map(|hit| hit.as_ref() as &dyn RecordedHit);
    let mut near: Vec<_> = (material.recordings.hits().iter())
        .map(|hit| hit as &dyn RecordedHit)
        .chain(own)
        .collect();
    near.sort_by(|one, other| away(one.hertz()).total_cmp(&away(other.hertz())));
    near.truncate(TAKES);
    let Some(hit) = near.get(take % near.len().max(1)) else {
        return;
    };
    let samples = hit.samples();
    let early = &samples[..samples.len().min((0.05 * BANK_RATE) as usize)];
    let power = early.iter().map(|value| value * value).sum::<f32>() / early.len().max(1) as f32;
    let level = RECORDED_LEVEL * material.recorded / power.max(1e-12).sqrt();
    let rate = (wanted / hit.hertz()).clamp(0.6, 1.6) * chance.between(0.94, 1.06);
    let length = (samples.len() as f32 / rate) as usize;
    if sound.len() < length {
        sound.resize(length, 0.0);
    }
    for (at, value) in sound.iter_mut().enumerate().take(length) {
        *value += level * sample(&samples, at as f32 * rate);
    }
}

/// What the ground gives under a thing, lower and longer for a large one.
fn thud(sound: &mut [f32], weight: f32, size: f32) {
    let level = 0.45 * weight * (size / 0.25).powf(1.3).min(1.6);
    if level < SILENCE {
        return;
    }
    let hertz = (26.0 / size).clamp(48.0, 190.0);
    let over = (0.05 + 0.1 * (size / 0.5).min(1.0)) / 2.2;
    let mut turn = 0.0f32;
    for (at, value) in sound.iter_mut().enumerate() {
        let time = at as f32 / BANK_RATE;
        turn += TAU * hertz * (1.0 + 0.5 * (-time / 0.015).exp()) / BANK_RATE;
        *value += level * (-time / over).exp() * (time / 0.002).min(1.0) * turn.sin();
    }
}

/// How much of the way a one-pole low-pass at `hertz` goes in `step` seconds.
pub(crate) fn one_pole(hertz: f32, step: f32) -> f32 {
    1.0 - (-TAU * hertz * step).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zero crossings a second over the first 50 ms: about twice the pitch.
    fn crossings(sound: &[f32]) -> usize {
        let part = &sound[..sound.len().min(2400)];
        part.windows(2)
            .filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0))
            .count()
    }

    fn seconds_to(sound: &[f32], part: f32) -> f32 {
        let window = 480;
        let levels: Vec<f32> = sound
            .chunks(window)
            .map(|chunk| chunk.iter().map(|value| value * value).sum::<f32>().sqrt())
            .collect();
        let peak = levels.iter().fold(0.0f32, |peak, level| peak.max(*level));
        let last = levels.iter().rposition(|level| *level > peak * part);
        last.unwrap_or(0) as f32 * window as f32 / BANK_RATE
    }

    #[test]
    fn a_small_thing_sounds_higher_and_metal_rings_longer() {
        let median = |material: &ImpactMaterial, size, measure: fn(&[f32]) -> f32| {
            let mut all: Vec<f32> = (0..9)
                .map(|at| measure(&hit(material, &[], size, at)))
                .collect();
            all.sort_by(f32::total_cmp);
            all[4]
        };
        let high = |sound: &[f32]| crossings(sound) as f32;
        for material in [
            ImpactMaterial::WOOD,
            ImpactMaterial::STONE,
            ImpactMaterial::GLASS,
        ] {
            assert!(
                median(&material, 0.04, high) > 1.3 * median(&material, 0.64, high),
                "{material:?}"
            );
        }
        let long = |sound: &[f32]| seconds_to(sound, 0.03);
        let metal = median(&ImpactMaterial::METAL, 0.3, long);
        assert!(
            metal > 3.0 * median(&ImpactMaterial::BRICK, 0.3, long),
            "{metal}"
        );
    }

    #[test]
    fn a_hollow_thing_booms_where_a_solid_one_does_not() {
        // The part of a hit's power below 350 Hz, by four one-pole filters.
        let low = |sound: &[f32]| {
            let (follow, mut held, mut sum) = (one_pole(350.0, 1.0 / BANK_RATE), [0.0f32; 4], 0.0);
            for value in sound {
                let mut passed = *value;
                for held in &mut held {
                    *held += follow * (passed - *held);
                    passed = *held;
                }
                sum += passed * passed;
            }
            sum / sound.iter().map(|value| value * value).sum::<f32>()
        };
        for (material, size) in [(ImpactMaterial::WOOD, 0.3), (ImpactMaterial::METAL, 0.6)] {
            let part = |hollow| {
                let material = ImpactMaterial { hollow, ..material };
                (0..TAKES)
                    .map(|take| low(&hit(&material, &[], size, take)))
                    .sum::<f32>()
            };
            let (solid, half, all) = (part(0.0), part(0.5), part(1.0));
            assert!(half > 1.3 * solid, "{solid} {half} {all}");
            assert!(all > 1.3 * solid, "{solid} {half} {all}");
        }
    }

    #[test]
    fn a_products_own_hits_are_in_what_is_made_of_them() {
        let tone = |hertz: f32| {
            let turn = TAU * hertz / BANK_RATE;
            let clip = |at| (turn * at as f32).sin() * (-(at as f32) / 4000.0).exp();
            let clip: Vec<f32> = (0..20_000).map(clip).collect();
            Arc::new(OwnHit::new(&clip, BANK_RATE).expect("a hit"))
        };
        let only = ImpactMaterial {
            recordings: crate::Recordings::Own,
            computed: 0.0,
            ..ImpactMaterial::STONE
        };
        let own = [tone(500.0), tone(4000.0)];
        let high = |sound: &[f32]| crossings(sound) as f32 / 0.1;
        // Nothing is in it but the two, each for the size it is near.
        let large = high(&hit(&only, &own[..1], 0.64, 0));
        let small = high(&hit(&only, &own[1..], 0.04, 0));
        assert!((250.0..1000.0).contains(&large), "{large}");
        assert!((2300.0..7000.0).contains(&small), "{small}");
        assert!(hit(&only, &[], 0.3, 0).iter().all(|value| *value == 0.0));

        // The same hits are not made again, others are.
        let banks = SoundBanks::new(vec![(only, own.to_vec())], &SoundBanks::default());
        while banks.make_next() {}
        let same = SoundBanks::new(vec![(only, own.to_vec())], &banks);
        assert!(!same.make_next());
        let fewer = SoundBanks::new(vec![(only, own[..1].to_vec())], &banks);
        assert!(fewer.make_next());
    }

    #[test]
    fn two_makers_at_once_make_each_bank_of_its_own_material() {
        let materials = [ImpactMaterial::STONE, ImpactMaterial::BRICK];
        let made = materials.map(|material| (material, Vec::new()));
        let banks = SoundBanks::new(made.to_vec(), &SoundBanks::default());
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| while banks.make_next() {});
            }
        });
        for (at, material) in materials.into_iter().enumerate() {
            let bank = banks.get(at as u32).unwrap();
            let alone = SoundBank::new(material, &[]);
            assert!(bank.material == material && bank.hits == alone.hits);
            assert!(bank.bed == alone.bed && bank.slide == alone.slide);
        }
    }

    #[test]
    fn a_bank_is_the_same_every_time_and_its_textures_are_level() {
        let (one, two) = (
            SoundBank::new(ImpactMaterial::STONE, &[]),
            SoundBank::new(ImpactMaterial::STONE, &[]),
        );
        assert_eq!(one.hits, two.hits);
        for texture in [one.bed(), one.slide()] {
            let power = texture.iter().map(|value| value * value).sum::<f32>();
            assert!((power / texture.len() as f32 - 1.0).abs() < 1e-2);
        }
        assert!(one
            .hits
            .iter()
            .flat_map(|hit| hit.iter())
            .all(|value| value.is_finite()));
    }
}
