//! The product module's side of the sound link.
//!
//! What is played is the shared core's (`csharp_product_core::audio`); here
//! its player is another Wasm module, in the page's sound worker, so each
//! call the core makes of it waits in a list that the page's script carries
//! across after a driver call, as it does the renderer's messages. What was
//! played comes back the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

use render_presentation::{
    bang_reach, AcousticKey, AcousticPlayer, AcousticSource, AudioAcoustics, AudioClipSource,
    AudioEmitter, AudioEntityPositions, AudioHandle, AudioPlayer, AudioProjectionOp, AudioRolloff,
    AudioSignalHandle, AudioSourceDescriptor, AudioVoiceControl, AudioVoiceDesiredState, Bang,
    ImpactPlace, PresentationOp, RealizedAudioFact, SoundLevels, SpaceReverb, VoiceAcoustics,
};
use rusty_web_wire::{self as wire, Sound};

struct Link {
    /// Whether a sound worker listens: without one, calls keep their audio.
    attached: bool,
    waiting: Vec<Sound>,
    /// The list the page is reading, until it takes the next.
    taken: Vec<u8>,
    played: Vec<RealizedAudioFact>,
    /// Lists the page has taken.
    told: u32,
    /// The list that last stopped everything, and the one that stopped each
    /// sound the product ended: what the worker played before it read that
    /// list is no longer the product's to hear of.
    reset: u32,
    ended: BTreeMap<Sounding, u32>,
    /// What the worker last reported sounding through the geometry, after
    /// how many lists.
    sounding: Option<(u32, BTreeSet<AcousticKey>)>,
}

/// A sound the product can end.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sounding {
    Voice(AudioHandle),
    OneShot(AudioSignalHandle),
}

impl Link {
    /// The list that what is told now travels in.
    fn next(&self) -> u32 {
        self.told + 1
    }

    /// Takes in what the worker played, without what the product had ended
    /// by then: in one process a sound that was stopped reports nothing.
    fn take_played(&mut self, played: wire::Played) {
        let at = played.told;
        if at < self.reset {
            return;
        }
        if let Some(keys) = played.sounding {
            self.sounding = Some((at, keys.into_iter().collect()));
        }
        self.ended.retain(|_, list| at < *list);
        self.played.extend(played.facts.into_iter().filter(|fact| {
            let sounding = match fact {
                RealizedAudioFact::VoiceCompleted { handle, .. } => Sounding::Voice(*handle),
                RealizedAudioFact::OneShotCompleted { signal_handle, .. } => {
                    Sounding::OneShot(*signal_handle)
                }
                RealizedAudioFact::Diagnostic { .. } => return true,
            };
            !self.ended.contains_key(&sounding)
        }));
    }
}

static LINK: Mutex<Link> = Mutex::new(Link {
    attached: false,
    waiting: Vec::new(),
    taken: Vec::new(),
    played: Vec::new(),
    told: 0,
    reset: 0,
    ended: BTreeMap::new(),
    sounding: None,
});

fn link() -> MutexGuard<'static, Link> {
    LINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn attached() -> bool {
    link().attached
}

fn end(sounding: Sounding) {
    let mut link = link();
    let list = link.next();
    link.ended.insert(sounding, list);
}

fn send(sound: Sound) {
    link().waiting.push(sound);
}

/// The sound module as the runtime's audio player. It remembers what the
/// module was told, so that a clip's bytes cross once and an entity's
/// position when it changed.
#[derive(Default)]
pub struct SoundModule {
    clips: BTreeSet<String>,
    /// The entity each attached voice follows.
    attached: BTreeMap<AudioHandle, u64>,
    /// Where the module has the entities it was told of.
    entities: BTreeMap<u64, [f32; 3]>,
    /// The video clip whose bytes the module keeps.
    soundtrack: Option<String>,
    /// Every voice, and each one-shot the world's geometry acts on, as the
    /// ops told the module of them: what the runtime asks of the module's
    /// player ([`AcousticPlayer::acoustic_sources`]) is answered here, so
    /// that a sound is heard through the geometry in the call that starts
    /// it. Once the module has read the op that last started a sound, it is
    /// sounding only as the module reports: a start that failed, a voice
    /// that ended.
    sounds: BTreeMap<AcousticKey, Told>,
    /// How far things that touch are heard, while the module plays them.
    impacts: Option<f32>,
}

/// What the module was told of one sound.
struct Told {
    emitter: AudioEmitter,
    max_distance: f32,
    rolloff: AudioRolloff,
    acoustics: AudioAcoustics,
    /// It has had no acoustics set since it last started.
    fresh: bool,
    paused: bool,
    /// The list carrying the latest op on which the module may play it on a
    /// new track.
    told_in: u32,
}

impl Told {
    fn new(descriptor: &AudioSourceDescriptor, paused: bool) -> Self {
        Self {
            emitter: descriptor.emitter.clone(),
            max_distance: descriptor.max_distance,
            rolloff: descriptor.rolloff,
            acoustics: descriptor.acoustics,
            fresh: true,
            paused,
            told_in: link().next(),
        }
    }

    /// Whether the module has it sounding: once the module has read its
    /// latest start, as the module last reported.
    fn sounding(&self, key: &AcousticKey, link: &Link) -> bool {
        match &link.sounding {
            Some((read, keys)) if self.told_in <= *read => keys.contains(key),
            _ => true,
        }
    }

