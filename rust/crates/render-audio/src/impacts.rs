//! Plays what touches ([`AudioProjectionOp::Impacts`]): one spatial sound for
//! each place, made as it plays from banks of its materials' sounds.
//!
//! [`AudioProjectionOp::Impacts`]: render_presentation::AudioProjectionOp

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use kira::info::Info;
use kira::sound::{Sound, SoundData};
use kira::Frame;
use render_presentation::{AudioBus, AudioClipRef, AudioImpactSounds, ImpactPlace};
use svc_impact::{OwnHit, PlaceVoice, SoundBanks};

use crate::Placed;

/// Samples a place is mixed in at a time.
const BLOCK: usize = 128;
/// How long a new place waits before its first blow, in seconds. What the walls
/// do to it is set just after it begins and moves in over a block, which is
/// as long as the loudest of a blow.
const BEFORE_FIRST: f32 = 0.005;
/// Steps that wait for a device that takes none, at most.
const WAITING_STEPS: usize = 128;

/// The places that sound, and what with.
#[derive(Default)]
pub(crate) struct Impacts {
    sounds: Option<AudioImpactSounds>,
    /// Kept while no sounds are set, for a baseline that sets the same again.
    banks: Arc<SoundBanks>,
    /// The product's own hits, by their clips' identities.
    own: HashMap<String, Arc<OwnHit>>,
    pub(crate) places: BTreeMap<u32, PlaceSound>,
}

/// One place's track and what the mixer is told of it.
pub(crate) struct PlaceSound {
    pub(crate) placed: Placed,
    pub(crate) at: [f32; 3],
    mixing: Arc<Mixing>,
}

/// What the mixer reads of a place while it plays.
struct Mixing {
    steps: Mutex<Steps>,
    /// How fast it plays, as the bits of an `f32`.
    rate: AtomicU32,
    paused: AtomicBool,
    stopped: AtomicBool,
}

/// Steps on their way to the mixer. It only marks them played: they are let
/// go of here, for the mixer frees no memory.
#[derive(Default)]
struct Steps {
    waiting: Vec<(ImpactPlace, f32)>,
    played: usize,
    /// The mixer has played all and there is nothing more to hear.
    quiet: bool,
}

impl Impacts {
    pub(crate) fn sounds(&self) -> Option<&AudioImpactSounds> {
        self.sounds.as_ref()
    }

    pub(crate) fn on(&self, bus: AudioBus) -> bool {
        self.sounds.as_ref().is_some_and(|sounds| sounds.bus == bus)
    }

    /// What sounds goes on with; places that sound end. `open` gives a clip's
    /// hit. One that gives none is left out, and the last such error returned.
    pub(crate) fn set<E>(
        &mut self,
        sounds: Option<&AudioImpactSounds>,
        mut open: impl FnMut(&AudioClipRef) -> Result<OwnHit, E>,
    ) -> Result<(), E> {
        if self.sounds.as_ref() == sounds {
            return Ok(());
        }
        self.stop();
        self.sounds = sounds.cloned();
        let Some(sounds) = sounds else {
            return Ok(());
        };
        let mut result = Ok(());
        let mut known = std::mem::take(&mut self.own);
        for (_, clip) in &sounds.hits {
            if self.own.contains_key(&clip.identity) {
                continue;
            }
            let hit = known
                .remove(&clip.identity)
                .map_or_else(|| open(clip).map(Arc::new), Ok);
            match hit {
                Ok(hit) => drop(self.own.insert(clip.identity.clone(), hit)),
                Err(error) => result = Err(error),
            }
        }
        let made = sounds.materials.iter().enumerate().map(|(at, material)| {
            let hits = sounds.hits.iter().filter(|(of, _)| *of as usize == at);
            let hits = hits.filter_map(|(_, clip)| self.own.get(&clip.identity).cloned());
            (*material, hits.collect())
        });
        self.banks = Arc::new(SoundBanks::new(made.collect(), &self.banks));
        // Some tens of milliseconds for each material. A browser's mixer has
        // no thread to give it to and asks for a piece at a time.
        #[cfg(not(target_family = "wasm"))]
        {
            let banks = Arc::clone(&self.banks);
            let make = move || while banks.make_next() {};
            let thread = std::thread::Builder::new().name("impact-sounds".to_owned());
            if thread.spawn(make).is_err() {
                while self.banks.make_next() {}
            }
        }
        result
    }

    /// Nothing sounds until it is set again.
    pub(crate) fn forget(&mut self) {
        self.stop();
        self.sounds = None;
    }

    /// Makes a piece more of what is not made. False once all is.
    pub(crate) fn make_next(&self) -> bool {
        self.sounds.is_some() && self.banks.make_next()
    }

