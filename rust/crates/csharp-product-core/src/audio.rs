//! What a host plays of the audio its product's calls commit.
//!
//! Committed audio ops play on the host's [`AudioPlayer`]: they are taken out
//! of the call's publications. Natural completions and realization
//! diagnostics reach the Engine as realization facts.
//!
//! The listener follows the camera of the primary view in the committed view
//! composition, and entity-attached emitters follow the committed graphics
//! node published for their entity. A playing video clip's own sound plays
//! here too, from the clip's start, beside the picture the host draws.

use std::time::Instant;

use csharp_engine_abi::NativeAudioDiagnosticCode;
use csharp_engine_services::acoustics::{ListenerAcoustics, Sounding};
use csharp_engine_services::{AudioRealizationFact, EngineServiceSet};
use product_host_contracts::RuntimePublication;
use render_host_contracts::{RendererViewComposition, RendererViewTarget};
use render_presentation::{
    AcousticKey, AcousticPlayer, AcousticSource, AudioEntityPositions, AudioPlayer,
    PresentationFrameDiff, PresentationOp, RealizedAudioFact, SoundLevels, SpaceReverb,
    VideoProjectionOp, VoiceAcoustics,
};

use crate::{CsharpProductRuntimeError, WorldTime};

/// One runtime's played audio, on the host's player.
pub struct AudioOutput<P> {
    player: P,
    next_fact_id: u64,
    /// Whether every sound holds, whether the world holds, and how fast it
    /// runs, as last followed.
    world: Option<WorldTime>,
    /// The player's sound levels as last followed.
    levels: SoundLevels,
    /// The Engine world time the device last caught up with.
    world_seconds: f64,
    /// Where the listener is, as the primary view's camera last put it.
    listener: Option<[f32; 3]>,
    acoustics: Acoustics,
}

/// Playback's side of the world's acoustics: refreshed for the nearest
/// [`ACOUSTIC_SOUNDS`] audible sounds every [`ACOUSTIC_REFRESH_SECONDS`],
/// and for a new sound in the call that starts it.
struct Acoustics {
    listener: ListenerAcoustics,
    /// The steady clock refreshes are paced on.
    clock: Instant,
    /// When acoustics last refreshed every sound, on `clock`.
    refreshed: Option<f64>,
    /// Acoustics act on some sound or the space's reverb.
    active: bool,
}

/// Acoustics refresh this often.
const ACOUSTIC_REFRESH_SECONDS: f64 = 0.1;
/// The most sounds one refresh hears, nearest first; further ones keep
/// what they last had.
const ACOUSTIC_SOUNDS: usize = 32;

impl Acoustics {
    fn new() -> Self {
        Self {
            listener: ListenerAcoustics::default(),
            clock: Instant::now(),
            refreshed: None,
            active: false,
        }
    }

    /// Takes the player into an acoustic space or out of it. Before a call's
    /// own sounds start, so that one of them behind a wall waits for what the
    /// wall does to it; the space's reverb follows with the refresh, which is
    /// then due.
    fn stand<P: AcousticPlayer>(
        &mut self,
        player: &mut P,
        inside: bool,
        entities: &impl AudioEntityPositions,
    ) {
        if self.active == inside {
            return;
        }
        self.active = inside;
        self.refreshed = None;
        if inside {
            player.set_space_reverb(Some(SpaceReverb {
                send: 0.0,
                feedback: 0.0,
            }));
        } else {
            player.clear_acoustics(entities);
            self.listener = ListenerAcoustics::default();
        }
    }