    /// Follows a voice's op, as the module plays it.
    fn follow(
        &mut self,
        key: &AcousticKey,
        op: &AudioProjectionOp,
        entities: &BTreeMap<u64, [f32; 3]>,
    ) {
        let link = link();
        // Whether the op may start the voice on a new track in the module,
        // which then sounds until the module's report says otherwise.
        let mut started = false;
        match op {
            AudioProjectionOp::Update { patch, .. } => {
                let ranged = patch
                    .max_distance
                    .is_some_and(|value| value != self.max_distance);
                let heard = patch.acoustics.is_some_and(|value| value != self.acoustics);
                let rebuilt = patch.emitter.is_some()
                    || ranged
                    || heard
                    || patch.rolloff.is_some_and(|value| value != self.rolloff);
                // A new emitter, range or kind of acoustics plays on a new
                // track with none set; so does any new track for a paused
                // voice, whose Resume plays it.
                if patch.emitter.is_some() || ranged || heard || (rebuilt && self.paused) {
                    self.fresh = true;
                }
                // The module replays a playing voice that has a track. One it
                // did not report for another reason, its acoustics or an
                // emitter that was nowhere, may have one.
                let somewhere = |emitter: &AudioEmitter| match emitter {
                    AudioEmitter::World3d { .. } => true,
                    AudioEmitter::EntityAttached { entity, .. } => entities.contains_key(entity),
                    AudioEmitter::Global2d => false,
                };
                let placed_alike = patch
                    .emitter
                    .as_ref()
                    .is_none_or(|emitter| somewhere(emitter) == somewhere(&self.emitter));
                started = !self.paused
                    && (heard || !placed_alike || (rebuilt && self.sounding(key, &link)));
                if let Some(emitter) = &patch.emitter {
                    self.emitter = emitter.clone();
                }
                self.max_distance = patch.max_distance.unwrap_or(self.max_distance);
                self.rolloff = patch.rolloff.unwrap_or(self.rolloff);
                self.acoustics = patch.acoustics.unwrap_or(self.acoustics);
            }
            AudioProjectionOp::VoiceControl { control, .. } => match control {
                AudioVoiceControl::Pause => self.paused = true,
                AudioVoiceControl::Resume => {
                    started = self.paused;
                    self.paused = false;
                }
                AudioVoiceControl::Retrigger => {
                    started = true;
                    self.paused = false;
                    self.fresh = true;
                }
            },
            _ => {}
        }
        if started {
            self.told_in = link.next();
        }
    }
}

impl SoundModule {
    /// Gives the module a clip it has not had. One with no bytes fails there,
    /// as it would here.
    fn give(&mut self, identity: &str, clips: &impl AudioClipSource) {
        if self.clips.contains(identity) {
            return;
        }
        if let Some(bytes) = clips.clip_bytes(identity) {
            self.clips.insert(identity.to_owned());
            send(Sound::Clip {
                identity: identity.to_owned(),
                bytes: bytes.to_vec(),
            });
        }
    }

    /// Takes in where things touch in a step. A place the module has let go of
    /// starts again there, as a new sound.
    fn touch(&mut self, places: &[ImpactPlace]) {
        let Some(max_distance) = self.impacts else {
            return;
        };
        for place in places {
            let key = AcousticKey::Impacts(place.id);
            let emitter = AudioEmitter::World3d { position: place.at };
            let mut link = link();
            let sounding = |told: &&mut Told| told.sounding(&key, &link);
            if let Some(told) = self.sounds.get_mut(&key).filter(sounding) {
                told.emitter = emitter;
                continue;
            }
            let told_in = link.next();
            if let Some((_, keys)) = &mut link.sounding {
                keys.remove(&key);
            }
            let told = Told {
                emitter,
                max_distance,
                rolloff: AudioRolloff::LinearDecibels,
                acoustics: AudioAcoustics::World,
                fresh: true,
                paused: false,
                told_in,
            };
            self.sounds.insert(key, told);
        }
    }

    /// Takes in charges that went off.
    fn set_off(&mut self, bangs: &[Bang]) {
        for bang in bangs {
            let told = Told {
                emitter: AudioEmitter::World3d { position: bang.at },
                max_distance: bang_reach(bang.joules),
                rolloff: AudioRolloff::LinearDecibels,
                acoustics: AudioAcoustics::World,
                fresh: true,
                paused: false,
                told_in: link().next(),
            };
            self.sounds.insert(AcousticKey::Bang(bang.id), told);
        }
    }

    /// Forgets the places and bangs the module has let go of, or `all` places.
    fn forget_places(&mut self, all: bool) {
        let link = link();
        self.sounds.retain(|key, told| match key {
            AcousticKey::Impacts(_) => !all && told.sounding(key, &link),
            AcousticKey::Bang(_) => told.sounding(key, &link),
            _ => true,
        });
    }

    /// Tells the module where `followed` entities are, if that changed. One
    /// that is gone is nowhere: what is attached to it must not start where
    /// it last was.
    fn place(
        &mut self,
        followed: impl IntoIterator<Item = u64>,
        entities: &impl AudioEntityPositions,
    ) {
        let mut arrived_or_gone = BTreeSet::new();
        let moved: Vec<_> = followed
            .into_iter()
            .map(|entity| (entity, entities.entity_position(entity)))
            .filter(|(entity, position)| {
                let told = match position {
                    Some(position) => self.entities.insert(*entity, *position),
                    None => self.entities.remove(entity),
                };
                if told.is_some() != position.is_some() {
                    arrived_or_gone.insert(*entity);
                }
                told != *position
            })
            .collect();
        if !moved.is_empty() {
            // What sounds at an entity that arrived or went is the module's
            // to say again once it reads this.
            let list = link().next();
            for told in self.sounds.values_mut() {
                if attached_to(&told.emitter)
                    .is_some_and(|entity| arrived_or_gone.contains(&entity))
                {
                    told.told_in = list;
                }
            }
            send(Sound::Entities(moved));
        }
    }

    /// Places every entity a sound may start at in the call that follows:
    /// `named` ones, those of the voices, and those told before, whose
    /// one-shots may still play and start again after a hold.
    fn place_all(
        &mut self,
        named: impl IntoIterator<Item = u64>,
        entities: &impl AudioEntityPositions,
    ) {
        let all: BTreeSet<u64> = named
            .into_iter()
            .chain(self.attached.values().copied())
            .chain(self.entities.keys().copied())
            .collect();
        self.place(all, entities);
    }
}

/// The emitter an op gives a sound.
fn emitter(op: &AudioProjectionOp) -> Option<&AudioEmitter> {
    match op {
        AudioProjectionOp::Emit { descriptor, .. }
        | AudioProjectionOp::Create { descriptor, .. }
        | AudioProjectionOp::Restore { descriptor, .. } => Some(&descriptor.emitter),
        AudioProjectionOp::Update { patch, .. } => patch.emitter.as_ref(),
        _ => None,
    }
}

/// The entity an emitter is attached to.
fn attached_to(emitter: &AudioEmitter) -> Option<u64> {
    match emitter {
        AudioEmitter::EntityAttached { entity, .. } => Some(*entity),
        _ => None,
    }
}

