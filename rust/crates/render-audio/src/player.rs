//! The realizer as what a runtime plays on.

use kira::backend::Backend;
use render_presentation::{
    AcousticKey, AcousticPlayer, AcousticSource, AudioClipSource, AudioEntityPositions,
    AudioPlayer, PresentationOp, RealizedAudioFact, SoundLevels, SpaceReverb, VoiceAcoustics,
};

use crate::AudioRealizer;

/// Each call is the realizer's own method of that name.
macro_rules! realized {
    ($(fn $name:ident(&mut self $(, $arg:ident: $type:ty)*) $(-> $output:ty)?;)*) => {
        $(fn $name(&mut self $(, $arg: $type)*) $(-> $output)? {
            AudioRealizer::$name(self $(, $arg)*)
        })*
    };
}

impl<B: Backend> AudioPlayer for AudioRealizer<B> {
    realized! {
        fn apply(&mut self, ops: &[PresentationOp], clips: &impl AudioClipSource, entities: &impl AudioEntityPositions);
        fn refresh(&mut self, entities: &impl AudioEntityPositions);
        fn reset(&mut self);
        fn stop_all(&mut self);
        fn stop_soundtrack(&mut self);
        fn set_listener_pose(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]);
        fn set_suspended(&mut self, suspended: bool, clips: &impl AudioClipSource, entities: &impl AudioEntityPositions);
        fn set_world_held(&mut self, held: bool, clips: &impl AudioClipSource, entities: &impl AudioEntityPositions);
        fn set_world_rate(&mut self, rate: f64);
        fn set_levels(&mut self, levels: SoundLevels);
        fn advance_held(&mut self, world_seconds: f64);
        fn take_facts(&mut self) -> Vec<RealizedAudioFact>;
        fn retain_clips(&mut self, admitted: impl Fn(&str) -> bool);
    }

    fn play_soundtrack(&mut self, _identity: &str, clip: &[u8]) -> Result<(), String> {
        AudioRealizer::play_soundtrack(self, clip)
    }
}

impl<B: Backend> AcousticPlayer for AudioRealizer<B> {
    realized! {
        fn set_acoustics(&mut self, key: AcousticKey, acoustics: Option<VoiceAcoustics>, entities: &impl AudioEntityPositions);
        fn set_space_reverb(&mut self, space: Option<SpaceReverb>);
        fn clear_acoustics(&mut self, entities: &impl AudioEntityPositions);
    }

    fn acoustic_sources(&self, entities: &impl AudioEntityPositions) -> Vec<AcousticSource> {
        AudioRealizer::acoustic_sources(self, entities)
    }
}
