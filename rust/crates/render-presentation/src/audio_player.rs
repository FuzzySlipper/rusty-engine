//! What a runtime plays committed audio on: [`AudioPlayer`], and what one
//! reads and reports. The runtime decides what is played, held and reported
//! (`csharp-product-core`); `render-audio` mixes it, in the same process or,
//! in a browser, in a module of its own that a player there sends to.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AudioBus, AudioHandle, AudioProjectionDiagnostic, AudioRolloff, AudioSignalHandle,
    PresentationOp,
};

/// Encoded clip bytes by identity. The Engine owns the bytes; a player
/// shares them while it decodes or streams the clip.
pub trait AudioClipSource {
    fn clip_bytes(&self, identity: &str) -> Option<Arc<[u8]>>;
}

impl<F> AudioClipSource for F
where
    F: Fn(&str) -> Option<Arc<[u8]>>,
{
    fn clip_bytes(&self, identity: &str) -> Option<Arc<[u8]>> {
        self(identity)
    }
}

/// World position of an entity for entity-attached emitters.
pub trait AudioEntityPositions {
    fn entity_position(&self, entity: u64) -> Option<[f32; 3]>;
}

/// No entity positions. Entity-attached voices then fail with a host
/// diagnostic.
pub struct NoEntityPositions;

impl AudioEntityPositions for NoEntityPositions {
    fn entity_position(&self, _entity: u64) -> Option<[f32; 3]> {
        None
    }
}

/// What a player did, in the order it happened. These map one to one onto
/// the Engine's existing audio realization facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RealizedAudioFact {
    OneShotCompleted {
        sequence: u32,
        signal_handle: AudioSignalHandle,
    },
    VoiceCompleted {
        sequence: u32,
        handle: AudioHandle,
    },
    Diagnostic {
        diagnostic: AudioProjectionDiagnostic,
        signal_handle: Option<AudioSignalHandle>,
    },
}

/// What the world's geometry does to one spatial sound on its way to the
/// listener ([`AcousticPlayer::set_acoustics`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceAcoustics {
    /// Where the sound is heard from when it arrives by an open path round
    /// the solid: the listener's position moved along the way the path
    /// leaves it by the path's length. `None` hears it at its emitter.
    pub heard_at: Option<[f32; 3]>,
    /// The amplitude left after the solid it crosses, in 0..=1.
    pub transmission: f32,
    /// The low-pass cutoff the solid leaves, in hertz; `None` leaves the
    /// sound unfiltered.
    pub low_pass_hz: Option<f32>,
}

/// The listener's space: how much of each acoustic sound feeds its bus's
/// reverb, and how long that reverb rings ([`AcousticPlayer::set_space_reverb`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpaceReverb {
    /// Send amplitude in 0..=1.
    pub send: f32,
    /// kira reverb feedback in 0..1: larger rings longer.
    pub feedback: f64,
}

/// One playing sound the world's geometry acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AcousticKey {
    Voice(AudioHandle),
    OneShot(AudioSignalHandle),
    /// A place where things touch ([`crate::ImpactPlace::id`]).
    Impacts(u32),
    /// A charge that went off ([`crate::Bang::id`]).
    Bang(u32),
}

/// A playing spatial sound with acoustics, where its emitter is now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AcousticSource {
    pub key: AcousticKey,
    pub position: [f32; 3],
    pub max_distance: f32,
    pub rolloff: AudioRolloff,
    /// Its playback has had no acoustics set yet.
    pub fresh: bool,
}

/// How loud the player wants it, over whatever the game sets: 1 is as the
/// game made it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SoundLevels {
    /// Everything, a video's own sound too.
    pub overall: f32,
    pub sfx: f32,
    pub ambient: f32,
    pub ui: f32,
    pub music: f32,
}

impl Default for SoundLevels {
    fn default() -> Self {
        Self {
            overall: 1.0,
            sfx: 1.0,
            ambient: 1.0,
            ui: 1.0,
            music: 1.0,
        }
    }
}

impl SoundLevels {
    pub fn bus(&self, bus: AudioBus) -> f32 {
        match bus {
            AudioBus::Sfx => self.sfx,
            AudioBus::Ambient => self.ambient,
            AudioBus::Ui => self.ui,
            AudioBus::Music => self.music,
        }
    }
}

/// Plays the committed audio projection.
pub trait AudioPlayer {
    /// Plays committed audio ops in order; other domains are ignored. A
    /// failing op is reported as a diagnostic fact and the rest still apply.
    fn apply(
        &mut self,
        ops: &[PresentationOp],
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    );

    /// Notices sounds that ended and follows entity-attached emitters.
    fn refresh(&mut self, entities: &impl AudioEntityPositions);

    /// Stops retained voices and restores default buses before a baseline.
    fn reset(&mut self);

    /// Stops every sound, for a runtime that has shut down.
    fn stop_all(&mut self);

    /// Plays a video clip's own sound from its start. `identity` names
    /// `clip`'s bytes: a player that keeps a clip's bytes elsewhere needs
    /// them again only for a clip it has not been given.
    fn play_soundtrack(&mut self, identity: &str, clip: &[u8]) -> Result<(), String>;

    fn stop_soundtrack(&mut self);

    fn set_listener_pose(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]);

    /// Holds every sound while the runtime admits no host time.
    fn set_suspended(
        &mut self,
        suspended: bool,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    );

    /// Holds the sounds on `World` buses while the world does.
    fn set_world_held(
        &mut self,
        held: bool,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    );

    /// Plays sounds on `World` buses at `rate` times their own rate.
    fn set_world_rate(&mut self, rate: f64);

    /// Plays everything at the player's levels, over the buses' own volumes.
    /// They outlive a reset.
    fn set_levels(&mut self, levels: SoundLevels);

    /// Moves held `World` sounds on by world time that passed while they
    /// held.
    fn advance_held(&mut self, world_seconds: f64);

    /// What was played since the last call.
    fn take_facts(&mut self) -> Vec<RealizedAudioFact>;

    /// Lets go of clips the Engine no longer owns.
    fn retain_clips(&mut self, admitted: impl Fn(&str) -> bool);
}

/// A player that also plays sounds through the world's geometry.
pub trait AcousticPlayer: AudioPlayer {
    /// The playing spatial sounds the world's geometry acts on.
    fn acoustic_sources(&self, entities: &impl AudioEntityPositions) -> Vec<AcousticSource>;

    /// Sets what the world's geometry does to one playing sound; `None`
    /// clears it.
    fn set_acoustics(
        &mut self,
        key: AcousticKey,
        acoustics: Option<VoiceAcoustics>,
        entities: &impl AudioEntityPositions,
    );

    /// Sets the listener's space; `None` sends nothing to its reverb.
    fn set_space_reverb(&mut self, space: Option<SpaceReverb>);

    /// Clears every sound's acoustics and the space's reverb.
    fn clear_acoustics(&mut self, entities: &impl AudioEntityPositions);
}