impl AudioPlayer for SoundModule {
    fn apply(
        &mut self,
        ops: &[PresentationOp],
        clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        // Every place a voice is given on the way through the ops counts: it
        // starts again at each.
        let named = ops.iter().filter_map(|op| match op {
            PresentationOp::Audio { op, .. } => emitter(op).and_then(attached_to),
            _ => None,
        });
        self.place_all(named, entities);
        for op in ops {
            let PresentationOp::Audio { op, .. } = op else {
                continue;
            };
            let (voice, source) = match op {
                AudioProjectionOp::Emit {
                    signal_handle,
                    descriptor,
                    ..
                } => {
                    if descriptor.acoustics == AudioAcoustics::World {
                        self.sounds.insert(
                            AcousticKey::OneShot(*signal_handle),
                            Told::new(descriptor, false),
                        );
                    }
                    (None, descriptor)
                }
                AudioProjectionOp::Create { handle, descriptor } => {
                    self.sounds
                        .insert(AcousticKey::Voice(*handle), Told::new(descriptor, false));
                    (Some(*handle), descriptor)
                }
                AudioProjectionOp::Restore {
                    handle,
                    descriptor,
                    desired_state,
                    ..
                } => {
                    let paused = *desired_state == AudioVoiceDesiredState::Paused;
                    self.sounds
                        .insert(AcousticKey::Voice(*handle), Told::new(descriptor, paused));
                    (Some(*handle), descriptor)
                }
                AudioProjectionOp::Update { handle, patch } => {
                    if let Some(emitter) = &patch.emitter {
                        self.attached.remove(handle);
                        if let Some(entity) = attached_to(emitter) {
                            self.attached.insert(*handle, entity);
                        }
                    }
                    let key = AcousticKey::Voice(*handle);
                    if let Some(told) = self.sounds.get_mut(&key) {
                        told.follow(&key, op, &self.entities);
                    }
                    continue;
                }
                AudioProjectionOp::VoiceControl { handle, .. } => {
                    let key = AcousticKey::Voice(*handle);
                    if let Some(told) = self.sounds.get_mut(&key) {
                        told.follow(&key, op, &self.entities);
                    }
                    continue;
                }
                AudioProjectionOp::Destroy { handle } => {
                    self.attached.remove(handle);
                    self.sounds.remove(&AcousticKey::Voice(*handle));
                    end(Sounding::Voice(*handle));
                    continue;
                }
                AudioProjectionOp::SetImpacts { sounds } => {
                    self.forget_places(true);
                    self.impacts = sounds.as_ref().map(|sounds| sounds.max_distance);
                    for (_, clip) in sounds.iter().flat_map(|sounds| &sounds.hits) {
                        self.give(&clip.identity, clips);
                    }
                    continue;
                }
                AudioProjectionOp::Impacts { places, .. } => {
                    self.touch(places);
                    continue;
                }
                AudioProjectionOp::Bangs { bangs, .. } => {
                    self.set_off(bangs);
                    continue;
                }
                AudioProjectionOp::Retire { signal_handle } => {
                    self.sounds.remove(&AcousticKey::OneShot(*signal_handle));
                    end(Sounding::OneShot(*signal_handle));
                    continue;
                }
                _ => continue,
            };
            self.give(&source.clip.identity, clips);
            if let Some(entity) = attached_to(&source.emitter) {
                if let Some(voice) = voice {
                    self.attached.insert(voice, entity);
                }
            }
        }
        send(Sound::Apply(ops.to_vec()));
    }

    /// Follows the voices' entities, and those of the sounds the world's
    /// geometry acts on, whose acoustics hear them where they are now.
    fn refresh(&mut self, entities: &impl AudioEntityPositions) {
        self.forget_places(false);
        let followed: BTreeSet<u64> = self
            .attached
            .values()
            .copied()
            .chain(
                self.sounds
                    .values()
                    .filter_map(|told| attached_to(&told.emitter)),
            )
            .collect();
        self.place(followed, entities);
    }

    fn reset(&mut self) {
        self.attached.clear();
        self.sounds.clear();
        // What the replaced sounds did is not the next owner's.
        {
            let mut link = link();
            link.played.clear();
            link.ended.clear();
            link.sounding = None;
            link.reset = link.next();
        }
        send(Sound::Reset);
    }

    fn stop_all(&mut self) {
        self.attached.clear();
        self.sounds.clear();
        send(Sound::StopAll);
    }

    /// The module keeps the last clip's bytes, so they cross again only for
    /// another clip. A clip that cannot be read fails in the module, its
    /// sound simply absent, as in one process.
    fn play_soundtrack(&mut self, identity: &str, clip: &[u8]) -> Result<(), String> {
        let kept = self.soundtrack.as_deref() == Some(identity);
        if !kept {
            self.soundtrack = Some(identity.to_owned());
        }
        send(Sound::Soundtrack((!kept).then(|| clip.to_vec())));
        Ok(())
    }

    fn stop_soundtrack(&mut self) {
        send(Sound::StopSoundtrack);
    }

    fn set_listener_pose(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
        send(Sound::Listener {
            position,
            forward,
            up,
        });
    }

    fn set_suspended(
        &mut self,
        suspended: bool,
        _clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        self.place_all([], entities);
        send(Sound::Suspended(suspended));
    }

    fn set_world_held(
        &mut self,
        held: bool,
        _clips: &impl AudioClipSource,
        entities: &impl AudioEntityPositions,
    ) {
        self.place_all([], entities);
        send(Sound::WorldHeld(held));
    }

    fn set_levels(&mut self, levels: SoundLevels) {
        send(Sound::Levels(levels));
    }

    fn set_world_rate(&mut self, rate: f64) {
        send(Sound::WorldRate(rate));
    }

    fn advance_held(&mut self, world_seconds: f64) {
        send(Sound::AdvanceHeld(world_seconds));
    }

    fn take_facts(&mut self) -> Vec<RealizedAudioFact> {
        let facts = std::mem::take(&mut link().played);
        for fact in &facts {
            match fact {
                RealizedAudioFact::OneShotCompleted { signal_handle, .. }
                | RealizedAudioFact::Diagnostic {
                    signal_handle: Some(signal_handle),
                    ..
                } => {
                    self.sounds.remove(&AcousticKey::OneShot(*signal_handle));
                }
                RealizedAudioFact::VoiceCompleted { .. } | RealizedAudioFact::Diagnostic { .. } => {
                }
            }
        }
        facts
    }

    fn retain_clips(&mut self, admitted: impl Fn(&str) -> bool) {
        self.clips.retain(|identity| {
            let kept = admitted(identity);
            if !kept {
                send(Sound::Forget(identity.clone()));
            }
            kept
        });
    }
}

