use std::borrow::Cow;
use std::f32::consts::TAU;
use std::sync::Arc;

use crate::bank::{sample, BANK_RATE};

/// How much of a hit counts for its pitch, in seconds, and where that is
/// looked for: the octaves between, halved so often.
const PITCH_SECONDS: f32 = 0.25;
const LOWEST: f32 = 40.0;
const HIGHEST: f32 = 18_000.0;
const HALVINGS: usize = 7;
/// What of a product's hit is heard: from where it first reaches this part of
/// its loudest, for so many seconds.
const BEGINS: f32 = 0.05;
const LONGEST: f32 = 3.0;

/// A recorded hit a material may have in it.
pub(crate) trait RecordedHit {
    /// The middle of its spectrum, in hertz: half its power lies below.
    fn hertz(&self) -> f32;
    fn samples(&self) -> Cow<'_, [f32]>;
}

/// A hit that came with the product.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnHit {
    hertz: f32,
    samples: Arc<[f32]>,
}

impl OwnHit {
    /// From a clip of one channel. One that is silent is no hit.
    pub fn new(clip: &[f32], rate: f32) -> Option<Self> {
        let loudest = clip
            .iter()
            .fold(0.0f32, |most, value| most.max(value.abs()));
        let begins = clip
            .iter()
            .position(|value| value.abs() > BEGINS * loudest)?;
        let clip = &clip[begins.saturating_sub((0.001 * rate) as usize)..];
        let seconds = (clip.len() as f32 / rate).min(LONGEST);
        let samples: Arc<[f32]> = (0..(seconds * BANK_RATE) as usize)
            .map(|at| sample(clip, at as f32 * rate / BANK_RATE))
            .collect();
        let hertz = middle(&samples[..samples.len().min((PITCH_SECONDS * BANK_RATE) as usize)]);
        Some(Self { hertz, samples })
    }
}

/// Below which half the power of `sound` lies, in hertz.
fn middle(sound: &[f32]) -> f32 {
    let power = |hertz: f32| low_passed_power(sound, hertz);
    let whole = sound.iter().map(|value| value * value).sum::<f32>();
    let (mut low, mut high) = (LOWEST, HIGHEST);
    for _ in 0..HALVINGS {
        let between = (low * high).sqrt();
        if power(between) < whole / 2.0 {
            low = between;
        } else {
            high = between;
        }
    }
    (low * high).sqrt()
}

/// The power of `sound` below `hertz`: through a fourth-order Butterworth
/// low-pass, as two second-order ones.
fn low_passed_power(sound: &[f32], hertz: f32) -> f32 {
    let (sin, cos) = (TAU * hertz / BANK_RATE).sin_cos();
    let mut parts = [0.541_2, 1.306_6].map(|sharp: f32| {
        let alpha = sin / (2.0 * sharp);
        let whole = 1.0 + alpha;
        let (gain, one, two) = (
            (1.0 - cos) / 2.0 / whole,
            -2.0 * cos / whole,
            (1.0 - alpha) / whole,
        );
        (gain, one, two, [0.0f32; 2])
    });
    let mut power = 0.0;
    for value in sound {
        let mut value = *value;
        for (gain, one, two, held) in &mut parts {
            let out = *gain * value + held[0];
            held[0] = 2.0 * *gain * value - *one * out + held[1];
            held[1] = *gain * value - *two * out;
            value = out;
        }
        power += value * value;
    }
    power
}

impl RecordedHit for OwnHit {
    fn hertz(&self) -> f32 {
        self.hertz
    }

    fn samples(&self) -> Cow<'_, [f32]> {
        Cow::Borrowed(&self.samples)
    }
}

/// One hit cut from a recording: `recordings/README.md` says from which.
pub(crate) struct Recording {
    hertz: f32,
    wav: &'static [u8],
}

/// Bytes before the samples of a WAV file as `scripts/cut-impact-hit.py`
/// writes it: 48 kHz, one channel, 16 bits.
const HEADER: usize = 44;

impl RecordedHit for Recording {
    fn hertz(&self) -> f32 {
        self.hertz
    }

    fn samples(&self) -> Cow<'_, [f32]> {
        let (samples, _) = self.wav[HEADER..].as_chunks();
        let sample = |bytes: &[u8; 2]| f32::from(i16::from_le_bytes(*bytes)) / 32768.0;
        samples.iter().map(sample).collect()
    }
}

macro_rules! recordings {
    ($($name:ident: $folder:literal [$($hertz:literal $file:literal)*])*) => {$(
        pub(crate) const $name: &[Recording] = &[$(Recording {
            hertz: $hertz,
            wav: include_bytes!(concat!("../recordings/", $folder, "/", $file, ".wav")),
        }),*];
    )*};
}

