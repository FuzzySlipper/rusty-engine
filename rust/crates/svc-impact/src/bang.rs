//! The sound of a blast: one push of the air, a few milliseconds long, and the
//! roar that comes back from all round. Recordings of blasts near and far say
//! how the two compare and how each octave falls.

use std::f32::consts::{PI, TAU};

use serde::{Deserialize, Serialize};

use crate::Chance;

/// Metres a second that sound runs.
pub const SOUND_SPEED: f32 = 340.0;
/// Joules in a kilogram of TNT.
const TNT: f32 = 4.2e6;
const RATE: f32 = 48_000.0;
/// How loud the loudest is played.
const LOUDEST: f32 = 0.6;
/// Decibels of that, which are a kilogram's five metres away, and how many a
/// bang is played quieter for each that it is less.
const LOUDEST_DECIBELS: f32 = 185.0;
const QUIETER: f32 = 0.6;
const LOUDNESS_METRES: f32 = 5.0;
/// How far a kilogram is heard at all.
const REACH: f32 = 1_200.0;
/// Seconds before anything is heard of it, however near: what the walls do to
/// it is set just after it begins.
const BEFORE: f32 = 0.005;
/// Seconds that the push of a kilogram lasts a metre away; it grows on the way.
const PUSH_SECONDS: f32 = 0.003;
const PUSH_GROWS: f32 = 0.2;
/// The tail beside the push, how it comes to be more of it far off, and how
/// soon it is there.
const TAIL: f32 = 0.1;
const TAIL_METRES: f32 = 200.0;
const TAIL_MOST: f32 = 2.0;
const TAIL_COMES: f32 = 0.006;
/// Its first part, by how much more it is, is over in so many seconds.
const BOOM: f32 = 1.5;
const BOOM_SECONDS: f32 = 0.09;
/// How its octaves fall off above the loudest and below it, in decibels, and
/// how long they ring: the one at 63 Hz, and the higher the shorter.
const ABOVE: f32 = 4.0;
const BELOW: f32 = 6.0;
const RING_SECONDS: f32 = 3.0;
const RING_FALLS: f32 = 0.25;
const RING_GROWS: f32 = 0.1;
/// The tail swells and sinks this often, by this share.
const LUMP_SECONDS: f32 = 0.07;
const LUMPS: f32 = 0.6;
/// Pushes that come back whole from one thing or another.
const ECHOES: usize = 5;
const ECHO_SECONDS: [f32; 2] = [0.02, 0.45];
/// How far off a bang keeps the octaves below 1 kHz only.
const DULL_METRES: f32 = 200.0;
/// How much a close bang is more than an ear or a microphone can take.
const TOO_MUCH: f32 = 5.0;
/// The lowest octave of the tail, in hertz.
const LOWEST: f32 = 40.0;
const OCTAVES: usize = 9;
/// Quieter than this it is over.
const OVER: f32 = -70.0;

/// A charge that went off.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bang {
    /// Its own among those that sound.
    pub id: u32,
    pub at: [f32; 3],
    pub joules: f32,
}

/// The highest pressure so far from a charge in the open, in decibels over
/// 20 µPa: Sadovsky's fit.
fn decibels(joules: f32, metres: f32) -> f32 {
    let scaled = metres.max(0.1) / (joules / TNT).cbrt();
    let kilopascals = 85.0 / scaled + 300.0 / scaled.powi(2) + 800.0 / scaled.powi(3);
    20.0 * (kilopascals * 1_000.0 / 20.0e-6).log10()
}

/// Metres at which a charge is silent.
pub fn bang_reach(joules: f32) -> f32 {
    REACH * (joules / TNT).cbrt()
}

/// How loud a charge is where it goes off, up to 1. How much of that is left
/// farther away is for what plays it.
pub fn bang_loudness(joules: f32) -> f32 {
    loudness(joules, LOUDNESS_METRES)
}

fn loudness(joules: f32, metres: f32) -> f32 {
    amplitude(QUIETER * (decibels(joules, metres) - LOUDEST_DECIBELS).min(0.0))
}

/// A bang on its way to an ear, and then as it is heard there.
#[derive(Debug)]
pub struct BangVoice {
    joules: f32,
    chance: Chance,
    /// Metres that its front has run.
    front: f32,
    heard: Option<Heard>,
}

impl BangVoice {
    pub fn new(joules: f32, seed: u32) -> Self {
        Self {
            joules,
            chance: Chance::new(u64::from(seed)),
            front: -SOUND_SPEED * BEFORE,
            heard: None,
        }
    }

    /// Nothing more comes of it.
    pub fn is_over(&self) -> bool {
        match &self.heard {
            Some(heard) => heard.is_over(),
            None => self.front > bang_reach(self.joules),
        }
    }

    /// Lets time go by unheard, for an ear `metres` away. What sounded, or came
    /// in that time, is over after it.
    pub fn skip(&mut self, seconds: f32, metres: f32) {
        self.front += SOUND_SPEED * seconds;
        if self.heard.take().is_some() || self.front >= metres {
            self.front = f32::INFINITY;
        }
    }