impl AcousticPlayer for SoundModule {
    fn acoustic_sources(&self, entities: &impl AudioEntityPositions) -> Vec<AcousticSource> {
        let link = link();
        self.sounds
            .iter()
            .filter(|(key, told)| {
                told.acoustics == AudioAcoustics::World
                    && !told.paused
                    && !matches!(told.emitter, AudioEmitter::Global2d)
                    && told.sounding(key, &link)
            })
            .filter_map(|(key, told)| {
                let position = match &told.emitter {
                    AudioEmitter::World3d { position } => *position,
                    AudioEmitter::EntityAttached { entity, offset } => {
                        let base = entities.entity_position(*entity)?;
                        [
                            base[0] + offset[0],
                            base[1] + offset[1],
                            base[2] + offset[2],
                        ]
                    }
                    AudioEmitter::Global2d => return None,
                };
                Some(AcousticSource {
                    key: *key,
                    position,
                    max_distance: told.max_distance,
                    rolloff: told.rolloff,
                    fresh: told.fresh,
                })
            })
            .collect()
    }

    /// The module hears the sound at its emitter where no path moves it: a
    /// one-shot's entity, which nothing else follows, is told first.
    fn set_acoustics(
        &mut self,
        key: AcousticKey,
        acoustics: Option<VoiceAcoustics>,
        entities: &impl AudioEntityPositions,
    ) {
        if let Some(told) = self.sounds.get_mut(&key) {
            told.fresh = acoustics.is_none();
            if let Some(entity) = attached_to(&told.emitter) {
                self.place([entity], entities);
            }
        }
        send(Sound::Acoustics { key, acoustics });
    }

    fn set_space_reverb(&mut self, space: Option<SpaceReverb>) {
        send(Sound::SpaceReverb(space));
    }

    fn clear_acoustics(&mut self, entities: &impl AudioEntityPositions) {
        let mut followed = BTreeSet::new();
        for told in self.sounds.values_mut() {
            told.fresh = true;
            followed.extend(attached_to(&told.emitter));
        }
        self.place(followed, entities);
        send(Sound::ClearAcoustics);
    }
}

/// What the player was told since the last take (a list of
/// `rusty_web_wire::Sound`), readable until the next; 0 when there is
/// nothing.
///
/// # Safety
/// `bytes` and `len` are writable.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_sound_take(bytes: *mut *const u8, len: *mut usize) -> i32 {
    let mut link = link();
    if link.waiting.is_empty() {
        return 0;
    }
    link.taken = wire::encode(&std::mem::take(&mut link.waiting));
    link.told += 1;
    unsafe {
        *bytes = link.taken.as_ptr();
        *len = link.taken.len();
    }
    1
}

