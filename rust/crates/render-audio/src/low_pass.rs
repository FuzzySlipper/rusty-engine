//! The low-pass over a whole bus, as for ears under water. It glides evenly by
//! ear, in octaves a second, and does nothing while it is open.

use std::f64::consts::{PI, SQRT_2};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use kira::effect::{Effect, EffectBuilder};
use kira::info::Info;
use kira::Frame;
use render_presentation::OPEN_CUTOFF_HZ;

/// The lowest cutoff, which nobody hears.
const LOWEST_HZ: f32 = 10.0;
/// The highest one, as a share of the sample rate: half of it can't be done.
const HIGHEST: f64 = 0.49;
/// The shortest glide, in seconds: a sooner one clicks.
const SOONEST: f64 = 0.02;
/// The filter is a fraction of a frame behind, which clicks where it begins and
/// ends. So the untouched sound fades into it over the first octaves from open.
const FADES_IN: f64 = 1.0;
/// What is left of a sound that ended, where it is no longer kept.
const SILENT: f32 = 1e-15;

/// Where a bus's filters go, over its sounds and over their reverb: the cutoff
/// in hertz and the seconds it takes to get there.
#[derive(Clone)]
pub(crate) struct LowPass(Arc<AtomicU64>);

impl LowPass {
    pub(crate) fn open() -> Self {
        Self(Arc::new(AtomicU64::new(packed(OPEN_CUTOFF_HZ, 0.0))))
    }

    pub(crate) fn set(&self, hertz: f32, seconds: f32) {
        self.0.store(packed(hertz, seconds), Ordering::Relaxed);
    }
}

fn packed(hertz: f32, seconds: f32) -> u64 {
    u64::from(hertz.to_bits()) << 32 | u64::from(seconds.to_bits())
}

impl EffectBuilder for LowPass {
    type Handle = ();

    fn build(self) -> (Box<dyn Effect>, Self::Handle) {
        let open = f64::from(OPEN_CUTOFF_HZ).log2();
        let filter = Filter {
            aim: self,
            heard: packed(OPEN_CUTOFF_HZ, 0.0),
            pitch: open,
            goal: open,
            speed: 0.0,
            gains: [0.0; 3],
            band: Frame::ZERO,
            low: Frame::ZERO,
        };
        (Box::new(filter), ())
    }
}

/// Two poles without resonance (a state-variable filter as kira's own).
struct Filter {
    aim: LowPass,
    /// What was last heard of `aim`.
    heard: u64,
    /// The cutoff now and where it goes, as powers of two, and octaves a second.
    pitch: f64,
    goal: f64,
    speed: f64,
    gains: [f32; 3],
    band: Frame,
    low: Frame,
}

impl Filter {
    fn tune(&mut self, seconds_per_frame: f64) {
        let turn = (self.pitch.exp2() * seconds_per_frame).min(HIGHEST);
        let slope = (PI * turn).tan();
        let own = 1.0 / (1.0 + slope * (slope + SQRT_2));
        self.gains = [own, slope * own, slope * slope * own].map(|gain| gain as f32);
    }
}

impl Effect for Filter {
    fn process(&mut self, input: &mut [Frame], dt: f64, _info: &Info) {
        let open = f64::from(OPEN_CUTOFF_HZ).log2();
        let aim = self.aim.0.load(Ordering::Relaxed);
        if aim != self.heard {
            self.heard = aim;
            let (hertz, seconds) = (
                f32::from_bits((aim >> 32) as u32),
                f32::from_bits(aim as u32),
            );
            self.goal = f64::from(hertz.clamp(LOWEST_HZ, OPEN_CUTOFF_HZ)).log2();
            self.speed = (self.goal - self.pitch).abs() / f64::from(seconds).max(SOONEST);
        }
        if self.pitch == self.goal && self.pitch == open {
            // Open: it only keeps up, to start from here without a step.
            self.band = Frame::ZERO;
            self.low = input.last().copied().unwrap_or(Frame::ZERO);
            return;
        }
        self.tune(dt);
        for frame in input.iter_mut() {
            if self.pitch != self.goal {
                let step = self.speed * dt;
                self.pitch += (self.goal - self.pitch).clamp(-step, step);
                self.tune(dt);
            }
            let [own, across, through] = self.gains;
            let over = *frame - self.low;
            let band = self.band * own + over * across;
            let low = self.low + self.band * across + over * through;
            self.band = band * 2.0 - self.band;
            self.low = low * 2.0 - self.low;
            let untouched = (1.0 - (open - self.pitch) / FADES_IN).max(0.0) as f32;
            *frame = low + (*frame - low) * untouched;
        }
        for kept in [&mut self.band, &mut self.low] {
            if kept.left.abs().max(kept.right.abs()) < SILENT {
                *kept = Frame::ZERO;
            }
        }
    }
}