    /// The next samples, `step` seconds apart, for an ear `metres` away; not
    /// once it is over.
    pub fn render(&mut self, out: &mut [f32], step: f32, metres: f32) {
        for out in out {
            *out = match &mut self.heard {
                Some(heard) => heard.next(step),
                None => {
                    self.front += SOUND_SPEED * step;
                    if self.front >= metres {
                        self.heard = Some(Heard::new(self.joules, metres, self.chance));
                    }
                    0.0
                }
            };
        }
    }
}

#[derive(Debug)]
struct Heard {
    chance: Chance,
    /// Seconds of the push, and samples made.
    push: f32,
    made: u32,
    echoes: [(f32, f32); ECHOES],
    octaves: [Octave; OCTAVES],
    lump: [f32; 2],
    dull: LowPass,
    loud: f32,
    drive: f32,
    lasts: f32,
    /// Between which two samples it is heard, and where.
    between: [f32; 2],
    past: f32,
}

impl Heard {
    fn new(joules: f32, metres: f32, mut chance: Chance) -> Self {
        let size = (joules / TNT).cbrt().max(0.01);
        let metres = metres.max(1.0);
        let push = PUSH_SECONDS * size * (metres / size).max(1.0).powf(PUSH_GROWS);
        let tail = TAIL * (1.0 + metres / TAIL_METRES).min(TAIL_MOST);
        let loudest = (1.0 / (3.0 * push)).max(LOWEST);
        let mut octaves = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0].map(|octave: f32| {
            let hertz = LOWEST * octave.exp2();
            let off = (hertz / loudest).log2();
            let level = amplitude(if off > 0.0 { -ABOVE * off } else { BELOW * off });
            let ring = RING_SECONDS * (hertz / 63.0).powf(-RING_FALLS) * size.powf(RING_GROWS);
            Octave::new(hertz, level, ring)
        });
        let power = octaves
            .iter()
            .map(|octave| octave.level.powi(2))
            .sum::<f32>();
        for octave in &mut octaves {
            octave.level *= tail / power.sqrt() * octave.gain;
        }
        let echoes = std::array::from_fn(|_| {
            let after = chance
                .between(ECHO_SECONDS[0].ln(), ECHO_SECONDS[1].ln())
                .exp();
            let level = tail * (ECHO_SECONDS[0] / after).powf(0.3) * chance.between(-1.0, 1.0);
            (after, level)
        });
        Self {
            push,
            made: 0,
            echoes,
            lasts: octaves[0].ring * -OVER / 60.0,
            octaves,
            lump: [1.0; 2],
            dull: LowPass::new(1_000.0 * (DULL_METRES / metres).sqrt()),
            loud: LOUDEST * bang_loudness(joules),
            drive: 1.0 + TOO_MUCH * loudness(joules, metres),
            between: [0.0; 2],
            past: 0.0,
            chance,
        }
    }

    fn is_over(&self) -> bool {
        self.made as f32 > self.lasts * RATE
    }

    fn next(&mut self, step: f32) -> f32 {
        self.past += step * RATE;
        while self.past >= 1.0 {
            self.between = [self.between[1], self.sample()];
            self.past -= 1.0;
        }
        self.between[0] + (self.between[1] - self.between[0]) * self.past
    }

    fn sample(&mut self) -> f32 {
        let every = (LUMP_SECONDS * RATE) as u32;
        let along = self.made % every;
        if along == 0 {
            self.lump = [self.lump[1], 1.0 + LUMPS * self.chance.between(-1.0, 1.0)];
        }
        let at = self.made as f32 / RATE;
        self.made += 1;
        let mut value = pushed(at / self.push);
        for (after, level) in self.echoes {
            value += level * pushed((at - after) / self.push);
        }
        let noise = self.chance.between(-1.0, 1.0);
        let tail: f32 = (self.octaves.iter_mut())
            .map(|octave| octave.next(noise))
            .sum();
        let lump = self.lump[0] + (self.lump[1] - self.lump[0]) * along as f32 / every as f32;
        let boom = 1.0 + BOOM * (-at / BOOM_SECONDS).exp();
        value += (1.0 - (-at / TAIL_COMES).exp()) * boom * lump * tail;
        let value = self.dull.next(value);
        self.loud * (self.drive * value).tanh() / self.drive.tanh()
    }
}

/// The push of a blast in the open, by how long it has been here in lengths of
/// it: up at once, down, and a longer pull after it.
fn pushed(along: f32) -> f32 {
    if along < 0.0 {
        0.0
    } else {
        (1.0 - along) * (-along).exp()
    }
}

fn amplitude(decibels: f32) -> f32 {
    10.0_f32.powf(decibels / 20.0)
}

/// Noise an octave wide that rings out.
#[derive(Debug)]
struct Octave {
    level: f32,
    /// Seconds in which it falls by 60 dB, and what is left after a sample.
    ring: f32,
    left: f32,
    /// What brings noise through the filter to a mean square of one.
    gain: f32,
    feed: f32,
    back: [f32; 2],
    noise: [f32; 2],
    held: [f32; 2],
}

