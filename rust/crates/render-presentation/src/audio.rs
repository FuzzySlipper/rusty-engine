use std::collections::{BTreeMap, BTreeSet};

use render_model::RenderAssetKind;
use serde::{Deserialize, Serialize};
pub use svc_impact::{bang_reach, Bang, ImpactMaterial, Place as ImpactPlace};

use crate::{
    verify_asset, PresentationAssetError, PresentationAssetLookup, PresentationOp,
    PresentationOpMeta,
};

/// Maximum number of projector diagnostics retained for indexed inspection.
/// Diagnostics are retained in oldest-to-newest order; entries beyond this
/// bound evict the oldest entry.
pub const MAX_AUDIO_DIAGNOSTICS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AudioHandle(u64);

impl AudioHandle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Engine-issued correlation for one realized one-shot audio signal. The
/// product's `signal_id` is only a label; repeated labels are distinct emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AudioSignalHandle(u64);

impl AudioSignalHandle {
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioBus {
    Sfx,
    Ambient,
    Ui,
    Music,
}

/// The cutoff of a low-pass that leaves a sound as it is; so does a higher one.
pub const OPEN_CUTOFF_HZ: f32 = 20_000.0;

/// The time a bus's sounds follow. `World` sounds hold while gameplay time is
/// held, resume where they held, and play at the gameplay rate; `Host` sounds
/// play on at their own rate through holds and rate changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioClock {
    World,
    Host,
}

impl AudioBus {
    /// Effects follow the world; music, ambience and interface sound play on
    /// through a held world until a product chooses otherwise.
    pub const fn default_clock(self) -> AudioClock {
        match self {
            AudioBus::Sfx => AudioClock::World,
            AudioBus::Ambient | AudioBus::Ui | AudioBus::Music => AudioClock::Host,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AudioEmitter {
    Global2d,
    World3d { position: [f32; 3] },
    EntityAttached { entity: u64, offset: [f32; 3] },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioClipRef {
    pub asset: String,
    pub identity: String,
    /// The container the clip's extension declared, which picks its decoder.
    /// `None` streams it through the general decoder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<render_model::AudioContainer>,
    /// Engine-admitted duration for content with a known timeline. It lets a
    /// retained voice recover from the Engine timeline without treating a
    /// browser callback as canonical. Older or opaque resources may omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioSourceDescriptor {
    pub clip: AudioClipRef,
    pub bus: AudioBus,
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    pub spatial_blend: f32,
    /// Silent at and beyond this distance from the listener.
    pub max_distance: f32,
    pub rolloff: AudioRolloff,
    pub pan: f32,
    pub emitter: AudioEmitter,
    /// Whether the world's geometry acts on a spatial source.
    #[serde(default)]
    pub acoustics: AudioAcoustics,
}

/// How a spatial source's level falls from full volume at the reference
/// distance, `min(1, max_distance / 2)`, to silence at `max_distance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioRolloff {
    /// Amplitude falls linearly.
    Linear,
    /// Level falls linearly in decibels, to -60 dB.
    LinearDecibels,
}

/// Spatial sources within this distance play at full volume (the browser
/// panner's reference distance of 1), or within half their range if less.
const ROLLOFF_REFERENCE_DISTANCE: f32 = 1.0;
/// The level `LinearDecibels` falls to at the maximum distance.
const ROLLOFF_SILENCE_DECIBELS: f32 = -60.0;

impl AudioRolloff {
    /// The amplitude a spatial source with this range plays at `distance`
    /// from the listener: one within `min(1, max_distance / 2)`, falling by
    /// the model to zero at `max_distance`.
    pub fn gain(self, max_distance: f32, distance: f32) -> f32 {
        if distance >= max_distance {
            return 0.0;
        }
        let reference = ROLLOFF_REFERENCE_DISTANCE.min(max_distance * 0.5);
        let fraction = ((distance - reference) / (max_distance - reference)).clamp(0.0, 1.0);
        match self {
            Self::Linear => 1.0 - fraction,
            Self::LinearDecibels => 10.0_f32.powf(ROLLOFF_SILENCE_DECIBELS * fraction / 20.0),
        }
    }
}

/// Whether the world's geometry acts on a spatial source, once the product
/// names an acoustic space: solid between it and the listener muffles it,
/// open passages carry it, and the listener's space adds reverb.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioAcoustics {
    #[default]
    World,
    /// Plays as if nothing stood in the way, with no reverb.
    Dry,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioSourcePatch {
    pub volume: Option<f32>,
    pub pitch: Option<f32>,
    pub looping: Option<bool>,
    pub spatial_blend: Option<f32>,
    pub max_distance: Option<f32>,
    pub rolloff: Option<AudioRolloff>,
    pub pan: Option<f32>,
    pub emitter: Option<AudioEmitter>,
    #[serde(default)]
    pub acoustics: Option<AudioAcoustics>,
}

/// The desired presentation state for a retained voice.
///
/// This is deliberately not a host cursor or completion signal. The audio
/// owner knows whether the product currently wants the retained voice playing
/// or paused; host realization owns any eventual playback position feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioVoiceDesiredState {
    Playing,
    Paused,
}

/// How things that touch each other sound: what [`AudioProjectionOp::Impacts`]
/// plays with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioImpactSounds {
    /// What a place's sounds name by number.
    pub materials: Vec<ImpactMaterial>,
    /// Hits the product recorded, each for the material at a place in
    /// `materials`.
    pub hits: Vec<(u32, AudioClipRef)>,
    pub bus: AudioBus,
    pub volume: f32,
    /// Silent at and beyond this distance from the listener.
    pub max_distance: f32,
}

/// A lifecycle control for a retained audio voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioVoiceControl {
    Pause,
    Resume,
    Retrigger,
}

