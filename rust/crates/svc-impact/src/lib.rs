//! Sounds of things that touch, from what they are made of, how big they are
//! and how hard they meet.
//!
//! 1. [`ContactEar`] listens to a solver's contacts step by step and takes off
//!    what only rests, which leaves blows and slides ([`Touch`]).
//! 2. [`Gatherer`] brings a step's touches together into a few [`Place`]s with
//!    a bounded number of sounds in each, however many touches there were.
//! 3. [`SoundBank`] holds the sounds of one [`ImpactMaterial`], made once, and
//!    [`PlaceVoice`] plays one place from it.
//!
//! [`BangVoice`] is another's: the sound of a blast, from its energy.

mod bang;
mod bank;
mod ear;
mod gather;
mod material;
mod recordings;
mod voice;

pub use bang::{bang_loudness, bang_reach, Bang, BangVoice, SOUND_SPEED};
pub use bank::{SoundBank, SoundBanks, BANK_RATE};
pub use ear::{ContactEar, EarContact, EarSide, Touch, TouchKind};
pub use gather::{BedLevel, Gatherer, GathererLimits, Hit, Place, SlideLevel, GROUND_LEVEL_ENERGY};
pub use material::{ImpactMaterial, Recordings, CURVE_BANDS, DECAY_BANDS};
pub use recordings::OwnHit;
pub use voice::{PlaceVoice, MAX_PLACE_HITS};

/// A small, fast generator: a sound's chance needs no more, and the same
/// contacts give the same sounds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chance(u64);

impl Chance {
    pub(crate) const fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    /// In 0..1.
    pub(crate) fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    pub(crate) fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }
}
