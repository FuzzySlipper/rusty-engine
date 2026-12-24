//! Plays charges that went off ([`AudioProjectionOp::Bangs`]): one spatial
//! sound for each, silent until its front gets to the listener by whatever way
//! it is heard.
//!
//! [`AudioProjectionOp::Bangs`]: render_presentation::AudioProjectionOp

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use kira::info::Info;
use kira::sound::{Sound, SoundData};
use kira::Frame;
use render_presentation::{bang_reach, AcousticKey, AcousticSource, AudioBus, Bang};
use svc_impact::BangVoice;

use crate::{Placed, BANG_ROLLOFF};

/// Samples a bang is mixed in at a time.
const BLOCK: usize = 128;

/// The bangs that sound or are on their way.
#[derive(Default)]
pub(crate) struct Bangs {
    pub(crate) sounding: BTreeMap<u32, BangSound>,
}

/// One bang's track and what the mixer is told of it.
pub(crate) struct BangSound {
    pub(crate) placed: Placed,
    pub(crate) at: [f32; 3],
    pub(crate) bus: AudioBus,
    reach: f32,
    told: Arc<Told>,
}

/// What the mixer reads of a bang while it plays.
pub(crate) struct Told {
    /// How fast it plays, as the bits of an `f32`.
    rate: AtomicU32,
    /// Seconds that went by while it was held, as the bits of an `f32`.
    skips: AtomicU32,
    paused: AtomicBool,
    stopped: AtomicBool,
    /// The mixer is done with it.
    over: AtomicBool,
}

impl Bangs {
    fn on(&self, bus: AudioBus) -> impl Iterator<Item = &BangSound> {
        (self.sounding.values()).filter(move |bang| bang.bus == bus)
    }

    /// Ends every bang.
    pub(crate) fn stop(&mut self) {
        for bang in self.sounding.values() {
            bang.told.stopped.store(true, Ordering::Relaxed);
        }
        self.sounding.clear();
    }

    /// Lets go of those that are done.
    pub(crate) fn refresh(&mut self) {
        self.sounding
            .retain(|_, bang| !bang.told.over.load(Ordering::Relaxed));
    }

    pub(crate) fn pause(&self, bus: AudioBus, paused: bool) {
        for bang in self.on(bus) {
            bang.told.paused.store(paused, Ordering::Relaxed);
        }
    }

    pub(crate) fn retime(&self, bus: AudioBus, rate: f64) {
        for bang in self.on(bus) {
            let rate = (rate as f32).to_bits();
            bang.told.rate.store(rate, Ordering::Relaxed);
        }
    }

    pub(crate) fn skip(&self, bus: AudioBus, seconds: f32) {
        for bang in self.on(bus) {
            // Only the mixer takes from it.
            let waits = f32::from_bits(bang.told.skips.swap(0, Ordering::Relaxed));
            let waits = (waits + seconds).to_bits();
            bang.told.skips.store(waits, Ordering::Relaxed);
        }
    }

    pub(crate) fn acoustic_sources(&self) -> impl Iterator<Item = AcousticSource> + '_ {
        self.sounding.iter().map(|(id, bang)| AcousticSource {
            key: AcousticKey::Bang(*id),
            position: bang.at,
            max_distance: bang.reach,
            rolloff: BANG_ROLLOFF,
            fresh: !bang.placed.evaluated,
        })
    }
}

impl BangSound {
    pub(crate) fn new(placed: Placed, bang: &Bang, bus: AudioBus, told: Arc<Told>) -> Self {
        Self {
            placed,
            at: bang.at,
            bus,
            reach: bang_reach(bang.joules),
            told,
        }
    }
}

pub(crate) struct NewBang {
    voice: BangVoice,
    volume: f32,
    told: Arc<Told>,
}

impl NewBang {
    pub(crate) fn new(bang: &Bang, volume: f32, rate: f64, paused: bool) -> Self {
        Self {
            voice: BangVoice::new(bang.joules, bang.id),
            volume,
            told: Arc::new(Told {
                rate: AtomicU32::new((rate as f32).to_bits()),
                skips: AtomicU32::new(0),
                paused: AtomicBool::new(paused),
                stopped: AtomicBool::new(false),
                over: AtomicBool::new(false),
            }),
        }
    }
}

impl SoundData for NewBang {
    type Error = Infallible;
    type Handle = Arc<Told>;

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        let handle = Arc::clone(&self.told);
        let sound = Mixed {
            voice: self.voice,
            volume: self.volume,
            told: self.told,
            block: [0.0; BLOCK],
        };
        Ok((Box::new(sound), handle))
    }
}

struct Mixed {
    voice: BangVoice,
    volume: f32,
    told: Arc<Told>,
    block: [f32; BLOCK],
}

impl Sound for Mixed {
    fn process(&mut self, out: &mut [Frame], dt: f64, info: &Info) {
        if self.told.paused.load(Ordering::Relaxed) {
            out.fill(Frame::ZERO);
            return;
        }
        // Round a corner this is the length of the way round.
        let metres = info.listener_distance().unwrap_or(0.0);
        let skips = f32::from_bits(self.told.skips.swap(0, Ordering::Relaxed));
        if skips > 0.0 {
            self.voice.skip(skips, metres);
            if self.voice.is_over() {
                self.told.over.store(true, Ordering::Relaxed);
                out.fill(Frame::ZERO);
                return;
            }
        }
        let step = dt as f32 * f32::from_bits(self.told.rate.load(Ordering::Relaxed));
        for out in out.chunks_mut(BLOCK) {
            let block = &mut self.block[..out.len()];
            self.voice.render(block, step, metres);
            for (frame, value) in out.iter_mut().zip(block) {
                *frame = Frame::from_mono(self.volume * *value);
            }
        }
        if self.voice.is_over() {
            self.told.over.store(true, Ordering::Relaxed);
        }
    }

    fn finished(&self) -> bool {
        self.told.stopped.load(Ordering::Relaxed) || self.told.over.load(Ordering::Relaxed)
    }
}