/// A fixed-bus control. Audio buses are a closed Engine enum; this is not a
/// product-defined group registry.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AudioBusControl {
    SetVolume {
        volume: f32,
    },
    SetMuted {
        muted: bool,
    },
    SetClock {
        clock: AudioClock,
    },
    /// Muffles all of the bus above `low_pass_hz`, getting there in `seconds`.
    /// [`OPEN_CUTOFF_HZ`] and more leave it as it is.
    SetLowPass {
        low_pass_hz: f32,
        seconds: f32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioVoiceReadout {
    pub handle: AudioHandle,
    pub descriptor: AudioSourceDescriptor,
    pub desired_state: AudioVoiceDesiredState,
    /// Engine playback cursor. This is sampled only from admitted update time,
    /// never from a browser completion callback.
    pub cursor_seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioBusReadout {
    pub bus: AudioBus,
    pub volume: f32,
    pub muted: bool,
    pub clock: AudioClock,
    /// Where the bus's low-pass is, or is on its way to.
    pub low_pass_hz: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AudioProjectionOp {
    Emit {
        signal_handle: AudioSignalHandle,
        signal_id: String,
        descriptor: AudioSourceDescriptor,
    },
    /// End a pending one-shot without fabricating a realization completion.
    /// The service owner releases the matching clip reference at admission;
    /// the realizer stops any currently playing signal idempotently.
    Retire {
        signal_handle: AudioSignalHandle,
    },
    Create {
        handle: AudioHandle,
        descriptor: AudioSourceDescriptor,
    },
    /// Reconstruct a retained voice at an Engine-owned cursor. This belongs
    /// only in a baseline; normal product changes retain Create and controls.
    Restore {
        handle: AudioHandle,
        descriptor: AudioSourceDescriptor,
        desired_state: AudioVoiceDesiredState,
        cursor_seconds: f64,
    },
    Update {
        handle: AudioHandle,
        patch: AudioSourcePatch,
    },
    Destroy {
        handle: AudioHandle,
    },
    VoiceControl {
        handle: AudioHandle,
        control: AudioVoiceControl,
    },
    BusControl {
        bus: AudioBus,
        control: AudioBusControl,
    },
    /// How touches sound from now on; `None` ends those that sound.
    SetImpacts {
        sounds: Option<AudioImpactSounds>,
    },
    /// What touched in the last `seconds`, already brought together into
    /// places. Like a one-shot it is not retained.
    Impacts {
        seconds: f32,
        places: Vec<ImpactPlace>,
    },
    /// Charges that went off. Each is heard as its front gets to the
    /// listener. Like a one-shot they are not retained.
    Bangs {
        bus: AudioBus,
        volume: f32,
        bangs: Vec<Bang>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioProjectionDiagnosticCode {
    InvalidDescriptor,
    AssetMissing,
    AssetKindMismatch,
    DuplicateSignal,
    UnknownHandle,
    InvalidControl,
    UnavailableHost,
    AudioContextBlocked,
    DecodeFailed,
    HostFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioProjectionDiagnostic {
    pub code: AudioProjectionDiagnosticCode,
    pub sequence: u32,
    pub handle: Option<AudioHandle>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AudioProjectionReadout {
    pub active_sources: u32,
    pub paused_sources: u32,
    pub referenced_clips: u32,
    pub emitted_signals: u64,
    pub retained_diagnostic_count: u32,
    pub evicted_diagnostic_count: u64,
    pub diagnostics: Vec<AudioProjectionDiagnostic>,
}

#[derive(Debug, Clone, Default)]
pub struct AudioProjector {
    active: BTreeMap<AudioHandle, RetainedAudioVoice>,
    buses: BTreeMap<AudioBus, AudioBusState>,
    impacts: Option<AudioImpactSounds>,
    referenced_clips: BTreeSet<String>,
    emitted_signals: u64,
    diagnostics: Vec<AudioProjectionDiagnostic>,
    evicted_diagnostic_count: u64,
}

#[derive(Debug, Clone)]
struct RetainedAudioVoice {
    descriptor: AudioSourceDescriptor,
    desired_state: AudioVoiceDesiredState,
    cursor_seconds: f64,
}

#[derive(Debug, Clone, Copy)]
struct AudioBusState {
    volume: f32,
    muted: bool,
    clock: AudioClock,
    low_pass_hz: f32,
}

impl AudioBusState {
    fn new(bus: AudioBus) -> Self {
        Self {
            volume: 1.0,
            muted: false,
            clock: bus.default_clock(),
            low_pass_hz: OPEN_CUTOFF_HZ,
        }
    }
}

impl AudioProjector {
    /// Projects one op. A refused one changes nothing but the diagnostics.
    pub fn project(
        &mut self,
        assets: &impl PresentationAssetLookup,
        meta: PresentationOpMeta,
        op: AudioProjectionOp,
    ) -> Result<PresentationOp, AudioProjectionDiagnostic> {
        if let Err(code) = self.validate_and_apply(assets, &op) {
            let diagnostic = AudioProjectionDiagnostic {
                code,
                sequence: meta.sequence,
                handle: operation_handle(&op),
                message: diagnostic_message(code).to_string(),
            };
            self.retain_diagnostic(diagnostic.clone());
            return Err(diagnostic);
        }
        Ok(PresentationOp::Audio { meta, op })
    }

    pub fn descriptor(&self, handle: AudioHandle) -> Option<&AudioSourceDescriptor> {
        self.active.get(&handle).map(|voice| &voice.descriptor)
    }

    pub fn voice(&self, handle: AudioHandle) -> Option<AudioVoiceReadout> {
        self.active.get(&handle).map(|voice| AudioVoiceReadout {
            handle,
            descriptor: voice.descriptor.clone(),
            desired_state: voice.desired_state,
            cursor_seconds: voice.cursor_seconds,
        })
    }

    /// Iterates the retained voices in stable handle order. This is a
    /// read-only projection view for a fresh host baseline; one-shot signals
    /// are intentionally absent because they are not retained state.
    pub fn active_voices(&self) -> impl Iterator<Item = AudioVoiceReadout> + '_ {
        self.active
            .iter()
            .map(|(&handle, voice)| AudioVoiceReadout {
                handle,
                descriptor: voice.descriptor.clone(),
                desired_state: voice.desired_state,
                cursor_seconds: voice.cursor_seconds,
            })
    }

    /// Returns the complete closed bus state, including buses that retain
    /// their default values and therefore have no explicit map entry.
    pub fn buses(&self) -> [AudioBusReadout; 4] {
        [
            self.bus(AudioBus::Sfx),
            self.bus(AudioBus::Ambient),
            self.bus(AudioBus::Ui),
            self.bus(AudioBus::Music),
        ]
    }

    pub fn bus(&self, bus: AudioBus) -> AudioBusReadout {
        let state = self
            .buses
            .get(&bus)
            .copied()
            .unwrap_or_else(|| AudioBusState::new(bus));
        AudioBusReadout {
            bus,
            volume: state.volume,
            muted: state.muted,
            clock: state.clock,
            low_pass_hz: state.low_pass_hz,
        }
    }

    /// How touches sound, once a product has said.
    pub fn impacts(&self) -> Option<&AudioImpactSounds> {
        self.impacts.as_ref()
    }

    pub fn readout(&self) -> AudioProjectionReadout {
        AudioProjectionReadout {
            active_sources: self.active.len() as u32,
            paused_sources: self
                .active
                .values()
                .filter(|voice| voice.desired_state == AudioVoiceDesiredState::Paused)
                .count() as u32,
            referenced_clips: self.referenced_clips.len() as u32,
            emitted_signals: self.emitted_signals,
            retained_diagnostic_count: self.diagnostics.len() as u32,
            evicted_diagnostic_count: self.evicted_diagnostic_count,
            diagnostics: self.diagnostics.clone(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The clock a bus follows.
    pub fn bus_clock(&self, bus: AudioBus) -> AudioClock {
        clock_of(&self.buses, bus)
    }

    /// Advances only retained desired playback: a voice on a `World` bus by
    /// the admitted world seconds, one on a `Host` bus by the host seconds
    /// the same update reported. Non-looping voices stop at their known end
    /// and are retained paused at that cursor, so a later baseline does not
    /// restart them.
    pub fn advance_elapsed(&mut self, world_seconds: f64, host_seconds: f64) {
        let valid = |seconds: f64| {
            if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            }
        };
        let (world_seconds, host_seconds) = (valid(world_seconds), valid(host_seconds));
        let buses = &self.buses;
        for voice in self.active.values_mut() {
            if voice.desired_state != AudioVoiceDesiredState::Playing {
                continue;
            }
            let seconds = match clock_of(buses, voice.descriptor.bus) {
                AudioClock::World => world_seconds,
                AudioClock::Host => host_seconds,
            };
            if seconds == 0.0 {
                continue;
            }
            let elapsed = seconds * f64::from(voice.descriptor.pitch);
            let next = voice.cursor_seconds + elapsed;
            match voice.descriptor.clip.duration_seconds {
                Some(duration) if voice.descriptor.looping => {
                    voice.cursor_seconds = normalize_cursor(next, duration, true);
                }
                Some(duration) if next >= duration => {
                    voice.cursor_seconds = duration;
                    voice.desired_state = AudioVoiceDesiredState::Paused;
                }
                _ => voice.cursor_seconds = next,
            }
        }
    }

    fn retain_diagnostic(&mut self, diagnostic: AudioProjectionDiagnostic) {
        if let Some(index) = self.diagnostics.iter().position(|existing| {
            existing.code == diagnostic.code
                && existing.handle == diagnostic.handle
                && existing.message == diagnostic.message
        }) {
            self.diagnostics[index] = diagnostic;
            return;
        }
        if self.diagnostics.len() == MAX_AUDIO_DIAGNOSTICS {
            self.diagnostics.remove(0);
            self.evicted_diagnostic_count = self.evicted_diagnostic_count.saturating_add(1);
        }
        self.diagnostics.push(diagnostic);
    }

    fn validate_and_apply(
        &mut self,
        assets: &impl PresentationAssetLookup,
        op: &AudioProjectionOp,
    ) -> Result<(), AudioProjectionDiagnosticCode> {
        match op {
            AudioProjectionOp::Emit {
                signal_id,
                descriptor,
                ..
            } => {
                if signal_id.is_empty() {
                    return Err(AudioProjectionDiagnosticCode::InvalidDescriptor);
                }
                validate_descriptor(assets, descriptor)?;
                self.referenced_clips.insert(descriptor.clip.asset.clone());
                self.emitted_signals = self.emitted_signals.saturating_add(1);
            }
            AudioProjectionOp::Retire { .. } => {}
            // Creating or restoring a live handle replaces its voice.
            AudioProjectionOp::Create { handle, descriptor } => {
                validate_descriptor(assets, descriptor)?;
                self.referenced_clips.insert(descriptor.clip.asset.clone());
                self.active.insert(
                    *handle,
                    RetainedAudioVoice {
                        descriptor: descriptor.clone(),
                        // Creation is an explicit play from offset zero. The
                        // offset is a wire/host realization rule, not a host
                        // cursor this owner can truthfully report.
                        desired_state: AudioVoiceDesiredState::Playing,
                        cursor_seconds: 0.0,
                    },
                );
            }
            AudioProjectionOp::Restore {
                handle,
                descriptor,
                desired_state,
                cursor_seconds,
            } => {
                validate_descriptor(assets, descriptor)?;
                if !cursor_seconds.is_finite() || *cursor_seconds < 0.0 {
                    return Err(AudioProjectionDiagnosticCode::InvalidDescriptor);
                }
                self.referenced_clips.insert(descriptor.clip.asset.clone());
                self.active.insert(
                    *handle,
                    RetainedAudioVoice {
                        descriptor: descriptor.clone(),
                        desired_state: *desired_state,
                        cursor_seconds: normalized_voice_cursor(descriptor, *cursor_seconds),
                    },
                );
            }
            AudioProjectionOp::Update { handle, patch } => {
                let voice = self
                    .active
                    .get_mut(handle)
                    .ok_or(AudioProjectionDiagnosticCode::UnknownHandle)?;
                // A patch never changes the clip, which was found when the
                // voice was created: a clip released since leaves the voice
                // playing, and its updates still move it.
                validate_patch(patch)?;
                apply_patch(&mut voice.descriptor, patch);
                voice.cursor_seconds =
                    normalized_voice_cursor(&voice.descriptor, voice.cursor_seconds);
            }
            AudioProjectionOp::Destroy { handle } => {
                if self.active.remove(handle).is_none() {
                    return Err(AudioProjectionDiagnosticCode::UnknownHandle);
                }
            }
            AudioProjectionOp::VoiceControl { handle, control } => {
                let voice = self
                    .active
                    .get_mut(handle)
                    .ok_or(AudioProjectionDiagnosticCode::UnknownHandle)?;
                voice.desired_state = match control {
                    AudioVoiceControl::Pause => AudioVoiceDesiredState::Paused,
                    AudioVoiceControl::Resume => AudioVoiceDesiredState::Playing,
                    AudioVoiceControl::Retrigger => {
                        voice.cursor_seconds = 0.0;
                        AudioVoiceDesiredState::Playing
                    }
                };
            }
            AudioProjectionOp::BusControl { bus, control } => {
                let plays = match control {
                    AudioBusControl::SetVolume { volume } => at_least(*volume, 0.0),
                    AudioBusControl::SetLowPass {
                        low_pass_hz,
                        seconds,
                    } => at_least(*low_pass_hz, 0.0) && at_least(*seconds, 0.0),
                    AudioBusControl::SetMuted { .. } | AudioBusControl::SetClock { .. } => true,
                };
                if !plays {
                    return Err(AudioProjectionDiagnosticCode::InvalidControl);
                }
                let state = self
                    .buses
                    .entry(*bus)
                    .or_insert_with(|| AudioBusState::new(*bus));
                match control {
                    AudioBusControl::SetVolume { volume } => state.volume = *volume,
                    AudioBusControl::SetMuted { muted } => state.muted = *muted,
                    AudioBusControl::SetClock { clock } => state.clock = *clock,
                    AudioBusControl::SetLowPass { low_pass_hz, .. } => {
                        state.low_pass_hz = *low_pass_hz;
                    }
                }
            }
            AudioProjectionOp::SetImpacts { sounds } => {
                let plays = |sounds: &AudioImpactSounds| {
                    volume_plays(sounds.volume) && distance_plays(sounds.max_distance)
                };
                if !sounds.as_ref().is_none_or(plays) {
                    return Err(AudioProjectionDiagnosticCode::InvalidDescriptor);
                }
                self.impacts.clone_from(sounds);
            }
            AudioProjectionOp::Impacts { .. } | AudioProjectionOp::Bangs { .. } => {}
        }
        Ok(())
    }
}

fn validate_descriptor(
    assets: &impl PresentationAssetLookup,
    descriptor: &AudioSourceDescriptor,
) -> Result<(), AudioProjectionDiagnosticCode> {
    validate_values(descriptor)?;
    verify_asset(assets, &descriptor.clip.asset, RenderAssetKind::Audio).map_err(asset_diagnostic)
}

fn validate_values(
    descriptor: &AudioSourceDescriptor,
) -> Result<(), AudioProjectionDiagnosticCode> {
    if !volume_plays(descriptor.volume)
        || !pitch_plays(descriptor.pitch)
        || !in_range(descriptor.spatial_blend, 0.0, 1.0)
        || !in_range(descriptor.pan, -1.0, 1.0)
        || !distance_plays(descriptor.max_distance)
        || !emitter_is_finite(&descriptor.emitter)
        || descriptor.clip.identity.is_empty()
        || descriptor
            .clip
            .duration_seconds
            .is_some_and(|duration| !duration.is_finite() || duration <= 0.0)
    {
        return Err(AudioProjectionDiagnosticCode::InvalidDescriptor);
    }
    Ok(())
}

/// [`validate_values`] for the values a patch sets: the voice it lands on
/// holds valid ones.
fn validate_patch(patch: &AudioSourcePatch) -> Result<(), AudioProjectionDiagnosticCode> {
    let valid = patch.volume.is_none_or(volume_plays)
        && patch.pitch.is_none_or(pitch_plays)
        && patch
            .spatial_blend
            .is_none_or(|value| in_range(value, 0.0, 1.0))
        && patch.pan.is_none_or(|value| in_range(value, -1.0, 1.0))
        && patch.max_distance.is_none_or(distance_plays)
        && patch.emitter.as_ref().is_none_or(emitter_is_finite);
    valid
        .then_some(())
        .ok_or(AudioProjectionDiagnosticCode::InvalidDescriptor)
}

/// Volume is a gain, so it has no upper bound.
fn volume_plays(volume: f32) -> bool {
    at_least(volume, 0.0)
}

/// Pitch is a playback rate, and kira takes any positive one.
fn pitch_plays(pitch: f32) -> bool {
    pitch.is_finite() && pitch > 0.0
}

fn distance_plays(distance: f32) -> bool {
    distance.is_finite() && distance > 0.0
}

fn apply_patch(descriptor: &mut AudioSourceDescriptor, patch: &AudioSourcePatch) {
    if let Some(value) = patch.volume {
        descriptor.volume = value;
    }
    if let Some(value) = patch.pitch {
        descriptor.pitch = value;
    }
    if let Some(value) = patch.looping {
        descriptor.looping = value;
    }
    if let Some(value) = patch.spatial_blend {
        descriptor.spatial_blend = value;
    }
    if let Some(value) = patch.max_distance {
        descriptor.max_distance = value;
    }
    if let Some(value) = patch.rolloff {
        descriptor.rolloff = value;
    }
    if let Some(value) = patch.pan {
        descriptor.pan = value;
    }
    if let Some(value) = &patch.emitter {
        descriptor.emitter = value.clone();
    }
    if let Some(value) = patch.acoustics {
        descriptor.acoustics = value;
    }
}

fn asset_diagnostic(error: PresentationAssetError) -> AudioProjectionDiagnosticCode {
    match error {
        PresentationAssetError::Missing => AudioProjectionDiagnosticCode::AssetMissing,
        PresentationAssetError::WrongKind => AudioProjectionDiagnosticCode::AssetKindMismatch,
    }
}

fn at_least(value: f32, minimum: f32) -> bool {
    value.is_finite() && value >= minimum
}

fn in_range(value: f32, minimum: f32, maximum: f32) -> bool {
    value.is_finite() && (minimum..=maximum).contains(&value)
}

fn emitter_is_finite(emitter: &AudioEmitter) -> bool {
    match emitter {
        AudioEmitter::Global2d => true,
        AudioEmitter::World3d { position }
        | AudioEmitter::EntityAttached {
            offset: position, ..
        } => position.iter().all(|value| value.is_finite()),
    }
}

fn operation_handle(op: &AudioProjectionOp) -> Option<AudioHandle> {
    match op {
        AudioProjectionOp::Emit { .. } => None,
        AudioProjectionOp::Retire { .. } => None,
        AudioProjectionOp::Create { handle, .. }
        | AudioProjectionOp::Restore { handle, .. }
        | AudioProjectionOp::Update { handle, .. }
        | AudioProjectionOp::Destroy { handle }
        | AudioProjectionOp::VoiceControl { handle, .. } => Some(*handle),
        AudioProjectionOp::BusControl { .. }
        | AudioProjectionOp::SetImpacts { .. }
        | AudioProjectionOp::Impacts { .. }
        | AudioProjectionOp::Bangs { .. } => None,
    }
}

fn normalized_voice_cursor(descriptor: &AudioSourceDescriptor, cursor_seconds: f64) -> f64 {
    match descriptor.clip.duration_seconds {
        Some(duration) => normalize_cursor(cursor_seconds, duration, descriptor.looping),
        None => cursor_seconds,
    }
}

fn clock_of(buses: &BTreeMap<AudioBus, AudioBusState>, bus: AudioBus) -> AudioClock {
    buses
        .get(&bus)
        .map_or_else(|| bus.default_clock(), |state| state.clock)
}

fn normalize_cursor(cursor_seconds: f64, duration_seconds: f64, looping: bool) -> f64 {
    if looping {
        let remainder = cursor_seconds % duration_seconds;
        if remainder < 0.0 {
            remainder + duration_seconds
        } else {
            remainder
        }
    } else {
        cursor_seconds.min(duration_seconds)
    }
}

const fn diagnostic_message(code: AudioProjectionDiagnosticCode) -> &'static str {
    match code {
        AudioProjectionDiagnosticCode::InvalidDescriptor => "audio descriptor is invalid",
        AudioProjectionDiagnosticCode::AssetMissing => "audio clip is unavailable",
        AudioProjectionDiagnosticCode::AssetKindMismatch => {
            "audio clip reference has the wrong resource kind"
        }
        AudioProjectionDiagnosticCode::DuplicateSignal => {
            "audio one-shot signal id was already projected"
        }
        AudioProjectionDiagnosticCode::UnknownHandle => "audio handle is not active",
        AudioProjectionDiagnosticCode::InvalidControl => "audio control is invalid",
        AudioProjectionDiagnosticCode::UnavailableHost => "audio host is unavailable",
        AudioProjectionDiagnosticCode::AudioContextBlocked => "audio context start was blocked",
        AudioProjectionDiagnosticCode::DecodeFailed => "audio clip decoding failed",
        AudioProjectionDiagnosticCode::HostFailure => "audio host operation failed",
    }
}
