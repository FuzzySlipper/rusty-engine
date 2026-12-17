//! The Engine's mixer as a browser module: `render-audio` mixing when asked,
//! in a worker of its own, for the page's audio worklet to play.
//!
//! It is told what the runtime would tell its player in the same process
//! (`rusty_web_wire::Sound`) and reports what was played. Nothing here
//! decides what is heard.

use std::collections::HashMap;
use std::sync::Arc;

use render_audio::{AudioEntityPositions, AudioRealizer, OfflineBackend, OfflineBackendSettings};
use rusty_web_wire::{self as wire, Sound};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

/// Where the entities sounds are attached to were last said to be.
#[derive(Default)]
struct Entities(HashMap<u64, [f32; 3]>);

impl AudioEntityPositions for Entities {
    fn entity_position(&self, entity: u64) -> Option<[f32; 3]> {
        self.0.get(&entity).copied()
    }
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub struct Mixer {
    realizer: AudioRealizer<OfflineBackend>,
    clips: HashMap<String, Arc<[u8]>>,
    entities: Entities,
    /// Lists told so far.
    told: u32,
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
impl Mixer {
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen(constructor))]
    pub fn new(sample_rate: u32) -> Result<Mixer, String> {
        #[cfg(target_arch = "wasm32")]
        console_error_panic_hook::set_once();
        Ok(Self {
            realizer: AudioRealizer::with_backend_settings(OfflineBackendSettings { sample_rate })?,
            clips: HashMap::new(),
            entities: Entities::default(),
            told: 0,
        })
    }

    /// Takes one list of `Sound` from the product module.
    pub fn tell(&mut self, sounds: &[u8]) -> Result<(), String> {
        self.told += 1;
        for sound in wire::decode::<Vec<Sound>>(sounds)? {
            self.take(sound);
        }
        Ok(())
    }

    /// Mixes the next `frames` frames, rounded up to whole 10 ms blocks, as
    /// interleaved stereo.
    pub fn mix(&mut self, frames: usize) -> Vec<f32> {
        self.realizer.backend_mut().render(frames)
    }

    /// What was played since the last report (`rusty_web_wire::Played`);
    /// empty when nothing ended or failed.
    pub fn played(&mut self) -> Vec<u8> {
        self.realizer.refresh(&self.entities);
        let facts = self.realizer.take_facts();
        if facts.is_empty() {
            return Vec::new();
        }
        wire::encode(&wire::Played {
            told: self.told,
            facts,
        })
    }
}

impl Mixer {
    fn take(&mut self, sound: Sound) {
        let bytes = &self.clips;
        let clips = |identity: &str| bytes.get(identity).cloned();
        match sound {
            Sound::Clip { identity, bytes } => {
                self.clips.insert(identity, bytes.into());
            }
            Sound::Forget(identity) => {
                self.clips.remove(&identity);
                let kept = &self.clips;
                self.realizer
                    .retain_clips(|identity| kept.contains_key(identity));
            }
            Sound::Entities(moved) => {
                self.entities.0.extend(moved);
                self.realizer.refresh(&self.entities);
            }
            Sound::Apply(ops) => self.realizer.apply(&ops, &clips, &self.entities),
            Sound::Reset => self.realizer.reset(),
            Sound::StopAll => self.realizer.stop_all(),
            Sound::Listener {
                position,
                forward,
                up,
            } => self.realizer.set_listener_pose(position, forward, up),
            Sound::Suspended(suspended) => {
                self.realizer
                    .set_suspended(suspended, &clips, &self.entities);
            }
            Sound::WorldHeld(held) => {
                self.realizer.set_world_held(held, &clips, &self.entities);
            }
            Sound::WorldRate(rate) => self.realizer.set_world_rate(rate),
            Sound::AdvanceHeld(seconds) => self.realizer.advance_held(seconds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_presentation::{
        AudioAcoustics, AudioBus, AudioClipRef, AudioEmitter, AudioProjectionOp, AudioRolloff,
        AudioSignalHandle, AudioSourceDescriptor, PresentationOp, PresentationOpMeta,
        RealizedAudioFact,
    };

    const SAMPLE_RATE: u32 = 48_000;
    const CLIP: &str = "sha256:step";
    const CLIP_FRAMES: u32 = 4_800;
    const SIGNAL: u64 = 3;

    /// A tenth of a second at one level, mono 16-bit.
    fn clip() -> Vec<u8> {
        let length = CLIP_FRAMES * 2;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + length).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend([1_u16, 1].map(u16::to_le_bytes).concat());
        bytes.extend(
            [SAMPLE_RATE, SAMPLE_RATE * 2]
                .map(u32::to_le_bytes)
                .concat(),
        );
        bytes.extend([2_u16, 16].map(u16::to_le_bytes).concat());
        bytes.extend(b"data");
        bytes.extend(length.to_le_bytes());
        bytes.extend(8_000_i16.to_le_bytes().repeat(CLIP_FRAMES as usize));
        bytes
    }

    /// A one-shot told as the product module tells it is heard, held with
    /// the world, and reported once it has ended.
    #[test]
    fn a_told_one_shot_plays_holds_with_the_world_and_is_reported_ended() {
        let emit = PresentationOp::Audio {
            meta: PresentationOpMeta::new(1),
            op: AudioProjectionOp::Emit {
                signal_id: "step".into(),
                signal_handle: AudioSignalHandle::new(SIGNAL),
                descriptor: AudioSourceDescriptor {
                    clip: AudioClipRef {
                        asset: CLIP.into(),
                        identity: CLIP.into(),
                        container: None,
                        duration_seconds: None,
                    },
                    bus: AudioBus::Sfx,
                    volume: 1.0,
                    pitch: 1.0,
                    looping: false,
                    spatial_blend: 0.0,
                    max_distance: 10.0,
                    rolloff: AudioRolloff::Linear,
                    pan: 0.0,
                    emitter: AudioEmitter::Global2d,
                    acoustics: AudioAcoustics::Dry,
                },
            },
        };
        let mut mixer = Mixer::new(SAMPLE_RATE).unwrap();
        let tell = |mixer: &mut Mixer, sounds: &[Sound]| {
            mixer.tell(&wire::encode(&sounds.to_vec())).unwrap();
        };
        let heard = |mix: &[f32]| mix.iter().any(|sample| sample.abs() > 0.01);
        tell(
            &mut mixer,
            &[
                Sound::Clip {
                    identity: CLIP.into(),
                    bytes: clip(),
                },
                Sound::WorldHeld(false),
                Sound::Apply(vec![emit]),
            ],
        );
        assert!(heard(&mixer.mix(1_920)));
        tell(&mut mixer, &[Sound::WorldHeld(true)]);
        // The hold fades for a moment first.
        mixer.mix(4_800);
        assert!(!heard(&mixer.mix(9_600)));
        assert!(mixer.played().is_empty(), "held, not ended");
        tell(&mut mixer, &[Sound::WorldHeld(false)]);
        assert!(heard(&mixer.mix(4_800)));
        mixer.mix(4_800);
        let played: wire::Played = wire::decode(&mixer.played()).unwrap();
        assert!(matches!(
            played.facts[..],
            [RealizedAudioFact::OneShotCompleted { signal_handle, .. }]
                if signal_handle == AudioSignalHandle::new(SIGNAL)
        ));
    }
}