impl Octave {
    fn new(hertz: f32, level: f32, ring: f32) -> Self {
        let turn = TAU * hertz / RATE;
        let wide = turn.sin() / (2.0 * std::f32::consts::SQRT_2);
        let passes = 0.5 * PI * hertz / std::f32::consts::SQRT_2 / (0.5 * RATE) / 3.0;
        Self {
            level,
            ring,
            left: amplitude(-60.0 / (ring * RATE)),
            gain: passes.sqrt().recip(),
            feed: wide / (1.0 + wide),
            back: [-2.0 * turn.cos(), 1.0 - wide].map(|value| value / (1.0 + wide)),
            noise: [0.0; 2],
            held: [0.0; 2],
        }
    }

    fn next(&mut self, noise: f32) -> f32 {
        let value = self.feed * (noise - self.noise[1])
            - self.back[0] * self.held[0]
            - self.back[1] * self.held[1];
        self.noise = [noise, self.noise[0]];
        self.held = [value, self.held[0]];
        self.level *= self.left;
        self.level * value
    }
}

/// Two poles that take the treble.
#[derive(Debug)]
struct LowPass {
    share: f32,
    held: [f32; 2],
}

impl LowPass {
    fn new(hertz: f32) -> Self {
        Self {
            share: 1.0 - (-TAU * hertz.min(0.4 * RATE) / RATE).exp(),
            held: [0.0; 2],
        }
    }

    fn next(&mut self, value: f32) -> f32 {
        self.held[0] += self.share * (value - self.held[0]);
        self.held[1] += self.share * (self.held[0] - self.held[1]);
        self.held[1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(kilograms: f32, metres: f32, seconds: f32) -> Vec<f32> {
        let mut voice = BangVoice::new(kilograms * TNT, 7);
        let mut out = vec![0.0; (RATE * seconds) as usize];
        voice.render(&mut out, 1.0 / RATE, metres);
        out
    }

    /// The seconds until anything is heard.
    fn silence(out: &[f32]) -> f32 {
        let first = out.iter().position(|value| value.abs() > 1e-6);
        first.map_or(f32::INFINITY, |first| first as f32 / RATE)
    }

    /// How often it goes from below nothing to above it in a second.
    fn pitch(out: &[f32]) -> f32 {
        let from = (silence(out) * RATE) as usize;
        let out = &out[from..from + (0.3 * RATE) as usize];
        out.windows(2)
            .filter(|two| two[0] < 0.0 && two[1] >= 0.0)
            .count() as f32
            / 0.3
    }

    fn peak(out: &[f32]) -> f32 {
        out.iter().fold(0.0, |peak, value| peak.max(value.abs()))
    }

    #[test]
    fn a_bang_comes_as_late_and_as_dull_as_it_is_far_off() {
        let (near, far) = (heard(1.0, 5.0, 1.0), heard(1.0, 300.0, 2.0));
        assert!((silence(&near) - 5.0 / SOUND_SPEED - BEFORE).abs() < 1e-3);
        assert!((silence(&far) - 300.0 / SOUND_SPEED - BEFORE).abs() < 1e-3);
        let (near, far) = (pitch(&near), pitch(&far));
        assert!(far < 0.7 * near, "{far} Hz beside {near} Hz");
    }

    #[test]
    fn more_of_it_is_louder_and_nothing_is_louder_than_can_be_played() {
        let peaks = [0.001, 0.2, 1.0, 50.0].map(|much| peak(&heard(much, 3.0, 1.0)));
        assert!(
            peaks[0] < 0.5 * peaks[1] && peaks[1] < peaks[2],
            "{peaks:?}"
        );
        assert!(peaks[3] <= LOUDEST + 1e-3, "{peaks:?}");
        assert!(bang_reach(8.0 * TNT) > 1.9 * bang_reach(TNT));
    }

    #[test]
    fn it_ends_heard_or_not_and_time_unheard_brings_it_nearer() {
        let rendered = |voice: &mut BangVoice, seconds: f32, metres| {
            let mut out = vec![0.0; (RATE * seconds) as usize];
            voice.render(&mut out, 1.0 / RATE, metres);
            out
        };
        let mut voice = BangVoice::new(0.2 * TNT, 1);
        rendered(&mut voice, 1.0, 10.0);
        assert!(!voice.is_over());
        rendered(&mut voice, 5.0, 10.0);
        assert!(voice.is_over());

        // Out of earshot.
        let mut voice = BangVoice::new(0.001 * TNT, 1);
        assert_eq!(peak(&rendered(&mut voice, 1.0, 500.0)), 0.0);
        assert!(voice.is_over());

        let mut voice = BangVoice::new(TNT, 1);
        voice.skip(0.9, 340.0);
        let out = rendered(&mut voice, 0.2, 340.0);
        assert!((silence(&out) - 0.1 - BEFORE).abs() < 1e-3);
        voice.skip(0.1, 340.0);
        assert!(voice.is_over());

        // It came and went meanwhile.
        let mut voice = BangVoice::new(TNT, 1);
        voice.skip(1.1, 340.0);
        assert!(voice.is_over());
    }
}
