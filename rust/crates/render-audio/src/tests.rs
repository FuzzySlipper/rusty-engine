use super::*;
use kira::backend::Backend;
use render_presentation::PresentationOpMeta;

const SAMPLE_RATE: u32 = 48_000;
/// kira's mock backend renders its internal buffer (128 frames) per call.
const SECONDS_PER_PROCESS: f64 = 128.0 / SAMPLE_RATE as f64;
const WAV: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.wav");
const OGG: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.ogg");
const OPUS: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.opus");
const MP3: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.mp3");
const FLAC: &[u8] = include_bytes!("../../../../fixtures/audio-containers/tone.flac");

struct Clips(Vec<(&'static str, &'static [u8])>);

impl Clips {
    fn fixtures() -> Self {
        Self(vec![
            ("sha256:wav", WAV),
            ("sha256:ogg", OGG),
            ("sha256:opus", OPUS),
            ("sha256:mp3", MP3),
            ("sha256:flac", FLAC),
        ])
    }
}

impl AudioClipSource for Clips {
    fn clip_bytes(&self, identity: &str) -> Option<Arc<[u8]>> {
        self.0
            .iter()
            .find(|(hash, _)| *hash == identity)
            .map(|(_, bytes)| Arc::from(*bytes))
    }
}

fn realizer() -> AudioRealizer<MockBackend> {
    AudioRealizer::with_backend_settings(MockBackendSettings {
        sample_rate: SAMPLE_RATE,
    })
    .expect("mock backend opens")
}

fn run(realizer: &mut AudioRealizer<MockBackend>, seconds: f64) {
    let steps = (seconds / SECONDS_PER_PROCESS).ceil() as usize;
    for _ in 0..steps {
        let backend = realizer.backend_mut();
        backend.on_start_processing();
        backend.process();
    }
}

fn descriptor(hash: &str, looping: bool) -> AudioSourceDescriptor {
    AudioSourceDescriptor {
        clip: AudioClipRef {
            asset: format!("audio/{hash}"),
            identity: hash.to_owned(),
            // The fixtures are named `sha256:<extension>`.
            container: AudioContainer::from_path(&hash.replace("sha256:", ".")),
            duration_seconds: None,
        },
        bus: AudioBus::Sfx,
        volume: 0.8,
        pitch: 1.0,
        looping,
        spatial_blend: 0.0,
        max_distance: 1.0,
        rolloff: render_presentation::AudioRolloff::Linear,
        pan: 0.0,
        emitter: AudioEmitter::Global2d,
        acoustics: render_presentation::AudioAcoustics::World,
    }
}

fn op(sequence: u32, op: AudioProjectionOp) -> PresentationOp {
    PresentationOp::Audio {
        meta: PresentationOpMeta::new(sequence),
        op,
    }
}

fn emit(sequence: u32, signal: u64, descriptor: AudioSourceDescriptor) -> PresentationOp {
    op(
        sequence,
        AudioProjectionOp::Emit {
            signal_handle: AudioSignalHandle::new(signal),
            signal_id: "fire".to_owned(),
            descriptor,
        },
    )
}

fn restore(
    handle: u64,
    descriptor: AudioSourceDescriptor,
    desired_state: AudioVoiceDesiredState,
    cursor_seconds: f64,
) -> PresentationOp {
    op(
        1,
        AudioProjectionOp::Restore {
            handle: AudioHandle::new(handle),
            descriptor,
            desired_state,
            cursor_seconds,
        },
    )
}

fn control(handle: u64, control: AudioVoiceControl) -> PresentationOp {
    op(
        2,
        AudioProjectionOp::VoiceControl {
            handle: AudioHandle::new(handle),
            control,
        },
    )
}

fn apply(realizer: &mut AudioRealizer<MockBackend>, ops: &[PresentationOp]) {
    realizer.apply(ops, &Clips::fixtures(), &NoEntityPositions);
}

#[test]
fn one_shots_complete_for_every_decoded_container() {
    for (signal, hash) in [
        (1, "sha256:wav"),
        (2, "sha256:ogg"),
        (3, "sha256:mp3"),
        (4, "sha256:flac"),
        (5, "sha256:opus"),
    ] {
        let mut realizer = realizer();
        apply(&mut realizer, &[emit(7, signal, descriptor(hash, false))]);
        assert_eq!(realizer.take_facts(), [], "{hash} starts");
        run(&mut realizer, 0.5);
        realizer.refresh(&NoEntityPositions);
        assert_eq!(realizer.take_facts(), [], "{hash} is still playing");
        // Compressed clips stream from a decoder thread; the mock backend
        // renders faster than real time, so wait on the fact rather than on a
        // render budget that a loaded machine's decoder may not meet.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let facts = loop {
            run(&mut realizer, 0.05);
            realizer.refresh(&NoEntityPositions);
            let facts = realizer.take_facts();
            if !facts.is_empty() || std::time::Instant::now() > deadline {
                break facts;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(
            facts,
            [RealizedAudioFact::OneShotCompleted {
                sequence: 7,
                signal_handle: AudioSignalHandle::new(signal),
            }],
            "{hash} completes once"
        );
        assert_eq!(realizer.readout().one_shots, 0);
        run(&mut realizer, 0.5);
        realizer.refresh(&NoEntityPositions);
        assert_eq!(realizer.take_facts(), [], "{hash} completes only once");
    }
}

#[test]
fn a_looping_baseline_voice_resumes_from_the_engine_cursor() {
    for hash in ["sha256:wav", "sha256:ogg", "sha256:opus"] {
        let mut realizer = realizer();
        // 1.25 s into a 1 s loop is 0.25 s into the clip.
        let mut looped = descriptor(hash, true);
        looped.clip.duration_seconds = Some(1.0);
        apply(
            &mut realizer,
            &[restore(4, looped, AudioVoiceDesiredState::Playing, 1.25)],
        );
        run(&mut realizer, SECONDS_PER_PROCESS);
        let cursor = realizer.voice_cursor(AudioHandle::new(4)).expect("voice");
        assert!((cursor - 0.25).abs() < 0.02, "{hash} cursor {cursor}");
        run(&mut realizer, 2.0);
        realizer.refresh(&NoEntityPositions);
        assert_eq!(
            realizer.voice_state(AudioHandle::new(4)),
            Some(RealizedVoiceState::Playing),
            "{hash} loops"
        );
        assert_eq!(realizer.take_facts(), []);
    }
}

#[test]
fn a_finished_baseline_voice_is_not_restarted_or_completed_again() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[restore(
            5,
            descriptor("sha256:wav", false),
            AudioVoiceDesiredState::Playing,
            1.0,
        )],
    );
    assert_eq!(
        realizer.voice_state(AudioHandle::new(5)),
        Some(RealizedVoiceState::Completed)
    );
    run(&mut realizer, 0.1);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(realizer.take_facts(), []);
}

#[test]
fn a_retained_voice_reports_its_natural_completion() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[op(
            6,
            AudioProjectionOp::Create {
                handle: AudioHandle::new(8),
                descriptor: descriptor("sha256:wav", false),
            },
        )],
    );
    run(&mut realizer, 1.1);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [RealizedAudioFact::VoiceCompleted {
            sequence: 6,
            handle: AudioHandle::new(8),
        }]
    );
    assert_eq!(
        realizer.voice_state(AudioHandle::new(8)),
        Some(RealizedVoiceState::Completed)
    );
}

#[test]
fn a_paused_baseline_voice_resumes_at_its_cursor_and_controls_keep_position() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[restore(
            2,
            descriptor("sha256:wav", true),
            AudioVoiceDesiredState::Paused,
            0.4,
        )],
    );
    assert_eq!(
        realizer.voice_state(AudioHandle::new(2)),
        Some(RealizedVoiceState::Paused)
    );
    apply(&mut realizer, &[control(2, AudioVoiceControl::Resume)]);
    run(&mut realizer, 0.2);
    let resumed = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    assert!((resumed - 0.6).abs() < 0.02, "resumed at {resumed}");

    apply(&mut realizer, &[control(2, AudioVoiceControl::Pause)]);
    run(&mut realizer, 0.3);
    let paused = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    assert!((paused - resumed).abs() < 0.02, "pause holds {paused}");

    apply(&mut realizer, &[control(2, AudioVoiceControl::Retrigger)]);
    run(&mut realizer, 0.1);
    let retriggered = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    assert!(retriggered < 0.12, "retrigger restarts at {retriggered}");
    assert_eq!(realizer.take_facts(), []);
}