    /// Hears the player's playing sounds through the named acoustic
    /// space's geometry, or clears what it did once none is named.
    fn follow<P: AcousticPlayer>(
        &mut self,
        player: &mut P,
        space: Option<csharp_engine_services::acoustics::AcousticWorld>,
        listener: Option<[f32; 3]>,
        entities: &impl AudioEntityPositions,
    ) {
        self.stand(player, space.is_some() && listener.is_some(), entities);
        let (Some(world), Some(listener)) = (space, listener) else {
            return;
        };
        world.air.focus(listener.map(f64::from));
        let now = self.clock.elapsed().as_secs_f64();
        let due = self
            .refreshed
            .is_none_or(|at| now - at >= ACOUSTIC_REFRESH_SECONDS);
        let mut sources = player.acoustic_sources(entities);
        if !due && !sources.iter().any(|source| source.fresh) {
            return;
        }
        if due {
            self.refreshed = Some(now);
            let (send, feedback) = self
                .listener
                .space(&world.walls, listener, world.reverb_level);
            player.set_space_reverb(Some(SpaceReverb { send, feedback }));
        } else {
            sources.retain(|source| source.fresh);
        }
        let distance = |source: &AcousticSource| {
            let offset = [
                source.position[0] - listener[0],
                source.position[1] - listener[1],
                source.position[2] - listener[2],
            ];
            (offset[0] * offset[0] + offset[1] * offset[1] + offset[2] * offset[2]).sqrt()
        };
        // Out of range a sound is silent whatever the geometry; it plays
        // from its emitter again.
        let (mut audible, silent): (Vec<_>, Vec<_>) = sources
            .into_iter()
            .partition(|source| distance(source) < source.max_distance);
        for source in silent {
            player.set_acoustics(source.key, Some(OPEN), entities);
        }
        audible.sort_by(|left, right| {
            right
                .fresh
                .cmp(&left.fresh)
                .then(distance(left).total_cmp(&distance(right)))
        });
        audible.truncate(ACOUSTIC_SOUNDS);
        let sounds: Vec<Sounding> = audible
            .iter()
            .map(|source| Sounding {
                position: source.position,
                max_distance: source.max_distance,
                rolloff: source.rolloff,
                bang: matches!(source.key, AcousticKey::Bang(_)),
            })
            .collect();
        let heard = self
            .listener
            .hear(&world.walls, &world.air.latest(), listener, &sounds);
        for (source, heard) in audible.iter().zip(heard) {
            player.set_acoustics(
                source.key,
                Some(VoiceAcoustics {
                    heard_at: heard.heard_at,
                    transmission: heard.transmission,
                    low_pass_hz: heard.low_pass_hz,
                }),
                entities,
            );
        }
    }
}

/// A sound nothing stands in front of.
const OPEN: VoiceAcoustics = VoiceAcoustics {
    heard_at: None,
    transmission: 1.0,
    low_pass_hz: None,
};

impl<P: AudioPlayer> AudioOutput<P> {
    pub fn new(player: P) -> Self {
        Self {
            player,
            next_fact_id: 1,
            world: None,
            levels: SoundLevels::default(),
            world_seconds: 0.0,
            listener: None,
            acoustics: Acoustics::new(),
        }
    }

    pub fn player(&mut self) -> &mut P {
        &mut self.player
    }

    /// Reports what the device finished or failed since the last call, and
    /// releases decoded clips the Engine no longer owns. Call between
    /// product calls.
    pub fn report(
        &mut self,
        services: &mut EngineServiceSet,
    ) -> Result<(), CsharpProductRuntimeError> {
        self.player.refresh(&EngineEntities(services));
        self.follow_levels(services);
        self.player
            .retain_clips(|hash| services.has_audio_clip(hash));
        let facts = self.player.take_facts();
        services.ingest_audio_realization_feedback(
            false,
            0,
            facts.into_iter().map(|fact| self.engine_fact(fact)),
        )?;
        Ok(())
    }

    fn follow_levels(&mut self, services: &EngineServiceSet) {
        let levels = services.sound_levels();
        if self.levels != levels {
            self.levels = levels;
            self.player.set_levels(levels);
        }
    }

    /// Starts or ends the playing clip's sound with its video ops.
    fn follow_video(&mut self, services: &EngineServiceSet, frame: &PresentationFrameDiff) {
        for op in &frame.ops {
            let PresentationOp::Video { op, .. } = op else {
                continue;
            };
            match op {
                VideoProjectionOp::Play { clip, .. } => {
                    // A clip the renderer cannot read fails there, as a
                    // playback; its sound is simply absent here.
                    match services.borrowed_renderer_resource(&clip.asset) {
                        Some(resource) => {
                            let _ = self
                                .player
                                .play_soundtrack(&clip.identity, resource.bytes());
                        }
                        None => self.player.stop_soundtrack(),
                    }
                }
                VideoProjectionOp::Stop { .. } | VideoProjectionOp::Skip { .. } => {
                    self.player.stop_soundtrack();
                }
            }
        }
    }

