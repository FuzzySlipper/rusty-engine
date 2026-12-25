//! Device realization of the Engine's committed audio projection.
//!
//! `AudioProjector` (render-presentation) admits and retains audio intent.
//! [`AudioRealizer`] turns the committed `PresentationOp::Audio` stream into
//! sound on one output device through kira. It owns no Engine clock: retained
//! cursors reach it only through `Restore` ops in a baseline, and the device
//! plays in real time between baselines. Each bus follows its clock: a `World`
//! bus holds while the world does and plays at the world's rate, a `Host` bus
//! plays on. Realized positions never flow back into Engine state; only
//! natural completions and diagnostics are reported.
//!
//! Only this crate depends on kira and cpal. Without its `device` feature it
//! opens no output device and depends on no cpal, as a browser's build does:
//! there [`OfflineBackend`] mixes each block as the page asks for it.

mod bangs;
mod impacts;
mod low_pass;
mod offline;
mod opus;
mod player;
mod rolloff;
mod soundtrack;
mod stream;

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::sync::Arc;

use kira::backend::Backend;
use kira::effect::filter::{FilterBuilder, FilterHandle, FilterMode};
use kira::effect::reverb::{ReverbBuilder, ReverbHandle};
use kira::listener::ListenerHandle;
use kira::sound::static_sound::{StaticSoundData, StaticSoundHandle, StaticSoundSettings};
use kira::sound::streaming::{StreamingSoundData, StreamingSoundHandle, StreamingSoundSettings};
use kira::sound::{FromFileError, PlaybackState, Region};
use kira::track::{
    SendTrackBuilder, SendTrackHandle, SpatialTrackBuilder, SpatialTrackHandle, TrackBuilder,
    TrackHandle,
};
use kira::{
    AudioManager, AudioManagerSettings, Capacities, Decibels, Easing, Mix, Panning, PlaybackRate,
    StartTime, Tween,
};
use render_model::AudioContainer;
use render_presentation::{
    bang_reach, AudioAcoustics, AudioBus, AudioBusControl, AudioClipRef, AudioClock, AudioEmitter,
    AudioHandle, AudioProjectionDiagnostic, AudioProjectionDiagnosticCode, AudioProjectionOp,
    AudioRolloff, AudioSignalHandle, AudioSourceDescriptor, AudioSourcePatch, AudioVoiceControl,
    AudioVoiceDesiredState, Bang, ImpactPlace, PresentationOp, OPEN_CUTOFF_HZ,
};
pub use render_presentation::{
    AcousticKey, AcousticSource, AudioClipSource, AudioEntityPositions, AudioPlayer,
    NoEntityPositions, RealizedAudioFact, SoundLevels, SpaceReverb, VoiceAcoustics,
};

use low_pass::LowPass;

pub use kira::backend::mock::{MockBackend, MockBackendSettings};
pub use kira::backend::Backend as AudioBackend;
pub use kira::DefaultBackend;
pub use offline::{OfflineBackend, OfflineBackendSettings};
pub use stream::{AudioBlockSink, StreamBackend, StreamBackendSettings};

