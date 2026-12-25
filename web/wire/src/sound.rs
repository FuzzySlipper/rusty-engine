//! What crosses between the product module and the sound module: the calls
//! the runtime makes of its audio player
//! (`render_presentation::AudioPlayer`) one way, what was played the other.

use render_presentation::{
    AcousticKey, PresentationOp, RealizedAudioFact, SoundLevels, SpaceReverb, VoiceAcoustics,
};
use serde::{Deserialize, Serialize};

/// One thing the player is told. They travel as a list, in order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Sound {
    /// A clip's encoded bytes, before the first op that plays it.
    Clip {
        identity: String,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
    },
    /// The Engine no longer owns this clip.
    Forget(String),
    /// Where entities that sounds are attached to are now; none for one that
    /// is nowhere.
    Entities(Vec<(u64, Option<[f32; 3]>)>),
    Apply(Vec<PresentationOp>),
    Reset,
    StopAll,
    Listener {
        position: [f32; 3],
        forward: [f32; 3],
        up: [f32; 3],
    },
    Suspended(bool),
    WorldHeld(bool),
    WorldRate(f64),
    Levels(SoundLevels),
    AdvanceHeld(f64),
    /// A video clip's own sound plays from its start, in place of any other
    /// clip's: from these bytes, which the player keeps, or with none from
    /// the clip it was last given.
    Soundtrack(#[serde(with = "serde_bytes")] Option<Vec<u8>>),
    StopSoundtrack,
    /// What the world's geometry does to one playing sound
    /// (`AcousticPlayer::set_acoustics`); a sound the player no longer has
    /// is passed over.
    Acoustics {
        key: AcousticKey,
        acoustics: Option<VoiceAcoustics>,
    },
    SpaceReverb(Option<SpaceReverb>),
    ClearAcoustics,
}

/// What was played since the last report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Played {
    /// How many lists the player had been told by then: a list on its way
    /// may have stopped what this reports.
    pub told: u32,
    pub facts: Vec<RealizedAudioFact>,
    /// The sounds the world's geometry acts on that the player has playing
    /// (`AcousticPlayer::acoustic_sources`), once it has been told any
    /// acoustics; none before.
    pub sounding: Option<Vec<AcousticKey>>,
}