#[test]
fn reset_stops_voices_and_forgets_one_shot_owners() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[
            emit(1, 1, descriptor("sha256:wav", false)),
            restore(
                3,
                descriptor("sha256:ogg", true),
                AudioVoiceDesiredState::Playing,
                0.0,
            ),
        ],
    );
    realizer.reset();
    run(&mut realizer, 1.2);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(realizer.take_facts(), []);
    assert_eq!(realizer.readout().voices, 0);
    assert_eq!(realizer.readout().one_shots, 0);
}

#[test]
fn suspension_holds_playback_position() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[restore(
            1,
            descriptor("sha256:wav", true),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
    );
    run(&mut realizer, 0.2);
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    let held = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    run(&mut realizer, 0.5);
    let still = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(
        (still - held).abs() < 1e-9,
        "suspended cursor moved {held} -> {still}"
    );
    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.2);
    let moved = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(moved > still + 0.1, "resumed cursor {moved}");
}

#[test]
fn playback_keeps_pace_with_a_slowed_world() {
    let mut realizer = realizer();
    let mut looped = descriptor("sha256:wav", true);
    looped.clip.duration_seconds = Some(1.0);
    apply(
        &mut realizer,
        &[restore(1, looped, AudioVoiceDesiredState::Playing, 0.0)],
    );
    // A tenth of realtime: half a second of device time is 0.05 s of world
    // time, as the Engine cursor advances.
    realizer.set_world_rate(0.1);
    run(&mut realizer, 0.02);
    let from = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    run(&mut realizer, 0.5);
    let slow = realizer.voice_cursor(AudioHandle::new(1)).expect("voice") - from;
    assert!((slow - 0.05).abs() < 0.01, "slowed cursor moved {slow}");
    // A voice started while slowed starts slowed too.
    apply(
        &mut realizer,
        &[emit(2, 7, descriptor("sha256:wav", false))],
    );
    realizer.set_world_rate(1.0);
    run(&mut realizer, 0.02);
    let from = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    run(&mut realizer, 0.3);
    let realtime = realizer.voice_cursor(AudioHandle::new(1)).expect("voice") - from;
    assert!(
        (realtime - 0.3).abs() < 0.02,
        "realtime cursor moved {realtime}"
    );
}

#[test]
fn world_time_advanced_while_suspended_moves_every_sound_on() {
    let mut realizer = realizer();
    let mut looped = descriptor("sha256:wav", true);
    looped.clip.duration_seconds = Some(1.0);
    apply(
        &mut realizer,
        &[
            restore(1, looped, AudioVoiceDesiredState::Playing, 0.0),
            emit(2, 7, descriptor("sha256:wav", false)),
        ],
    );
    run(&mut realizer, 0.1);
    // Held (an inspection hold): the device stops where it is...
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    let held = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    // ...and the inspection advance runs 0.4 s of world time.
    realizer.advance_held(0.4);
    run(&mut realizer, 0.05);
    let advanced = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(
        (advanced - held - 0.4).abs() < 0.02,
        "voice moved {held} -> {advanced}"
    );
    // A further 1 s carries the one-shot (about 1 s long) past its end: it
    // completes at that world moment, while the device is still held.
    realizer.advance_held(1.0);
    run(&mut realizer, 0.05);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [RealizedAudioFact::OneShotCompleted {
            sequence: 2,
            signal_handle: AudioSignalHandle::new(7),
        }]
    );
    let looped_on = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(
        (looped_on - (advanced + 1.0) % 1.0).abs() < 0.02,
        "looping voice wraps: {advanced} -> {looped_on}"
    );
    // Resuming plays on from that world moment, not from where it held.
    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.1);
    let resumed = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(
        (resumed - (looped_on + 0.1)).abs() < 0.03,
        "resumed at {resumed}, expected about {}",
        looped_on + 0.1
    );
}

fn on_bus(bus: AudioBus, looping: bool) -> AudioSourceDescriptor {
    let mut descriptor = descriptor("sha256:wav", looping);
    descriptor.clip.duration_seconds = Some(1.0);
    descriptor.bus = bus;
    descriptor
}

fn cursor(realizer: &AudioRealizer<MockBackend>, handle: u64) -> f64 {
    realizer
        .voice_cursor(AudioHandle::new(handle))
        .expect("voice")
}

#[test]
fn a_held_world_holds_world_buses_and_host_buses_play_on() {
    let mut realizer = realizer();
    assert_eq!(
        BUSES.map(|bus| realizer.bus_clock(bus)),
        [
            AudioClock::World,
            AudioClock::Host,
            AudioClock::Host,
            AudioClock::Host
        ],
        "effects follow the world; ambience, interface and music the host"
    );
    // Handles 1-4 are looping voices on Sfx, Ambient, Ui and Music, and two
    // one-shots of about a second play on Sfx and Ui.
    let mut ops = BUSES
        .iter()
        .zip(1..)
        .map(|(bus, handle)| {
            restore(
                handle,
                on_bus(*bus, true),
                AudioVoiceDesiredState::Playing,
                0.0,
            )
        })
        .collect::<Vec<_>>();
    ops.push(emit(2, 7, on_bus(AudioBus::Sfx, false)));
    ops.push(emit(3, 8, on_bus(AudioBus::Ui, false)));
    apply(&mut realizer, &ops);
    run(&mut realizer, 0.1);

    realizer.set_world_held(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    let held = [1, 2, 3, 4].map(|handle| cursor(&realizer, handle));
    run(&mut realizer, 1.2);
    let after = [1, 2, 3, 4].map(|handle| cursor(&realizer, handle));
    assert!(
        (after[0] - held[0]).abs() < 1e-9,
        "the Sfx voice holds: {held:?} -> {after:?}"
    );
    for index in 1..4 {
        let moved = (after[index] - held[index]).rem_euclid(1.0);
        assert!(
            (moved - 0.2).abs() < 0.02,
            "a Host voice plays on: {held:?} -> {after:?}"
        );
    }
    // The Ui one-shot finished during the hold; the Sfx one waits for the
    // world.
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [RealizedAudioFact::OneShotCompleted {
            sequence: 3,
            signal_handle: AudioSignalHandle::new(8),
        }]
    );
    assert_eq!(realizer.readout().one_shots, 1);

    // Released into slow motion: the Sfx voice resumes where it held, at
    // half speed, and Music keeps realtime.
    realizer.set_world_rate(0.5);
    realizer.set_world_held(false, &Clips::fixtures(), &NoEntityPositions);
    let music = cursor(&realizer, 4);
    run(&mut realizer, 0.4);
    let effect = cursor(&realizer, 1) - held[0];
    assert!(
        (effect - 0.2).abs() < 0.02,
        "the Sfx voice resumed where it held, slowed: moved {effect}"
    );
    let music = (cursor(&realizer, 4) - music).rem_euclid(1.0);
    assert!(
        (music - 0.4).abs() < 0.02,
        "Music ignores the gameplay rate: moved {music}"
    );
}

#[test]
fn a_bus_clock_change_applies_to_sounds_already_playing() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[restore(
            1,
            on_bus(AudioBus::Music, true),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
    );
    let set_clock = |clock| {
        op(
            3,
            AudioProjectionOp::BusControl {
                bus: AudioBus::Music,
                control: AudioBusControl::SetClock { clock },
            },
        )
    };
    realizer.set_world_held(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.1);
    assert!(cursor(&realizer, 1) > 0.05, "Music plays through the hold");

    // The product puts Music on world time: it holds with the world now.
    apply(&mut realizer, &[set_clock(AudioClock::World)]);
    assert_eq!(realizer.bus_clock(AudioBus::Music), AudioClock::World);
    run(&mut realizer, 0.05);
    let held = cursor(&realizer, 1);
    run(&mut realizer, 0.3);
    assert!(
        (cursor(&realizer, 1) - held).abs() < 1e-9,
        "Music now holds with the world"
    );

    // Back on host time it resumes where it held.
    apply(&mut realizer, &[set_clock(AudioClock::Host)]);
    run(&mut realizer, 0.2);
    let moved = cursor(&realizer, 1) - held;
    assert!((moved - 0.2).abs() < 0.02, "resumed where it held: {moved}");

    // A baseline starts from the default clocks; its own bus ops set them.
    apply(&mut realizer, &[set_clock(AudioClock::World)]);
    realizer.reset();
    assert_eq!(realizer.bus_clock(AudioBus::Music), AudioClock::Host);
}