/// What the sound module played (`rusty_web_wire::Played`); none when `len`
/// is 0. The first call attaches it, and belongs before the product starts.
///
/// # Safety
/// `bytes` is `len` readable bytes.
#[no_mangle]
pub unsafe extern "C" fn rusty_web_sound_report(bytes: *const u8, len: usize) -> i32 {
    let mut link = link();
    link.attached = true;
    if len == 0 {
        return 1;
    }
    match wire::decode::<wire::Played>(unsafe { std::slice::from_raw_parts(bytes, len) }) {
        Ok(played) => {
            link.take_played(played);
            1
        }
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use render_presentation::{
        AudioAcoustics, AudioBus, AudioBusControl, AudioClipRef, AudioClock, AudioRolloff,
        AudioSourceDescriptor, AudioSourcePatch, AudioVoiceControl, AudioVoiceDesiredState,
        NoEntityPositions, PresentationOpMeta,
    };

    /// The link is the process's: one test at a time.
    static ALONE: Mutex<()> = Mutex::new(());

    const CLIP: &str = "sha256:step";

    fn emit(signal: u64) -> PresentationOp {
        emit_at(signal, AudioEmitter::Global2d)
    }

    fn emit_at(signal: u64, emitter: AudioEmitter) -> PresentationOp {
        PresentationOp::Audio {
            meta: PresentationOpMeta::new(1),
            op: AudioProjectionOp::Emit {
                signal_id: "step".into(),
                signal_handle: AudioSignalHandle::new(signal),
                descriptor: AudioSourceDescriptor {
                    clip: AudioClipRef {
                        asset: CLIP.into(),
                        identity: CLIP.into(),
                        container: Some(render_model::AudioContainer::Wave),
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
                    emitter,
                    acoustics: AudioAcoustics::Dry,
                },
            },
        }
    }

    /// What the worker reports after `told` lists, as the product reads it.
    fn heard(module: &mut SoundModule, told: u32, signal: u64, voice: u64) -> usize {
        link().take_played(wire::Played {
            told,
            sounding: None,
            facts: vec![
                RealizedAudioFact::OneShotCompleted {
                    sequence: 1,
                    signal_handle: AudioSignalHandle::new(signal),
                },
                RealizedAudioFact::VoiceCompleted {
                    sequence: 1,
                    handle: AudioHandle::new(voice),
                },
            ],
        });
        module.take_facts().len()
    }

    fn carry() {
        let mut link = link();
        link.waiting.clear();
        link.told += 1;
    }

    #[test]
    fn a_report_that_crossed_the_products_stop_is_dropped() {
        let _alone = ALONE.lock();
        let mut module = SoundModule::default();
        let told = link().told;
        assert_eq!(heard(&mut module, told, 1, 1), 2);
        let op = |op| PresentationOp::Audio {
            meta: PresentationOpMeta::new(1),
            op,
        };
        module.apply(
            &[
                op(AudioProjectionOp::Retire {
                    signal_handle: AudioSignalHandle::new(1),
                }),
                op(AudioProjectionOp::Destroy {
                    handle: AudioHandle::new(1),
                }),
            ],
            &|_: &str| None,
            &NoEntityPositions,
        );
        assert_eq!(heard(&mut module, told, 1, 1), 0, "sent before the stop");
        assert_eq!(heard(&mut module, told, 2, 2), 2, "other sounds ended");
        carry();
        assert_eq!(heard(&mut module, told, 1, 1), 0, "the stop on its way");

        // A baseline restores the voice under its own handle.
        module.reset();
        assert_eq!(heard(&mut module, told + 1, 2, 2), 0);
        carry();
        assert_eq!(heard(&mut module, told + 1, 2, 2), 0);
        assert_eq!(heard(&mut module, told + 2, 2, 2), 2, "the restored one");
    }

    /// Where things touch is heard through the geometry from the call that
    /// says so until the module lets it go, and again when it is touched anew.
    #[test]
    fn a_place_where_things_touch_sounds_through_the_geometry() {
        let _alone = ALONE.lock();
        let mut module = SoundModule::default();
        let touch = |module: &mut SoundModule, x: f32| {
            let place = ImpactPlace {
                id: 4,
                at: [x, 0.0, 0.0],
                hits: Vec::new(),
                beds: Vec::new(),
                slides: Vec::new(),
                ground: 0.0,
                crumbs: Vec::new(),
            };
            let op = PresentationOp::Audio {
                meta: PresentationOpMeta::new(1),
                op: AudioProjectionOp::Impacts {
                    seconds: 1.0 / 60.0,
                    places: vec![place],
                },
            };
            module.apply(&[op], &|_: &str| None, &NoEntityPositions);
        };
        let sources = |module: &SoundModule| -> Vec<_> {
            let sources = module.acoustic_sources(&NoEntityPositions);
            sources
                .iter()
                .map(|source| (source.position[0], source.max_distance, source.fresh))
                .collect()
        };
        let report = |sounding: &[AcousticKey]| {
            let mut link = link();
            let told = link.told;
            link.take_played(wire::Played {
                told,
                sounding: Some(sounding.to_vec()),
                facts: Vec::new(),
            });
        };
        touch(&mut module, 1.0);
        assert_eq!(sources(&module), [], "no sounds are set");
        module.impacts = Some(50.0);
        touch(&mut module, 1.0);
        assert_eq!(sources(&module), [(1.0, 50.0, true)]);
        let key = AcousticKey::Impacts(4);
        module.set_acoustics(key, Some(MUFFLED), &NoEntityPositions);
        carry();
        report(&[key]);
        touch(&mut module, 2.0);
        assert_eq!(sources(&module), [(2.0, 50.0, false)]);
        carry();
        report(&[]);
        assert_eq!(sources(&module), []);
        touch(&mut module, 3.0);
        assert_eq!(sources(&module), [(3.0, 50.0, true)]);
        module.reset();
        carry();
    }

    /// A video clip played again crosses without its bytes; another clip
    /// crosses with its own.
    #[test]
    fn a_video_clips_bytes_cross_once_until_another_clip_plays() {
        let _alone = ALONE.lock();
        link().waiting.clear();
        let mut module = SoundModule::default();
        let mut play = |identity: &str| {
            module
                .play_soundtrack(identity, identity.as_bytes())
                .unwrap();
            module.stop_soundtrack();
            std::mem::take(&mut link().waiting)
                .into_iter()
                .map(|sound| match sound {
                    Sound::Soundtrack(bytes) => format!("{:?}", bytes.map(String::from_utf8)),
                    Sound::StopSoundtrack => "stop".into(),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        assert_eq!(play("intro"), "Some(Ok(\"intro\")), stop");
        assert_eq!(play("intro"), "None, stop");
        assert_eq!(play("ending"), "Some(Ok(\"ending\")), stop");
        assert_eq!(play("intro"), "Some(Ok(\"intro\")), stop");
    }

    struct Placed(Option<[f32; 3]>);

    impl AudioEntityPositions for Placed {
        fn entity_position(&self, _entity: u64) -> Option<[f32; 3]> {
            self.0
        }
    }

    #[test]
    fn an_entity_that_is_gone_is_told_before_what_may_start_at_it() {
        let _alone = ALONE.lock();
        link().waiting.clear();
        let mut module = SoundModule::default();
        let attached = |signal| {
            emit_at(
                signal,
                AudioEmitter::EntityAttached {
                    entity: 9,
                    offset: [0.0; 3],
                },
            )
        };
        let told = || {
            std::mem::take(&mut link().waiting)
                .into_iter()
                .map(|sound| match sound {
                    Sound::Entities(moved) => format!("{moved:?}"),
                    Sound::Apply(_) => "apply".into(),
                    Sound::WorldHeld(held) => format!("held {held}"),
                    other => panic!("{other:?}"),
                })
                .collect::<Vec<_>>()
        };
        let no_clips = |_: &str| None;
        let here = Placed(Some([1.0, 0.0, 0.0]));
        module.apply(&[attached(1)], &no_clips, &here);
        assert_eq!(told(), ["[(9, Some([1.0, 0.0, 0.0]))]", "apply"]);
        module.refresh(&here);
        module.apply(&[attached(2)], &no_clips, &here);
        assert_eq!(told(), ["apply"], "still where it was told to be");

        module.refresh(&Placed(None));
        module.apply(&[attached(3)], &no_clips, &Placed(None));
        assert_eq!(told(), ["[(9, None)]", "apply"]);

        // A streamed one-shot may start again when the world goes on.
        module.apply(&[attached(4)], &no_clips, &here);
        told();
        module.set_world_held(false, &no_clips, &Placed(None));
        assert_eq!(told(), ["[(9, None)]", "held false"]);
    }

    #[test]
    fn a_clips_bytes_cross_once_until_the_engine_lets_it_go() {
        let _alone = ALONE.lock();
        let mut module = SoundModule::default();
        let bytes = |_: &str| Some(std::sync::Arc::from(&[1_u8, 2][..]));
        let mut told = |emits: &[PresentationOp], owned: bool| {
            module.apply(emits, &bytes, &NoEntityPositions);
            module.retain_clips(|_| owned);
            std::mem::take(&mut link().waiting)
                .iter()
                .filter_map(|sound| match sound {
                    Sound::Clip { .. } => Some("clip"),
                    Sound::Forget(_) => Some("forget"),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(told(&[emit(1), emit(2)], true), ["clip"]);
        assert_eq!(told(&[emit(3)], false), ["forget"]);
        assert_eq!(told(&[emit(4)], true), ["clip"]);
    }

    const RATE: u32 = 48_000;

    /// A tenth of a second of a rising ramp, mono 16-bit: a sound's moment
    /// and its place both show in the mix.
    fn ramp() -> Vec<u8> {
        let frames = RATE / 10;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + frames * 2).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend([1_u16, 1].map(u16::to_le_bytes).concat());
        bytes.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
        bytes.extend([2_u16, 16].map(u16::to_le_bytes).concat());
        bytes.extend(b"data");
        bytes.extend((frames * 2).to_le_bytes());
        for frame in 0..frames {
            bytes.extend(((frame * 12_000 / frames) as i16 + 500).to_le_bytes());
        }
        bytes
    }

    /// Where a product's entities are; some are nowhere.
    #[derive(Default)]
    struct World(BTreeMap<u64, [f32; 3]>);

    impl AudioEntityPositions for World {
        fn entity_position(&self, entity: u64) -> Option<[f32; 3]> {
            self.0.get(&entity).copied()
        }
    }

    /// The browser's mixer, in a worker that reads each list at once, beside
    /// one that the same calls are made of directly, as on a desktop.
    struct Both {
        linked: SoundModule,
        worker: rusty_web_sound::Mixer,
        direct: render_audio::AudioRealizer<render_audio::OfflineBackend>,
    }

    impl Both {
        fn new() -> Self {
            {
                let mut link = link();
                link.waiting.clear();
                link.played.clear();
                link.ended.clear();
                link.sounding = None;
                (link.told, link.reset) = (0, 0);
            }
            let settings = render_audio::OfflineBackendSettings { sample_rate: RATE };
            Self {
                linked: SoundModule::default(),
                worker: rusty_web_sound::Mixer::new(RATE).unwrap(),
                direct: render_audio::AudioRealizer::with_backend_settings(settings).unwrap(),
            }
        }

        /// What both play after a call, and what they report.
        fn agree(&mut self, world: &World, after: &str) -> Vec<RealizedAudioFact> {
            self.linked.refresh(world);
            self.direct.refresh(world);
            let told = std::mem::take(&mut link().waiting);
            link().told += 1;
            self.worker.tell(&wire::encode(&told)).unwrap();
            // The worker reports after every block it mixes, as its page
            // asks: what it last reported is refreshed before the next.
            let before = self.worker.played();
            if !before.is_empty() {
                link().take_played(wire::decode(&before).unwrap());
            }
            let frames = RATE as usize / 100;
            let heard = self.worker.mix(frames);
            let expected = self.direct.backend_mut().render(frames);
            let apart = heard.iter().zip(&expected).map(|(a, b)| (a - b).abs());
            assert!(apart.fold(0.0, f32::max) < 1e-4, "the mixes part {after}");
            self.direct.refresh(world);
            let expected = self.direct.take_facts();
            let played = self.worker.played();
            if !played.is_empty() {
                link().take_played(wire::decode(&played).unwrap());
            }
            let facts = self.linked.take_facts();
            assert_eq!(facts, expected, "{after}");
            facts
        }
    }

    fn at(entity: u64) -> AudioEmitter {
        AudioEmitter::EntityAttached {
            entity,
            offset: [0.0, 0.5, 0.0],
        }
    }

    fn voice(emitter: AudioEmitter) -> AudioSourceDescriptor {
        let PresentationOp::Audio { op, .. } = emit_at(0, emitter) else {
            unreachable!()
        };
        let AudioProjectionOp::Emit { mut descriptor, .. } = op else {
            unreachable!()
        };
        descriptor.spatial_blend = 1.0;
        descriptor.looping = true;
        descriptor
    }

    fn audio(op: AudioProjectionOp) -> PresentationOp {
        PresentationOp::Audio {
            meta: PresentationOpMeta::new(1),
            op,
        }
    }

    fn moved_to(voice: u64, emitter: AudioEmitter) -> PresentationOp {
        audio(AudioProjectionOp::Update {
            handle: AudioHandle::new(voice),
            patch: AudioSourcePatch {
                emitter: Some(emitter),
                ..AudioSourcePatch::default()
            },
        })
    }

    #[test]
    fn a_voice_moved_twice_in_one_call_plays_on_at_the_second() {
        let _alone = ALONE.lock();
        let ramp: std::sync::Arc<[u8]> = ramp().into();
        let clips = |_: &str| Some(ramp.clone());
        let place = |entity| (entity, [entity as f32, 0.0, 0.0]);
        let world = World([1, 2, 3].map(place).into());
        let mut both = Both::new();
        let create = audio(AudioProjectionOp::Create {
            handle: AudioHandle::new(1),
            descriptor: voice(at(1)),
        });
        for ops in [vec![create], vec![moved_to(1, at(2)), moved_to(1, at(3))]] {
            both.linked.apply(&ops, &clips, &world);
            both.direct.apply(&ops, &clips, &world);
            assert_eq!(both.agree(&world, "after a move"), []);
        }
        let heard = both.worker.mix(RATE as usize / 4);
        assert!(heard.iter().any(|sample| sample.abs() > 0.01));
    }

    /// Whatever a product does with its sounds and its entities, in whatever
    /// order, the link changes nothing about it.
    #[test]
    fn the_link_plays_and_reports_what_direct_calls_would() {
        let _alone = ALONE.lock();
        let ramp: std::sync::Arc<[u8]> = ramp().into();
        let clips = |_: &str| Some(ramp.clone());
        let mut state = 11_824_u64;
        let mut pick = |choices: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % choices
        };
        let mut reported = 0;
        let mut heard_through = 0;
        let mut confirmed = 0;
        for product in 0..12 {
            let mut both = Both::new();
            let mut world = World::default();
            let [mut suspended, mut held] = [false; 2];
            let mut sounds = 4;
            for step in 0..40 {
                for entity in 0..4 {
                    match pick(6) {
                        0 => drop(world.0.remove(&entity)),
                        1 | 2 => {
                            let place = [pick(9) as f32 - 4.0, 0.0, pick(9) as f32 - 4.0];
                            world.0.insert(entity, place);
                        }
                        _ => {}
                    }
                }
                let after = format!("in product {product} at step {step}");
                match pick(12) {
                    0 => {
                        suspended = !suspended;
                        both.linked.set_suspended(suspended, &clips, &world);
                        both.direct.set_suspended(suspended, &clips, &world);
                    }
                    1 | 2 => {
                        held = !held;
                        both.linked.set_world_held(held, &clips, &world);
                        both.direct.set_world_held(held, &clips, &world);
                    }
                    3 => {
                        both.linked.reset();
                        both.direct.reset();
                    }
                    _ => {}
                }
                let mut ops = Vec::new();
                for _ in 0..pick(5) {
                    let emitter = match pick(5) {
                        0 => AudioEmitter::Global2d,
                        _ => at(pick(4)),
                    };
                    let mut descriptor = voice(emitter.clone());
                    descriptor.looping = pick(2) == 0;
                    if pick(2) == 0 {
                        descriptor.acoustics = AudioAcoustics::World;
                    }
                    // As the Engine does, each sound has a handle of its own.
                    let recent = AudioHandle::new(sounds - pick(4));
                    let op = match pick(10) {
                        0 | 1 => {
                            sounds += 1;
                            descriptor.looping = false;
                            AudioProjectionOp::Emit {
                                signal_id: "step".into(),
                                signal_handle: AudioSignalHandle::new(sounds),
                                descriptor,
                            }
                        }
                        2 => {
                            sounds += 1;
                            AudioProjectionOp::Create {
                                handle: AudioHandle::new(sounds),
                                descriptor,
                            }
                        }
                        3 => {
                            sounds += 1;
                            AudioProjectionOp::Restore {
                                handle: AudioHandle::new(sounds),
                                descriptor,
                                desired_state: [
                                    AudioVoiceDesiredState::Playing,
                                    AudioVoiceDesiredState::Paused,
                                ][pick(2) as usize],
                                cursor_seconds: 0.1,
                            }
                        }
                        4 | 5 => AudioProjectionOp::Update {
                            handle: recent,
                            patch: AudioSourcePatch {
                                emitter: Some(emitter),
                                ..AudioSourcePatch::default()
                            },
                        },
                        6 => AudioProjectionOp::Update {
                            handle: recent,
                            patch: AudioSourcePatch {
                                max_distance: [None, Some(5.0 + pick(9) as f32)][pick(2) as usize],
                                rolloff: [
                                    None,
                                    Some(AudioRolloff::Linear),
                                    Some(AudioRolloff::LinearDecibels),
                                ][pick(3) as usize],
                                volume: Some(pick(4) as f32 / 4.0),
                                acoustics: [
                                    None,
                                    Some(AudioAcoustics::World),
                                    Some(AudioAcoustics::Dry),
                                ][pick(3) as usize],
                                ..AudioSourcePatch::default()
                            },
                        },
                        7 => AudioProjectionOp::Destroy { handle: recent },
                        8 => AudioProjectionOp::BusControl {
                            bus: AudioBus::Sfx,
                            control: [
                                AudioBusControl::SetClock {
                                    clock: [AudioClock::Host, AudioClock::World][pick(2) as usize],
                                },
                                AudioBusControl::SetLowPass {
                                    low_pass_hz: [500.0, 20_000.0][pick(2) as usize],
                                    seconds: pick(3) as f32 / 10.0,
                                },
                            ][pick(2) as usize],
                        },
                        _ => AudioProjectionOp::VoiceControl {
                            handle: recent,
                            control: [
                                AudioVoiceControl::Pause,
                                AudioVoiceControl::Resume,
                                AudioVoiceControl::Retrigger,
                            ][pick(3) as usize],
                        },
                    };
                    ops.push(audio(op));
                }
                both.linked.apply(&ops, &clips, &world);
                both.direct.apply(&ops, &clips, &world);
                both.linked.refresh(&world);
                both.direct.refresh(&world);
                // The runtime hears its sounds through the world's geometry
                // as it asks each player which there are.
                match pick(4) {
                    0 => {
                        both.linked.clear_acoustics(&world);
                        both.direct.clear_acoustics(&world);
                    }
                    1 | 2 => {
                        let linked = both.linked.acoustic_sources(&world);
                        let direct = both.direct.acoustic_sources(&world);
                        // The module may still be asked of a sound the
                        // worker finished before its report came back.
                        for source in &direct {
                            assert!(linked.contains(source), "{source:?} {after}");
                        }
                        let space = (pick(2) == 0).then(|| SpaceReverb {
                            send: pick(5) as f32 / 5.0,
                            feedback: 0.5 + pick(4) as f64 / 10.0,
                        });
                        both.linked.set_space_reverb(space);
                        both.direct.set_space_reverb(space);
                        let heard = |source: &AcousticSource| {
                            let [x, y, z] = source.position;
                            let solid = (x + z).rem_euclid(3.0);
                            VoiceAcoustics {
                                heard_at: (solid > 2.0).then_some([z, y + 1.0, x]),
                                transmission: 1.0 - solid / 4.0,
                                low_pass_hz: (solid > 1.0).then_some(400.0 * solid),
                            }
                        };
                        heard_through += direct.len();
                        for source in linked {
                            both.linked
                                .set_acoustics(source.key, Some(heard(&source)), &world);
                        }
                        for source in direct {
                            both.direct
                                .set_acoustics(source.key, Some(heard(&source)), &world);
                        }
                    }
                    _ => {}
                }
                // A page may carry several calls across at once.
                if pick(3) > 0 {
                    reported += both.agree(&world, &after).len();
                    // Once the worker has reported on every list, the module
                    // answers what a direct player would.
                    if link().sounding.is_some() {
                        let keys = |sources: Vec<AcousticSource>| -> Vec<AcousticKey> {
                            sources.into_iter().map(|source| source.key).collect()
                        };
                        assert_eq!(
                            keys(both.linked.acoustic_sources(&world)),
                            keys(both.direct.acoustic_sources(&world)),
                            "{after}"
                        );
                        confirmed += 1;
                    }
                }
            }
        }
        assert!(reported > 100, "{reported} reports: sounds end and fail");
        assert!(
            heard_through > 100,
            "{heard_through} sounds heard through geometry"
        );
        assert!(confirmed > 100, "{confirmed} reports of what sounds");
    }

    /// The worker's report on what it has sounding, as the page carries it.
    fn report(both: &mut Both) {
        let played = both.worker.played();
        if !played.is_empty() {
            link().take_played(wire::decode(&played).unwrap());
        }
        both.linked.take_facts();
    }

    /// Carries what the module was told across, as the page does.
    fn carry_to(both: &mut Both) {
        let told = std::mem::take(&mut link().waiting);
        link().told += 1;
        both.worker.tell(&wire::encode(&told)).unwrap();
    }

    fn keys(module: &SoundModule, world: &World) -> Vec<AcousticKey> {
        module
            .acoustic_sources(world)
            .into_iter()
            .map(|source| source.key)
            .collect()
    }

    fn acoustic(emitter: AudioEmitter, looping: bool) -> AudioSourceDescriptor {
        let mut descriptor = voice(emitter);
        descriptor.acoustics = AudioAcoustics::World;
        descriptor.looping = looping;
        descriptor
    }

    const MUFFLED: VoiceAcoustics = VoiceAcoustics {
        heard_at: None,
        transmission: 0.5,
        low_pass_hz: Some(800.0),
    };

    /// A voice that ended in the worker and was started again before the
    /// worker's report of its end came back is heard through the geometry
    /// as it plays on.
    #[test]
    fn a_voice_started_again_across_the_report_of_its_end_keeps_its_acoustics() {
        let _alone = ALONE.lock();
        let ramp: std::sync::Arc<[u8]> = ramp().into();
        let clips = |_: &str| Some(ramp.clone());
        let world = World::default();
        let mut both = Both::new();
        let key = AcousticKey::Voice(AudioHandle::new(1));
        let create = audio(AudioProjectionOp::Create {
            handle: AudioHandle::new(1),
            descriptor: acoustic(
                AudioEmitter::World3d {
                    position: [2.0, 0.0, 0.0],
                },
                false,
            ),
        });
        both.linked.apply(&[create], &clips, &world);
        both.linked.set_acoustics(key, Some(MUFFLED), &world);
        carry_to(&mut both);
        // The ramp ends in the worker; its report is on its way.
        both.worker.mix(RATE as usize / 4);
        let ended = both.worker.played();
        assert!(!ended.is_empty());
        let retrigger = audio(AudioProjectionOp::VoiceControl {
            handle: AudioHandle::new(1),
            control: AudioVoiceControl::Retrigger,
        });
        both.linked.apply(&[retrigger], &clips, &world);
        carry_to(&mut both);
        link().take_played(wire::decode(&ended).unwrap());
        let facts = both.linked.take_facts();
        assert!(matches!(
            facts[..],
            [RealizedAudioFact::VoiceCompleted { .. }]
        ));
        assert_eq!(keys(&both.linked, &world), [key], "playing again");
        // The worker's own report, after it started it again, agrees.
        both.linked.set_acoustics(key, Some(MUFFLED), &world);
        carry_to(&mut both);
        report(&mut both);
        assert_eq!(keys(&both.linked, &world), [key], "as the worker reports");
    }

    /// A voice whose entity was nowhere when it was to start never started
    /// in the worker: it is not heard through the geometry once the entity
    /// is somewhere, and a sound that does start there is.
    #[test]
    fn a_voice_that_failed_to_start_takes_no_part_in_acoustics() {
        let _alone = ALONE.lock();
        let ramp: std::sync::Arc<[u8]> = ramp().into();
        let clips = |_: &str| Some(ramp.clone());
        let mut world = World::default();
        let mut both = Both::new();
        let create = |handle| {
            audio(AudioProjectionOp::Create {
                handle: AudioHandle::new(handle),
                descriptor: acoustic(at(7), true),
            })
        };
        both.linked.apply(&[create(1)], &clips, &world);
        both.linked.set_space_reverb(None);
        carry_to(&mut both);
        report(&mut both);
        world.0.insert(7, [3.0, 0.0, 0.0]);
        both.linked.refresh(&world);
        // Its entity arriving is the worker's to hear of before it says.
        carry_to(&mut both);
        report(&mut both);
        assert_eq!(keys(&both.linked, &world), [], "it never started");
        let louder = audio(AudioProjectionOp::Update {
            handle: AudioHandle::new(1),
            patch: AudioSourcePatch {
                volume: Some(0.5),
                ..AudioSourcePatch::default()
            },
        });
        let aside = audio(AudioProjectionOp::Update {
            handle: AudioHandle::new(1),
            patch: AudioSourcePatch {
                emitter: Some(AudioEmitter::EntityAttached {
                    entity: 7,
                    offset: [1.0, 0.0, 0.0],
                }),
                ..AudioSourcePatch::default()
            },
        });
        for update in [louder, aside] {
            both.linked.apply(&[update], &clips, &world);
            both.linked.refresh(&world);
            assert_eq!(keys(&both.linked, &world), [], "an update starts nothing");
        }
        both.linked.apply(&[create(2)], &clips, &world);
        let started = AcousticKey::Voice(AudioHandle::new(2));
        assert_eq!(keys(&both.linked, &world), [started], "heard as it starts");
        carry_to(&mut both);
        report(&mut both);
        assert_eq!(keys(&both.linked, &world), [started], "and it plays");
    }

    /// A paused voice given a new rolloff resumes on a new track, with no
    /// acoustics set: it is heard through the geometry as it resumes.
    #[test]
    fn a_voice_resumed_on_a_new_track_is_heard_through_the_geometry_again() {
        let _alone = ALONE.lock();
        let ramp: std::sync::Arc<[u8]> = ramp().into();
        let clips = |_: &str| Some(ramp.clone());
        let world = World::default();
        let mut both = Both::new();
        let key = AcousticKey::Voice(AudioHandle::new(1));
        let handle = AudioHandle::new(1);
        let create = audio(AudioProjectionOp::Create {
            handle,
            descriptor: acoustic(
                AudioEmitter::World3d {
                    position: [2.0, 0.0, 0.0],
                },
                true,
            ),
        });
        let control = |control| audio(AudioProjectionOp::VoiceControl { handle, control });
        let rolloff = audio(AudioProjectionOp::Update {
            handle,
            patch: AudioSourcePatch {
                rolloff: Some(AudioRolloff::LinearDecibels),
                ..AudioSourcePatch::default()
            },
        });
        let fresh = |player: &dyn Fn() -> Vec<AcousticSource>| -> Vec<(AcousticKey, bool)> {
            player()
                .into_iter()
                .map(|source| (source.key, source.fresh))
                .collect()
        };
        both.linked
            .apply(std::slice::from_ref(&create), &clips, &world);
        both.direct.apply(&[create], &clips, &world);
        both.linked.set_acoustics(key, Some(MUFFLED), &world);
        both.direct.set_acoustics(key, Some(MUFFLED), &world);
        let ops = [control(AudioVoiceControl::Pause), rolloff];
        both.linked.apply(&ops, &clips, &world);
        both.direct.apply(&ops, &clips, &world);
        let resume = [control(AudioVoiceControl::Resume)];
        both.linked.apply(&resume, &clips, &world);
        both.direct.apply(&resume, &clips, &world);
        assert_eq!(
            fresh(&|| both.direct.acoustic_sources(&world)),
            [(key, true)]
        );
        assert_eq!(
            fresh(&|| both.linked.acoustic_sources(&world)),
            [(key, true)],
            "resumed with none set"
        );
        both.linked.set_acoustics(key, Some(MUFFLED), &world);
        both.direct.set_acoustics(key, Some(MUFFLED), &world);
        both.agree(&world, "muffled as it resumes");
        // A new rolloff while it plays carries its acoustics over.
        let rolloff = [audio(AudioProjectionOp::Update {
            handle,
            patch: AudioSourcePatch {
                rolloff: Some(AudioRolloff::Linear),
                ..AudioSourcePatch::default()
            },
        })];
        both.linked.apply(&rolloff, &clips, &world);
        both.direct.apply(&rolloff, &clips, &world);
        assert_eq!(
            fresh(&|| both.direct.acoustic_sources(&world)),
            [(key, false)]
        );
        assert_eq!(
            fresh(&|| both.linked.acoustic_sources(&world)),
            [(key, false)]
        );
        both.agree(&world, "still muffled");
    }
}