    /// Moves the listener to the primary view's camera. A composition with
    /// no primary view leaves the listener where it was.
    fn follow_camera(&mut self, composition: &RendererViewComposition) {
        if let Some((position, forward, up)) = primary_listener(composition) {
            self.player.set_listener_pose(position, forward, up);
            self.listener = Some(position);
        }
    }

    /// Follows the clocks the Engine's cursors advance on: every sound holds
    /// while no host time is admitted, and `World` buses also hold while
    /// gameplay time does and play at its rate, as their cursors advance only
    /// with admitted steps. `Host` buses play on through a held world.
    pub fn follow_world(&mut self, time: WorldTime, services: &EngineServiceSet) {
        if self.world == Some(time) {
            return;
        }
        self.world = Some(time);
        let clips = |hash: &str| services.audio_clip_bytes(hash);
        let entities = EngineEntities(services);
        self.player.set_suspended(time.suspended, &clips, &entities);
        self.player.set_world_held(time.held, &clips, &entities);
        self.player.set_world_rate(time.rate);
    }

    pub fn silence(&mut self) {
        self.player.stop_all();
    }

    fn engine_fact(&mut self, fact: RealizedAudioFact) -> AudioRealizationFact {
        let fact_id = self.next_fact_id;
        self.next_fact_id += 1;
        match fact {
            RealizedAudioFact::OneShotCompleted {
                sequence,
                signal_handle,
            } => AudioRealizationFact::NaturalCompletionOneShot {
                fact_id,
                sequence,
                signal_handle: signal_handle.raw(),
            },
            RealizedAudioFact::VoiceCompleted { sequence, handle } => {
                AudioRealizationFact::NaturalCompletionRetainedVoice {
                    fact_id,
                    sequence,
                    voice_handle: handle.raw(),
                }
            }
            RealizedAudioFact::Diagnostic {
                diagnostic,
                signal_handle,
            } => AudioRealizationFact::Diagnostic {
                fact_id,
                code: native_audio_diagnostic_code(diagnostic.code),
                sequence: diagnostic.sequence,
                signal_handle: signal_handle.map(|handle| handle.raw()),
                voice_handle: diagnostic.handle.map(|handle| handle.raw()),
            },
        }
    }
}

impl<P: AcousticPlayer> AudioOutput<P> {
    /// Plays a committed call's audio ops and removes them from its
    /// publications, then follows the call's camera and entity changes.
    pub fn realize(&mut self, services: &EngineServiceSet, outputs: &mut [RuntimePublication]) {
        // World time this call admitted while the device held (a playtest
        // inspection advance) moves the held sounds on, before the call's own
        // new sounds start at its end.
        let world_seconds = services.presentation_elapsed_seconds();
        let advanced = world_seconds - std::mem::replace(&mut self.world_seconds, world_seconds);
        if advanced > 0.0 && self.world.is_some_and(|time| time.suspended || time.held) {
            self.player.advance_held(advanced);
        }
        self.follow_levels(services);
        for output in outputs.iter() {
            if let RuntimePublication::ViewComposition(composition) = output {
                self.follow_camera(composition);
            }
        }
        for output in outputs.iter() {
            if let RuntimePublication::Presentation(frame) = output {
                self.follow_video(services, frame);
            }
        }
        let entities = EngineEntities(services);
        let ops = take_audio_ops(outputs);
        if !ops.is_empty() {
            self.stand(services);
            self.player.apply(
                &ops,
                &|hash: &str| services.audio_clip_bytes(hash),
                &entities,
            );
        }
        self.player.refresh(&entities);
    }

    /// Replaces the realization with the committed baseline after the
    /// realization owner was reset. Voices resume at their Engine cursors;
    /// earlier one-shots are not replayed.
    pub fn rebaseline(&mut self, services: &EngineServiceSet) {
        let baseline = services.audio_snapshot_frame();
        self.world_seconds = services.presentation_elapsed_seconds();
        self.follow_camera(&services.view_composition());
        self.player.reset();
        // A fresh realization plays an active clip from its start, as the
        // renderer shows it.
        self.player.stop_soundtrack();
        self.follow_video(services, &services.video_snapshot_frame());
        self.stand(services);
        self.player.apply(
            &baseline.ops,
            &|hash: &str| services.audio_clip_bytes(hash),
            &EngineEntities(services),
        );
    }