/// Renders after resume until `cursor` moves clearly past `from`, checking
/// at every block that it never plays from before `from` (stale buffered or
/// restarted audio) and never runs ahead of the audio rendered since. The
/// decoder threads set the pace, so this waits for movement rather than for a
/// fixed amount of it.
fn plays_on_from(
    realizer: &mut AudioRealizer<MockBackend>,
    from: f64,
    cursor: impl Fn(&AudioRealizer<MockBackend>) -> f64,
    label: &str,
) {
    let mut rendered = 0.0;
    let mut now = from;
    while now < from + 0.1 && rendered < 10.0 {
        run(realizer, 0.02);
        rendered += 0.02;
        std::thread::sleep(std::time::Duration::from_millis(2));
        now = cursor(realizer);
        assert!(
            now >= from - 1e-3 && now <= from + rendered + 0.03,
            "{label}: at {now} after {rendered} s rendered from {from}"
        );
    }
    assert!(
        now >= from + 0.1,
        "{label}: never resumed from {from} ({now})"
    );
}

#[test]
fn a_held_advance_keeps_a_streaming_voices_updated_settings() {
    let mut realizer = realizer();
    let mut looped = descriptor("sha256:ogg", true);
    looped.clip.duration_seconds = Some(1.0);
    apply(
        &mut realizer,
        &[restore(1, looped, AudioVoiceDesiredState::Playing, 0.0)],
    );
    // An ordinary in-place update changes its pitch and volume.
    apply(
        &mut realizer,
        &[op(
            2,
            AudioProjectionOp::Update {
                handle: AudioHandle::new(1),
                patch: render_presentation::AudioSourcePatch {
                    volume: Some(0.25),
                    pitch: Some(1.5),
                    ..Default::default()
                },
            },
        )],
    );
    run(&mut realizer, 0.05);
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    // Resuming starts the streaming voice again at its held moment...
    realizer.advance_held(0.5);
    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    // ...with the settings it had, not the ones it was created with.
    let playback = realizer.voices[&AudioHandle::new(1)]
        .playback
        .as_ref()
        .expect("playing");
    assert!(matches!(playback.sound, Sound::Streaming(_)));
    assert_eq!(playback.pitch, 1.5);
    assert_eq!(playback.descriptor.pitch, 1.5);
    assert_eq!(playback.descriptor.volume, 0.25);
}

#[test]
fn a_streaming_voice_resumes_from_its_held_advance_without_stale_audio() {
    for hash in ["sha256:wav", "sha256:ogg", "sha256:opus"] {
        let mut realizer = realizer();
        let mut looped = descriptor(hash, true);
        looped.clip.duration_seconds = Some(1.0);
        apply(
            &mut realizer,
            &[restore(1, looped, AudioVoiceDesiredState::Playing, 0.0)],
        );
        for _ in 0..4 {
            run(&mut realizer, 0.05);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
        run(&mut realizer, 0.05);
        let held = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
        realizer.advance_held(0.5);
        let target = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
        assert!(
            (target - (held + 0.5) % 1.0).abs() < 1e-6,
            "{hash}: {held} -> {target}"
        );
        realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
        plays_on_from(
            &mut realizer,
            target,
            |realizer| realizer.voice_cursor(AudioHandle::new(1)).expect("voice"),
            hash,
        );
    }
}

/// Waits, however slow the machine's decoder threads are, until the sounds
/// that played on `bus` have left it.
fn until_silent(realizer: &mut AudioRealizer<MockBackend>, bus: AudioBus, label: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while realizer.buses[bus_index(bus)].num_sounds() > 0 {
        assert!(std::time::Instant::now() < deadline, "{label} never ends");
        run(realizer, 0.05);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A decoder that starts partway primes on its first packet and hears nothing
/// of it, so it holds fewer frames to the end than kira counts on.
#[test]
fn a_sound_started_again_partway_still_ends() {
    for hash in ["sha256:ogg", "sha256:mp3", "sha256:flac", "sha256:opus"] {
        let mut realizer = realizer();
        apply(&mut realizer, &[emit(1, 1, descriptor(hash, false))]);
        run(&mut realizer, 0.1);
        realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
        realizer.advance_held(0.35);
        realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
        until_silent(&mut realizer, AudioBus::Sfx, hash);
    }
}

#[test]
fn spatial_emitters_play_and_unresolved_entities_are_diagnosed() {
    let mut realizer = realizer();
    let mut world = descriptor("sha256:wav", false);
    world.emitter = AudioEmitter::World3d {
        position: [3.0, 0.0, -2.0],
    };
    world.spatial_blend = 1.0;
    world.max_distance = 20.0;
    let mut attached = world.clone();
    attached.emitter = AudioEmitter::EntityAttached {
        entity: 12,
        offset: [0.0; 3],
    };
    apply(&mut realizer, &[emit(1, 1, world), emit(2, 2, attached)]);
    let facts = realizer.take_facts();
    assert!(matches!(
        facts.as_slice(),
        [RealizedAudioFact::Diagnostic { diagnostic, signal_handle: Some(signal) }]
            if diagnostic.code == AudioProjectionDiagnosticCode::HostFailure
                && *signal == AudioSignalHandle::new(2)
    ));
    run(&mut realizer, 1.1);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [RealizedAudioFact::OneShotCompleted {
            sequence: 1,
            signal_handle: AudioSignalHandle::new(1),
        }]
    );
}

#[test]
fn missing_bytes_and_unknown_handles_are_diagnosed_per_op() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[
            emit(1, 1, descriptor("sha256:absent", false)),
            control(99, AudioVoiceControl::Pause),
            emit(3, 3, descriptor("sha256:wav", false)),
        ],
    );
    let codes: Vec<_> = realizer
        .take_facts()
        .into_iter()
        .map(|fact| match fact {
            RealizedAudioFact::Diagnostic { diagnostic, .. } => diagnostic.code,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        codes,
        [
            AudioProjectionDiagnosticCode::AssetMissing,
            AudioProjectionDiagnosticCode::UnknownHandle
        ]
    );
    assert_eq!(realizer.readout().one_shots, 1, "later ops still apply");
}

#[test]
fn released_clips_are_dropped_unless_a_voice_still_plays_them() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[
            emit(1, 1, descriptor("sha256:wav", false)),
            restore(
                2,
                descriptor("sha256:ogg", true),
                AudioVoiceDesiredState::Playing,
                0.0,
            ),
        ],
    );
    assert_eq!(realizer.readout().decoded_clips, 2);
    realizer.retain_clips(|_| false);
    assert_eq!(realizer.readout().decoded_clips, 1);
}

/// Renders through kira's real mixer so tests can measure the samples a
/// device would receive, per stereo channel.
struct CaptureBackend {
    renderer: Option<kira::backend::Renderer>,
    frames: Vec<f32>,
}

impl Backend for CaptureBackend {
    type Settings = ();
    type Error = ();

    fn setup(_: (), internal_buffer_size: usize) -> Result<(Self, u32), ()> {
        Ok((
            Self {
                renderer: None,
                frames: vec![0.0; internal_buffer_size * 2],
            },
            SAMPLE_RATE,
        ))
    }

    fn start(&mut self, renderer: kira::backend::Renderer) -> Result<(), ()> {
        self.renderer = Some(renderer);
        Ok(())
    }
}

impl CaptureBackend {
    /// Peak absolute sample of the left and right channels over `seconds`.
    fn render_peaks(&mut self, seconds: f64) -> [f32; 2] {
        let mut peaks = [0.0_f32; 2];
        for _ in 0..(seconds / SECONDS_PER_PROCESS).ceil() as usize {
            let renderer = self.renderer.as_mut().expect("started");
            renderer.on_start_processing();
            renderer.process(&mut self.frames, 2);
            for frame in self.frames.as_chunks::<2>().0 {
                peaks[0] = peaks[0].max(frame[0].abs());
                peaks[1] = peaks[1].max(frame[1].abs());
            }
        }
        peaks
    }

