//! Where the native host plays committed audio: this process's output
//! device, or mixed for the pages that watch its frames. What is played is
//! the core's ([`csharp_product_core::audio`]).
//!
//! The runtime opens its audio output when it loads and closes it when it
//! drops.
//!
//! With the manifest's `audio.output` at `stream` (the default for streamed
//! frames), the same realizer mixes in real time with no device and the host
//! streams each mixed block to every watching page; voices complete on time
//! whether or not a page listens. `device-optional` (the default for window
//! output) plays on the default output device, and a machine without one (a
//! CI runner, a headless server) runs silent after one warning: its audio ops
//! are dropped and report no completions. `device-required` fails the load
//! without one.

use std::sync::Arc;

use csharp_product_core::audio::AudioOutput as PlayedAudio;
use product_host::{ProductHostAudioStream, PRODUCT_HOST_AUDIO_SAMPLE_RATE};
use product_host_contracts::RuntimePublication;
use render_audio::{AudioRealizer, StreamBackend};

use crate::{AudioOutputSelection, CsharpProductRuntimeError, EngineServiceSet, WorldTime};

/// The one realizer's output, on a device or mixing for the stream.
pub(crate) enum AudioOutput {
    Device(PlayedAudio<AudioRealizer>),
    Stream {
        played: PlayedAudio<AudioRealizer<StreamBackend>>,
        stream: Arc<ProductHostAudioStream>,
    },
}

/// Forwards each call to whichever output plays.
macro_rules! forward {
    ($(fn $name:ident(&mut self $(, $arg:ident: $type:ty)*) $(-> $output:ty)?;)*) => {
        $(pub(crate) fn $name(&mut self $(, $arg: $type)*) $(-> $output)? {
            match self {
                AudioOutput::Device(played) => played.$name($($arg),*),
                AudioOutput::Stream { played, .. } => played.$name($($arg),*),
            }
        })*
    };
}

impl AudioOutput {
    /// Opens the selected output. `None` when no device opens and the
    /// device was not `required` (the manifest's `audio.output`).
    pub(crate) fn open(
        selection: AudioOutputSelection,
    ) -> Result<Option<Self>, CsharpProductRuntimeError> {
        Ok(Some(match selection {
            AudioOutputSelection::Stream => {
                let stream = ProductHostAudioStream::new();
                let sink = Arc::clone(&stream);
                let realizer = AudioRealizer::open_stream(
                    PRODUCT_HOST_AUDIO_SAMPLE_RATE,
                    Arc::new(move |block: &[f32]| sink.publish(block)),
                )
                .map_err(|message| {
                    CsharpProductRuntimeError::new("CSHARP_AUDIO_OUTPUT", message)
                })?;
                Self::Stream {
                    played: PlayedAudio::new(realizer),
                    stream,
                }
            }
            AudioOutputSelection::Device { required } => {
                match AudioRealizer::open_default_device() {
                    Ok(realizer) => Self::Device(PlayedAudio::new(realizer)),
                    Err(message) if required => {
                        return Err(CsharpProductRuntimeError::new(
                            "CSHARP_AUDIO_OUTPUT",
                            message,
                        ))
                    }
                    Err(message) => {
                        eprintln!("rusty: {message}; the product runs silent");
                        return Ok(None);
                    }
                }
            }
        }))
    }

    /// The mixed audio for the watching pages, when it streams.
    pub(crate) fn stream(&self) -> Option<Arc<ProductHostAudioStream>> {
        match self {
            Self::Device(_) => None,
            Self::Stream { stream, .. } => Some(Arc::clone(stream)),
        }
    }

    pub(crate) fn realize(
        &mut self,
        services: &EngineServiceSet,
        outputs: &mut [RuntimePublication],
    ) {
        match self {
            Self::Device(played) => {
                played.realize(services, outputs);
                played.follow_acoustics(services);
            }
            Self::Stream { played, .. } => {
                played.realize(services, outputs);
                played.follow_acoustics(services);
            }
        }
    }