    /// The space the call left named is there before its sounds start.
    fn stand(&mut self, services: &EngineServiceSet) {
        let inside = self.listener.is_some() && services.audio_acoustic_space().is_some();
        self.acoustics
            .stand(&mut self.player, inside, &EngineEntities(services));
    }

    /// Hears playing sounds through the acoustic space's geometry. Call
    /// after each [`AudioOutput::realize`], on a host that can start the
    /// thread that finds the ways through it.
    pub fn follow_acoustics(&mut self, services: &EngineServiceSet) {
        self.acoustics.follow(
            &mut self.player,
            services.audio_acoustic_space(),
            self.listener,
            &EngineEntities(services),
        );
    }
}

struct EngineEntities<'a>(&'a EngineServiceSet);

impl AudioEntityPositions for EngineEntities<'_> {
    fn entity_position(&self, entity: u64) -> Option<[f32; 3]> {
        self.0.entity_world_position(entity)
    }
}

type ListenerPose = ([f32; 3], [f32; 3], [f32; 3]);

/// Position, forward and up of the camera shown by the lowest-ordered primary
/// view. Without an explicit basis, yaw 0 faces -Z, positive yaw turns right
/// and positive pitch looks up, as the renderer draws the camera.
fn primary_listener(composition: &RendererViewComposition) -> Option<ListenerPose> {
    let view = composition
        .views
        .iter()
        .filter(|view| matches!(view.target, RendererViewTarget::Primary))
        .min_by(|left, right| left.order.cmp(&right.order).then(left.id.cmp(&right.id)))?;
    let camera = composition
        .cameras
        .iter()
        .find(|camera| camera.id == view.camera_id)?;
    let position = camera.pose.position.map(|value| value as f32);
    if let Some(basis) = camera.basis {
        return Some((
            position,
            basis.forward.map(|value| value as f32),
            basis.up.map(|value| value as f32),
        ));
    }
    let (yaw, pitch) = (
        camera.pose.yaw_degrees.to_radians(),
        camera.pose.pitch_degrees.to_radians(),
    );
    let forward = [
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    ];
    let up = [
        -yaw.sin() * pitch.sin(),
        pitch.cos(),
        yaw.cos() * pitch.sin(),
    ];
    Some((
        position,
        forward.map(|value| value as f32),
        up.map(|value| value as f32),
    ))
}

/// Removes audio ops from presentation publications, in order. A frame's
/// publication stamp counts its own ops, so the count follows the removal;
/// its revisions are unchanged.
pub fn take_audio_ops(outputs: &mut [RuntimePublication]) -> Vec<PresentationOp> {
    let mut taken = Vec::new();
    for output in outputs {
        let RuntimePublication::Presentation(frame) = output else {
            continue;
        };
        if !frame
            .ops
            .iter()
            .any(|op| matches!(op, PresentationOp::Audio { .. }))
        {
            continue;
        }
        let (audio, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut frame.ops)
            .into_iter()
            .partition(|op| matches!(op, PresentationOp::Audio { .. }));
        taken.extend(audio);
        frame.ops = rest;
    }
    taken
}

fn native_audio_diagnostic_code(
    code: render_presentation::AudioProjectionDiagnosticCode,
) -> NativeAudioDiagnosticCode {
    match code {
        render_presentation::AudioProjectionDiagnosticCode::InvalidDescriptor => {
            NativeAudioDiagnosticCode::InvalidDescriptor
        }
        render_presentation::AudioProjectionDiagnosticCode::AssetMissing => {
            NativeAudioDiagnosticCode::AssetMissing
        }
        render_presentation::AudioProjectionDiagnosticCode::AssetKindMismatch => {
            NativeAudioDiagnosticCode::AssetKindMismatch
        }
        render_presentation::AudioProjectionDiagnosticCode::DuplicateSignal => {
            NativeAudioDiagnosticCode::DuplicateSignal
        }
        render_presentation::AudioProjectionDiagnosticCode::UnknownHandle => {
            NativeAudioDiagnosticCode::UnknownHandle
        }
        render_presentation::AudioProjectionDiagnosticCode::UnavailableHost => {
            NativeAudioDiagnosticCode::UnavailableHost
        }
        render_presentation::AudioProjectionDiagnosticCode::AudioContextBlocked => {
            NativeAudioDiagnosticCode::AudioContextBlocked
        }
        render_presentation::AudioProjectionDiagnosticCode::DecodeFailed => {
            NativeAudioDiagnosticCode::DecodeFailed
        }
        render_presentation::AudioProjectionDiagnosticCode::HostFailure => {
            NativeAudioDiagnosticCode::HostFailure
        }
        render_presentation::AudioProjectionDiagnosticCode::InvalidControl => {
            NativeAudioDiagnosticCode::InvalidControl
        }
    }
}