/// kira preallocates its realtime arenas. Each spatial voice or one-shot
/// takes one sub-track; each bus plays every non-spatial sound directly.
const SUB_TRACK_CAPACITY: usize = 1024;
const BUS_SOUND_CAPACITY: usize = 1024;
/// Changes apply at once; any fade is the product's decision.
const IMMEDIATE: Tween = Tween {
    start_time: StartTime::Immediate,
    duration: std::time::Duration::ZERO,
    easing: Easing::Linear,
};
/// Acoustic changes to a playing sound glide over this long, so a refresh
/// never steps its level or tone.
const ACOUSTIC_TWEEN: Tween = Tween {
    start_time: StartTime::Immediate,
    duration: std::time::Duration::from_millis(100),
    easing: Easing::Linear,
};
/// How long a sound in an acoustic space waits before it starts, until what the
/// walls do to it stands. That is set just after the sound is made, and moves
/// in over kira's first block of 128 frames, which would be the loudest of a
/// shot.
const BEFORE_ACOUSTICS: std::time::Duration = std::time::Duration::from_millis(5);
/// How quickly a space's reverb loses its high frequencies.
const REVERB_DAMPING: f64 = 0.4;
/// What is below this, in hertz, stays out of the reverb: all of its echoes add
/// up there, and a bang in a closed room was drowned in 30 Hz.
const REVERB_LOWEST_HZ: f64 = 90.0;
/// kira's reverb takes its input at a low fixed gain; a full send is lifted
/// by this much so a closed space's reverb sits some 10 dB under the sound.
const REVERB_SEND_DECIBELS: f32 = 9.0;
/// A blow is heard far, and ever more quietly.
const IMPACT_ROLLOFF: AudioRolloff = AudioRolloff::LinearDecibels;
/// So is a blast, and the Engine tells of it so (`Blast.Hear`).
const BANG_ROLLOFF: AudioRolloff = AudioRolloff::LinearDecibels;
const BUSES: [AudioBus; 4] = [
    AudioBus::Sfx,
    AudioBus::Ambient,
    AudioBus::Ui,
    AudioBus::Music,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealizedVoiceState {
    Playing,
    Paused,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioRealizationReadout {
    pub voices: usize,
    pub playing_voices: usize,
    pub one_shots: usize,
    pub decoded_clips: usize,
    /// Places where things that touch sound.
    pub impact_places: usize,
}

/// Clip data shared by every playback of one clip. WAV decodes once, as the
/// browser buffer path does; compressed containers stay encoded and each
/// playback streams its own decoder, as the browser media-element path does.
#[derive(Clone)]
enum ClipData {
    Static(Box<StaticSoundData>),
    Encoded { bytes: Arc<[u8]>, opus: bool },
}

/// A fresh streaming decoder over encoded clip bytes. Opus uses its own
/// decoder; symphonia decodes Vorbis, MP3 and FLAC.
fn streaming_data(
    bytes: Arc<[u8]>,
    opus: bool,
) -> Result<StreamingSoundData<FromFileError>, FromFileError> {
    if opus {
        Ok(StreamingSoundData::from_decoder(opus::OggOpusDecoder::new(
            bytes,
        )?))
    } else {
        StreamingSoundData::from_cursor(Cursor::new(bytes))
    }
}

enum Sound {
    Static(StaticSoundHandle),
    Streaming(StreamingSoundHandle<FromFileError>),
}

macro_rules! each_sound {
    ($sound:expr, $handle:ident => $body:expr) => {
        match $sound {
            Sound::Static($handle) => $body,
            Sound::Streaming($handle) => $body,
        }
    };
}

/// The sub-track of its own a spatial sound plays on.
struct Placed {
    track: SpatialTrackHandle,
    /// Its low-pass filter, open until solid closes it; a `Dry` sound has none.
    filter: Option<FilterHandle>,
    /// What the world's geometry does to it, as last set.
    acoustics: Option<VoiceAcoustics>,
    /// Acoustics were set at least once.
    evaluated: bool,
}

impl Placed {
    /// It is heard along a path until acoustics move it again.
    fn heard_elsewhere(&self) -> bool {
        self.acoustics
            .is_some_and(|acoustics| acoustics.heard_at.is_some())
    }

    /// Applies what the world's geometry does to it; `None` is nothing.
    /// `emitter` is where the emitter is, heard there when no path moves it.
    fn set_acoustics(&mut self, acoustics: Option<VoiceAcoustics>, emitter: Option<[f32; 3]>) {
        let tween = if self.evaluated {
            ACOUSTIC_TWEEN
        } else {
            IMMEDIATE
        };
        self.evaluated = acoustics.is_some();
        self.acoustics = acoustics;
        let transmission = acoustics.map_or(1.0, |acoustics| acoustics.transmission);
        self.track
            .set_volume(amplitude_to_decibels(transmission), tween);
        if let Some(position) = acoustics
            .and_then(|acoustics| acoustics.heard_at)
            .or(emitter)
        {
            self.track
                .set_position(mint::Vector3::from(position), tween);
        }
        if let Some(filter) = self.filter.as_mut() {
            match acoustics.and_then(|acoustics| acoustics.low_pass_hz) {
                Some(cutoff) if cutoff < OPEN_CUTOFF_HZ => {
                    filter.set_cutoff(f64::from(cutoff), tween);
                    filter.set_mix(Mix::WET, tween);
                }
                _ => {
                    filter.set_cutoff(f64::from(OPEN_CUTOFF_HZ), tween);
                    filter.set_mix(Mix::DRY, tween);
                }
            }
        }
    }
}

/// What a spatial track is built with.
struct TrackPlan {
    bus: AudioBus,
    position: [f32; 3],
    max_distance: f32,
    rolloff: AudioRolloff,
    spatial_blend: f32,
    dry: bool,
    acoustics: Option<VoiceAcoustics>,
}

/// One realized playback. A spatial emitter plays into its own spatial
/// sub-track, which persists until its sound finishes.
struct Playback {
    sound: Sound,
    spatial: Option<Placed>,
    duration: Option<f64>,
    /// The descriptor's own rate, before the world rate scales it.
    pitch: f64,
    /// What it plays, so resuming can start it again at its held moment.
    descriptor: AudioSourceDescriptor,
    /// Where world time moved the sound while it was held; the cursor until
    /// it resumes.
    held_at: Option<f64>,
    /// World time carried the sound past its end while held.
    ended: bool,
}

impl Playback {
    fn finished(&self) -> bool {
        self.ended || each_sound!(&self.sound, handle => handle.state()) == PlaybackState::Stopped
    }

    fn position(&self) -> f64 {
        self.held_at
            .unwrap_or_else(|| each_sound!(&self.sound, handle => handle.position()))
    }

    fn cursor(&self, looping: bool) -> f64 {
        normalize_cursor(self.position(), self.duration, looping)
    }

    fn pause(&mut self) {
        each_sound!(&mut self.sound, handle => handle.pause(IMMEDIATE));
    }

    fn resume(&mut self) {
        each_sound!(&mut self.sound, handle => handle.resume(IMMEDIATE));
    }

    fn stop(&mut self) {
        each_sound!(&mut self.sound, handle => handle.stop(IMMEDIATE));
    }

    fn take_error(&mut self) -> Option<String> {
        match &mut self.sound {
            Sound::Static(_) => None,
            Sound::Streaming(handle) => handle.pop_error().map(|error| error.to_string()),
        }
    }

    /// Where `world_seconds` more world time at its own rate puts the
    /// suspended sound, or `None` when a non-looping sound ends on the way (it
    /// then stops and completes).
    fn target(&mut self, world_seconds: f64, looping: bool) -> Option<f64> {
        if self.ended {
            return None;
        }
        let target = self.position() + world_seconds * self.pitch;
        if let Some(duration) = self.duration.filter(|duration| *duration > 0.0) {
            if !looping && target >= duration {
                self.stop();
                self.ended = true;
                return None;
            }
        }
        Some(normalize_cursor(target, self.duration, looping))
    }

    /// Moves the suspended sound's cursor on. Nothing reaches kira until it
    /// resumes, so a held step costs no decoder work.
    fn advance_held(&mut self, world_seconds: f64, looping: bool) {
        if let Some(target) = self.target(world_seconds, looping) {
            self.held_at = Some(target);
        }
    }

    /// Plays at the descriptor's rate scaled by its bus clock's.
    fn follow_rate(&mut self, clock_rate: f64) {
        let rate = PlaybackRate(self.pitch * clock_rate);
        each_sound!(&mut self.sound, handle => handle.set_playback_rate(rate, IMMEDIATE));
    }

    /// Applies the descriptor fields a playing sound can change in place.
    fn apply(&mut self, descriptor: &AudioSourceDescriptor, clock_rate: f64) {
        // A held advance may start the sound again from this descriptor.
        self.descriptor = descriptor.clone();
        self.pitch = f64::from(descriptor.pitch);
        let volume = amplitude_to_decibels(descriptor.volume);
        let rate = PlaybackRate(self.pitch * clock_rate);
        let pan = Panning(descriptor.pan);
        let region = loop_region(descriptor.looping);
        each_sound!(&mut self.sound, handle => {
            handle.set_volume(volume, IMMEDIATE);
            handle.set_playback_rate(rate, IMMEDIATE);
            handle.set_panning(pan, IMMEDIATE);
            handle.set_loop_region(region);
        });
        if let Some(placed) = self.spatial.as_mut() {
            placed
                .track
                .set_spatialization_strength(descriptor.spatial_blend, IMMEDIATE);
        }
    }

    fn acoustics(&self) -> Option<VoiceAcoustics> {
        self.spatial.as_ref()?.acoustics
    }
}

struct Voice {
    descriptor: AudioSourceDescriptor,
    sequence: u32,
    state: RealizedVoiceState,
    /// Cursor while no playback exists (paused from a baseline, or complete).
    cursor: f64,
    playback: Option<Playback>,
}

struct OneShot {
    sequence: u32,
    signal_handle: AudioSignalHandle,
    playback: Playback,
}

#[derive(Clone, Copy)]
struct BusState {
    volume: f32,
    muted: bool,
    clock: AudioClock,
}

impl BusState {
    const fn new(bus: AudioBus) -> Self {
        Self {
            volume: 1.0,
            muted: false,
            clock: bus.default_clock(),
        }
    }

    fn gain(self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.volume
        }
    }
}

type OpError = (AudioProjectionDiagnosticCode, String);

/// Plays the committed audio projection on one output device.
pub struct AudioRealizer<B: Backend = DefaultBackend> {
    manager: AudioManager<B>,
    listener: ListenerHandle,
    buses: [TrackHandle; BUSES.len()],
    /// Each bus's reverb, fed by its acoustic sounds and following its gain.
    reverbs: [(SendTrackHandle, ReverbHandle); BUSES.len()],
    /// The listener's space, while one is set.
    space: Option<SpaceReverb>,
    bus_states: [BusState; BUSES.len()],
    /// What each bus's sounds and their reverb go through, over whatever each
    /// sound goes through itself.
    low_passes: [LowPass; BUSES.len()],
    /// The player's own levels, over the buses' volumes.
    levels: SoundLevels,
    clips: HashMap<String, ClipData>,
    voices: BTreeMap<AudioHandle, Voice>,
    one_shots: Vec<OneShot>,
    /// One-shots of a replaced owner: still playing out after a reset, no
    /// longer reported, but stoppable at shutdown.
    released_one_shots: Vec<Playback>,
    /// The places where things that touch sound.
    impacts: impacts::Impacts,
    bangs: bangs::Bangs,
    facts: Vec<RealizedAudioFact>,
    /// The playing video's own sound, outside the Engine buses.
    soundtrack: Option<StreamingSoundHandle<FromFileError>>,
    /// The soundtrack's clip, so resuming can start it again at its held
    /// moment.
    soundtrack_clip: Option<Arc<render_video::VideoClip>>,
    /// The soundtrack's position after a held advance, until it resumes.
    soundtrack_held_at: Option<f64>,
    /// How fast world time runs against realtime; every sound on a `World`
    /// bus plays at this multiple of its own rate (see
    /// [`AudioRealizer::set_world_rate`]).
    world_rate: f64,
    /// The device holds every sound (see [`AudioRealizer::set_suspended`]).
    suspended: bool,
    /// The world holds, and every sound on a `World` bus with it (see
    /// [`AudioRealizer::set_world_held`]).
    world_held: bool,
}

/// What holds, and how fast each bus plays, at one moment; comparing two
/// tells which sounds a change holds, releases or retimes.
#[derive(Clone, Copy, PartialEq)]
struct Timing {
    held: [bool; BUSES.len()],
    rates: [f64; BUSES.len()],
    soundtrack_held: bool,
    soundtrack_rate: f64,
}

#[cfg(feature = "device")]
impl AudioRealizer<DefaultBackend> {
    /// Opens the system default output device. kira follows later
    /// default-device changes itself; dropping the realizer closes the stream.
    pub fn open_default_device() -> Result<Self, String> {
        Self::with_backend_settings(Default::default())
    }
}

impl AudioRealizer<StreamBackend> {
    /// Mixes in real time into `sink` at `sample_rate`, with no device.
    pub fn open_stream(sample_rate: u32, sink: AudioBlockSink) -> Result<Self, String> {
        Self::with_backend_settings(StreamBackendSettings { sample_rate, sink })
    }
}

impl<B: Backend> AudioRealizer<B> {
    pub fn with_backend_settings(backend_settings: B::Settings) -> Result<Self, String> {
        let settings = AudioManagerSettings {
            capacities: Capacities {
                sub_track_capacity: SUB_TRACK_CAPACITY,
                ..Capacities::default()
            },
            main_track_builder: Default::default(),
            internal_buffer_size: AudioManagerSettings::<DefaultBackend>::default()
                .internal_buffer_size,
            backend_settings,
        };
        let mut manager = AudioManager::<B>::new(settings)
            .map_err(|_| "audio output device could not be opened".to_owned())?;
        let listener = manager
            .add_listener(
                mint::Vector3::from([0.0, 0.0, 0.0]),
                mint::Quaternion::from([0.0, 0.0, 0.0, 1.0]),
            )
            .map_err(|error| error.to_string())?;
        let low_passes = BUSES.map(|_| LowPass::open());
        let [sfx, ambient, ui, music] = &low_passes;
        let mut bus = |low_pass: &LowPass| {
            manager
                .add_sub_track(
                    TrackBuilder::new()
                        .sound_capacity(BUS_SOUND_CAPACITY)
                        .sub_track_capacity(SUB_TRACK_CAPACITY)
                        .with_effect(low_pass.clone()),
                )
                .map_err(|error| error.to_string())
        };
        let buses = [bus(sfx)?, bus(ambient)?, bus(ui)?, bus(music)?];
        let mut reverb = |low_pass: &LowPass| {
            let bass = FilterBuilder::new()
                .mode(FilterMode::HighPass)
                .cutoff(REVERB_LOWEST_HZ);
            let mut builder = SendTrackBuilder::new().with_effect(bass);
            let handle =
                builder.add_effect(ReverbBuilder::new().damping(REVERB_DAMPING).mix(Mix::WET));
            builder.add_effect(low_pass.clone());
            manager
                .add_send_track(builder)
                .map(|track| (track, handle))
                .map_err(|error| error.to_string())
        };
        let reverbs = [reverb(sfx)?, reverb(ambient)?, reverb(ui)?, reverb(music)?];
        Ok(Self {
            manager,
            listener,
            buses,
            reverbs,
            space: None,
            bus_states: BUSES.map(BusState::new),
            low_passes,
            levels: SoundLevels::default(),
            clips: HashMap::new(),
            voices: BTreeMap::new(),
            one_shots: Vec::new(),
            released_one_shots: Vec::new(),
            impacts: impacts::Impacts::default(),
            bangs: bangs::Bangs::default(),
            facts: Vec::new(),
            soundtrack: None,
            soundtrack_clip: None,
            soundtrack_held_at: None,
            world_rate: 1.0,
            suspended: false,
            world_held: false,
        })
    }

    pub fn backend_mut(&mut self) -> &mut B {
        self.manager.backend_mut()
    }

    /// Applies committed audio ops in order; other domains are ignored. A
    /// failing op is reported as a diagnostic fact and the rest still apply.
    pub fn apply<'a>(
        &mut self,
        ops: impl IntoIterator<Item = &'a PresentationOp>,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        for op in ops {
            let PresentationOp::Audio { meta, op } = op else {
                continue;
            };
            if let Err((code, message)) = self.apply_op(meta.sequence, op, clips, entities) {
                let (handle, signal_handle) = match op {
                    AudioProjectionOp::Emit { signal_handle, .. } => (None, Some(*signal_handle)),
                    AudioProjectionOp::Retire { .. } => (None, None),
                    AudioProjectionOp::Create { handle, .. }
                    | AudioProjectionOp::Restore { handle, .. }
                    | AudioProjectionOp::Update { handle, .. }
                    | AudioProjectionOp::Destroy { handle }
                    | AudioProjectionOp::VoiceControl { handle, .. } => (Some(*handle), None),
                    AudioProjectionOp::BusControl { .. }
                    | AudioProjectionOp::SetImpacts { .. }
                    | AudioProjectionOp::Impacts { .. }
                    | AudioProjectionOp::Bangs { .. } => (None, None),
                };
                self.facts.push(RealizedAudioFact::Diagnostic {
                    diagnostic: AudioProjectionDiagnostic {
                        code,
                        sequence: meta.sequence,
                        handle,
                        message,
                    },
                    signal_handle,
                });
            }
        }
    }

    /// Stops retained voices and restores default buses before a baseline.
    /// One-shots already playing finish on their own, as they do in the
    /// browser, but their completions belong to the replaced owner and are
    /// not reported.
    pub fn reset(&mut self) {
        for voice in self.voices.values_mut() {
            if let Some(playback) = voice.playback.as_mut() {
                playback.stop();
            }
        }
        self.voices.clear();
        self.released_one_shots
            .extend(self.one_shots.drain(..).map(|one_shot| one_shot.playback));
        self.released_one_shots
            .retain(|playback| !playback.finished());
        self.impacts.forget();
        self.bangs.stop();
        self.facts.clear();
        let before = self.timing();
        for bus in BUSES {
            self.bus_states[bus_index(bus)] = BusState::new(bus);
            self.low_passes[bus_index(bus)].set(OPEN_CUTOFF_HZ, 0.0);
            self.apply_bus_gain(bus);
        }
        // Only released one-shots remain to follow a clock the reset changed;
        // a streaming one that cannot start again is sought instead.
        self.follow_timing(before, &|_: &str| None, &NoEntityPositions);
    }

    /// Stops every sound, one-shots included, for a runtime that has shut
    /// down. Unlike [`Self::reset`], nothing keeps playing.
    pub fn stop_all(&mut self) {
        self.reset();
        self.stop_soundtrack();
        for playback in &mut self.released_one_shots {
            playback.stop();
        }
        self.released_one_shots.clear();
    }

    /// Stops one active one-shot and forgets its realization identity without
    /// reporting a natural completion. The Engine service releases the
    /// product's pending clip owner when it admits the matching operation;
    /// unknown and already-completed signals are intentionally idempotent.
    pub fn retire_one_shot(&mut self, signal_handle: AudioSignalHandle) {
        self.one_shots.retain_mut(|one_shot| {
            if one_shot.signal_handle == signal_handle {
                one_shot.playback.stop();
                false
            } else {
                true
            }
        });
    }

    /// Follows the runtime lifecycle and playtest inspection: while neither
    /// admits host time, no Engine cursor advances, so the device holds every
    /// sound where it is, whatever its bus's clock. Sounds hold rather than
    /// their tracks: a paused track processes nothing, so a sound stopped on
    /// one would keep its streaming decoder thread until the track resumed.
    pub fn set_suspended(
        &mut self,
        suspended: bool,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        let before = self.timing();
        self.suspended = suspended;
        self.follow_timing(before, clips, entities);
    }

    /// Follows held gameplay time: the sounds on `World` buses and the video
    /// soundtrack hold while the world does and resume where they held;
    /// `Host` buses play on.
    pub fn set_world_held(
        &mut self,
        held: bool,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        let before = self.timing();
        self.world_held = held;
        self.follow_timing(before, clips, entities);
    }

    /// Plays every sound on a `World` bus, and the video soundtrack, at
    /// `rate` times its own rate, so device cursors keep pace with the
    /// Engine's when gameplay time runs slower than realtime. This resamples
    /// (pitch falls with the rate); it is not a time stretch. A held world
    /// (rate 0) is [`Self::set_world_held`] instead.
    pub fn set_world_rate(&mut self, rate: f64) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        let before = self.timing();
        self.world_rate = rate;
        self.follow_timing(before, &|_: &str| None, &NoEntityPositions);
    }

    /// Plays everything at the player's levels, over the buses' own volumes.
    pub fn set_levels(&mut self, levels: SoundLevels) {
        self.levels = levels;
        for bus in BUSES {
            self.apply_bus_gain(bus);
        }
        self.manager
            .main_track()
            .set_volume(amplitude_to_decibels(levels.overall), IMMEDIATE);
    }

    /// The clock a bus follows.
    pub fn bus_clock(&self, bus: AudioBus) -> AudioClock {
        self.bus_states[bus_index(bus)].clock
    }

    /// Moves every held sound on a `World` bus, and the video soundtrack, on
    /// by `world_seconds` of world time that passed while it held (a
    /// playtest inspection advance runs world steps with the device
    /// suspended), so the device stands where the Engine's cursors do. A
    /// one-shot moved past its end completes as it would have. `Host` buses
    /// admit no host time from such an advance and stay where they are.
    pub fn advance_held(&mut self, world_seconds: f64) {
        if !world_seconds.is_finite() || world_seconds <= 0.0 {
            return;
        }
        let timing = self.timing();
        let moves =
            |bus: AudioBus| timing.held[bus_index(bus)] && self.bus_clock(bus) == AudioClock::World;
        let moved = BUSES.map(moves);
        let moves = |playback: &Playback| moved[bus_index(playback.descriptor.bus)];
        for voice in self.voices.values_mut() {
            if voice.state != RealizedVoiceState::Playing {
                continue;
            }
            if let Some(playback) = voice.playback.as_mut().filter(|playback| moves(playback)) {
                playback.advance_held(world_seconds, voice.descriptor.looping);
            }
        }
        // One-shots never loop.
        let one_shots = self
            .one_shots
            .iter_mut()
            .map(|one_shot| &mut one_shot.playback);
        for playback in one_shots.chain(&mut self.released_one_shots) {
            if moves(playback) {
                playback.advance_held(world_seconds, false);
            }
        }
        // What touched before that time has sounded by now.
        if BUSES
            .iter()
            .zip(moved)
            .any(|(bus, moved)| moved && self.impacts.on(*bus))
        {
            self.impacts.stop();
        }
        // What was on its way has come that much nearer.
        for (bus, _) in BUSES.iter().zip(moved).filter(|(_, moved)| *moved) {
            self.bangs.skip(*bus, world_seconds as f32);
        }
        if !timing.soundtrack_held {
            return;
        }
        if let Some(soundtrack) = &self.soundtrack {
            let held = self
                .soundtrack_held_at
                .unwrap_or_else(|| soundtrack.position());
            self.soundtrack_held_at = Some(held + world_seconds);
        }
    }

    fn timing(&self) -> Timing {
        let world = |bus: AudioBus| self.bus_clock(bus) == AudioClock::World;
        let world_stops = self.suspended || self.world_held;
        Timing {
            held: BUSES.map(|bus| self.suspended || (self.world_held && world(bus))),
            rates: BUSES.map(|bus| if world(bus) { self.world_rate } else { 1.0 }),
            soundtrack_held: world_stops,
            soundtrack_rate: self.world_rate,
        }
    }

    fn holds(&self, bus: AudioBus) -> bool {
        self.timing().held[bus_index(bus)]
    }

    fn clock_rate(&self, bus: AudioBus) -> f64 {
        self.timing().rates[bus_index(bus)]
    }

    /// Holds, releases and retimes the sounds whose bus `before` timed
    /// differently, so a change applies from now on to sounds already
    /// playing.
    fn follow_timing(
        &mut self,
        before: Timing,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        let after = self.timing();
        if after == before {
            return;
        }
        for bus in BUSES {
            let index = bus_index(bus);
            if after.rates[index] != before.rates[index] {
                self.retime_bus(bus, after.rates[index]);
            }
            match (before.held[index], after.held[index]) {
                (false, true) => self.hold_bus(bus),
                (true, false) => self.release_bus(bus, clips, entities),
                _ => {}
            }
        }
        if after.soundtrack_rate != before.soundtrack_rate {
            if let Some(soundtrack) = &mut self.soundtrack {
                soundtrack.set_playback_rate(PlaybackRate(after.soundtrack_rate), IMMEDIATE);
            }
        }
        match (before.soundtrack_held, after.soundtrack_held) {
            (false, true) => {
                if let Some(soundtrack) = &mut self.soundtrack {
                    soundtrack.pause(IMMEDIATE);
                }
            }
            (true, false) => {
                let restarted = match (self.soundtrack_held_at.take(), self.soundtrack_clip.clone())
                {
                    (Some(position), Some(clip)) => self.start_soundtrack(clip, position).is_ok(),
                    _ => false,
                };
                if !restarted {
                    if let Some(soundtrack) = &mut self.soundtrack {
                        soundtrack.resume(IMMEDIATE);
                    }
                }
            }
            _ => {}
        }
    }

    /// Every playing sound on `bus`: its voices that play, its one-shots and
    /// the released one-shots still playing out.
    fn bus_playbacks(&mut self, bus: AudioBus) -> impl Iterator<Item = &mut Playback> {
        let voices = self
            .voices
            .values_mut()
            .filter(|voice| voice.state == RealizedVoiceState::Playing)
            .filter_map(|voice| voice.playback.as_mut());
        let one_shots = self
            .one_shots
            .iter_mut()
            .map(|one_shot| &mut one_shot.playback);
        voices
            .chain(one_shots)
            .chain(&mut self.released_one_shots)
            .filter(move |playback| playback.descriptor.bus == bus)
    }

    fn retime_bus(&mut self, bus: AudioBus, clock_rate: f64) {
        let voices = self
            .voices
            .values_mut()
            .filter_map(|voice| voice.playback.as_mut());
        let one_shots = self
            .one_shots
            .iter_mut()
            .map(|one_shot| &mut one_shot.playback);
        for playback in voices
            .chain(one_shots)
            .chain(&mut self.released_one_shots)
            .filter(|playback| playback.descriptor.bus == bus)
        {
            playback.follow_rate(clock_rate);
        }
        if self.impacts.on(bus) {
            self.impacts.retime(clock_rate);
        }
        self.bangs.retime(bus, clock_rate);
    }

    fn hold_bus(&mut self, bus: AudioBus) {
        for playback in self.bus_playbacks(bus) {
            playback.pause();
        }
        if self.impacts.on(bus) {
            self.impacts.pause(true);
        }
        self.bangs.pause(bus, true);
    }

    fn release_bus(
        &mut self,
        bus: AudioBus,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        let handles = self
            .voices
            .iter()
            .filter(|(_, voice)| voice.descriptor.bus == bus)
            .map(|(handle, _)| *handle)
            .collect::<Vec<_>>();
        for handle in handles {
            let Some(voice) = self.voices.get_mut(&handle) else {
                continue;
            };
            let playing = voice.state == RealizedVoiceState::Playing;
            let Some(mut playback) = voice.playback.take() else {
                continue;
            };
            // The voice's descriptor, with every admitted update, is what a
            // restarted streaming sound plays.
            playback.descriptor = voice.descriptor.clone();
            let mut playback = self.stand_at_held_moment(playback, clips, entities);
            if playing {
                playback.resume();
            } else {
                playback.pause();
            }
            if let Some(voice) = self.voices.get_mut(&handle) {
                voice.playback = Some(playback);
            }
        }
        for mut one_shot in std::mem::take(&mut self.one_shots) {
            if one_shot.playback.descriptor.bus == bus {
                one_shot.playback = self.stand_at_held_moment(one_shot.playback, clips, entities);
                one_shot.playback.resume();
            }
            self.one_shots.push(one_shot);
        }
        for mut playback in std::mem::take(&mut self.released_one_shots) {
            if playback.descriptor.bus == bus {
                playback = self.stand_at_held_moment(playback, clips, entities);
                playback.resume();
            }
            self.released_one_shots.push(playback);
        }
        if self.impacts.on(bus) {
            self.impacts.pause(false);
        }
        self.bangs.pause(bus, false);
    }

    /// Play a WebM video clip's own sound from its start, replacing any
    /// other. A clip without an Opus track plays silently. The browser's
    /// video element played it outside the Engine buses; so does this.
    pub fn play_soundtrack(&mut self, clip: &[u8]) -> Result<(), String> {
        self.stop_soundtrack();
        let clip = render_video::VideoClip::open(clip).map_err(|error| error.to_string())?;
        if clip.audio.is_none() {
            return Ok(());
        }
        self.start_soundtrack(clip, 0.0)
    }

    /// Plays `clip`'s sound from `position` seconds, replacing the playing
    /// one; the decoder seeks before its first block.
    fn start_soundtrack(
        &mut self,
        clip: Arc<render_video::VideoClip>,
        position: f64,
    ) -> Result<(), String> {
        let decoder = soundtrack::SoundtrackDecoder::new(Arc::clone(&clip))
            .map_err(|error| error.to_string())?;
        let mut handle = self
            .manager
            .play(
                StreamingSoundData::from_decoder(decoder)
                    .start_position(position)
                    .playback_rate(PlaybackRate(self.world_rate)),
            )
            .map_err(|error| error.to_string())?;
        if self.timing().soundtrack_held {
            handle.pause(IMMEDIATE);
        }
        if let Some(mut previous) = self.soundtrack.replace(handle) {
            previous.stop(IMMEDIATE);
        }
        self.soundtrack_clip = Some(clip);
        self.soundtrack_held_at = None;
        Ok(())
    }

    pub fn stop_soundtrack(&mut self) {
        self.soundtrack_held_at = None;
        self.soundtrack_clip = None;
        if let Some(mut soundtrack) = self.soundtrack.take() {
            soundtrack.stop(IMMEDIATE);
        }
    }

    /// Seconds into the playing soundtrack, if one is playing.
    pub fn soundtrack_position(&self) -> Option<f64> {
        self.soundtrack
            .as_ref()
            .filter(|soundtrack| soundtrack.state() != PlaybackState::Stopped)
            .map(|soundtrack| {
                self.soundtrack_held_at
                    .unwrap_or_else(|| soundtrack.position())
            })
    }

    /// Drops decoded data for clips the Engine no longer owns, unless a
    /// realized voice still plays them.
    pub fn retain_clips(&mut self, admitted: impl Fn(&str) -> bool) {
        let voices = &self.voices;
        self.clips.retain(|hash, _| {
            admitted(hash)
                || voices
                    .values()
                    .any(|voice| voice.descriptor.clip.identity == *hash)
        });
    }

    /// Places the listener at a camera pose. `forward` and `up` need not be
    /// unit length; a degenerate basis keeps the previous orientation.
    /// Without a call the listener stays at the origin facing -Z.
    pub fn set_listener_pose(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
        self.listener
            .set_position(mint::Vector3::from(position), IMMEDIATE);
        if let Some(orientation) = listener_orientation(forward, up) {
            self.listener
                .set_orientation(mint::Quaternion::from(orientation), IMMEDIATE);
        }
    }

    /// Makes a piece more of the impact sounds that are not made, in a few
    /// milliseconds. False once all are. Only a build without threads needs
    /// to call it.
    pub fn make_impact_sounds(&mut self) -> bool {
        self.impacts.make_next()
    }

    /// Notices sounds that ended on the device and follows entity-attached
    /// emitters. Call between Engine calls; then [`Self::take_facts`].
    pub fn refresh(&mut self, entities: &impl AudioEntityPositions) {
        self.impacts.refresh();
        self.bangs.refresh();
        let facts = &mut self.facts;
        self.released_one_shots
            .retain(|playback| !playback.finished());
        self.one_shots.retain_mut(|one_shot| {
            if let Some(message) = one_shot.playback.take_error() {
                facts.push(decode_failure(
                    one_shot.sequence,
                    None,
                    Some(one_shot.signal_handle),
                    message,
                ));
                return false;
            }
            if !one_shot.playback.finished() {
                return true;
            }
            // A looping one-shot never ends naturally; it can only be stopped.
            facts.push(RealizedAudioFact::OneShotCompleted {
                sequence: one_shot.sequence,
                signal_handle: one_shot.signal_handle,
            });
            false
        });
        for (handle, voice) in &mut self.voices {
            let Some(playback) = voice.playback.as_mut() else {
                continue;
            };
            if let Some(message) = playback.take_error() {
                facts.push(decode_failure(voice.sequence, Some(*handle), None, message));
            }
            if playback.finished() {
                voice.cursor = playback.duration.unwrap_or(voice.cursor);
                voice.state = RealizedVoiceState::Completed;
                voice.playback = None;
                if !voice.descriptor.looping {
                    facts.push(RealizedAudioFact::VoiceCompleted {
                        sequence: voice.sequence,
                        handle: *handle,
                    });
                }
                continue;
            }
            let placed = playback.spatial.as_mut();
            if let (AudioEmitter::EntityAttached { entity, offset }, Some(placed)) = (
                &voice.descriptor.emitter,
                placed.filter(|placed| !placed.heard_elsewhere()),
            ) {
                if let Some(base) = entities.entity_position(*entity) {
                    placed
                        .track
                        .set_position(mint::Vector3::from(add(base, *offset)), IMMEDIATE);
                }
            }
        }
    }

    pub fn take_facts(&mut self) -> Vec<RealizedAudioFact> {
        std::mem::take(&mut self.facts)
    }

    /// The playing spatial sounds the world's geometry acts on (not `Dry`),
    /// with where their emitters are now.
    pub fn acoustic_sources(&self, entities: &impl AudioEntityPositions) -> Vec<AcousticSource> {
        let voices = self.voices.iter().filter_map(|(handle, voice)| {
            (voice.state == RealizedVoiceState::Playing)
                .then_some(())
                .and(voice.playback.as_ref())
                .map(|playback| (AcousticKey::Voice(*handle), playback))
        });
        let one_shots = self.one_shots.iter().map(|one_shot| {
            (
                AcousticKey::OneShot(one_shot.signal_handle),
                &one_shot.playback,
            )
        });
        let impacts = self.impacts.sounds().into_iter().flat_map(|sounds| {
            self.impacts
                .places
                .iter()
                .map(|(id, place)| AcousticSource {
                    key: AcousticKey::Impacts(*id),
                    position: place.at,
                    max_distance: sounds.max_distance,
                    rolloff: IMPACT_ROLLOFF,
                    fresh: !place.placed.evaluated,
                })
        });
        voices
            .chain(one_shots)
            .filter(|(_, playback)| {
                playback.descriptor.acoustics == AudioAcoustics::World && !playback.finished()
            })
            .filter_map(|(key, playback)| {
                let placed = playback.spatial.as_ref()?;
                Some(AcousticSource {
                    key,
                    position: emitter_position(&playback.descriptor.emitter, entities)?,
                    max_distance: playback.descriptor.max_distance,
                    rolloff: playback.descriptor.rolloff,
                    fresh: !placed.evaluated,
                })
            })
            .chain(impacts)
            .chain(self.bangs.acoustic_sources())
            .collect()
    }

    /// Sets what the world's geometry does to one playing sound; `None`
    /// clears it. A sound's first acoustics apply at once, later ones glide.
    pub fn set_acoustics(
        &mut self,
        key: AcousticKey,
        acoustics: Option<VoiceAcoustics>,
        entities: &impl AudioEntityPositions,
    ) {
        if let AcousticKey::Impacts(id) = key {
            if let Some(place) = self.impacts.places.get_mut(&id) {
                place.placed.set_acoustics(acoustics, Some(place.at));
            }
        } else if let AcousticKey::Bang(id) = key {
            if let Some(bang) = self.bangs.sounding.get_mut(&id) {
                bang.placed.set_acoustics(acoustics, Some(bang.at));
            }
        } else if let Some(playback) = self.playback_mut(key) {
            let emitter = emitter_position(&playback.descriptor.emitter, entities);
            if let Some(placed) = playback.spatial.as_mut() {
                placed.set_acoustics(acoustics, emitter);
            }
        }
    }

    /// What the world's geometry does to one playing sound, as last set.
    pub fn acoustics(&self, key: AcousticKey) -> Option<VoiceAcoustics> {
        match key {
            AcousticKey::Voice(handle) => self.voices.get(&handle)?.playback.as_ref()?.acoustics(),
            AcousticKey::OneShot(signal) => self
                .one_shots
                .iter()
                .find(|one_shot| one_shot.signal_handle == signal)?
                .playback
                .acoustics(),
            AcousticKey::Impacts(id) => self.impacts.places.get(&id)?.placed.acoustics,
            AcousticKey::Bang(id) => self.bangs.sounding.get(&id)?.placed.acoustics,
        }
    }

    /// Clears every sound's acoustics and the space's reverb, as when no
    /// acoustic space is named.
    pub fn clear_acoustics(&mut self, entities: &impl AudioEntityPositions) {
        let playbacks = self
            .voices
            .values_mut()
            .filter_map(|voice| voice.playback.as_mut())
            .chain(
                self.one_shots
                    .iter_mut()
                    .map(|one_shot| &mut one_shot.playback),
            );
        for playback in playbacks {
            let emitter = emitter_position(&playback.descriptor.emitter, entities);
            if let Some(placed) = playback.spatial.as_mut().filter(|placed| placed.evaluated) {
                placed.set_acoustics(None, emitter);
            }
        }
        for place in self.impacts.places.values_mut() {
            if place.placed.evaluated {
                place.placed.set_acoustics(None, Some(place.at));
            }
        }
        for bang in self.bangs.sounding.values_mut() {
            if bang.placed.evaluated {
                bang.placed.set_acoustics(None, Some(bang.at));
            }
        }
        self.set_space_reverb(None);
    }

    /// Sets the listener's space: every acoustic sound feeds its bus's reverb
    /// by `send`. `None` sends nothing.
    pub fn set_space_reverb(&mut self, space: Option<SpaceReverb>) {
        if self.space == space {
            return;
        }
        self.space = space;
        if let Some(space) = space {
            for (_, reverb) in &mut self.reverbs {
                reverb.set_feedback(space.feedback, ACOUSTIC_TWEEN);
            }
        }
        let send = self.space_send();
        let reverbs = self.reverbs.each_ref().map(|(track, _)| track.id());
        let playbacks = self
            .voices
            .values_mut()
            .filter_map(|voice| voice.playback.as_mut())
            .chain(
                self.one_shots
                    .iter_mut()
                    .map(|one_shot| &mut one_shot.playback),
            );
        for playback in playbacks {
            if playback.descriptor.acoustics != AudioAcoustics::World {
                continue;
            }
            let reverb = reverbs[bus_index(playback.descriptor.bus)];
            if let Some(placed) = playback.spatial.as_mut() {
                // Only acoustic spatial tracks are built with this route.
                let _ = placed.track.set_send(reverb, send, ACOUSTIC_TWEEN);
            }
        }
        if let Some(bus) = self.impacts.sounds().map(|sounds| sounds.bus) {
            for place in self.impacts.places.values_mut() {
                let track = &mut place.placed.track;
                let _ = track.set_send(reverbs[bus_index(bus)], send, ACOUSTIC_TWEEN);
            }
        }
        for bang in self.bangs.sounding.values_mut() {
            let track = &mut bang.placed.track;
            let _ = track.set_send(reverbs[bus_index(bang.bus)], send, ACOUSTIC_TWEEN);
        }
    }

    /// The listener's space, while one is set.
    pub fn space_reverb(&self) -> Option<SpaceReverb> {
        self.space
    }

    fn space_send(&self) -> Decibels {
        match self.space.map_or(0.0, |space| space.send) {
            send if send > 0.0 => Decibels(amplitude_to_decibels(send).0 + REVERB_SEND_DECIBELS),
            _ => Decibels::SILENCE,
        }
    }

    fn playback_mut(&mut self, key: AcousticKey) -> Option<&mut Playback> {
        match key {
            AcousticKey::Voice(handle) => self.voices.get_mut(&handle)?.playback.as_mut(),
            AcousticKey::OneShot(signal) => self
                .one_shots
                .iter_mut()
                .find(|one_shot| one_shot.signal_handle == signal)
                .map(|one_shot| &mut one_shot.playback),
            AcousticKey::Impacts(_) | AcousticKey::Bang(_) => None,
        }
    }

    pub fn voice_state(&self, handle: AudioHandle) -> Option<RealizedVoiceState> {
        self.voices.get(&handle).map(|voice| voice.state)
    }

    /// The device's playback position, for inspection and tests only. The
    /// Engine cursor is the projector's.
    pub fn voice_cursor(&self, handle: AudioHandle) -> Option<f64> {
        self.voices.get(&handle).map(|voice| match &voice.playback {
            Some(playback) => playback.cursor(voice.descriptor.looping),
            None => voice.cursor,
        })
    }

    pub fn readout(&self) -> AudioRealizationReadout {
        AudioRealizationReadout {
            voices: self.voices.len(),
            playing_voices: self
                .voices
                .values()
                .filter(|voice| voice.state == RealizedVoiceState::Playing)
                .count(),
            one_shots: self.one_shots.len(),
            decoded_clips: self.clips.len(),
            impact_places: self.impacts.places.len(),
        }
    }

    fn apply_op(
        &mut self,
        sequence: u32,
        op: &AudioProjectionOp,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) -> Result<(), OpError> {
        match op {
            AudioProjectionOp::Emit {
                signal_handle,
                descriptor,
                ..
            } => {
                let playback = self.play(descriptor, 0.0, clips, entities, None)?;
                self.one_shots.push(OneShot {
                    sequence,
                    signal_handle: *signal_handle,
                    playback,
                });
            }
            AudioProjectionOp::Retire { signal_handle } => self.retire_one_shot(*signal_handle),
            AudioProjectionOp::Create { handle, descriptor } => self.insert_voice(
                *handle,
                sequence,
                descriptor,
                AudioVoiceDesiredState::Playing,
                0.0,
                clips,
                entities,
            )?,
            AudioProjectionOp::Restore {
                handle,
                descriptor,
                desired_state,
                cursor_seconds,
            } => self.insert_voice(
                *handle,
                sequence,
                descriptor,
                *desired_state,
                *cursor_seconds,
                clips,
                entities,
            )?,
            AudioProjectionOp::Update { handle, patch } => {
                self.update_voice(*handle, sequence, patch, clips, entities)?;
            }
            AudioProjectionOp::Destroy { handle } => {
                let mut voice = self.voices.remove(handle).ok_or_else(unknown_handle)?;
                if let Some(playback) = voice.playback.as_mut() {
                    playback.stop();
                }
            }
            AudioProjectionOp::VoiceControl { handle, control } => {
                self.control_voice(*handle, sequence, *control, clips, entities)?;
            }
            AudioProjectionOp::BusControl { bus, control } => {
                let before = self.timing();
                let state = &mut self.bus_states[bus_index(*bus)];
                match *control {
                    AudioBusControl::SetVolume { volume } => state.volume = volume,
                    AudioBusControl::SetMuted { muted } => state.muted = muted,
                    // Sounds already playing on the bus follow it from now on.
                    AudioBusControl::SetClock { clock } => state.clock = clock,
                    AudioBusControl::SetLowPass {
                        low_pass_hz,
                        seconds,
                    } => self.low_passes[bus_index(*bus)].set(low_pass_hz, seconds),
                }
                self.apply_bus_gain(*bus);
                self.follow_timing(before, clips, entities);
            }
            AudioProjectionOp::SetImpacts { sounds } => {
                let open = |clip: &AudioClipRef| own_hit(clip, clips);
                self.impacts.set(sounds.as_ref(), open)?;
            }
            AudioProjectionOp::Impacts { seconds, places } => {
                for place in places {
                    self.play_place(place, *seconds)?;
                }
            }
            AudioProjectionOp::Bangs { bus, volume, bangs } => {
                for bang in bangs {
                    self.set_off(bang, *bus, *volume)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_voice(
        &mut self,
        handle: AudioHandle,
        sequence: u32,
        descriptor: &AudioSourceDescriptor,
        desired: AudioVoiceDesiredState,
        cursor: f64,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) -> Result<(), OpError> {
        let duration = self.clip_duration(&descriptor.clip, clips)?;
        let cursor = normalize_cursor(cursor, duration, descriptor.looping);
        let finished = !descriptor.looping && duration.is_some_and(|end| cursor >= end);
        let (state, playback) = match desired {
            // A baseline cursor at the end of a finite clip is already
            // complete; starting it would fabricate a second completion.
            AudioVoiceDesiredState::Playing if finished => (RealizedVoiceState::Completed, None),
            AudioVoiceDesiredState::Playing => (
                RealizedVoiceState::Playing,
                Some(self.play(descriptor, cursor, clips, entities, None)?),
            ),
            AudioVoiceDesiredState::Paused => (RealizedVoiceState::Paused, None),
        };
        let voice = Voice {
            descriptor: descriptor.clone(),
            sequence,
            state,
            cursor,
            playback,
        };
        // A live handle's voice is replaced: the old one stops.
        if let Some(mut replaced) = self.voices.insert(handle, voice) {
            if let Some(playback) = replaced.playback.as_mut() {
                playback.stop();
            }
        }
        Ok(())
    }

    fn update_voice(
        &mut self,
        handle: AudioHandle,
        sequence: u32,
        patch: &AudioSourcePatch,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) -> Result<(), OpError> {
        let bus = self
            .voices
            .get(&handle)
            .ok_or_else(unknown_handle)?
            .descriptor
            .bus;
        let clock_rate = self.clock_rate(bus);
        let voice = self.voices.get_mut(&handle).ok_or_else(unknown_handle)?;
        let next = patched(voice.descriptor.clone(), patch);
        let previous = std::mem::replace(&mut voice.descriptor, next);
        voice.sequence = sequence;
        let Some(playback) = voice.playback.as_mut() else {
            return Ok(());
        };
        // A spatial track's range, rolloff and emitter kind are fixed when it
        // is built; changing them replays the voice from its cursor on a new one.
        let rebuild = is_spatial(&previous) != is_spatial(&voice.descriptor)
            || previous.max_distance != voice.descriptor.max_distance
            || previous.rolloff != voice.descriptor.rolloff
            || previous.acoustics != voice.descriptor.acoustics
            || (is_spatial(&previous) && patch.emitter.is_some());
        if !rebuild {
            playback.apply(&voice.descriptor, clock_rate);
            return Ok(());
        }
        let cursor = playback.cursor(previous.looping);
        // A moved emitter or a changed range needs acoustics set again.
        let acoustics = (previous.acoustics == voice.descriptor.acoustics
            && previous.max_distance == voice.descriptor.max_distance
            && patch.emitter.is_none())
        .then_some(playback.acoustics())
        .flatten();
        playback.stop();
        voice.playback = None;
        if voice.state != RealizedVoiceState::Playing {
            // A paused voice keeps its cursor; Resume builds the new track.
            voice.cursor = cursor;
            return Ok(());
        }
        let descriptor = voice.descriptor.clone();
        let playback = self.play(&descriptor, cursor, clips, entities, acoustics)?;
        if let Some(voice) = self.voices.get_mut(&handle) {
            voice.playback = Some(playback);
        }
        Ok(())
    }

    fn control_voice(
        &mut self,
        handle: AudioHandle,
        sequence: u32,
        control: AudioVoiceControl,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) -> Result<(), OpError> {
        let bus = self
            .voices
            .get(&handle)
            .ok_or_else(unknown_handle)?
            .descriptor
            .bus;
        let held = self.holds(bus);
        let voice = self.voices.get_mut(&handle).ok_or_else(unknown_handle)?;
        voice.sequence = sequence;
        let restart_at = match control {
            AudioVoiceControl::Pause => {
                if voice.state == RealizedVoiceState::Playing {
                    if let Some(playback) = voice.playback.as_mut() {
                        playback.pause();
                    }
                    voice.state = RealizedVoiceState::Paused;
                }
                return Ok(());
            }
            AudioVoiceControl::Resume => match (voice.state, voice.playback.as_mut()) {
                (RealizedVoiceState::Paused, Some(playback)) => {
                    // A held bus resumes it with everything else on it.
                    if !held {
                        playback.resume();
                    }
                    voice.state = RealizedVoiceState::Playing;
                    return Ok(());
                }
                (RealizedVoiceState::Paused, None) => voice.cursor,
                // Playing needs nothing; a completed voice has nothing left.
                _ => return Ok(()),
            },
            AudioVoiceControl::Retrigger => {
                if let Some(playback) = voice.playback.as_mut() {
                    playback.stop();
                }
                voice.playback = None;
                voice.cursor = 0.0;
                0.0
            }
        };
        let acoustics = voice.playback.as_ref().and_then(Playback::acoustics);
        let descriptor = voice.descriptor.clone();
        let playback = self.play(&descriptor, restart_at, clips, entities, acoustics)?;
        if let Some(voice) = self.voices.get_mut(&handle) {
            voice.playback = Some(playback);
            voice.state = RealizedVoiceState::Playing;
        }
        Ok(())
    }

    fn apply_bus_gain(&mut self, bus: AudioBus) {
        let gain = self.bus_states[bus_index(bus)].gain() * self.levels.bus(bus);
        let gain = amplitude_to_decibels(gain);
        self.buses[bus_index(bus)].set_volume(gain, IMMEDIATE);
        // The reverb a bus feeds is the bus's sound too.
        self.reverbs[bus_index(bus)].0.set_volume(gain, IMMEDIATE);
    }

    fn clip(
        &mut self,
        clip: &AudioClipRef,
        clips: &impl AudioClipSource,
    ) -> Result<ClipData, OpError> {
        if let Some(data) = self.clips.get(&clip.identity) {
            return Ok(data.clone());
        }
        let bytes = clips.clip_bytes(&clip.identity).ok_or((
            AudioProjectionDiagnosticCode::AssetMissing,
            "audio clip bytes are not admitted".to_owned(),
        ))?;
        // The container the clip declared picks the decoder: WAV decodes once,
        // Opus streams through its own decoder, and the rest stream through
        // symphonia, which reads its own headers.
        let data = if clip.container == Some(AudioContainer::Wave) {
            ClipData::Static(Box::new(
                StaticSoundData::from_cursor(Cursor::new(bytes))
                    .map_err(|error| decode_failed(&error))?,
            ))
        } else {
            let opus = clip.container == Some(AudioContainer::Opus);
            // Probe once so a codec failure reports on the op that used it.
            streaming_data(Arc::clone(&bytes), opus).map_err(|error| decode_failed(&error))?;
            ClipData::Encoded { bytes, opus }
        };
        self.clips.insert(clip.identity.clone(), data.clone());
        Ok(data)
    }

    fn clip_duration(
        &mut self,
        clip: &AudioClipRef,
        clips: &impl AudioClipSource,
    ) -> Result<Option<f64>, OpError> {
        Ok(match self.clip(clip, clips)? {
            ClipData::Static(data) => Some(data.duration().as_secs_f64()),
            // Streaming durations come from container metadata that the
            // Engine does not admit; use the Engine's when it has one.
            ClipData::Encoded { .. } => clip.duration_seconds,
        })
    }

    /// Starts a playback. `acoustics` carries a replaced playback's, so the
    /// new one sounds as the old one did until acoustics are set again.
    fn play(
        &mut self,
        descriptor: &AudioSourceDescriptor,
        cursor: f64,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
        acoustics: Option<VoiceAcoustics>,
    ) -> Result<Playback, OpError> {
        let data = self.clip(&descriptor.clip, clips)?;
        let bus = bus_index(descriptor.bus);
        let mut spatial = if is_spatial(descriptor) {
            let position = emitter_position(&descriptor.emitter, entities).ok_or((
                AudioProjectionDiagnosticCode::HostFailure,
                "entity-attached audio source has no projected position".to_owned(),
            ))?;
            Some(self.place(TrackPlan {
                bus: descriptor.bus,
                position,
                max_distance: descriptor.max_distance,
                rolloff: descriptor.rolloff,
                spatial_blend: descriptor.spatial_blend,
                dry: descriptor.acoustics == AudioAcoustics::Dry,
                acoustics,
            })?)
        } else {
            None
        };
        let awaits_acoustics = self.space.is_some()
            && spatial
                .as_ref()
                .is_some_and(|placed| placed.filter.is_some() && !placed.evaluated);
        let start = if awaits_acoustics {
            StartTime::Delayed(BEFORE_ACOUSTICS)
        } else {
            StartTime::Immediate
        };
        let volume = amplitude_to_decibels(descriptor.volume);
        let pitch = f64::from(descriptor.pitch);
        let rate = PlaybackRate(pitch * self.clock_rate(descriptor.bus));
        let pan = Panning(descriptor.pan);
        let region = loop_region(descriptor.looping);
        let (sound, duration) = match data {
            ClipData::Static(data) => {
                let duration = data.duration().as_secs_f64();
                let data = data.with_settings(
                    StaticSoundSettings::new()
                        .start_time(start)
                        .start_position(cursor)
                        .loop_region(region)
                        .volume(volume)
                        .playback_rate(rate)
                        .panning(pan),
                );
                let handle = match spatial.as_mut() {
                    Some(placed) => placed.track.play(data),
                    None => self.buses[bus].play(data),
                }
                .map_err(|error| host_failure(&error))?;
                (Sound::Static(handle), Some(duration))
            }
            ClipData::Encoded { bytes, opus } => {
                let data = streaming_data(bytes, opus)
                    .map_err(|error| decode_failed(&error))?
                    .with_settings(
                        StreamingSoundSettings::new()
                            .start_time(start)
                            .start_position(cursor)
                            .loop_region(region)
                            .volume(volume)
                            .playback_rate(rate)
                            .panning(pan),
                    );
                let duration = Some(data.duration().as_secs_f64())
                    .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                    .or(descriptor.clip.duration_seconds);
                let handle = match spatial.as_mut() {
                    Some(placed) => placed.track.play(data),
                    None => self.buses[bus].play(data),
                }
                .map_err(|error| host_failure(&error))?;
                (Sound::Streaming(handle), duration)
            }
        };
        let mut playback = Playback {
            sound,
            spatial,
            duration,
            pitch,
            descriptor: descriptor.clone(),
            held_at: None,
            ended: false,
        };
        if self.holds(descriptor.bus) {
            playback.pause();
        }
        Ok(playback)
    }

    /// A track for one spatial sound.
    fn place(&mut self, plan: TrackPlan) -> Result<Placed, OpError> {
        let bus = bus_index(plan.bus);
        let acoustics = plan.acoustics;
        let position = acoustics
            .and_then(|acoustics| acoustics.heard_at)
            .unwrap_or(plan.position);
        let mut builder = SpatialTrackBuilder::new()
            .attenuation_function(None)
            .with_effect(rolloff::DistanceRolloff::new(
                plan.max_distance,
                plan.rolloff,
            ))
            .spatialization_strength(plan.spatial_blend)
            .persist_until_sounds_finish(true);
        let mut filter = None;
        if !plan.dry {
            let cutoff = acoustics
                .and_then(|acoustics| acoustics.low_pass_hz)
                .filter(|cutoff| *cutoff < OPEN_CUTOFF_HZ);
            filter = Some(
                builder.add_effect(
                    FilterBuilder::new()
                        .cutoff(f64::from(cutoff.unwrap_or(OPEN_CUTOFF_HZ)))
                        .mix(if cutoff.is_some() { Mix::WET } else { Mix::DRY }),
                ),
            );
            builder = builder
                .volume(amplitude_to_decibels(
                    acoustics.map_or(1.0, |acoustics| acoustics.transmission),
                ))
                .with_send(self.reverbs[bus].0.id(), self.space_send());
        }
        let listener = self.listener.id();
        let track = self.buses[bus]
            .add_spatial_sub_track(listener, mint::Vector3::from(position), builder)
            .map_err(|error| host_failure(&error))?;
        Ok(Placed {
            track,
            filter,
            evaluated: acoustics.is_some(),
            acoustics,
        })
    }

    /// Plays what a place did in a step, on a new track if it was silent.
    fn play_place(&mut self, step: &ImpactPlace, seconds: f32) -> Result<(), OpError> {
        let Some(sounds) = self.impacts.sounds() else {
            return Ok(());
        };
        let (bus, volume, max_distance) = (sounds.bus, sounds.volume, sounds.max_distance);
        if let Some(place) = self.impacts.places.get_mut(&step.id) {
            if place.at != step.at {
                place.at = step.at;
                if !place.placed.heard_elsewhere() {
                    let to = mint::Vector3::from(step.at);
                    place.placed.track.set_position(to, ACOUSTIC_TWEEN);
                }
            }
            place.play(step, seconds);
            return Ok(());
        }
        let mut placed = self.place(TrackPlan {
            bus,
            position: step.at,
            max_distance,
            rolloff: IMPACT_ROLLOFF,
            spatial_blend: 1.0,
            dry: false,
            acoustics: None,
        })?;
        let (rate, held) = (self.clock_rate(bus), self.holds(bus));
        let sound = self.impacts.begin(step.id, volume, rate, held);
        let mixing = placed
            .track
            .play(sound)
            .map_err(|error| host_failure(&error))?;
        let mut place = impacts::PlaceSound::new(placed, step.at, mixing);
        place.play(step, seconds);
        self.impacts.places.insert(step.id, place);
        Ok(())
    }

    /// Sets a bang on its way to the listener.
    fn set_off(&mut self, bang: &Bang, bus: AudioBus, volume: f32) -> Result<(), OpError> {
        let mut placed = self.place(TrackPlan {
            bus,
            position: bang.at,
            max_distance: bang_reach(bang.joules),
            rolloff: BANG_ROLLOFF,
            spatial_blend: 1.0,
            dry: false,
            acoustics: None,
        })?;
        let sound = bangs::NewBang::new(bang, volume, self.clock_rate(bus), self.holds(bus));
        let told = placed
            .track
            .play(sound)
            .map_err(|error| host_failure(&error))?;
        (self.bangs.sounding).insert(bang.id, bangs::BangSound::new(placed, bang, bus, told));
        Ok(())
    }

    /// Puts a resuming sound at the moment world time carried it to. A static
    /// sound seeks in place. A streaming sound seeks asynchronously and would
    /// first play what its decoder buffered before the seek, so it starts again
    /// there, once for the whole hold however many steps it lasted.
    fn stand_at_held_moment(
        &mut self,
        mut playback: Playback,
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) -> Playback {
        let Some(position) = playback.held_at.take() else {
            return playback;
        };
        if matches!(playback.sound, Sound::Streaming(_)) {
            let descriptor = playback.descriptor.clone();
            if let Ok(replacement) =
                self.play(&descriptor, position, clips, entities, playback.acoustics())
            {
                playback.stop();
                return replacement;
            }
        }
        // A static sound, or a streaming one that could not start again.
        each_sound!(&mut playback.sound, handle => handle.seek_to(position));
        playback
    }
}

fn bus_index(bus: AudioBus) -> usize {
    match bus {
        AudioBus::Sfx => 0,
        AudioBus::Ambient => 1,
        AudioBus::Ui => 2,
        AudioBus::Music => 3,
    }
}

fn is_spatial(descriptor: &AudioSourceDescriptor) -> bool {
    !matches!(descriptor.emitter, AudioEmitter::Global2d)
}

fn emitter_position(
    emitter: &AudioEmitter,
    entities: &impl AudioEntityPositions,
) -> Option<[f32; 3]> {
    match emitter {
        AudioEmitter::Global2d => Some([0.0; 3]),
        AudioEmitter::World3d { position } => Some(*position),
        AudioEmitter::EntityAttached { entity, offset } => entities
            .entity_position(*entity)
            .map(|base| add(base, *offset)),
    }
}

fn add(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [left[0] + right[0], left[1] + right[1], left[2] + right[2]]
}

/// The `[x, y, z, w]` rotation taking kira's listener frame (+X right, +Y
/// up, -Z forward) to the given world forward and up.
fn listener_orientation(forward: [f32; 3], up: [f32; 3]) -> Option<[f32; 4]> {
    let normalize = |v: [f32; 3]| {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (length.is_finite() && length > f32::EPSILON).then(|| v.map(|c| c / length))
    };
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let forward = normalize(forward)?;
    let right = normalize(cross(forward, up))?;
    let up = cross(right, forward);
    let back = forward.map(|c| -c);
    // Columns of the rotation matrix are the local axes in world space.
    let (m00, m01, m02) = (right[0], up[0], back[0]);
    let (m10, m11, m12) = (right[1], up[1], back[1]);
    let (m20, m21, m22) = (right[2], up[2], back[2]);
    let trace = m00 + m11 + m22;
    let quaternion = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    Some(quaternion)
}

fn loop_region(looping: bool) -> Option<Region> {
    looping.then(|| Region::from(0.0..))
}

/// Linear gain in 0..=1 to kira decibels; kira treats -60 dB as silence.
fn amplitude_to_decibels(amplitude: f32) -> Decibels {
    if amplitude <= 0.0 {
        Decibels::SILENCE
    } else {
        Decibels((20.0 * amplitude.log10()).max(Decibels::SILENCE.0))
    }
}

fn normalize_cursor(cursor: f64, duration: Option<f64>, looping: bool) -> f64 {
    match duration {
        Some(duration) if looping => cursor.rem_euclid(duration),
        Some(duration) => cursor.min(duration),
        None => cursor,
    }
}

fn patched(
    mut descriptor: AudioSourceDescriptor,
    patch: &AudioSourcePatch,
) -> AudioSourceDescriptor {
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
    descriptor
}

fn unknown_handle() -> OpError {
    (
        AudioProjectionDiagnosticCode::UnknownHandle,
        "audio handle is not realized".to_owned(),
    )
}

fn decode_failed(error: &impl std::fmt::Display) -> OpError {
    (
        AudioProjectionDiagnosticCode::DecodeFailed,
        format!("audio clip decoding failed: {error}"),
    )
}

fn host_failure(error: &impl std::fmt::Display) -> OpError {
    (
        AudioProjectionDiagnosticCode::HostFailure,
        format!("audio device operation failed: {error}"),
    )
}

/// A clip the product gave as a hit of one of its materials.
fn own_hit(
    clip: &AudioClipRef,
    clips: &impl AudioClipSource,
) -> Result<svc_impact::OwnHit, OpError> {
    let bytes = clips.clip_bytes(&clip.identity).ok_or((
        AudioProjectionDiagnosticCode::AssetMissing,
        "audio clip bytes are not admitted".to_owned(),
    ))?;
    let (frames, rate) = decoded(bytes, clip.container == Some(AudioContainer::Opus))
        .map_err(|error| decode_failed(&error))?;
    let one: Vec<f32> = (frames.iter())
        .map(|frame| 0.5 * (frame.left + frame.right))
        .collect();
    svc_impact::OwnHit::new(&one, rate as f32).ok_or((
        AudioProjectionDiagnosticCode::DecodeFailed,
        "an impact material's clip is silent; it is left out".to_owned(),
    ))
}

/// All of a clip, and its samples a second.
fn decoded(bytes: Arc<[u8]>, opus: bool) -> Result<(Vec<kira::Frame>, u32), FromFileError> {
    use kira::sound::streaming::Decoder;
    if !opus {
        let data = StaticSoundData::from_cursor(Cursor::new(bytes))?;
        return Ok((data.frames.to_vec(), data.sample_rate));
    }
    let mut decoder = opus::OggOpusDecoder::new(bytes)?;
    let mut frames = Vec::new();
    loop {
        let more = decoder.decode()?;
        if more.is_empty() {
            return Ok((frames, decoder.sample_rate()));
        }
        frames.extend(more);
    }
}

fn decode_failure(
    sequence: u32,
    handle: Option<AudioHandle>,
    signal_handle: Option<AudioSignalHandle>,
    message: String,
) -> RealizedAudioFact {
    RealizedAudioFact::Diagnostic {
        diagnostic: AudioProjectionDiagnostic {
            code: AudioProjectionDiagnosticCode::DecodeFailed,
            sequence,
            handle,
            message,
        },
        signal_handle,
    }
}

#[cfg(test)]
mod tests;