    forward! {
        fn rebaseline(&mut self, services: &EngineServiceSet);
        fn report(&mut self, services: &mut EngineServiceSet) -> Result<(), CsharpProductRuntimeError>;
        fn follow_world(&mut self, time: WorldTime, services: &EngineServiceSet);
        fn silence(&mut self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use csharp_engine_abi::*;
    use render_audio::RealizedAudioFact;
    use render_presentation::AudioHandle;

    const TONE: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.wav");
    const OK: i32 = 1;

    fn utf8(text: &'static str) -> NativeUtf8Slice {
        NativeUtf8Slice {
            bytes: text.as_ptr(),
            len: text.len(),
        }
    }

    fn source(clip: NativeAudioClipHandle, looping: bool) -> NativeAudioSourceDescriptor {
        NativeAudioSourceDescriptor {
            clip,
            bus: NativeAudioBus::Sfx,
            volume: 1.0,
            pitch: 1.0,
            looping,
            spatial_blend: 0.0,
            max_distance: 1.0,
            rolloff: NativeAudioRolloff::Linear,
            pan: 0.0,
            emitter_kind: NativeAudioEmitterKind::Global2d,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
            acoustics: NativeAudioAcoustics::World,
        }
    }

    fn one_step(services: &mut EngineServiceSet, step: u64) {
        services.begin_update_call(
            runtime_ui::RuntimeUiRuntimeBinding::new(
                runtime_lifecycle::RuntimeInstanceId::new(1),
                runtime_lifecycle::RuntimeGeneration::ZERO,
                runtime_lifecycle::RuntimeControlRevision::ZERO,
            ),
            NativeProductUpdateFacts {
                lifecycle_state: NativeProductLifecycleState::Running,
                generation: 1,
                control_revision: 1,
                observed_host_time_nanoseconds: 0,
                simulation_step: step,
                fixed_step_hz: 60,
                admitted_step_count: 1,
                dropped_step_count: 0,
                fixed_delta_seconds: 1.0 / 60.0,
                gameplay_time_selected: false,
                gameplay_rate: 1.0,
                gameplay_advance_remaining_steps: 0,
                host_elapsed_seconds: 0.0,
            },
        );
        services.finish_call().expect("update call");
    }

    #[test]
    fn an_inspection_advance_moves_held_device_audio_to_the_world_moment() {
        let mut services = EngineServiceSet::new(
            csharp_engine_services::parse_runtime_appearance_catalog(None).unwrap(),
            csharp_engine_services::StagedContent::hashing(
                [(
                    "tone.wav".to_owned(),
                    csharp_engine_services::ContentBytes::from(TONE),
                )]
                .into(),
            ),
            None,
            product_host_contracts::ProductHostLog::new(Default::default())
                .unwrap()
                .handle(),
        )
        .unwrap();
        let mut output = PlayedAudio::new(
            AudioRealizer::open_stream(PRODUCT_HOST_AUDIO_SAMPLE_RATE, Arc::new(|_: &[f32]| {}))
                .expect("stream output"),
        );
        // The product starts a looping voice and a one-second one-shot.
        services.begin_call(runtime_ui::RuntimeUiRuntimeBinding::new(
            runtime_lifecycle::RuntimeInstanceId::new(1),
            runtime_lifecycle::RuntimeGeneration::ZERO,
            runtime_lifecycle::RuntimeControlRevision::ZERO,
        ));
        let api = services.api().audio;
        let mut clip = NativeAudioClipHandle::default();
        let mut voice = NativeAudioVoiceHandle::default();
        let mut signal = NativeAudioSignalHandle::default();
        let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        unsafe {
            let request = NativeAudioClipRequest {
                path: utf8("tone.wav"),
            };
            assert_eq!(
                (api.open_clip)(api.context, &request, &mut clip, &mut error),
                OK
            );
            let looped = source(clip, true);
            assert_eq!(
                (api.create_voice)(api.context, &looped, &mut voice, &mut error),
                OK
            );
            let emit = NativeAudioEmitRequest {
                signal_id: utf8("shot"),
                descriptor: source(clip, false),
            };
            assert_eq!((api.emit)(api.context, &emit, &mut signal, &mut error), OK);
        }
        let mut call = services.finish_call().expect("product call");
        let mut outputs = crate::service_outputs(call.take_output()).expect("outputs");
        output.realize(&services, &mut outputs);
        // Playtest inspection holds the world: the device holds too.
        output.follow_world(
            WorldTime {
                suspended: true,
                held: false,
                rate: 1.0,
            },
            &services,
        );
        let held = output
            .player()
            .voice_cursor(AudioHandle::new(voice.value))
            .expect("voice");
        // A 0.25 s inspection advance: fifteen admitted steps.
        for step in 0..15 {
            one_step(&mut services, step);
            output.realize(&services, &mut []);
        }
        let moved = output
            .player()
            .voice_cursor(AudioHandle::new(voice.value))
            .expect("voice");
        assert!(
            (moved - held - 0.25).abs() < 0.02,
            "the voice stands at the world moment: {held} -> {moved}"
        );
        // A further second carries the one-shot past its end: it completes
        // at that world moment, while the world is still held.
        for step in 15..75 {
            one_step(&mut services, step);
            output.realize(&services, &mut []);
        }
        assert!(output.player().take_facts().iter().any(|fact| matches!(
            fact,
            RealizedAudioFact::OneShotCompleted { signal_handle, .. }
                if signal_handle.raw() == signal.value
        )));
    }
}