#[cfg(test)]
mod sound_world;

#[cfg(test)]
mod tests {
    use render_presentation::{
        AudioBus, AudioBusControl, AudioProjectionOp, PresentationOpMeta, VideoPlaybackHandle,
    };

    use super::*;

    fn composition(views: serde_json::Value) -> RendererViewComposition {
        let camera = |id: &str, yaw: f64, pitch: f64| {
            serde_json::json!({
                "id": id,
                "pose": { "position": [1.0, 2.0, 3.0], "pitchDegrees": pitch, "yawDegrees": yaw },
                "projection": { "kind": "perspective", "fovYDegrees": 60.0, "near": 0.1, "far": 100.0 }
            })
        };
        serde_json::from_value(serde_json::json!({
            "cameras": [camera("side", 90.0, 0.0), camera("down", 0.0, -90.0)],
            "targets": [],
            "views": views,
            "presentations": []
        }))
        .expect("composition")
    }

    fn view(id: &str, camera: &str, order: u64, target: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "cameraId": camera,
            "target": target,
            "viewport": { "x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0 },
            "order": order
        })
    }

    fn close(actual: [f32; 3], expected: [f32; 3]) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(actual, expected)| (actual - expected).abs() < 1e-5)
    }

    #[test]
    fn the_listener_is_the_lowest_ordered_primary_view_camera() {
        let primary = serde_json::json!({ "kind": "primary" });
        let offscreen =
            serde_json::json!({ "kind": "offscreen", "targetId": "minimap", "targetRevision": 1 });
        let (position, forward, up) = primary_listener(&composition(serde_json::json!([
            view("map", "down", 0, offscreen),
            view("late", "down", 5, primary.clone()),
            view("main", "side", 1, primary),
        ])))
        .expect("primary view");
        assert_eq!(position, [1.0, 2.0, 3.0]);
        // Yaw 90 turns right from -Z to +X.
        assert!(close(forward, [1.0, 0.0, 0.0]), "{forward:?}");
        assert!(close(up, [0.0, 1.0, 0.0]), "{up:?}");

        let (_, forward, up) = primary_listener(&composition(serde_json::json!([view(
            "main",
            "down",
            0,
            serde_json::json!({ "kind": "primary" })
        )])))
        .expect("primary view");
        // Pitch -90 looks straight down with up along -Z.
        assert!(close(forward, [0.0, -1.0, 0.0]), "{forward:?}");
        assert!(close(up, [0.0, 0.0, -1.0]), "{up:?}");

        assert!(primary_listener(&composition(serde_json::json!([]))).is_none());
    }

    #[test]
    fn audio_ops_leave_the_frame() {
        let audio = PresentationOp::Audio {
            meta: PresentationOpMeta::new(1),
            op: AudioProjectionOp::BusControl {
                bus: AudioBus::Sfx,
                control: AudioBusControl::SetMuted { muted: true },
            },
        };
        let other = PresentationOp::Video {
            meta: PresentationOpMeta::new(2),
            op: VideoProjectionOp::Stop {
                handle: VideoPlaybackHandle::new(1),
            },
        };
        let mut frame = PresentationFrameDiff::new();
        frame.ops = vec![audio.clone(), other.clone()];
        let mut outputs = vec![RuntimePublication::Presentation(frame)];

        assert_eq!(take_audio_ops(&mut outputs), [audio]);
        let RuntimePublication::Presentation(frame) = &outputs[0] else {
            unreachable!();
        };
        assert_eq!(frame.ops, [other]);
    }
}