    /// Makes the banks that are not made yet, instead of waiting for them.
    #[cfg(test)]
    pub(crate) fn make_banks(&self) {
        while self.banks.make_next() {}
    }

    /// Ends every place.
    pub(crate) fn stop(&mut self) {
        for place in self.places.values() {
            place.mixing.stopped.store(true, Ordering::Relaxed);
        }
        self.places.clear();
    }

    /// Lets go of the places that are done.
    pub(crate) fn refresh(&mut self) {
        self.places.retain(|_, place| {
            let steps = place.mixing.steps();
            let done = steps.quiet && steps.played == steps.waiting.len();
            if done {
                place.mixing.stopped.store(true, Ordering::Relaxed);
            }
            !done
        });
    }

    pub(crate) fn pause(&mut self, paused: bool) {
        for place in self.places.values() {
            place.mixing.paused.store(paused, Ordering::Relaxed);
        }
    }

    pub(crate) fn retime(&mut self, rate: f64) {
        for place in self.places.values() {
            let rate = (rate as f32).to_bits();
            place.mixing.rate.store(rate, Ordering::Relaxed);
        }
    }

    /// The sound of a new place, for the caller to play on a track.
    pub(crate) fn begin(&self, id: u32, volume: f32, rate: f64, paused: bool) -> NewPlace {
        NewPlace {
            voice: PlaceVoice::new(Arc::clone(&self.banks), id),
            volume,
            mixing: Arc::new(Mixing {
                steps: Mutex::default(),
                rate: AtomicU32::new((rate as f32).to_bits()),
                paused: AtomicBool::new(paused),
                stopped: AtomicBool::new(false),
            }),
        }
    }
}

impl PlaceSound {
    pub(crate) fn new(placed: Placed, at: [f32; 3], mixing: PlaceHandle) -> Self {
        Self {
            placed,
            at,
            mixing: mixing.0,
        }
    }

    pub(crate) fn play(&mut self, place: &ImpactPlace, seconds: f32) {
        let mut steps = self.mixing.steps();
        if steps.played == steps.waiting.len() || steps.waiting.len() >= WAITING_STEPS {
            steps.waiting.clear();
            steps.played = 0;
        }
        steps.waiting.push((place.clone(), seconds));
        steps.quiet = false;
    }
}

impl Mixing {
    fn steps(&self) -> MutexGuard<'_, Steps> {
        self.steps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub(crate) struct PlaceHandle(Arc<Mixing>);

pub(crate) struct NewPlace {
    voice: PlaceVoice,
    volume: f32,
    mixing: Arc<Mixing>,
}

impl SoundData for NewPlace {
    type Error = Infallible;
    type Handle = PlaceHandle;

    fn into_sound(self) -> Result<(Box<dyn Sound>, Self::Handle), Self::Error> {
        let handle = PlaceHandle(Arc::clone(&self.mixing));
        let sound = Mixed {
            voice: self.voice,
            volume: self.volume,
            mixing: self.mixing,
            waits: BEFORE_FIRST,
            block: [0.0; BLOCK],
        };
        Ok((Box::new(sound), handle))
    }
}

struct Mixed {
    voice: PlaceVoice,
    volume: f32,
    mixing: Arc<Mixing>,
    waits: f32,
    block: [f32; BLOCK],
}

impl Sound for Mixed {
    fn on_start_processing(&mut self) {
        // One that is being told something is asked again a block later.
        let Ok(mut steps) = self.mixing.steps.try_lock() else {
            return;
        };
        let from = steps.played;
        for (place, seconds) in &steps.waiting[from..] {
            self.voice.play(place, 0.0, *seconds);
        }
        steps.played = steps.waiting.len();
        steps.quiet = self.voice.is_quiet();
    }

    fn process(&mut self, out: &mut [Frame], dt: f64, _info: &Info) {
        if self.mixing.paused.load(Ordering::Relaxed) {
            out.fill(Frame::ZERO);
            return;
        }
        if self.waits > 0.0 {
            self.waits -= dt as f32 * out.len() as f32;
            out.fill(Frame::ZERO);
            return;
        }
        let rate = f32::from_bits(self.mixing.rate.load(Ordering::Relaxed));
        let step = dt as f32 * rate;
        for out in out.chunks_mut(BLOCK) {
            let block = &mut self.block[..out.len()];
            self.voice.render(block, step);
            for (frame, value) in out.iter_mut().zip(block) {
                *frame = Frame::from_mono(self.volume * *value);
            }
        }
    }

    fn finished(&self) -> bool {
        self.mixing.stopped.load(Ordering::Relaxed)
    }
}