    fn render_peak(&mut self, seconds: f64) -> f32 {
        let [left, right] = self.render_peaks(seconds);
        left.max(right)
    }
}

fn capture_realizer() -> AudioRealizer<CaptureBackend> {
    AudioRealizer::with_backend_settings(()).expect("capture backend opens")
}

#[test]
fn rebuilding_a_paused_voice_keeps_it_paused_at_its_cursor() {
    let mut realizer = realizer();
    apply(
        &mut realizer,
        &[restore(
            1,
            descriptor("sha256:wav", true),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
    );
    run(&mut realizer, 0.1);
    apply(&mut realizer, &[control(1, AudioVoiceControl::Pause)]);
    run(&mut realizer, 0.05);
    let paused = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    apply(
        &mut realizer,
        &[op(
            3,
            AudioProjectionOp::Update {
                handle: AudioHandle::new(1),
                patch: AudioSourcePatch {
                    max_distance: Some(2.0),
                    ..Default::default()
                },
            },
        )],
    );
    run(&mut realizer, 0.2);
    let held = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!(
        (held - paused).abs() < 0.01,
        "paused cursor advanced {paused} -> {held}"
    );
    assert_eq!(
        realizer.voice_state(AudioHandle::new(1)),
        Some(RealizedVoiceState::Paused)
    );
    apply(&mut realizer, &[control(1, AudioVoiceControl::Resume)]);
    run(&mut realizer, 0.1);
    let resumed = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    assert!((resumed - held - 0.1).abs() < 0.02, "resumed at {resumed}");
}

#[test]
fn stop_all_silences_one_shots_and_voices() {
    let mut realizer = capture_realizer();
    realizer.apply(
        &[
            emit(1, 1, descriptor("sha256:wav", false)),
            restore(
                2,
                descriptor("sha256:wav", true),
                AudioVoiceDesiredState::Playing,
                0.0,
            ),
        ],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    let before = realizer.backend_mut().render_peak(0.1);
    assert!(before > 0.01, "fixture plays: {before}");
    realizer.stop_all();
    realizer.backend_mut().render_peak(0.05);
    let after = realizer.backend_mut().render_peak(0.1);
    assert!(after < 1e-5, "stopped runtime still emits {after}");
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [],
        "a stop is not a natural completion"
    );
}

#[test]
fn creating_a_live_voice_replaces_it_and_stops_the_old_playback() {
    let mut realizer = capture_realizer();
    let playing = restore(
        2,
        descriptor("sha256:wav", true),
        AudioVoiceDesiredState::Playing,
        0.0,
    );
    realizer.apply(&[playing], &Clips::fixtures(), &NoEntityPositions);
    let before = realizer.backend_mut().render_peak(0.1);
    assert!(before > 0.01, "fixture plays: {before}");
    // The same handle again, paused: the old voice must not keep sounding.
    let paused = restore(
        2,
        descriptor("sha256:wav", true),
        AudioVoiceDesiredState::Paused,
        0.0,
    );
    realizer.apply(&[paused], &Clips::fixtures(), &NoEntityPositions);
    realizer.backend_mut().render_peak(0.05);
    let after = realizer.backend_mut().render_peak(0.1);
    assert!(after < 1e-5, "the replaced voice still emits {after}");
    assert_eq!(realizer.readout().voices, 1);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(
        realizer.take_facts(),
        [],
        "a replacement is not a diagnostic"
    );
}

#[test]
fn retiring_one_shot_silences_it_without_completion() {
    let mut realizer = capture_realizer();
    realizer.apply(
        &[emit(1, 7, descriptor("sha256:wav", false))],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    assert!(realizer.backend_mut().render_peak(0.1) > 0.01);

    realizer.apply(
        &[op(
            2,
            AudioProjectionOp::Retire {
                signal_handle: AudioSignalHandle::new(7),
            },
        )],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    realizer.backend_mut().render_peak(0.05);
    assert!(
        realizer.backend_mut().render_peak(0.1) < 1e-5,
        "retired one-shot kept rendering"
    );
    realizer.refresh(&NoEntityPositions);
    assert_eq!(realizer.take_facts(), [], "retirement is not completion");
    assert_eq!(realizer.readout().one_shots, 0);
}

fn spatial(hash: &str, emitter: AudioEmitter, looping: bool) -> AudioSourceDescriptor {
    AudioSourceDescriptor {
        spatial_blend: 1.0,
        max_distance: 20.0,
        rolloff: render_presentation::AudioRolloff::Linear,
        emitter,
        ..descriptor(hash, looping)
    }
}

/// Settles a pose change (kira interpolates listener and track positions over
/// one buffer), then measures.
fn settled_peaks(realizer: &mut AudioRealizer<CaptureBackend>) -> [f32; 2] {
    realizer.backend_mut().render_peaks(0.02);
    realizer.backend_mut().render_peaks(0.1)
}

#[test]
fn the_listener_pose_pans_and_attenuates_world_emitters() {
    let mut realizer = capture_realizer();
    realizer.apply(
        &[restore(
            1,
            spatial(
                "sha256:wav",
                AudioEmitter::World3d {
                    position: [0.0, 0.0, 3.0],
                },
                true,
            ),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    // Facing +X, world +Z is on the listener's right.
    realizer.set_listener_pose([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let [left, right] = settled_peaks(&mut realizer);
    assert!(right > 2.0 * left, "facing +X: left {left}, right {right}");
    // Facing -X, the same emitter is on the left.
    realizer.set_listener_pose([0.0; 3], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let [left, right] = settled_peaks(&mut realizer);
    assert!(left > 2.0 * right, "facing -X: left {left}, right {right}");
    // Moving away along -Z to 15 m from the emitter attenuates it.
    let near = left.max(right);
    realizer.set_listener_pose([0.0, 0.0, -12.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    let far = {
        let [left, right] = settled_peaks(&mut realizer);
        left.max(right)
    };
    assert!(far < 0.5 * near, "near {near}, far {far}");
}

struct MovingEntity(std::cell::Cell<[f32; 3]>);

impl AudioEntityPositions for MovingEntity {
    fn entity_position(&self, entity: u64) -> Option<[f32; 3]> {
        (entity == 9).then(|| self.0.get())
    }
}

#[test]
fn an_entity_attached_voice_follows_its_entity() {
    let mut realizer = capture_realizer();
    let entity = MovingEntity(std::cell::Cell::new([0.0, 0.0, 3.0]));
    realizer.set_listener_pose([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    realizer.apply(
        &[restore(
            1,
            spatial(
                "sha256:wav",
                AudioEmitter::EntityAttached {
                    entity: 9,
                    offset: [0.0, 1.0, 0.0],
                },
                true,
            ),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
        &Clips::fixtures(),
        &entity,
    );
    assert_eq!(realizer.take_facts(), []);
    let [left, right] = settled_peaks(&mut realizer);
    assert!(right > 2.0 * left, "entity on the right: {left} {right}");
    entity.0.set([0.0, 0.0, -3.0]);
    realizer.refresh(&entity);
    let [left, right] = settled_peaks(&mut realizer);
    assert!(left > 2.0 * right, "entity moved left: {left} {right}");
}

#[test]
fn stop_all_also_stops_one_shots_released_by_an_earlier_reset() {
    let mut realizer = capture_realizer();
    realizer.apply(
        &[emit(1, 1, descriptor("sha256:wav", false))],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    assert!(realizer.backend_mut().render_peak(0.1) > 0.01);
    // A baseline reset lets the one-shot play out without reporting it.
    realizer.reset();
    assert!(
        realizer.backend_mut().render_peak(0.05) > 0.01,
        "reset keeps it playing"
    );
    realizer.stop_all();
    realizer.backend_mut().render_peak(0.05);
    let after = realizer.backend_mut().render_peak(0.1);
    assert!(after < 1e-5, "shutdown after a reset still emits {after}");
    realizer.refresh(&NoEntityPositions);
    assert_eq!(realizer.take_facts(), []);
}

#[test]
fn a_video_soundtrack_plays_pauses_with_the_runtime_and_stops() {
    let clip = include_bytes!("../../render-video/tests/fixtures/testsrc.webm");
    let mut realizer = realizer();
    assert_eq!(realizer.soundtrack_position(), None);
    realizer.play_soundtrack(clip).expect("plays");
    // The soundtrack streams from a decoder thread; the mock backend renders
    // faster than real time, so give that thread time to keep up.
    let position = |realizer: &mut AudioRealizer<MockBackend>, seconds: f64| {
        for _ in 0..(seconds / 0.05) as usize {
            run(realizer, 0.05);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        realizer.soundtrack_position().expect("not stopped")
    };
    let playing = position(&mut realizer, 0.5);
    assert!(playing > 0.0, "{playing}");
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    let held = position(&mut realizer, 0.5);
    assert!((held - playing).abs() < 0.06, "{held} vs {playing}");
    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    realizer.stop_soundtrack();
    assert_eq!(realizer.soundtrack_position(), None);
}

#[test]
fn a_soundtrack_started_while_held_waits_at_the_world_moment() {
    let clip = include_bytes!("../../render-video/tests/fixtures/testsrc.webm");
    let mut realizer = realizer();
    let position = |realizer: &mut AudioRealizer<MockBackend>, seconds: f64| {
        for _ in 0..(seconds / 0.05) as usize {
            run(realizer, 0.05);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        realizer.soundtrack_position().expect("not stopped")
    };
    // The world holds (an inspection hold) before an update starts the clip.
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    realizer.play_soundtrack(clip).expect("plays");
    let started = position(&mut realizer, 0.5);
    assert!(started < 1e-6, "a held soundtrack does not play: {started}");
    // The inspection advance then admits 0.3 s of world time.
    realizer.advance_held(0.3);
    let advanced = position(&mut realizer, 0.3);
    assert!((advanced - 0.3).abs() < 1e-6, "{advanced}");
    // Resumed, it plays on from that world moment: forward from 0.3, never
    // back to its start, and no further than the audio rendered since. The
    // decoder thread sets the pace, so wait for movement rather than for a
    // fixed amount of it.
    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    plays_on_from(
        &mut realizer,
        advanced,
        |realizer| realizer.soundtrack_position().expect("not stopped"),
        "soundtrack",
    );
    realizer.stop_soundtrack();
}

/// A hold never restarts a sound per step, and a sound stopped while held
/// stops then: each kira streaming sound holds a decoder thread polling every
/// millisecond until kira has processed its stop.
#[test]
fn a_held_world_keeps_one_decoder_per_sound_however_long_it_advances() {
    let mut realizer = realizer();
    let mut looped = descriptor("sha256:ogg", true);
    looped.clip.duration_seconds = Some(1.0);
    apply(
        &mut realizer,
        &[restore(1, looped, AudioVoiceDesiredState::Playing, 0.0)],
    );
    run(&mut realizer, 0.05);
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    let sfx = bus_index(AudioBus::Sfx);
    assert_eq!(realizer.buses[sfx].num_sounds(), 1);
    for _ in 0..600 {
        realizer.advance_held(1.0 / 60.0);
        run(&mut realizer, 0.001);
    }
    assert_eq!(realizer.buses[sfx].num_sounds(), 1);

    // A one-shot played and carried past its end during the hold is gone
    // before the world resumes.
    apply(
        &mut realizer,
        &[emit(2, 2, descriptor("sha256:ogg", false))],
    );
    run(&mut realizer, 0.05);
    assert_eq!(realizer.buses[sfx].num_sounds(), 2);
    realizer.advance_held(60.0);
    run(&mut realizer, 0.05);
    run(&mut realizer, 0.05);
    assert_eq!(realizer.buses[sfx].num_sounds(), 1);
}

/// A voice the product paused stays paused through a hold, and one it resumes
/// during a hold waits for the device.
#[test]
fn a_hold_leaves_a_voices_own_pause_to_the_product() {
    let mut realizer = realizer();
    let wav = descriptor("sha256:wav", true);
    apply(
        &mut realizer,
        &[
            restore(1, wav.clone(), AudioVoiceDesiredState::Playing, 0.0),
            restore(2, wav, AudioVoiceDesiredState::Playing, 0.0),
        ],
    );
    run(&mut realizer, 0.05);
    let control = |handle, control| {
        op(
            3,
            AudioProjectionOp::VoiceControl {
                handle: AudioHandle::new(handle),
                control,
            },
        )
    };
    apply(&mut realizer, &[control(1, AudioVoiceControl::Pause)]);
    run(&mut realizer, 0.05);
    realizer.set_suspended(true, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    apply(&mut realizer, &[control(2, AudioVoiceControl::Pause)]);
    apply(&mut realizer, &[control(2, AudioVoiceControl::Resume)]);
    run(&mut realizer, 0.05);
    let held = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    run(&mut realizer, 0.2);
    let still = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    assert!((still - held).abs() < 1e-9, "held voice moved to {still}");

    realizer.set_suspended(false, &Clips::fixtures(), &NoEntityPositions);
    run(&mut realizer, 0.05);
    let paused = realizer.voice_cursor(AudioHandle::new(1)).expect("voice");
    run(&mut realizer, 0.2);
    assert!(
        (realizer.voice_cursor(AudioHandle::new(1)).expect("voice") - paused).abs() < 1e-9,
        "the product's paused voice resumed with the device"
    );
    let moving = realizer.voice_cursor(AudioHandle::new(2)).expect("voice");
    assert!(moving > still, "voice 2 stayed held at {moving}");
}

/// The device plays a spatial voice at the descriptor's rolloff of its
/// distance, silent at and beyond its maximum distance, and follows a range
/// change through an ordinary voice update.
#[test]
fn spatial_voices_fall_off_to_silence_at_their_maximum_distance() {
    let tone = |realizer: &mut AudioRealizer<CaptureBackend>,
                distance: f32,
                max_distance: f32,
                rolloff: render_presentation::AudioRolloff| {
        let mut source = descriptor("sha256:wav", true);
        source.volume = 1.0;
        source.max_distance = max_distance;
        source.rolloff = rolloff;
        if distance > 0.0 {
            source.emitter = AudioEmitter::World3d {
                position: [0.0, 0.0, -distance],
            };
        }
        realizer.apply(
            &[restore(1, source, AudioVoiceDesiredState::Playing, 0.0)],
            &Clips::fixtures(),
            &NoEntityPositions,
        );
        realizer.backend_mut().render_peak(0.05);
        realizer.backend_mut().render_peak(0.2)
    };
    let fresh = capture_realizer;
    use render_presentation::AudioRolloff::{Linear, LinearDecibels};

    let full = tone(&mut fresh(), 0.0, 16.0, Linear);
    assert!(full > 0.1, "the tone did not play: {full}");
    let level = |distance, max_distance, rolloff| {
        tone(&mut fresh(), distance, max_distance, rolloff) / full
    };
    let close = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    // Full volume within the reference distance, min(1, max / 2).
    assert!(close(level(0.5, 16.0, Linear), 1.0));
    // Linear: amplitude halves halfway from the reference to the maximum.
    assert!(close(level(8.5, 16.0, Linear), 0.5));
    // LinearDecibels: -30 dB there.
    assert!(close(level(8.5, 16.0, LinearDecibels), 10.0_f32.powf(-1.5)));
    for rolloff in [Linear, LinearDecibels] {
        assert_eq!(
            level(16.0, 16.0, rolloff),
            0.0,
            "{rolloff:?} at the maximum"
        );
        assert_eq!(
            level(20.0, 16.0, rolloff),
            0.0,
            "{rolloff:?} beyond the maximum"
        );
    }

    // A voice 20 m away: silent at 16 m, audible once its range is 24 m, and
    // silent again when the range goes back.
    let mut realizer = fresh();
    assert_eq!(tone(&mut realizer, 20.0, 16.0, Linear), 0.0);
    let range = |realizer: &mut AudioRealizer<CaptureBackend>, max_distance| {
        realizer.apply(
            &[op(
                3,
                AudioProjectionOp::Update {
                    handle: AudioHandle::new(1),
                    patch: AudioSourcePatch {
                        max_distance: Some(max_distance),
                        ..Default::default()
                    },
                },
            )],
            &Clips::fixtures(),
            &NoEntityPositions,
        );
        realizer.backend_mut().render_peak(0.05);
        realizer.backend_mut().render_peak(0.2) / full
    };
    assert!(close(range(&mut realizer, 24.0), 1.0 - 19.0 / 23.0));
    assert_eq!(range(&mut realizer, 16.0), 0.0);
}

#[test]
fn the_players_levels_lie_over_a_buss_volume_and_outlive_a_reset() {
    let music = AudioSourceDescriptor {
        bus: AudioBus::Music,
        ..descriptor("sha256:wav", true)
    };
    let mut realizer = capture_realizer();
    let play = |realizer: &mut AudioRealizer<CaptureBackend>| {
        let playing = AudioVoiceDesiredState::Playing;
        let start = [restore(1, music.clone(), playing, 0.0)];
        realizer.apply(&start, &Clips::fixtures(), &NoEntityPositions);
    };
    let peak = |realizer: &mut AudioRealizer<CaptureBackend>| {
        let [left, right] = settled_peaks(realizer);
        left.max(right)
    };
    play(&mut realizer);
    let full = peak(&mut realizer);
    assert!(full > 0.05, "music plays: {full}");
    realizer.set_levels(SoundLevels {
        overall: 0.5,
        music: 0.5,
        ..SoundLevels::default()
    });
    let quarter = peak(&mut realizer);
    assert!((quarter / full - 0.25).abs() < 0.05, "{quarter} of {full}");
    realizer.reset();
    play(&mut realizer);
    let again = peak(&mut realizer);
    assert!((again / full - 0.25).abs() < 0.05, "{again} of {full}");
}

#[test]
fn the_music_bus_silences_music_and_leaves_ambience_playing() {
    let on = |bus| AudioSourceDescriptor {
        bus,
        ..descriptor("sha256:wav", true)
    };
    let silence_music = op(
        3,
        AudioProjectionOp::BusControl {
            bus: AudioBus::Music,
            control: AudioBusControl::SetVolume { volume: 0.0 },
        },
    );
    let mut realizer = capture_realizer();
    let peak = |realizer: &mut AudioRealizer<CaptureBackend>| {
        let [left, right] = settled_peaks(realizer);
        left.max(right)
    };
    realizer.apply(
        &[restore(
            1,
            on(AudioBus::Music),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    let music = peak(&mut realizer);
    assert!(music > 0.05, "music plays: {music}");
    realizer.apply(&[silence_music], &Clips::fixtures(), &NoEntityPositions);
    let silenced = peak(&mut realizer);
    assert!(silenced < music * 0.05, "music bus at 0: {silenced}");
    realizer.apply(
        &[restore(
            2,
            on(AudioBus::Ambient),
            AudioVoiceDesiredState::Playing,
            0.0,
        )],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    let ambience = peak(&mut realizer);
    assert!(ambience > music * 0.5, "ambience still plays: {ambience}");
}

#[test]
fn a_streamed_mix_carries_a_one_shot_in_real_time_and_reports_it_complete() {
    let peak = Arc::new(std::sync::Mutex::new((0_usize, 0.0_f32)));
    let sink = Arc::clone(&peak);
    let opened = std::time::Instant::now();
    let mut realizer = AudioRealizer::open_stream(
        SAMPLE_RATE,
        Arc::new(move |block: &[f32]| {
            let mut state = sink.lock().unwrap();
            state.0 += block.len() / 2;
            state.1 = block
                .iter()
                .fold(state.1, |peak, sample| peak.max(sample.abs()));
        }),
    )
    .expect("a stream needs no device");
    realizer.apply(
        &[emit(1, 7, descriptor("sha256:wav", false))],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    let started = std::time::Instant::now();
    let completed = loop {
        std::thread::sleep(std::time::Duration::from_millis(20));
        realizer.refresh(&NoEntityPositions);
        if let Some(fact) = realizer.take_facts().into_iter().next() {
            break fact;
        }
        assert!(
            started.elapsed().as_secs() < 5,
            "the one-shot never completed"
        );
    };
    assert_eq!(
        completed,
        RealizedAudioFact::OneShotCompleted {
            sequence: 1,
            signal_handle: AudioSignalHandle::new(7),
        }
    );
    let (frames, peak) = *peak.lock().unwrap();
    // The mix renders whole 10 ms blocks only as they fall due.
    let elapsed = opened.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE);
    assert_eq!(frames % 480, 0);
    assert!((frames as f64) <= elapsed, "{frames} frames in {elapsed}");
    assert!(peak > 0.01, "the tone reached the stream: peak {peak}");
}

const IMPACT_STEP: f32 = 1.0 / 60.0;

fn impact_sounds() -> AudioProjectionOp {
    AudioProjectionOp::SetImpacts {
        sounds: Some(render_presentation::AudioImpactSounds {
            materials: vec![render_presentation::ImpactMaterial::WOOD],
            hits: Vec::new(),
            bus: AudioBus::Sfx,
            volume: 1.0,
            max_distance: 50.0,
        }),
    }
}

/// One material that is only the product's own clips.
fn own_sounds(clips: &[(&str, AudioContainer)]) -> AudioProjectionOp {
    let AudioProjectionOp::SetImpacts {
        sounds: Some(mut sounds),
    } = impact_sounds()
    else {
        unreachable!()
    };
    sounds.materials[0].recordings = svc_impact::Recordings::Own;
    sounds.materials[0].computed = 0.0;
    sounds.hits = (clips.iter())
        .map(|(identity, container)| {
            let clip = AudioClipRef {
                asset: "audio/own".to_owned(),
                identity: (*identity).to_owned(),
                container: Some(*container),
                duration_seconds: None,
            };
            (0, clip)
        })
        .collect();
    AudioProjectionOp::SetImpacts {
        sounds: Some(sounds),
    }
}

#[test]
fn a_products_own_clips_sound_as_a_material_and_a_missing_one_is_told() {
    use AudioContainer::{Opus, Vorbis, Wave};
    let mut realizer = capture_realizer();
    let mut peak = |clips: &[(&str, AudioContainer)]| {
        let sounds = own_sounds(clips);
        realizer.apply(&[op(1, sounds)], &Clips::fixtures(), &NoEntityPositions);
        realizer.impacts.make_banks();
        hear(&mut realizer, dropped(1, [0.5, 0.0, 0.0]));
        let peak = realizer.backend_mut().render_peak(0.3);
        realizer.backend_mut().render_peak(6.0);
        realizer.refresh(&NoEntityPositions);
        (peak, realizer.take_facts().len())
    };
    let ((silent, _), (wav, told)) = (peak(&[]), peak(&[("sha256:wav", Wave)]));
    // A blow is heard besides as what crumbles and what the ground gives.
    assert!(wav > 1.5 * silent, "{wav} beside {silent}");
    assert_eq!(told, 0);
    for clip in [("sha256:opus", Opus), ("sha256:ogg", Vorbis)] {
        let (loud, told) = peak(&[clip]);
        assert!(loud > 1.5 * silent, "{clip:?}: {loud} beside {silent}");
        assert_eq!(told, 0);
    }
    let (loud, told) = peak(&[("sha256:gone", Wave), ("sha256:wav", Wave)]);
    assert!(loud > 1.5 * silent, "{loud} beside {silent}");
    assert_eq!(told, 1);
}

/// A crate dropped at `at`.
fn dropped(id: u32, at: [f32; 3]) -> AudioProjectionOp {
    use svc_impact::{EarSide, Gatherer, ImpactMaterial, Touch, TouchKind};
    let side = |mass, size, material| EarSide {
        body: 0,
        mass,
        size,
        material,
    };
    let touch = Touch {
        kind: TouchKind::Blow,
        first: side(20.0, 0.4, Some(0)),
        second: side(f32::INFINITY, 1.0, None),
        point: at,
        normal: [0.0, 1.0, 0.0],
        after: 0.0,
        speed: 4.0,
        energy: 160.0,
    };
    let mut places =
        Gatherer::default().gather(&[touch], &[ImpactMaterial::WOOD], None, IMPACT_STEP);
    places[0].id = id;
    AudioProjectionOp::Impacts {
        seconds: IMPACT_STEP,
        places,
    }
}

/// A mixer whose banks are made.
fn impact_realizer() -> AudioRealizer<CaptureBackend> {
    let mut realizer = capture_realizer();
    realizer.apply(
        &[op(1, impact_sounds())],
        &Clips::fixtures(),
        &NoEntityPositions,
    );
    realizer.impacts.make_banks();
    realizer
}

fn hear(realizer: &mut AudioRealizer<CaptureBackend>, place: AudioProjectionOp) {
    realizer.apply(&[op(2, place)], &Clips::fixtures(), &NoEntityPositions);
}

#[test]
fn a_blow_is_heard_where_it_falls_and_its_place_is_let_go() {
    let mut realizer = impact_realizer();
    realizer.set_listener_pose([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
    hear(&mut realizer, dropped(1, [4.0, 0.0, 0.0]));
    assert_eq!(realizer.readout().impact_places, 1);
    let [left, right] = realizer.backend_mut().render_peaks(0.5);
    assert!(right > 0.02 && right > 2.0 * left, "{left} {right}");
    // It rings out within some seconds and its track goes.
    realizer.backend_mut().render_peaks(6.0);
    realizer.refresh(&NoEntityPositions);
    assert_eq!(realizer.readout().impact_places, 0);

    // Twenty times as far it is quiet, and past its reach not to be heard.
    hear(&mut realizer, dropped(2, [40.0, 0.0, 0.0]));
    let far = realizer.backend_mut().render_peak(0.5);
    assert!(far < 0.2 * right, "{far} beside {right}");
    realizer.backend_mut().render_peak(6.0);
    hear(&mut realizer, dropped(3, [60.0, 0.0, 0.0]));
    let past = realizer.backend_mut().render_peak(0.5);
    assert!(past < 1e-3 * right, "{past} beside {right}");
}

#[test]
fn blows_hold_with_the_world_and_end_with_the_scene() {
    let mut realizer = impact_realizer();
    hear(&mut realizer, dropped(1, [0.0, 0.0, -1.0]));
    let begun = realizer.backend_mut().render_peak(0.03);
    assert!(begun > 0.02);
    realizer.set_world_held(true, &Clips::fixtures(), &NoEntityPositions);
    realizer.backend_mut().render_peak(0.05);
    assert_eq!(realizer.backend_mut().render_peak(1.0), 0.0);
    // It goes on where it held.
    realizer.set_world_held(false, &Clips::fixtures(), &NoEntityPositions);
    assert!(realizer.backend_mut().render_peak(0.1) > 0.05 * begun);

    hear(&mut realizer, dropped(1, [0.0, 0.0, -1.0]));
    realizer.backend_mut().render_peak(0.03);
    realizer.reset();
    realizer.backend_mut().render_peak(0.1);
    assert_eq!(realizer.backend_mut().render_peak(0.3), 0.0);
    assert_eq!(realizer.readout().impact_places, 0);
}

#[test]
fn a_blow_behind_a_wall_is_muffled() {
    let peak = |acoustics: Option<VoiceAcoustics>| {
        let mut realizer = impact_realizer();
        hear(&mut realizer, dropped(1, [0.0, 0.0, -3.0]));
        let key = AcousticKey::Impacts(1);
        let sources = realizer.acoustic_sources(&NoEntityPositions);
        assert!(sources.iter().any(|source| source.key == key));
        realizer.set_acoustics(key, acoustics, &NoEntityPositions);
        realizer.backend_mut().render_peak(0.5)
    };
    let open = peak(None);
    let walled = peak(Some(VoiceAcoustics {
        transmission: 0.1,
        low_pass_hz: Some(600.0),
        heard_at: None,
    }));
    assert!(walled < 0.5 * open, "{walled} beside {open}");
}

/// A kilogram that goes off at `at`.
fn bang(at: [f32; 3]) -> AudioProjectionOp {
    AudioProjectionOp::Bangs {
        bus: AudioBus::Sfx,
        volume: 1.0,
        bangs: vec![Bang {
            id: 1,
            at,
            joules: 4.2e6,
        }],
    }
}

/// 170 m off, half a second away.
#[test]
fn a_bang_is_heard_when_its_front_comes_and_waits_with_the_world() {
    let mut realizer = capture_realizer();
    realizer.set_listener_pose([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
    hear(&mut realizer, bang([170.0, 0.0, 0.0]));
    assert_eq!(realizer.backend_mut().render_peak(0.3), 0.0);
    realizer.set_world_held(true, &Clips::fixtures(), &NoEntityPositions);
    assert_eq!(realizer.backend_mut().render_peak(1.0), 0.0);
    // A tenth passes held.
    realizer.advance_held(0.1);
    realizer.set_world_held(false, &Clips::fixtures(), &NoEntityPositions);
    assert_eq!(realizer.backend_mut().render_peak(0.08), 0.0);
    let [left, right] = realizer.backend_mut().render_peaks(0.1);
    assert!(right > 0.05 && right > 2.0 * left, "{left} {right}");
    realizer.backend_mut().render_peaks(6.0);
    realizer.refresh(&NoEntityPositions);
    assert!(realizer.acoustic_sources(&NoEntityPositions).is_empty());
}

/// One that came while the world was held has been, whether it had begun or not.
#[test]
fn a_bang_that_came_in_held_time_is_not_heard_after_it() {
    for (before, held) in [(0.3, 6.0), (0.3, 0.3), (0.7, 6.0)] {
        let mut realizer = capture_realizer();
        realizer.set_listener_pose([0.0; 3], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]);
        hear(&mut realizer, bang([170.0, 0.0, 0.0]));
        realizer.backend_mut().render_peak(before);
        realizer.set_world_held(true, &Clips::fixtures(), &NoEntityPositions);
        realizer.backend_mut().render_peak(0.1);
        realizer.advance_held(held);
        realizer.set_world_held(false, &Clips::fixtures(), &NoEntityPositions);
        let peak = realizer.backend_mut().render_peak(1.0);
        assert_eq!(peak, 0.0, "{held} s held after {before} s");
        realizer.refresh(&NoEntityPositions);
        assert!(realizer.acoustic_sources(&NoEntityPositions).is_empty());
    }
}

/// The way round is longer than through the wall.
#[test]
fn a_bang_round_a_corner_comes_later_and_behind_a_wall_it_is_a_thud() {
    let heard = |acoustics: Option<VoiceAcoustics>| {
        let mut realizer = capture_realizer();
        hear(&mut realizer, bang([0.0, 0.0, -34.0]));
        let key = AcousticKey::Bang(1);
        realizer.set_acoustics(key, acoustics, &NoEntityPositions);
        let backend = realizer.backend_mut();
        [backend.render_peak(0.15), backend.render_peak(0.3)]
    };
    let through = VoiceAcoustics {
        transmission: 0.2,
        low_pass_hz: Some(250.0),
        heard_at: None,
    };
    let round = VoiceAcoustics {
        transmission: 1.0,
        low_pass_hz: None,
        heard_at: Some([68.0, 0.0, 0.0]),
    };
    let [open, _] = heard(None);
    let [walled, _] = heard(Some(through));
    assert!(open > 0.1 && walled < 0.3 * open, "{walled} beside {open}");
    let [early, late] = heard(Some(round));
    assert!(early == 0.0 && late > 0.1, "{early} {late}");
}

/// A tenth of a second at one level: loud from its first frame, as a shot is.
fn hard_start() -> Arc<[u8]> {
    wav_of(&[16_000; SAMPLE_RATE as usize / 10])
}

/// A second of one pitch, which goes round without a seam.
fn pure(hertz: u32) -> Arc<[u8]> {
    pitch(hertz, SAMPLE_RATE)
}

fn pitch(hertz: u32, frames: u32) -> Arc<[u8]> {
    let turn = std::f64::consts::TAU * f64::from(hertz) / f64::from(SAMPLE_RATE);
    let samples: Vec<i16> = (0..frames)
        .map(|at| (16_000.0 * (turn * f64::from(at)).sin()) as i16)
        .collect();
    wav_of(&samples)
}

/// 16-bit mono WAV.
fn wav_of(samples: &[i16]) -> Arc<[u8]> {
    let frames = samples.len() as u32;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + 2 * frames).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16_u32.to_le_bytes());
    bytes.extend([1_u16, 1].map(u16::to_le_bytes).concat());
    bytes.extend(
        [SAMPLE_RATE, 2 * SAMPLE_RATE]
            .map(u32::to_le_bytes)
            .concat(),
    );
    bytes.extend([2_u16, 16].map(u16::to_le_bytes).concat());
    bytes.extend(b"data");
    bytes.extend((2 * frames).to_le_bytes());
    bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    bytes.into()
}

/// What follows a sound of one level in a closed room is not louder than it: the
/// reverb's echoes all add up in the deepest bass.
#[test]
fn a_rooms_reverb_leaves_the_deepest_bass_out() {
    let mut realizer = offline();
    realizer.set_space_reverb(Some(SpaceReverb {
        send: 1.0,
        feedback: 0.92,
    }));
    let near = AudioEmitter::World3d {
        position: [0.0, 0.0, -1.0],
    };
    realizer.apply(
        &[emit(1, 7, spatial("sha256:wav", near, false))],
        &|_: &str| Some(hard_start()),
        &NoEntityPositions,
    );
    let mut peak = |seconds: f32| {
        let heard = realizer
            .backend_mut()
            .render((SAMPLE_RATE as f32 * seconds) as usize);
        heard.iter().fold(0.0_f32, |peak, at| peak.max(at.abs()))
    };
    let (sound, _) = (peak(0.04), peak(0.08));
    let after = peak(0.3);
    assert!(after < 0.6 * sound, "{after} after {sound}");
}

/// The walls a sound starts behind are there from its first frame (#12444).
#[test]
fn a_shot_behind_a_wall_is_muffled_from_its_start() {
    let peak = |acoustics: VoiceAcoustics| {
        let mut realizer = offline();
        realizer.set_space_reverb(Some(SpaceReverb {
            send: 0.0,
            feedback: 0.0,
        }));
        let shot = AudioEmitter::World3d {
            position: [0.0, 0.0, -3.0],
        };
        realizer.apply(
            &[emit(1, 7, spatial("sha256:wav", shot, false))],
            &|_: &str| Some(hard_start()),
            &NoEntityPositions,
        );
        let key = AcousticKey::OneShot(AudioSignalHandle::new(7));
        realizer.set_acoustics(key, Some(acoustics), &NoEntityPositions);
        let heard = realizer.backend_mut().render(SAMPLE_RATE as usize / 5);
        heard.iter().fold(0.0_f32, |peak, at| peak.max(at.abs()))
    };
    let open = VoiceAcoustics {
        transmission: 1.0,
        low_pass_hz: None,
        heard_at: None,
    };
    let walled = VoiceAcoustics {
        transmission: 0.1,
        low_pass_hz: Some(600.0),
        heard_at: None,
    };
    let (open, walled) = (peak(open), peak(walled));
    assert!(open > 0.1 && walled < 0.12 * open, "{walled} beside {open}");
}

fn low_pass(bus: AudioBus, low_pass_hz: f32, seconds: f32) -> PresentationOp {
    op(
        3,
        AudioProjectionOp::BusControl {
            bus,
            control: AudioBusControl::SetLowPass {
                low_pass_hz,
                seconds,
            },
        },
    )
}

/// One pitch played on `Sfx` for good, mixed with no device.
fn humming(hertz: u32) -> AudioRealizer<OfflineBackend> {
    let mut realizer = offline();
    let clips = |_: &str| Some(pure(hertz));
    let hum = descriptor("sha256:wav", true);
    realizer.apply(&[emit(1, 7, hum)], &clips, &NoEntityPositions);
    render(&mut realizer, 0.1);
    realizer
}

fn offline() -> AudioRealizer<OfflineBackend> {
    AudioRealizer::with_backend_settings(OfflineBackendSettings {
        sample_rate: SAMPLE_RATE,
    })
    .expect("offline backend opens")
}

/// The left side of the next `seconds`.
fn render(realizer: &mut AudioRealizer<OfflineBackend>, seconds: f32) -> Vec<f32> {
    let frames = (SAMPLE_RATE as f32 * seconds) as usize;
    let heard = realizer.backend_mut().render(frames);
    heard.into_iter().step_by(2).collect()
}

fn peak_of(heard: &[f32]) -> f32 {
    heard.iter().fold(0.0, |peak, at| peak.max(at.abs()))
}

fn say(realizer: &mut AudioRealizer<OfflineBackend>, said: PresentationOp) {
    realizer.apply(&[said], &|_: &str| None, &NoEntityPositions);
}

#[test]
fn a_bus_with_a_low_pass_keeps_what_is_below_it_and_loses_what_is_above() {
    let left = |hertz: u32, bus: AudioBus| {
        let mut realizer = humming(hertz);
        let open = peak_of(&render(&mut realizer, 0.1));
        say(&mut realizer, low_pass(bus, 500.0, 0.0));
        render(&mut realizer, 0.1);
        peak_of(&render(&mut realizer, 0.1)) / open
    };
    let [low, at, high] = [100, 500, 4_000].map(|hertz| left(hertz, AudioBus::Sfx));
    assert!((low - 1.0).abs() < 0.02, "100 Hz keeps {low}");
    assert!((at - 0.707).abs() < 0.02, "500 Hz keeps {at}");
    assert!(high < 0.02, "4,000 Hz keeps {high}");
    // Another bus's is nothing to it.
    assert_eq!(left(4_000, AudioBus::Music), 1.0);
}

#[test]
fn a_low_pass_glides_evenly_by_ear_and_without_a_click() {
    // Halfway in time from 20,000 to 500 Hz is halfway in octaves: 3,162 Hz.
    let mut realizer = humming(3_162);
    let open = peak_of(&render(&mut realizer, 0.1));
    say(&mut realizer, low_pass(AudioBus::Sfx, 500.0, 1.0));
    render(&mut realizer, 0.49);
    let halfway = peak_of(&render(&mut realizer, 0.02)) / open;
    assert!((halfway - 0.707).abs() < 0.03, "halfway it keeps {halfway}");

    // A click is a bend no tone of 200 Hz has.
    let bend = |heard: &[f32]| {
        let bends = heard.windows(3).map(|at| at[0] - 2.0 * at[1] + at[2]);
        bends.fold(0.0_f32, |most, bend| most.max(bend.abs()))
    };
    for seconds in [0.0, 0.2] {
        let mut realizer = humming(200);
        let own = bend(&render(&mut realizer, 0.1));
        for hertz in [500.0, OPEN_CUTOFF_HZ, 500.0] {
            say(&mut realizer, low_pass(AudioBus::Sfx, hertz, seconds));
            // The last one turns round before it is there.
            let most = bend(&render(&mut realizer, 0.15));
            assert!(
                most < 1.2 * own,
                "{hertz} Hz in {seconds} s: {most} of {own}"
            );
        }
    }
}

#[test]
fn a_buses_reverb_goes_through_its_low_pass_and_a_reset_opens_it() {
    let after = |low_pass_hz: f32, reset: bool| {
        let mut realizer = offline();
        realizer.set_space_reverb(Some(SpaceReverb {
            send: 1.0,
            feedback: 0.92,
        }));
        say(&mut realizer, low_pass(AudioBus::Sfx, low_pass_hz, 0.0));
        if reset {
            realizer.reset();
        }
        let near = AudioEmitter::World3d {
            position: [0.0, 0.0, -1.0],
        };
        realizer.apply(
            &[emit(1, 7, spatial("sha256:wav", near, false))],
            &|_: &str| Some(pitch(4_000, SAMPLE_RATE / 10)),
            &NoEntityPositions,
        );
        render(&mut realizer, 0.15);
        peak_of(&render(&mut realizer, 0.1))
    };
    let open = after(OPEN_CUTOFF_HZ, false);
    assert!(open > 0.001, "the room rings: {open}");
    assert!(after(500.0, false) < 0.05 * open);
    assert_eq!(after(500.0, true), open);
}