// By material, low to high.
recordings! {
    WOOD: "wood" [
        173.0 "547383-1"
        196.0 "547383-2"
        429.0 "478238-1"
        443.0 "596484-1"
        445.0 "596484-2"
        784.0 "478238-2"
        786.0 "478238-3"
        807.0 "596484-3"
        1530.0 "319226-1"
        1590.0 "589866-1"
        1608.0 "589866-2"
        2004.0 "589866-3"
        2142.0 "537755-1"
        2784.0 "537755-2"
    ]
    STONE: "stone" [
        630.0 "488660-1"
        723.0 "567701-1"
        1093.0 "567701-2"
        1122.0 "488660-2"
        1126.0 "488660-3"
        1139.0 "666673-1"
        2022.0 "385358-1"
        2077.0 "381547-1"
        2216.0 "381547-2"
        2229.0 "567701-3"
        2547.0 "398698-1"
        2766.0 "381547-3"
        2848.0 "385358-2"
        3832.0 "385358-3"
    ]
    BRICK: "brick" [
        365.0 "438321-1"
        438.0 "438321-2"
        868.0 "735273-1"
        924.0 "843339-1"
        956.0 "542330-1"
        976.0 "843339-2"
        1541.0 "655622-1"
        1656.0 "735273-2"
        1696.0 "735273-3"
        2004.0 "542330-2"
        2476.0 "655622-2"
        3416.0 "843339-3"
        4400.0 "429402-1"
        6764.0 "542330-3"
    ]
    METAL: "metal" [
        220.0 "679994-1"
        304.0 "212463-1"
        524.0 "679994-2"
        700.0 "581616-1"
        868.0 "581616-2"
        936.0 "530486-1"
        1940.0 "680841-1"
        2320.0 "426850-1"
        2680.0 "679994-3"
        4180.0 "371353-1"
        4474.0 "371353-2"
        6103.0 "371353-3"
        6552.0 "426850-2"
        7736.0 "426850-3"
    ]
    GLASS: "glass" [
        524.0 "380840-1"
        772.0 "331646-1"
        812.0 "343756-1"
        2044.0 "349905-1"
        2648.0 "583065-1"
        4592.0 "343756-2"
        4704.0 "221528-1"
        4808.0 "778608-1"
        8836.0 "204185-1"
        9140.0 "204185-2"
        11512.0 "336425-1"
        13878.0 "336425-2"
        14500.0 "343756-3"
        16386.0 "336425-3"
    ]
    BONE: "bone" [
        343.0 "702293-1"
        814.0 "702293-2"
        1234.0 "702293-3"
        1296.0 "202102-1"
        2096.0 "202102-2"
        2768.0 "381859-1"
        4550.0 "737802-1"
        4680.0 "737802-2"
        4970.0 "574752-1"
        6663.0 "574752-2"
        7188.0 "574752-3"
        8300.0 "249319-1"
        8845.0 "249319-2"
        13252.0 "249319-3"
    ]
    EARTH: "earth" [
        68.0 "353907-1"
        100.0 "584881-1"
        126.0 "584891-1"
        193.0 "536766-1"
        260.0 "319222-1"
        292.0 "319229-1"
        510.0 "569745-1"
        552.0 "179341-1"
        676.0 "210867-1"
        696.0 "353907-2"
        804.0 "210867-2"
        922.0 "353907-3"
        1520.0 "584881-2"
        1980.0 "584891-2"
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_measured_as_the_engines_own_hits_were() {
        let mut away: Vec<f32> = [WOOD, STONE, METAL, GLASS]
            .into_iter()
            .flatten()
            .map(|hit| {
                let own = OwnHit::new(&hit.samples(), BANK_RATE).expect("a hit");
                (own.hertz / hit.hertz).log2().abs()
            })
            .collect();
        away.sort_by(f32::total_cmp);
        // In octaves. A hit with two loud bands has its middle between them.
        assert!(away[away.len() / 2] < 0.1, "{away:?}");
        assert!(away[away.len() - 1] < 0.75, "{away:?}");
    }

    #[test]
    fn a_clip_begins_at_its_blow_and_a_silent_one_is_none() {
        assert_eq!(OwnHit::new(&[0.0; 500], 44_100.0), None);
        let blow = |at: usize| (0.01 * at as f32).sin() * (-(at as f32) / 3000.0).exp();
        let late: Vec<f32> = (0..24_000)
            .map(|at| if at < 9000 { 0.0 } else { blow(at - 9000) })
            .collect();
        let hit = OwnHit::new(&late, 24_000.0).expect("a hit");
        // 15 000 samples at half the rate, and the millisecond before them.
        assert!(
            (29_900..=30_100).contains(&hit.samples.len()),
            "{}",
            hit.samples.len()
        );
    }
}
