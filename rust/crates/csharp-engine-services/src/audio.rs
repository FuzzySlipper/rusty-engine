use runtime_diagnostics::RuntimeDiagnosticsSink;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::c_void,
};

use csharp_engine_abi::*;
use render_model::RenderAssetKind;
use render_presentation::{
    AudioBus, AudioBusControl, AudioClock, AudioEmitter, AudioHandle,
    AudioProjectionDiagnosticCode, AudioProjectionOp, AudioProjector, AudioRolloff,
    AudioSourceDescriptor, AudioVoiceControl, AudioVoiceDesiredState, PresentationAssetLookup,
    PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};

#[cfg(test)]
use render_presentation::MAX_AUDIO_DIAGNOSTICS;

use crate::{
    composition::{borrowed_slice, borrowed_utf8, ABI_OK},
    content::{ContentIdentity, RetainedContent, RuntimeContentBridge},
    render_resources::CsharpRenderResource,
    CsharpEngineServicesError,
};

/// A clip's content-relative path, body and content identity.
type ClipSource = (String, crate::ContentBytes, ContentIdentity);

#[derive(Clone)]
struct AudioClip {
    asset: String,
    content_hash: String,
    /// What the clip's extension declares; `None` for an extension the
    /// Engine does not name, which plays if render-audio's decoder reads it.
    container: Option<render_model::AudioContainer>,
    duration_seconds: Option<f64>,
    resource: CsharpRenderResource,
    /// Every successful clip admission acquires one product owner. A shared
    /// native handle remains valid until all callers release it.
    owners: u32,
}

/// The hex SHA-256 digest an admitted clip's content hash names.
/// The live clips' presentation assets, from the digest index: a clip's
/// asset is `audio/<digest>`.
struct ClipAssets<'a>(&'a BTreeMap<String, u64>);

impl PresentationAssetLookup for ClipAssets<'_> {
    fn presentation_asset_kind(&self, id: &str) -> Option<RenderAssetKind> {
        let digest = id.strip_prefix("audio/")?;
        self.0
            .contains_key(digest)
            .then_some(RenderAssetKind::Audio)
    }
}

fn clip_digest(content_hash: &str) -> String {
    render_model::content_name(content_hash).to_owned()
}

/// One more (`add`) or one fewer user of `clip`.
fn count_clip_user(users: &mut BTreeMap<u64, u32>, clip: u64, add: bool) {
    if add {
        *users.entry(clip).or_default() += 1;
    } else if let Some(count) = users.get_mut(&clip) {
        *count -= 1;
        if *count == 0 {
            users.remove(&clip);
        }
    }
}

#[derive(Clone, Default)]
struct AudioState {
    projector: AudioProjector,
    clips: BTreeMap<u64, AudioClip>,
    /// Each clip by the hex SHA-256 digest of its body, which names both its
    /// content hash (`sha256:<digest>`) and its resource identity
    /// (`audio-resource/<digest>`).
    digests: BTreeMap<String, u64>,
    voices: BTreeMap<u64, AudioHandle>,
    voice_clips: BTreeMap<u64, u64>,
    one_shot_clips: BTreeMap<u64, u64>,
    /// Retained voices and pending one-shots playing each clip, with how
    /// many of each.
    clip_voices: BTreeMap<u64, u32>,
    clip_one_shots: BTreeMap<u64, u32>,
    /// A realization feedback overflow loses one or more terminal identities.
    /// Pending one-shots remain protected until an owner reset cancels them.
    one_shot_feedback_lost: bool,
    next_clip: u64,
    next_voice: u64,
    next_signal: u64,
    /// The spatial session whose geometry acts on spatial sources, and how
    /// much reverb its spaces add.
    acoustic_space: Option<AcousticSpace>,
}

/// The spatial session the listener and spatial sources are in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AcousticSpace {
    pub(crate) session: u64,
    pub(crate) reverb_level: f32,
}

impl AudioState {
    fn release_voice_clip(&mut self, voice: u64) {
        if let Some(clip) = self.voice_clips.remove(&voice) {
            count_clip_user(&mut self.clip_voices, clip, false);
        }
    }

    fn end_one_shot(&mut self, signal: u64) {
        if let Some(clip) = self.one_shot_clips.remove(&signal) {
            count_clip_user(&mut self.clip_one_shots, clip, false);
        }
    }

    fn clear_one_shots(&mut self) {
        self.one_shot_clips.clear();
        self.clip_one_shots.clear();
    }
}

/// Copied audio output realization feedback. Kept separate from the
/// projector state so C# can distinguish desired presentation from what the
/// audio device actually completed or diagnosed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioRealizationFact {
    NaturalCompletionOneShot {
        fact_id: u64,
        sequence: u32,
        signal_handle: u64,
    },
    NaturalCompletionRetainedVoice {
        fact_id: u64,
        sequence: u32,
        voice_handle: u64,
    },
    Diagnostic {
        fact_id: u64,
        code: NativeAudioDiagnosticCode,
        sequence: u32,
        signal_handle: Option<u64>,
        voice_handle: Option<u64>,
    },
}

impl AudioRealizationFact {
    pub const fn fact_id(&self) -> u64 {
        match self {
            Self::NaturalCompletionOneShot { fact_id, .. }
            | Self::NaturalCompletionRetainedVoice { fact_id, .. }
            | Self::Diagnostic { fact_id, .. } => *fact_id,
        }
    }

    fn native(&self) -> NativeAudioRealizationFact {
        match *self {
            Self::NaturalCompletionOneShot {
                fact_id,
                sequence,
                signal_handle,
            } => NativeAudioRealizationFact {
                kind: NativeAudioRealizationFactKind::NaturalCompletionOneShot,
                fact_id,
                sequence,
                signal_handle,
                voice_value: 0,
                code: NativeAudioDiagnosticCode::None,
            },
            Self::NaturalCompletionRetainedVoice {
                fact_id,
                sequence,
                voice_handle,
            } => NativeAudioRealizationFact {
                kind: NativeAudioRealizationFactKind::NaturalCompletionRetainedVoice,
                fact_id,
                sequence,
                signal_handle: 0,
                voice_value: voice_handle,
                code: NativeAudioDiagnosticCode::None,
            },
            Self::Diagnostic {
                fact_id,
                code,
                sequence,
                signal_handle,
                voice_handle,
            } => NativeAudioRealizationFact {
                kind: NativeAudioRealizationFactKind::Diagnostic,
                fact_id,
                sequence,
                signal_handle: signal_handle.unwrap_or(0),
                voice_value: voice_handle.unwrap_or(0),
                code,
            },
        }
    }
}

pub(crate) struct RuntimeAudioCall {
    state: AudioState,
    pub(crate) frame: Option<render_presentation::PresentationFrameDiff>,
}

/// Engine-owned audio admission and projector bridge. WAV resources are
/// admitted from immutable Engine content and realized only by the product
/// runtime's audio output; post-Create admission retains the selected body in this owner.
pub(crate) struct RuntimeAudioBridge {
    state: AudioState,
    content_resources: BTreeMap<String, crate::ContentBytes>,
    staged: Option<RuntimeAudioCall>,
    operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    realized_facts: VecDeque<AudioRealizationFact>,
    renderer_evicted_fact_count: u64,
    local_evicted_fact_count: u64,
    accepted_through_fact_id: Option<u64>,
    diagnostics_sink: Option<RuntimeDiagnosticsSink>,
    reported_recoverable_codes: BTreeSet<&'static str>,
    content: Option<*const RuntimeContentBridge>,
    /// The spatial sessions' collision, which acoustics read.
    collision: Option<crate::spatial::SpatialCollisionSource>,
    /// Backing of the latest borrowed Audio result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
}

impl RuntimeAudioBridge {
    pub(crate) fn new(content_resources: BTreeMap<String, crate::ContentBytes>) -> Self {
        Self {
            state: AudioState {
                projector: AudioProjector::default(),
                clips: BTreeMap::new(),
                digests: BTreeMap::new(),
                voices: BTreeMap::new(),
                voice_clips: BTreeMap::new(),
                one_shot_clips: BTreeMap::new(),
                clip_voices: BTreeMap::new(),
                clip_one_shots: BTreeMap::new(),
                one_shot_feedback_lost: false,
                next_clip: 1,
                next_voice: 1,
                next_signal: 1,
                acoustic_space: None,
            },
            content_resources,
            staged: None,
            operation_diagnostics: Default::default(),
            realized_facts: VecDeque::new(),
            renderer_evicted_fact_count: 0,
            local_evicted_fact_count: 0,
            accepted_through_fact_id: None,
            diagnostics_sink: None,
            reported_recoverable_codes: BTreeSet::new(),
            content: None,
            collision: None,
            borrowed: Default::default(),
        }
    }

    /// Composition supplies the stable boxed content owner. Audio retains
    /// copied resource bytes and never borrows through this pointer.
    pub(crate) fn bind_content(&mut self, content: &RuntimeContentBridge) {
        self.content = Some(content as *const RuntimeContentBridge);
    }

    /// Replaces or incrementally admits the audio output's realization facts
    /// (the product runtime's `render-audio` device) between C# calls.
    /// Monotonic fact ids make retries harmless; the copied FIFO stays bounded
    /// independently of the reporter's own eviction count.
    pub(crate) fn ingest_realized_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = AudioRealizationFact>,
    ) -> Result<(), CsharpEngineServicesError> {
        if replace_owner {
            self.realized_facts.clear();
            self.renderer_evicted_fact_count = evicted_fact_count;
            self.local_evicted_fact_count = 0;
            self.accepted_through_fact_id = None;
            // Historical one-shots are not replayed into a fresh host, so
            // their resources no longer have an active realization owner.
            self.state.clear_one_shots();
            self.state.one_shot_feedback_lost = false;
        } else if evicted_fact_count > self.renderer_evicted_fact_count {
            self.renderer_evicted_fact_count = evicted_fact_count;
            self.state.one_shot_feedback_lost = !self.state.one_shot_clips.is_empty();
        }
        for fact in facts {
            if self
                .accepted_through_fact_id
                .is_some_and(|last| fact.fact_id() <= last)
            {
                continue;
            }
            if self.realized_facts.len() == 128 {
                self.realized_facts.pop_front();
                self.local_evicted_fact_count = self.local_evicted_fact_count.saturating_add(1);
            }
            match &fact {
                AudioRealizationFact::NaturalCompletionOneShot { signal_handle, .. }
                | AudioRealizationFact::Diagnostic {
                    signal_handle: Some(signal_handle),
                    ..
                } => {
                    self.state.end_one_shot(*signal_handle);
                }
                _ => {}
            }
            let fact_id = fact.fact_id();
            self.realized_facts.push_back(fact);
            self.accepted_through_fact_id = Some(fact_id);
        }
        Ok(())
    }

    pub(crate) fn reset_realized_feedback(&mut self) {
        self.realized_facts.clear();
        self.renderer_evicted_fact_count = 0;
        self.local_evicted_fact_count = 0;
        self.accepted_through_fact_id = None;
        // An exact runtime binding reset also resets the audio feedback owner,
        // cancelling active one-shots before the next feedback owner starts.
        self.state.clear_one_shots();
        self.state.one_shot_feedback_lost = false;
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.diagnostics_sink = Some(sink);
    }

    pub(crate) fn begin_call(&mut self) {
        // The call owns the state until it finishes; nothing is copied.
        self.staged = Some(RuntimeAudioCall {
            state: std::mem::take(&mut self.state),
            frame: None,
        });
    }

    /// Advances retained playback by the update interval the runtime
    /// admitted: `World` buses by its world seconds, `Host` buses by its
    /// host seconds.
    pub(crate) fn advance_elapsed(&mut self, world_seconds: f64, host_seconds: f64) {
        if let Some(staged) = self.staged.as_mut() {
            staged
                .state
                .projector
                .advance_elapsed(world_seconds, host_seconds);
        }
    }

    pub(crate) fn take_staged_call(
        &mut self,
    ) -> Result<RuntimeAudioCall, CsharpEngineServicesError> {
        self.staged.take().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })
    }

    pub(crate) fn commit(&mut self, call: RuntimeAudioCall) {
        self.state = call.state;
    }

    /// Ends the open call, keeping its state.
    #[cfg(test)]
    pub(crate) fn end_call(&mut self) {
        let call = self.take_staged_call().expect("an open audio call");
        self.commit(call);
    }
    pub(crate) fn seal_resource_selection(&mut self) {
        self.content_resources.clear();
    }

    pub(crate) fn render_resources(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        self.state.clips.values().map(|clip| &clip.resource)
    }

    /// The admitted clip with this content hash.
    pub(crate) fn clip_by_content_hash(&self, content_hash: &str) -> Option<&CsharpRenderResource> {
        self.clip_by_digest(render_model::content_name(content_hash))
    }

    /// The admitted clip with this resource identity.
    pub(crate) fn clip_by_identity(&self, identity: &str) -> Option<&CsharpRenderResource> {
        self.clip_by_digest(identity.strip_prefix("audio-resource/")?)
    }

    fn clip_by_digest(&self, digest: &str) -> Option<&CsharpRenderResource> {
        let handle = self.state.digests.get(digest)?;
        Some(&self.state.clips.get(handle)?.resource)
    }

    /// Reconstructs the retained audio intent on a fresh realization. This
    /// copies only voices and closed-bus state: historical one-shot signals
    /// and realization feedback intentionally never cross a baseline.
    ///
    /// A baseline uses the Engine cursor and desired state. Historical
    /// one-shots and realization feedback remain outside it.
    pub(crate) fn snapshot_frame(&self) -> PresentationFrameDiff {
        Self::snapshot_frame_for_state(&self.state)
    }

    fn snapshot_frame_for_state(state: &AudioState) -> PresentationFrameDiff {
        #[cfg(test)]
        crate::appearance::MEDIA_SNAPSHOT_READS.with(|count| count.set(count.get() + 1));
        let mut ops = Vec::new();
        for voice in state.projector.active_voices() {
            ops.push(PresentationOp::Audio {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: AudioProjectionOp::Restore {
                    handle: voice.handle,
                    descriptor: voice.descriptor,
                    desired_state: voice.desired_state,
                    cursor_seconds: voice.cursor_seconds,
                },
            });
        }
        for bus in state.projector.buses() {
            ops.push(PresentationOp::Audio {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: AudioProjectionOp::BusControl {
                    bus: bus.bus,
                    control: AudioBusControl::SetVolume { volume: bus.volume },
                },
            });
            ops.push(PresentationOp::Audio {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: AudioProjectionOp::BusControl {
                    bus: bus.bus,
                    control: AudioBusControl::SetMuted { muted: bus.muted },
                },
            });
            ops.push(PresentationOp::Audio {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: AudioProjectionOp::BusControl {
                    bus: bus.bus,
                    control: AudioBusControl::SetClock { clock: bus.clock },
                },
            });
        }
        PresentationFrameDiff::from_ops(ops)
    }

    fn staged_mut(&mut self) -> Result<&mut RuntimeAudioCall, CsharpEngineServicesError> {
        self.staged.as_mut().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })
    }

    #[cfg(test)]
    fn staged_ref(&self) -> Result<&RuntimeAudioCall, CsharpEngineServicesError> {
        self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })
    }

    fn optional_preload_receipt(
        outcome: NativeAudioOptionalPreloadOutcome,
        clip: NativeAudioClipHandle,
    ) -> Result<NativeAudioOptionalPreloadReceipt, CsharpEngineServicesError> {
        Ok(NativeAudioOptionalPreloadReceipt { outcome, clip })
    }

    fn report_optional_preload_skip(&mut self, code: &'static str, message: &'static str) {
        if let Some(sink) = self.diagnostics_sink.as_ref() {
            crate::diagnostics::publish_recoverable_once(
                sink,
                &mut self.reported_recoverable_codes,
                "audio",
                code,
                message,
            );
        }
    }

    fn clip_source_from_retained(
        &self,
        content: RetainedContent,
    ) -> Result<ClipSource, CsharpEngineServicesError> {
        if content.path.is_empty() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_AUDIO_RESOURCE_PATH",
                "audio content reference has no canonical path",
            ));
        }
        Ok((content.path, content.bytes, content.identity))
    }

    fn clip_source_from_path(
        &self,
        relative_path: &str,
    ) -> Result<ClipSource, CsharpEngineServicesError> {
        let retained = self
            .content
            .and_then(|content| unsafe { content.as_ref() })
            .and_then(|content| content.retained_path(relative_path))
            .map(|content| self.clip_source_from_retained(content))
            .transpose()?
            .or_else(|| {
                self.content_resources
                    .get(relative_path)
                    .cloned()
                    .map(|bytes| (relative_path.to_owned(), bytes, ContentIdentity::default()))
            });
        retained.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_RESOURCE_UNKNOWN",
                format!("product content has no audio resource `{relative_path}`"),
            )
        })
    }

    fn clip_source_from_reference(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Result<ClipSource, CsharpEngineServicesError> {
        let content = self
            .content
            .and_then(|content| unsafe { content.as_ref() })
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_AUDIO_CONTENT",
                    "audio content references are not composed",
                )
            })?
            .retained_content(reference)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_AUDIO_CONTENT",
                    "audio content reference is not retained",
                )
            })?;
        self.clip_source_from_retained(content)
    }

    fn acquire_existing_clip(
        &mut self,
        resource_identity: &str,
    ) -> Result<Option<NativeAudioClipHandle>, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let Some(handle) = resource_identity
            .strip_prefix("audio-resource/")
            .and_then(|digest| staged.state.digests.get(digest))
            .copied()
        else {
            return Ok(None);
        };
        let clip = staged
            .state
            .clips
            .get_mut(&handle)
            .expect("an indexed clip is live");
        clip.owners = clip.owners.checked_add(1).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CLIP_OWNERS",
                "audio clip owner count exhausted",
            )
        })?;
        Ok(Some(NativeAudioClipHandle { value: handle }))
    }

    /// Admits a clip under its content identity, or acquires the live clip
    /// with that identity; the body is neither hashed again nor copied.
    fn admit_clip(
        &mut self,
        (relative_path, bytes, identity): ClipSource,
    ) -> Result<NativeAudioClipHandle, CsharpEngineServicesError> {
        let content_hash = identity.content_hash(&bytes);
        let resource = CsharpRenderResource::admit_audio(
            format!("content/{relative_path}"),
            bytes,
            content_hash,
        );
        if let Some(handle) = self.acquire_existing_clip(resource.identity())? {
            return Ok(handle);
        }
        let container = render_model::AudioContainer::from_path(resource.path());
        let duration_seconds = (container == Some(render_model::AudioContainer::Wave))
            .then(|| wav_duration_seconds(resource.bytes()))
            .flatten();
        let content_hash = resource.content_hash().to_owned();
        let asset = format!("audio/{}", render_model::content_name(&content_hash));
        let staged = self.staged_mut()?;
        let handle = staged.state.next_clip;
        staged.state.next_clip = handle + 1;
        staged
            .state
            .digests
            .insert(clip_digest(&content_hash), handle);
        staged.state.clips.insert(
            handle,
            AudioClip {
                asset,
                content_hash,
                container,
                duration_seconds,
                resource,
                owners: 1,
            },
        );
        Ok(NativeAudioClipHandle { value: handle })
    }

    fn open_clip(
        &mut self,
        request: &NativeAudioClipRequest,
    ) -> Result<NativeAudioClipHandle, CsharpEngineServicesError> {
        let requested_path =
            unsafe { borrowed_utf8(request.path.bytes, request.path.len, "audio resource path")? };
        let source = self.clip_source_from_path(requested_path)?;
        self.admit_clip(source)
    }

    fn open_clip_from_content(
        &mut self,
        request: NativeAudioClipFromContentRequest,
    ) -> Result<NativeAudioClipHandle, CsharpEngineServicesError> {
        let source = self.clip_source_from_reference(request.content)?;
        self.admit_clip(source)
    }

    fn preload_optional(
        &mut self,
        request: &NativeAudioClipRequest,
    ) -> Result<NativeAudioOptionalPreloadReceipt, CsharpEngineServicesError> {
        let requested_path =
            unsafe { borrowed_utf8(request.path.bytes, request.path.len, "audio resource path")? }
                .to_owned();
        let source = match self.clip_source_from_path(&requested_path) {
            Ok(source) => source,
            Err(error) if error.code() == "CSHARP_AUDIO_RESOURCE_UNKNOWN" => {
                let receipt = Self::optional_preload_receipt(
                    NativeAudioOptionalPreloadOutcome::SkippedMissing,
                    NativeAudioClipHandle::default(),
                )?;
                self.report_optional_preload_skip(
                    "CSHARP_AUDIO_PRELOAD_SKIPPED_MISSING",
                    "optional audio preload was skipped because the content resource is absent",
                );
                return Ok(receipt);
            }
            Err(error) => return Err(error),
        };
        let handle = self.admit_clip(source)?;
        Self::optional_preload_receipt(NativeAudioOptionalPreloadOutcome::Admitted, handle)
    }

    fn descriptor(
        &mut self,
        value: NativeAudioSourceDescriptor,
    ) -> Result<AudioSourceDescriptor, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let clip = staged.state.clips.get(&value.clip.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CLIP_HANDLE",
                "audio clip handle is not admitted",
            )
        })?;
        let clip = render_presentation::AudioClipRef {
            asset: clip.asset.clone(),
            content_hash: clip.content_hash.clone(),
            container: clip.container,
            duration_seconds: clip.duration_seconds,
        };
        Ok(Self::descriptor_with(value, clip))
    }

    /// `value` with its clip as given.
    fn descriptor_with(
        value: NativeAudioSourceDescriptor,
        clip: render_presentation::AudioClipRef,
    ) -> AudioSourceDescriptor {
        let bus = match value.bus {
            NativeAudioBus::Sfx => AudioBus::Sfx,
            NativeAudioBus::Ambient => AudioBus::Ambient,
            NativeAudioBus::Ui => AudioBus::Ui,
            NativeAudioBus::Music => AudioBus::Music,
        };
        let emitter = match value.emitter_kind {
            NativeAudioEmitterKind::Global2d => AudioEmitter::Global2d,
            NativeAudioEmitterKind::World3d => AudioEmitter::World3d {
                position: [value.position.x, value.position.y, value.position.z],
            },
            NativeAudioEmitterKind::EntityAttached => AudioEmitter::EntityAttached {
                entity: value.entity,
                offset: [value.offset.x, value.offset.y, value.offset.z],
            },
        };
        AudioSourceDescriptor {
            clip,
            bus,
            volume: value.volume,
            pitch: value.pitch,
            looping: value.looping,
            spatial_blend: value.spatial_blend,
            max_distance: value.max_distance,
            rolloff: match value.rolloff {
                NativeAudioRolloff::Linear => AudioRolloff::Linear,
                NativeAudioRolloff::LinearDecibels => AudioRolloff::LinearDecibels,
            },
            pan: value.pan,
            emitter,
            acoustics: match value.acoustics {
                NativeAudioAcoustics::World => render_presentation::AudioAcoustics::World,
                NativeAudioAcoustics::Dry => render_presentation::AudioAcoustics::Dry,
            },
        }
    }

    fn stage_op(&mut self, op: AudioProjectionOp) -> Result<(), CsharpEngineServicesError> {
        self.stage_ops(vec![op])
    }

    /// Projects the operations together; a refusal leaves projector and frame unchanged.
    fn stage_ops(&mut self, ops: Vec<AudioProjectionOp>) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let first = staged.frame.as_ref().map_or(0, |frame| frame.ops.len());
        let ops = ops
            .into_iter()
            .enumerate()
            .map(|(offset, op)| (PresentationOpMeta::new((first + offset) as u32), op))
            .collect::<Vec<_>>();
        let projected = staged
            .state
            .projector
            .project_batch(&ClipAssets(&staged.state.digests), ops)
            .map_err(audio_error)?;
        staged
            .frame
            .get_or_insert_with(render_presentation::PresentationFrameDiff::new)
            .ops
            .extend(projected);
        Ok(())
    }

    fn emit(
        &mut self,
        request: NativeAudioEmitRequest,
    ) -> Result<NativeAudioSignalHandle, CsharpEngineServicesError> {
        let signal_id = unsafe {
            borrowed_utf8(
                request.signal_id.bytes,
                request.signal_id.len,
                "audio signal id",
            )?
        }
        .to_owned();
        let descriptor = self.descriptor(request.descriptor)?;
        let signal_handle = {
            let staged = self.staged_mut()?;
            let value = staged.state.next_signal;
            staged.state.next_signal = value + 1;
            NativeAudioSignalHandle { value }
        };
        self.stage_op(AudioProjectionOp::Emit {
            signal_handle: render_presentation::AudioSignalHandle::new(signal_handle.value),
            signal_id,
            descriptor,
        })?;
        let state = &mut self.staged_mut()?.state;
        let clip = request.descriptor.clip.value;
        state.one_shot_clips.insert(signal_handle.value, clip);
        count_clip_user(&mut state.clip_one_shots, clip, true);
        Ok(signal_handle)
    }

    fn retire_one_shot(
        &mut self,
        signal_handle: NativeAudioSignalHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let pending = self
            .staged_mut()?
            .state
            .one_shot_clips
            .contains_key(&signal_handle.value);
        if !pending {
            // Natural completion, a terminal diagnostic, and repeated
            // retirement all leave no pending Engine owner. Keep the safe
            // cancellation operation idempotent for those states.
            return Ok(());
        }
        self.stage_op(AudioProjectionOp::Retire {
            signal_handle: render_presentation::AudioSignalHandle::new(signal_handle.value),
        })?;
        self.staged_mut()?.state.end_one_shot(signal_handle.value);
        Ok(())
    }

    fn create_voice(
        &mut self,
        descriptor: NativeAudioSourceDescriptor,
    ) -> Result<NativeAudioVoiceHandle, CsharpEngineServicesError> {
        let clip = descriptor.clip.value;
        let descriptor = self.descriptor(descriptor)?;
        self.create_voice_native(descriptor, clip)
    }

    fn update_voice(
        &mut self,
        request: NativeAudioVoiceUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &self.staged_mut()?.state;
        let handle = state
            .voices
            .get(&request.voice.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_AUDIO_VOICE_HANDLE",
                    "audio voice handle is not live",
                )
            })?;
        let current = state.projector.descriptor(handle).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_VOICE_HANDLE",
                "audio voice projector state is missing",
            )
        })?;
        // The voice's own clip, released or not, is the one it plays: an
        // update moves it and sets its levels without looking the clip up.
        let descriptor = if state.voice_clips.get(&request.voice.value)
            == Some(&request.descriptor.clip.value)
        {
            Self::descriptor_with(request.descriptor, current.clip.clone())
        } else {
            self.descriptor(request.descriptor)?
        };
        if current.clip != descriptor.clip || current.bus != descriptor.bus {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_AUDIO_UPDATE_REPLACEMENT",
                "UpdateVoice cannot replace an immutable clip or change bus; use ReplaceVoice",
            ));
        }
        let emitter = (current.emitter != descriptor.emitter).then_some(descriptor.emitter);
        self.stage_op(AudioProjectionOp::Update {
            handle,
            patch: render_presentation::AudioSourcePatch {
                volume: Some(descriptor.volume),
                pitch: Some(descriptor.pitch),
                looping: Some(descriptor.looping),
                spatial_blend: Some(descriptor.spatial_blend),
                max_distance: Some(descriptor.max_distance),
                rolloff: Some(descriptor.rolloff),
                pan: Some(descriptor.pan),
                emitter,
                acoustics: Some(descriptor.acoustics),
            },
        })
    }

    fn replace_voice(
        &mut self,
        request: NativeAudioVoiceReplaceRequest,
    ) -> Result<NativeAudioVoiceHandle, CsharpEngineServicesError> {
        let replacement_clip = request.descriptor.clip.value;
        let descriptor = self.descriptor(request.descriptor)?;
        let old = self.live_voice(request.voice.value)?;
        let voice = self.next_voice_handle()?;
        // Destroy and create project together, so a refused replacement keeps the prior voice.
        self.stage_ops(vec![
            AudioProjectionOp::Destroy { handle: old },
            AudioProjectionOp::Create {
                handle: AudioHandle::new(voice),
                descriptor,
            },
        ])?;
        let state = &mut self.staged_mut()?.state;
        state.voices.remove(&request.voice.value);
        state.release_voice_clip(request.voice.value);
        Ok(Self::retain_voice(state, voice, replacement_clip))
    }

    fn create_voice_native(
        &mut self,
        descriptor: AudioSourceDescriptor,
        clip: u64,
    ) -> Result<NativeAudioVoiceHandle, CsharpEngineServicesError> {
        let voice = self.next_voice_handle()?;
        self.stage_op(AudioProjectionOp::Create {
            handle: AudioHandle::new(voice),
            descriptor,
        })?;
        Ok(Self::retain_voice(
            &mut self.staged_mut()?.state,
            voice,
            clip,
        ))
    }

    fn next_voice_handle(&mut self) -> Result<u64, CsharpEngineServicesError> {
        Ok(self.staged_mut()?.state.next_voice)
    }

    fn retain_voice(state: &mut AudioState, voice: u64, clip: u64) -> NativeAudioVoiceHandle {
        state.next_voice = voice + 1;
        state.voices.insert(voice, AudioHandle::new(voice));
        state.voice_clips.insert(voice, clip);
        count_clip_user(&mut state.clip_voices, clip, true);
        NativeAudioVoiceHandle { value: voice }
    }

    fn live_voice(&mut self, voice: u64) -> Result<AudioHandle, CsharpEngineServicesError> {
        self.staged_mut()?
            .state
            .voices
            .get(&voice)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_AUDIO_VOICE_HANDLE",
                    "audio voice handle is not live",
                )
            })
    }

    fn destroy_voice(
        &mut self,
        voice: NativeAudioVoiceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let Some(handle) = self.staged_mut()?.state.voices.get(&voice.value).copied() else {
            return Ok(());
        };
        self.stage_op(AudioProjectionOp::Destroy { handle })?;
        let state = &mut self.staged_mut()?.state;
        state.voices.remove(&voice.value);
        state.release_voice_clip(voice.value);
        Ok(())
    }

    fn destroy_clip(
        &mut self,
        clip: NativeAudioClipHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        let Some(current) = staged.state.clips.get(&clip.value) else {
            return Ok(());
        };
        if current.owners > 1 {
            staged
                .state
                .clips
                .get_mut(&clip.value)
                .expect("checked clip")
                .owners -= 1;
            return Ok(());
        }
        if let Some(voices) = staged.state.clip_voices.get(&clip.value) {
            // The mixer holds the decoded clip by `Arc` while a voice plays
            // it, so the voices go on and their updates still move them and
            // set their levels; playing the released clip anew refuses, and a
            // fresh realization of one of them is silent (`AssetMissing`).
            // Clip handles are never reused.
            crate::appearance::warn_released_in_use(
                sink.as_ref(),
                "audio",
                "CSHARP_AUDIO_CLIP_IN_USE",
                format!(
                    "audio clip `{}` is released while {voices} retained voice(s) still play it",
                    current.content_hash
                ),
            );
        }
        if staged.state.clip_one_shots.contains_key(&clip.value) {
            let (code, detail) = if staged.state.one_shot_feedback_lost {
                (
                    "CSHARP_AUDIO_CLIP_FEEDBACK_LOST",
                    "one-shot feedback overflowed; reset the runtime audio owner before disposing its clip",
                )
            } else {
                (
                    "CSHARP_AUDIO_CLIP_PENDING_SIGNAL",
                    "wait for the one-shot terminal realization before disposing its clip",
                )
            };
            return Err(CsharpEngineServicesError::new(code, detail));
        }
        let clip = staged
            .state
            .clips
            .remove(&clip.value)
            .expect("checked clip");
        staged
            .state
            .digests
            .remove(&clip_digest(&clip.content_hash));
        Ok(())
    }

    fn control_voice(
        &mut self,
        voice: NativeAudioVoiceHandle,
        control: NativeAudioVoiceControl,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .staged_mut()?
            .state
            .voices
            .get(&voice.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_AUDIO_VOICE_HANDLE",
                    "audio voice handle is not live",
                )
            })?;
        let control = match control {
            NativeAudioVoiceControl::Pause => AudioVoiceControl::Pause,
            NativeAudioVoiceControl::Resume => AudioVoiceControl::Resume,
            NativeAudioVoiceControl::Retrigger => AudioVoiceControl::Retrigger,
        };
        self.stage_op(AudioProjectionOp::VoiceControl { handle, control })
    }

    fn set_bus_volume(
        &mut self,
        bus: NativeAudioBus,
        volume: f32,
    ) -> Result<(), CsharpEngineServicesError> {
        self.stage_op(AudioProjectionOp::BusControl {
            bus: audio_bus(bus),
            control: AudioBusControl::SetVolume { volume },
        })
    }

    fn set_bus_muted(
        &mut self,
        bus: NativeAudioBus,
        muted: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        self.stage_op(AudioProjectionOp::BusControl {
            bus: audio_bus(bus),
            control: AudioBusControl::SetMuted { muted },
        })
    }

    fn set_bus_clock(
        &mut self,
        bus: NativeAudioBus,
        clock: NativeAudioClock,
    ) -> Result<(), CsharpEngineServicesError> {
        let clock = match clock {
            NativeAudioClock::World => AudioClock::World,
            NativeAudioClock::Host => AudioClock::Host,
        };
        self.stage_op(AudioProjectionOp::BusControl {
            bus: audio_bus(bus),
            control: AudioBusControl::SetClock { clock },
        })
    }

    fn read(&mut self) -> Result<NativeAudioResult, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })?;
        let readout = staged.state.projector.readout();
        let diagnostics = readout
            .diagnostics
            .iter()
            .map(|diagnostic| NativeAudioDiagnostic {
                code: diagnostic_code(diagnostic.code),
                sequence: diagnostic.sequence,
                voice_value: diagnostic.handle.map_or(0, AudioHandle::raw),
            })
            .collect::<Box<[_]>>();
        let result = NativeAudioResult {
            diagnostics: diagnostics.as_ptr(),
            diagnostics_len: diagnostics.len(),
            active_voices: readout.active_sources,
            paused_voices: readout.paused_sources,
            admitted_clips: staged.state.clips.len() as u32,
            emitted_signals: readout.emitted_signals,
            evicted_diagnostic_count: readout.evicted_diagnostic_count,
        };
        self.borrowed.hold(diagnostics);
        Ok(result)
    }

    fn read_realization(
        &mut self,
    ) -> Result<NativeAudioRealizationResult, CsharpEngineServicesError> {
        self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })?;
        let facts = self
            .realized_facts
            .iter()
            .map(AudioRealizationFact::native)
            .collect::<Box<[_]>>();
        let result = NativeAudioRealizationResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            evicted_fact_count: self
                .renderer_evicted_fact_count
                .saturating_add(self.local_evicted_fact_count),
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    fn read_voice(
        &mut self,
        voice: NativeAudioVoiceHandle,
    ) -> Result<NativeAudioVoiceReadout, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })?;
        Ok(staged
            .state
            .projector
            .voice(AudioHandle::new(voice.value))
            .map_or_else(NativeAudioVoiceReadout::default, |voice| {
                NativeAudioVoiceReadout {
                    present: true,
                    desired_state: match voice.desired_state {
                        AudioVoiceDesiredState::Playing => NativeAudioVoiceDesiredState::Playing,
                        AudioVoiceDesiredState::Paused => NativeAudioVoiceDesiredState::Paused,
                    },
                }
            }))
    }

    fn read_bus(
        &mut self,
        bus: NativeAudioBus,
    ) -> Result<NativeAudioBusReadout, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_CALL",
                "audio service was called outside a product call",
            )
        })?;
        let readout = staged.state.projector.bus(audio_bus(bus));
        Ok(NativeAudioBusReadout {
            volume: readout.volume,
            muted: readout.muted,
            clock: match readout.clock {
                AudioClock::World => NativeAudioClock::World,
                AudioClock::Host => NativeAudioClock::Host,
            },
        })
    }

    /// Lets acoustics read the spatial sessions' collision.
    pub(crate) fn set_collision_source(&mut self, source: crate::spatial::SpatialCollisionSource) {
        self.collision = Some(source);
    }

    /// The acoustic space committed by the last call.
    pub(crate) fn acoustic_space(&self) -> Option<AcousticSpace> {
        self.state.acoustic_space
    }

    fn collision(
        &self,
    ) -> Result<&crate::spatial::SpatialCollisionSource, CsharpEngineServicesError> {
        self.collision.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUDIO_ACOUSTICS",
                "audio acoustics have no spatial collision in this host",
            )
        })
    }

    fn set_acoustic_space(
        &mut self,
        request: &NativeAudioAcousticSpaceRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // An unknown session refuses here rather than playing dry silently.
        // Its air graph starts building before the first sound needs it.
        self.collision()?.air(request.session)?;
        let reverb_level = if request.reverb_level.is_finite() {
            request.reverb_level.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.staged_mut()?.state.acoustic_space = Some(AcousticSpace {
            session: request.session.value,
            reverb_level,
        });
        Ok(())
    }

    fn clear_acoustic_space(&mut self) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.state.acoustic_space = None;
        Ok(())
    }

    fn query_arrival(
        &mut self,
        request: &NativeAudioArrivalRequest,
    ) -> Result<NativeAudioArrivalResult, CsharpEngineServicesError> {
        let points =
            unsafe { borrowed_slice(request.points, request.points_len, "audio arrival points") }?;
        if points.len() > crate::acoustics::QUERY_POINTS {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_AUDIO_ARRIVAL_POINTS",
                "an audio arrival query takes at most 64 points",
            ));
        }
        if !(request.range.is_finite() && request.range > 0.0) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_AUDIO_ARRIVAL_RANGE",
                "an audio arrival query's range must be positive and finite",
            ));
        }
        let scene = self.collision()?.scene(request.session)?;
        let air = self.collision()?.air(request.session)?;
        let vector = |value: NativeVec3| [value.x as f64, value.y as f64, value.z as f64];
        let points: Vec<[f64; 3]> = points.iter().map(|point| vector(*point)).collect();
        air.focus(vector(request.source));
        let outcome = crate::acoustics::query(
            &scene,
            &air.latest(),
            vector(request.source),
            request.range,
            match request.rolloff {
                NativeAudioRolloff::Linear => AudioRolloff::Linear,
                NativeAudioRolloff::LinearDecibels => AudioRolloff::LinearDecibels,
            },
            &points,
        );
        let arrivals: Vec<NativeAudioArrival> = outcome
            .arrivals
            .iter()
            .map(|(arrival, from)| NativeAudioArrival {
                path: match arrival.path {
                    crate::acoustics::ArrivalPath::Silent => NativeAudioArrivalPath::Silent,
                    crate::acoustics::ArrivalPath::Open => NativeAudioArrivalPath::Open,
                    crate::acoustics::ArrivalPath::Occluded => NativeAudioArrivalPath::Occluded,
                    crate::acoustics::ArrivalPath::Around => NativeAudioArrivalPath::Around,
                },
                gain: arrival.gain,
                low_pass_hz: arrival
                    .low_pass_hz
                    .unwrap_or(crate::acoustics::OPEN_CUTOFF_HZ),
                path_metres: arrival.metres as f32,
                arrives_from: NativeVec3 {
                    x: from[0] as f32,
                    y: from[1] as f32,
                    z: from[2] as f32,
                },
            })
            .collect();
        let result = NativeAudioArrivalResult {
            arrivals: arrivals.as_ptr(),
            arrivals_len: arrivals.len(),
            cells_searched: outcome.cells_searched,
            rays_cast: outcome.rays_cast,
            truncated: outcome.truncated,
        };
        self.borrowed.hold(arrivals);
        Ok(result)
    }
}

/// Reads the duration of a clip declared `.wav` from its `fmt ` byte rate and
/// `data` length, walking the chunks after the 12-byte RIFF header. A body
/// without them simply has no Engine timeline duration and is not expired
/// during recovery.
fn wav_duration_seconds(bytes: &[u8]) -> Option<f64> {
    let mut cursor = 12_usize;
    let mut byte_rate = None;
    let mut data_bytes = None;
    while cursor.checked_add(8)? <= bytes.len() {
        let id = bytes.get(cursor..cursor + 4)?;
        let length =
            u32::from_le_bytes(bytes.get(cursor + 4..cursor + 8)?.try_into().ok()?) as usize;
        let body = cursor.checked_add(8)?;
        let end = body.checked_add(length)?;
        if end > bytes.len() {
            return None;
        }
        if id == b"fmt " && length >= 12 {
            byte_rate = Some(u32::from_le_bytes(
                bytes.get(body + 8..body + 12)?.try_into().ok()?,
            ));
        } else if id == b"data" {
            data_bytes = Some(length);
        }
        if byte_rate.is_some() && data_bytes.is_some() {
            break;
        }
        cursor = end.checked_add(length % 2)?;
    }
    let byte_rate = byte_rate?;
    let data_bytes = data_bytes?;
    if byte_rate == 0 {
        return None;
    }
    let duration = data_bytes as f64 / f64::from(byte_rate);
    duration
        .is_finite()
        .then_some(duration)
        .filter(|duration| *duration > 0.0)
}

fn audio_bus(bus: NativeAudioBus) -> AudioBus {
    match bus {
        NativeAudioBus::Sfx => AudioBus::Sfx,
        NativeAudioBus::Ambient => AudioBus::Ambient,
        NativeAudioBus::Ui => AudioBus::Ui,
        NativeAudioBus::Music => AudioBus::Music,
    }
}

fn audio_error(error: render_presentation::AudioProjectionDiagnostic) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_AUDIO_PROJECTION", error.message)
}
fn diagnostic_code(code: AudioProjectionDiagnosticCode) -> NativeAudioDiagnosticCode {
    match code {
        AudioProjectionDiagnosticCode::InvalidDescriptor => {
            NativeAudioDiagnosticCode::InvalidDescriptor
        }
        AudioProjectionDiagnosticCode::AssetMissing => NativeAudioDiagnosticCode::AssetMissing,
        AudioProjectionDiagnosticCode::AssetKindMismatch => {
            NativeAudioDiagnosticCode::AssetKindMismatch
        }
        AudioProjectionDiagnosticCode::DuplicateSignal => {
            NativeAudioDiagnosticCode::DuplicateSignal
        }
        AudioProjectionDiagnosticCode::UnknownHandle => NativeAudioDiagnosticCode::UnknownHandle,
        AudioProjectionDiagnosticCode::InvalidControl => NativeAudioDiagnosticCode::InvalidControl,
        AudioProjectionDiagnosticCode::UnavailableHost => {
            NativeAudioDiagnosticCode::UnavailableHost
        }
        AudioProjectionDiagnosticCode::AudioContextBlocked => {
            NativeAudioDiagnosticCode::AudioContextBlocked
        }
        AudioProjectionDiagnosticCode::DecodeFailed => NativeAudioDiagnosticCode::DecodeFailed,
        AudioProjectionDiagnosticCode::HostFailure => NativeAudioDiagnosticCode::HostFailure,
    }
}

pub(crate) unsafe extern "C" fn open_audio_clip(
    context: *mut c_void,
    request: *const NativeAudioClipRequest,
    result: *mut NativeAudioClipHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.open_clip(unsafe { &*request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn open_audio_clip_from_content(
    context: *mut c_void,
    request: *const NativeAudioClipFromContentRequest,
    result: *mut NativeAudioClipHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.open_clip_from_content(unsafe { *request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn preload_optional_audio_clip(
    context: *mut c_void,
    request: *const NativeAudioClipRequest,
    result: *mut NativeAudioOptionalPreloadReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.preload_optional(unsafe { &*request }) {
        Ok(receipt) => {
            unsafe { *result = receipt };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn emit_audio(
    context: *mut c_void,
    request: *const NativeAudioEmitRequest,
    result: *mut NativeAudioSignalHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.emit(unsafe { *request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn retire_audio_one_shot(
    context: *mut c_void,
    signal_handle: NativeAudioSignalHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.retire_one_shot(signal_handle) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn create_audio_voice(
    context: *mut c_void,
    request: *const NativeAudioSourceDescriptor,
    result: *mut NativeAudioVoiceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.create_voice(unsafe { *request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn update_audio_voice(
    context: *mut c_void,
    request: *const NativeAudioVoiceUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.update_voice(unsafe { *request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn replace_audio_voice(
    context: *mut c_void,
    request: *const NativeAudioVoiceReplaceRequest,
    result: *mut NativeAudioVoiceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.replace_voice(unsafe { *request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn destroy_audio_voice(
    context: *mut c_void,
    voice: NativeAudioVoiceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.destroy_voice(voice) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn destroy_audio_clip(
    context: *mut c_void,
    clip: NativeAudioClipHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.destroy_clip(clip) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn control_audio_voice(
    context: *mut c_void,
    request: *const NativeAudioVoiceControlRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    let request = unsafe { *request };
    match bridge.control_voice(request.voice, request.control) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_audio_bus_volume(
    context: *mut c_void,
    request: *const NativeAudioBusVolumeRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    let request = unsafe { *request };
    match bridge.set_bus_volume(request.bus, request.volume) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_audio_bus_muted(
    context: *mut c_void,
    request: *const NativeAudioBusMutedRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    let request = unsafe { *request };
    match bridge.set_bus_muted(request.bus, request.muted) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn set_audio_bus_clock(
    context: *mut c_void,
    request: *const NativeAudioBusClockRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    let request = unsafe { *request };
    match bridge.set_bus_clock(request.bus, request.clock) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn read_audio(
    context: *mut c_void,
    result: *mut NativeAudioResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.read() {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_audio_voice(
    context: *mut c_void,
    request: *const NativeAudioVoiceReadRequest,
    result: *mut NativeAudioVoiceReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.read_voice(unsafe { (*request).voice }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn read_audio_bus(
    context: *mut c_void,
    request: *const NativeAudioBusReadRequest,
    result: *mut NativeAudioBusReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.read_bus(unsafe { (*request).bus }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn read_audio_realization(
    context: *mut c_void,
    result: *mut NativeAudioRealizationResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.read_realization() {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn set_audio_acoustic_space(
    context: *mut c_void,
    request: *const NativeAudioAcousticSpaceRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.set_acoustic_space(unsafe { &*request }) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn clear_audio_acoustic_space(
    context: *mut c_void,
    request: *const NativeAudioClearAcousticSpaceRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.clear_acoustic_space() {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn query_audio_arrival(
    context: *mut c_void,
    request: *const NativeAudioArrivalRequest,
    result: *mut NativeAudioArrivalResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAudioBridge>() };
    match bridge.query_arrival(unsafe { &*request }) {
        Ok(value) => {
            unsafe {
                *result = value;
            }
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}

pub(crate) fn api(bridge: &mut RuntimeAudioBridge) -> NativeAudioApi {
    NativeAudioApi {
        context: (bridge as *mut RuntimeAudioBridge).cast(),
        open_clip: open_audio_clip,
        open_clip_from_content: open_audio_clip_from_content,
        destroy_clip: destroy_audio_clip,
        preload_optional: preload_optional_audio_clip,
        emit: emit_audio,
        retire_one_shot: retire_audio_one_shot,
        create_voice: create_audio_voice,
        update_voice: update_audio_voice,
        replace_voice: replace_audio_voice,
        destroy_voice: destroy_audio_voice,
        control_voice: control_audio_voice,
        set_bus_volume: set_audio_bus_volume,
        set_bus_muted: set_audio_bus_muted,
        set_bus_clock: set_audio_bus_clock,
        read: read_audio,
        read_voice: read_audio_voice,
        read_bus: read_audio_bus,
        read_realization: read_audio_realization,
        set_acoustic_space: set_audio_acoustic_space,
        clear_acoustic_space: clear_audio_acoustic_space,
        query_arrival: query_audio_arrival,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copies a borrowed result slice before the next call, as generated C# does.
    fn copied<T: Copy>(values: *const T, len: usize) -> Vec<T> {
        if len == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(values, len) }.to_vec()
    }

    fn wav() -> crate::ContentBytes {
        let mut bytes = vec![0_u8; 48];
        bytes[..4].copy_from_slice(b"RIFF");
        bytes[4..8].copy_from_slice(&40_u32.to_le_bytes());
        bytes[8..12].copy_from_slice(b"WAVE");
        bytes[12..16].copy_from_slice(b"fmt ");
        bytes[16..20].copy_from_slice(&16_u32.to_le_bytes());
        bytes[20..22].copy_from_slice(&1_u16.to_le_bytes());
        bytes[22..24].copy_from_slice(&1_u16.to_le_bytes());
        bytes[24..28].copy_from_slice(&4_u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&4_u32.to_le_bytes());
        bytes[32..34].copy_from_slice(&1_u16.to_le_bytes());
        bytes[34..36].copy_from_slice(&8_u16.to_le_bytes());
        bytes[36..40].copy_from_slice(b"data");
        bytes[40..44].copy_from_slice(&4_u32.to_le_bytes());
        crate::ContentBytes::from(bytes)
    }

    #[test]
    fn clips_are_found_by_content_hash_and_identity_until_disposed() {
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.begin_call();
        let handles: Vec<_> = (0..64_u8)
            .map(|n| {
                let mut bytes = wav().to_vec();
                bytes[44] = n;
                bridge
                    .admit_clip((
                        format!("audio/{n}.wav"),
                        crate::ContentBytes::from(bytes),
                        ContentIdentity::default(),
                    ))
                    .unwrap()
            })
            .collect();
        bridge.end_call();
        let resource = bridge.state.clips[&handles[7].value].resource.clone();
        let found = |bridge: &RuntimeAudioBridge| {
            (
                bridge
                    .clip_by_content_hash(resource.content_hash())
                    .map(|clip| clip.identity().to_owned()),
                bridge
                    .clip_by_identity(resource.identity())
                    .map(|clip| clip.content_hash().to_owned()),
            )
        };
        assert_eq!(
            found(&bridge),
            (
                Some(resource.identity().to_owned()),
                Some(resource.content_hash().to_owned())
            )
        );
        // A second opener shares the clip, so one disposal keeps it.
        bridge.begin_call();
        let mut bytes = wav().to_vec();
        bytes[44] = 7;
        let shared = bridge
            .admit_clip((
                "audio/again.wav".to_owned(),
                crate::ContentBytes::from(bytes),
                ContentIdentity::default(),
            ))
            .unwrap();
        assert_eq!(shared, handles[7]);
        bridge.destroy_clip(shared).unwrap();
        bridge.end_call();
        assert_eq!(found(&bridge).0.as_deref(), Some(resource.identity()));
        bridge.begin_call();
        bridge.destroy_clip(handles[7]).unwrap();
        bridge.end_call();
        assert_eq!(found(&bridge), (None, None));
        assert!(bridge
            .clip_by_content_hash(
                bridge.state.clips[&handles[8].value]
                    .resource
                    .content_hash()
            )
            .is_some());
    }

    #[test]
    fn mixed_containers_share_owners_and_admit_past_former_budgets() {
        let samples: &[(&str, &[u8])] = &[
            (
                "wav",
                include_bytes!("../../../../fixtures/audio-containers/tone.wav"),
            ),
            (
                "ogg",
                include_bytes!("../../../../fixtures/audio-containers/tone.ogg"),
            ),
            (
                "opus",
                include_bytes!("../../../../fixtures/audio-containers/tone.opus"),
            ),
            (
                "mp3",
                include_bytes!("../../../../fixtures/audio-containers/tone.mp3"),
            ),
            (
                "flac",
                include_bytes!("../../../../fixtures/audio-containers/tone.flac"),
            ),
        ];
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.begin_call();
        for (extension, bytes) in samples {
            let path = format!("audio/tone.{extension}");
            let first = bridge
                .admit_clip((
                    path.clone(),
                    crate::ContentBytes::from(*bytes),
                    Default::default(),
                ))
                .unwrap();
            assert_eq!(
                bridge
                    .admit_clip((path, crate::ContentBytes::from(*bytes), Default::default()))
                    .unwrap()
                    .value,
                first.value
            );
        }
        let state = &bridge.staged_ref().unwrap().state;
        assert_eq!(state.clips.len(), 5);
        assert_eq!(
            state
                .clips
                .values()
                .map(|c| c.resource.bytes().len())
                .sum::<usize>(),
            samples.iter().map(|(_, b)| b.len()).sum::<usize>()
        );
        // Past the former 64-clip, 8 MiB-per-clip and 32 MiB-total budgets.
        for n in 5..70_u64 {
            let mut bytes = samples[3].1.to_vec();
            bytes.extend_from_slice(&n.to_le_bytes());
            bridge
                .admit_clip((
                    format!("audio/{n}.mp3"),
                    crate::ContentBytes::from(bytes),
                    Default::default(),
                ))
                .unwrap();
        }
        for (index, (extension, source)) in samples.iter().take(4).enumerate() {
            let mut bytes = source.to_vec();
            bytes.resize(9 * 1024 * 1024, index as u8);
            bridge
                .admit_clip((
                    format!("audio/large.{extension}"),
                    crate::ContentBytes::from(bytes),
                    Default::default(),
                ))
                .unwrap();
        }
        assert_eq!(bridge.staged_ref().unwrap().state.clips.len(), 74);
        let state = &bridge.staged_ref().unwrap().state;
        for (extension, _) in samples {
            let clip = state
                .clips
                .values()
                .find(|clip| clip.resource.path() == format!("content/audio/tone.{extension}"))
                .unwrap();
            assert_eq!(
                clip.container.map(render_model::AudioContainer::extension),
                Some(format!(".{extension}").as_str())
            );
        }
        // The extension declares the container and the bytes are not read: an
        // extension the Engine does not name is admitted with no container,
        // and fails where it is decoded if it is not audio.
        let unknown = bridge
            .admit_clip((
                "audio/unknown.aac".into(),
                crate::ContentBytes::from(b"not audio".as_slice()),
                Default::default(),
            ))
            .unwrap();
        let clip = &bridge.staged_ref().unwrap().state.clips[&unknown.value];
        assert_eq!((clip.container, clip.duration_seconds), (None, None));
    }

    fn descriptor(clip: NativeAudioClipHandle, bus: NativeAudioBus) -> NativeAudioSourceDescriptor {
        NativeAudioSourceDescriptor {
            clip,
            bus,
            volume: 0.5,
            pitch: 1.0,
            looping: false,
            spatial_blend: 0.0,
            max_distance: 32.0,
            rolloff: NativeAudioRolloff::Linear,
            pan: 0.0,
            emitter_kind: NativeAudioEmitterKind::Global2d,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
            acoustics: NativeAudioAcoustics::World,
        }
    }

    #[test]
    fn stages_admitted_audio_one_shots_and_retained_voice_lifetimes() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let request = NativeAudioClipRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
        };
        let clip = bridge.open_clip(&request).expect("admitted WAV clip");
        assert_eq!(bridge.open_clip(&request).expect("idempotent path"), clip);
        bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"trial-one-shot".as_ptr(),
                    len: b"trial-one-shot".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        let signal = bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"trial-one-shot-2".as_ptr(),
                    len: b"trial-one-shot-2".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("Engine-issued one-shot signal");
        assert_eq!(signal.value, 2);
        let voice = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("retained voice");
        bridge
            .update_voice(NativeAudioVoiceUpdateRequest {
                voice,
                descriptor: descriptor(clip, NativeAudioBus::Sfx),
            })
            .expect("parameter update");
        let replacement = bridge
            .replace_voice(NativeAudioVoiceReplaceRequest {
                voice,
                descriptor: descriptor(clip, NativeAudioBus::Ambient),
            })
            .expect("replace voice");
        bridge
            .destroy_voice(voice)
            .expect("old replacement tombstone releases safely");
        let readout = bridge.read().expect("projector readout");
        assert_eq!(readout.admitted_clips, 1);
        assert_eq!(readout.active_voices, 1);
        assert_eq!(readout.emitted_signals, 2);
        let staged = bridge.take_staged_call().expect("staged call");
        assert_eq!(staged.frame.as_ref().expect("audio frame").ops.len(), 6);
        bridge.commit(staged);
        bridge.seal_resource_selection();
        assert_eq!(bridge.render_resources().count(), 1);
        bridge.begin_call();
        bridge
            .destroy_voice(replacement)
            .expect("replacement release");
        assert_eq!(bridge.read().expect("post-stop readout").active_voices, 0);
    }

    #[test]
    fn optional_preload_skips_missing_without_faulting_the_call_then_admits() {
        let mut content = BTreeMap::new();
        content.insert("audio/valid.wav".to_owned(), wav());
        let mut large = wav().to_vec();
        large.resize(9 * 1024 * 1024, 0);
        content.insert(
            "audio/large.wav".to_owned(),
            crate::ContentBytes::from(large),
        );
        content.insert(
            "audio/corrupt.wav".to_owned(),
            crate::ContentBytes::from(vec![0_u8; 1024]),
        );
        let sink =
            RuntimeDiagnosticsSink::new(Default::default()).expect("bounded diagnostics sink");
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let request = |path: &'static [u8]| NativeAudioClipRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
        };

        let missing = bridge
            .preload_optional(&request(b"audio/missing.wav"))
            .expect("missing optional content is a receipt");
        assert_eq!(
            missing.outcome,
            NativeAudioOptionalPreloadOutcome::SkippedMissing
        );
        assert_eq!(missing.clip.value, 0);
        // Admission does not read the bytes: a corrupt body is admitted with
        // no duration and fails where the device decodes it.
        let corrupt = bridge
            .preload_optional(&request(b"audio/corrupt.wav"))
            .expect("a present body is admitted unread");
        assert_eq!(corrupt.outcome, NativeAudioOptionalPreloadOutcome::Admitted);
        let large = bridge
            .preload_optional(&request(b"audio/large.wav"))
            .expect("a clip past the former 8 MiB budget is admitted");
        assert_eq!(large.outcome, NativeAudioOptionalPreloadOutcome::Admitted);
        let admitted = bridge
            .preload_optional(&request(b"audio/valid.wav"))
            .expect("later valid preload continues the same product call");
        assert_eq!(
            admitted.outcome,
            NativeAudioOptionalPreloadOutcome::Admitted
        );
        assert_ne!(admitted.clip.value, 0);
        bridge
            .take_staged_call()
            .expect("recoverable preload outcomes do not abort the callback");
        let codes = sink
            .snapshot()
            .events
            .into_iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(codes, vec!["CSHARP_AUDIO_PRELOAD_SKIPPED_MISSING"]);

        let mut required = RuntimeAudioBridge::new(BTreeMap::new());
        required.begin_call();
        assert!(
            required.open_clip(&request(b"audio/missing.wav")).is_err(),
            "the required admission path remains strict"
        );
    }

    #[test]
    fn coalesces_repeated_projector_diagnostics_without_eviction() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted WAV clip");
        let request = NativeAudioEmitRequest {
            signal_id: NativeUtf8Slice {
                bytes: b"repeated-diagnostic".as_ptr(),
                len: b"repeated-diagnostic".len(),
            },
            descriptor: descriptor(clip, NativeAudioBus::Ui),
        };
        bridge.emit(request).expect("initial one-shot");
        let invalid = NativeAudioEmitRequest {
            descriptor: NativeAudioSourceDescriptor {
                volume: -1.0,
                ..request.descriptor
            },
            ..request
        };
        for _ in 0..MAX_AUDIO_DIAGNOSTICS + 2 {
            assert!(
                bridge.emit(invalid).is_err(),
                "invalid descriptor is diagnostic"
            );
        }

        let readout = bridge.read().expect("diagnostic readout");
        let diagnostics = copied(readout.diagnostics, readout.diagnostics_len);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(readout.evicted_diagnostic_count, 0);
    }

    #[test]
    fn stages_typed_voice_and_fixed_bus_controls_with_projector_readouts() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted WAV clip");
        let voice = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("retained voice");

        bridge
            .control_voice(voice, NativeAudioVoiceControl::Pause)
            .expect("pause retained voice");
        assert_eq!(bridge.read().expect("paused voice count").paused_voices, 1);
        assert_eq!(
            bridge
                .read_voice(voice)
                .expect("point voice readout")
                .desired_state,
            NativeAudioVoiceDesiredState::Paused
        );
        assert!(
            bridge
                .read_voice(voice)
                .expect("live voice is present")
                .present
        );
        assert!(
            !bridge
                .read_voice(NativeAudioVoiceHandle { value: 99 })
                .expect("tombstone point readout")
                .present
        );

        bridge
            .control_voice(voice, NativeAudioVoiceControl::Resume)
            .expect("resume retained voice");
        bridge
            .control_voice(voice, NativeAudioVoiceControl::Retrigger)
            .expect("retrigger retained voice");
        assert_eq!(bridge.read().expect("resumed voice count").paused_voices, 0);
        assert_eq!(
            bridge
                .read_voice(voice)
                .expect("resumed point readout")
                .desired_state,
            NativeAudioVoiceDesiredState::Playing
        );

        bridge
            .set_bus_volume(NativeAudioBus::Ui, 0.25)
            .expect("set fixed bus volume");
        bridge
            .set_bus_muted(NativeAudioBus::Ui, true)
            .expect("set fixed bus mute");
        assert_eq!(
            bridge
                .read_bus(NativeAudioBus::Ui)
                .expect("fixed bus readout"),
            NativeAudioBusReadout {
                volume: 0.25,
                muted: true,
                clock: NativeAudioClock::Host,
            }
        );
        assert_eq!(
            diagnostic_code(AudioProjectionDiagnosticCode::InvalidControl),
            NativeAudioDiagnosticCode::InvalidControl
        );

        let staged = bridge.take_staged_call().expect("staged controls");
        assert_eq!(staged.frame.expect("audio frame").ops.len(), 6);
    }

    #[test]
    fn refused_voice_create_and_replace_leave_retained_voices_unchanged() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted WAV clip");
        let voice = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("retained voice");
        // The projector refuses the volume after the bridge converts the descriptor.
        let invalid = NativeAudioSourceDescriptor {
            volume: -1.0,
            ..descriptor(clip, NativeAudioBus::Sfx)
        };
        bridge
            .create_voice(invalid)
            .expect_err("invalid voice is refused");
        bridge
            .replace_voice(NativeAudioVoiceReplaceRequest {
                voice,
                descriptor: invalid,
            })
            .expect_err("invalid replacement is refused");

        assert_eq!(bridge.read().expect("readout").active_voices, 1);
        assert!(bridge.read_voice(voice).expect("prior voice").present);
        let call = bridge
            .take_staged_call()
            .expect("refusals do not fail the call");
        assert_eq!(call.frame.as_ref().expect("audio frame").ops.len(), 1);
        bridge.commit(call);

        bridge.begin_call();
        bridge.destroy_voice(voice).expect("prior voice destroys");
        bridge
            .destroy_clip(clip)
            .expect("no phantom voice keeps the clip in use");
    }

    #[test]
    fn a_clip_is_disposable_once_its_last_voice_goes() {
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.begin_call();
        let mut other = wav().to_vec();
        other[44] = 7;
        let first = bridge
            .admit_clip(("audio/first.wav".to_owned(), wav(), Default::default()))
            .expect("first clip");
        let second = bridge
            .admit_clip((
                "audio/second.wav".to_owned(),
                crate::ContentBytes::from(other),
                Default::default(),
            ))
            .expect("second clip");
        let a = bridge
            .create_voice(descriptor(first, NativeAudioBus::Sfx))
            .expect("voice a");
        let b = bridge
            .create_voice(descriptor(first, NativeAudioBus::Sfx))
            .expect("voice b");
        let voices = |bridge: &RuntimeAudioBridge, clip: NativeAudioClipHandle| {
            let state = &bridge.staged_ref().expect("audio call").state;
            state.clip_voices.get(&clip.value).copied()
        };
        assert_eq!(voices(&bridge, first), Some(2));
        // Replacing a with the second clip moves its use.
        let a = bridge
            .replace_voice(NativeAudioVoiceReplaceRequest {
                voice: a,
                descriptor: descriptor(second, NativeAudioBus::Sfx),
            })
            .expect("replacement");
        assert_eq!(voices(&bridge, first), Some(1));
        assert_eq!(voices(&bridge, second), Some(1));
        bridge.destroy_voice(b).expect("voice b goes");
        assert_eq!(voices(&bridge, first), None);
        bridge
            .destroy_clip(first)
            .expect("no voice plays the first clip");
        bridge.destroy_voice(a).expect("voice a goes");
        bridge
            .destroy_clip(second)
            .expect("no voice plays the second clip");
        let state = &bridge.staged_ref().expect("audio call").state;
        assert!(state.clip_voices.is_empty() && state.clips.is_empty());
    }

    #[test]
    fn carries_spatial_range_and_rolloff_to_the_projection_and_refuses_invalid_ranges() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted WAV clip");
        let world = NativeAudioSourceDescriptor {
            spatial_blend: 1.0,
            max_distance: 16.0,
            rolloff: NativeAudioRolloff::Linear,
            emitter_kind: NativeAudioEmitterKind::World3d,
            position: NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: -4.0,
            },
            ..descriptor(clip, NativeAudioBus::Sfx)
        };
        let voice = bridge.create_voice(world).expect("retained voice");
        bridge
            .update_voice(NativeAudioVoiceUpdateRequest {
                voice,
                descriptor: NativeAudioSourceDescriptor {
                    max_distance: 20.0,
                    rolloff: NativeAudioRolloff::LinearDecibels,
                    ..world
                },
            })
            .expect("range change");
        for max_distance in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let refused = bridge
                .create_voice(NativeAudioSourceDescriptor {
                    max_distance,
                    ..world
                })
                .expect_err("an invalid range is refused");
            assert_eq!(refused.code(), "CSHARP_AUDIO_PROJECTION");
        }

        let staged = bridge.take_staged_call().expect("staged voice");
        let ops = staged.frame.expect("audio frame").ops;
        let audio = ops
            .iter()
            .filter_map(|op| match op {
                PresentationOp::Audio { op, .. } => Some(op),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            audio.as_slice(),
            [
                AudioProjectionOp::Create { descriptor, .. },
                AudioProjectionOp::Update { patch, .. },
            ] if descriptor.max_distance == 16.0
                && descriptor.rolloff == AudioRolloff::Linear
                && patch.max_distance == Some(20.0)
                && patch.rolloff == Some(AudioRolloff::LinearDecibels)
        ));
    }

    #[test]
    fn a_large_entity_and_loud_fast_voice_reach_the_frame_and_the_baseline() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted clip");
        // Entity ids are the product's u64s; nothing on this path reaches
        // JavaScript, so ids above 2^53 pass as they are.
        let entity = 1_u64 << 60;
        bridge
            .create_voice(NativeAudioSourceDescriptor {
                volume: 2.0,
                pitch: 6.0,
                emitter_kind: NativeAudioEmitterKind::EntityAttached,
                entity,
                ..descriptor(clip, NativeAudioBus::Sfx)
            })
            .expect("retained voice");
        let call = bridge.take_staged_call().expect("audio call");
        let created = |frame: &PresentationFrameDiff| {
            frame.ops.iter().any(|op| {
                matches!(
                    op,
                    PresentationOp::Audio {
                        op: AudioProjectionOp::Create { descriptor, .. }
                            | AudioProjectionOp::Restore { descriptor, .. },
                        ..
                    } if descriptor.pitch == 6.0
                        && descriptor.volume == 2.0
                        && matches!(
                            descriptor.emitter,
                            AudioEmitter::EntityAttached { entity: id, .. } if id == entity
                        )
                )
            })
        };
        assert!(created(call.frame.as_ref().expect("audio frame")));
        bridge.commit(call);
        assert!(created(&bridge.snapshot_frame()));
    }

    #[test]
    fn baseline_recreates_retained_audio_without_replaying_one_shots() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted clip");
        let voice = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("retained voice");
        bridge
            .control_voice(voice, NativeAudioVoiceControl::Pause)
            .expect("paused retained voice");
        bridge
            .set_bus_muted(NativeAudioBus::Ui, true)
            .expect("muted UI bus");
        bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"historical-one-shot".as_ptr(),
                    len: b"historical-one-shot".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot remains historical");
        let call = bridge.take_staged_call().expect("committed audio call");
        bridge.commit(call);

        let before = bridge.state.projector.readout();
        let baseline = bridge.snapshot_frame();
        assert!(baseline.ops.iter().all(|op| !matches!(
            op,
            PresentationOp::Audio {
                op: AudioProjectionOp::Emit { .. },
                ..
            }
        )));
        assert!(matches!(
            baseline.ops.first(),
            Some(PresentationOp::Audio {
                op: AudioProjectionOp::Restore { .. },
                ..
            })
        ));
        assert_eq!(
            baseline.ops.len(),
            13,
            "one restored voice and four bus states"
        );
        assert_eq!(bridge.state.projector.readout(), before);
    }

    #[test]
    fn staged_update_time_restores_playing_cursor_and_quiets_completed_one_shot_voices() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted clip");
        let voice = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("retained one-shot voice");
        let initial = bridge.take_staged_call().expect("initial call");
        bridge.commit(initial);

        bridge.begin_call();
        bridge.advance_elapsed(0.75, 0.0);
        let staged = bridge.take_staged_call().expect("staged elapsed state");
        bridge.commit(staged);
        let baseline = bridge.snapshot_frame();
        assert!(matches!(
            &baseline.ops[0],
            PresentationOp::Audio { op: AudioProjectionOp::Restore {
                handle, desired_state: AudioVoiceDesiredState::Playing, cursor_seconds, ..
            }, .. } if *handle == AudioHandle::new(voice.value) && (*cursor_seconds - 0.75).abs() < f64::EPSILON
        ));

        bridge.begin_call();
        bridge.advance_elapsed(0.5, 0.0);
        let staged = bridge.take_staged_call().expect("completed elapsed state");
        bridge.commit(staged);
        let baseline = bridge.snapshot_frame();
        assert!(matches!(
            &baseline.ops[0],
            PresentationOp::Audio { op: AudioProjectionOp::Restore {
                desired_state: AudioVoiceDesiredState::Paused, cursor_seconds, ..
            }, .. } if (*cursor_seconds - 1.0).abs() < f64::EPSILON
        ));
    }

    #[test]
    fn each_bus_cursor_advances_on_its_clock_and_a_product_can_change_it() {
        let mut content = BTreeMap::new();
        content.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(content);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("admitted clip");
        let clock = |bridge: &mut RuntimeAudioBridge, bus| bridge.read_bus(bus).unwrap().clock;
        assert_eq!(
            [
                NativeAudioBus::Sfx,
                NativeAudioBus::Ambient,
                NativeAudioBus::Ui,
                NativeAudioBus::Music,
            ]
            .map(|bus| clock(&mut bridge, bus)),
            [
                NativeAudioClock::World,
                NativeAudioClock::Host,
                NativeAudioClock::Host,
                NativeAudioClock::Host,
            ],
            "effects follow the world; music, ambience and UI the host"
        );
        let effect = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Sfx))
            .expect("effect voice");
        let music = bridge
            .create_voice(descriptor(clip, NativeAudioBus::Music))
            .expect("music voice");
        let call = bridge.take_staged_call().expect("first call");
        bridge.commit(call);
        let cursor = |bridge: &RuntimeAudioBridge, voice: NativeAudioVoiceHandle| {
            bridge
                .state
                .projector
                .voice(AudioHandle::new(voice.value))
                .expect("voice")
                .cursor_seconds
        };

        // A held update: no world time, a quarter second of host time.
        bridge.begin_call();
        bridge.advance_elapsed(0.0, 0.25);
        let call = bridge.take_staged_call().expect("held update");
        bridge.commit(call);
        assert_eq!(cursor(&bridge, effect), 0.0, "the effect holds");
        assert_eq!(cursor(&bridge, music), 0.25, "the music plays on");

        // Slow motion: world time at half the host's.
        bridge.begin_call();
        bridge.advance_elapsed(0.125, 0.25);
        let call = bridge.take_staged_call().expect("slow update");
        bridge.commit(call);
        assert_eq!(cursor(&bridge, effect), 0.125);
        assert_eq!(cursor(&bridge, music), 0.5);

        // The product moves Music onto world time; it holds from then on.
        bridge.begin_call();
        bridge
            .set_bus_clock(NativeAudioBus::Music, NativeAudioClock::World)
            .expect("music follows the world");
        assert_eq!(
            clock(&mut bridge, NativeAudioBus::Music),
            NativeAudioClock::World
        );
        bridge.advance_elapsed(0.0, 0.25);
        let call = bridge.take_staged_call().expect("override call");
        bridge.commit(call);
        assert_eq!(
            cursor(&bridge, music),
            0.5,
            "music now holds with the world"
        );
        assert!(
            bridge.snapshot_frame().ops.iter().any(|op| matches!(
                op,
                PresentationOp::Audio {
                    op: AudioProjectionOp::BusControl {
                        bus: AudioBus::Music,
                        control: AudioBusControl::SetClock {
                            clock: AudioClock::World
                        },
                    },
                    ..
                }
            )),
            "a fresh realization follows the product's clock"
        );
    }

    #[test]
    fn one_report_larger_than_the_store_keeps_its_newest_facts() {
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        let fact = |fact_id| AudioRealizationFact::NaturalCompletionRetainedVoice {
            fact_id,
            sequence: 0,
            voice_handle: 1,
        };
        // 130 facts and then an already accepted one, in a single report.
        bridge
            .ingest_realized_feedback(false, 0, (1..=130).map(fact).chain([fact(4)]))
            .expect("any report is ingested");
        bridge.begin_call();
        let result = bridge.read_realization().expect("realization facts");
        let facts = copied(result.facts, result.facts_len);
        assert_eq!(
            (
                facts.len(),
                facts[0].fact_id,
                facts[127].fact_id,
                result.evicted_fact_count
            ),
            (128, 3, 130, 2)
        );
        bridge.end_call();
    }

    #[test]
    fn retains_realization_facts_separately_with_cumulative_evictions() {
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge
            .ingest_realized_feedback(
                true,
                3,
                [AudioRealizationFact::NaturalCompletionOneShot {
                    fact_id: 4,
                    sequence: 2,
                    signal_handle: 7,
                }],
            )
            .expect("initial owner snapshot");
        bridge.begin_call();
        assert_eq!(
            {
                let result = bridge
                    .read_realization()
                    .expect("committed realization readout");
                (
                    copied(result.facts, result.facts_len).len(),
                    result.evicted_fact_count,
                )
            },
            (1, 3)
        );
        let result = bridge.read_realization().expect("realization facts");
        assert_eq!(
            copied(result.facts, result.facts_len)[0],
            NativeAudioRealizationFact {
                kind: NativeAudioRealizationFactKind::NaturalCompletionOneShot,
                fact_id: 4,
                sequence: 2,
                signal_handle: 7,
                voice_value: 0,
                code: NativeAudioDiagnosticCode::None,
            }
        );
        bridge.end_call();
        // A retry is deduplicated, while a newer reported cumulative eviction
        // count remains visible independently of local store evictions.
        bridge
            .ingest_realized_feedback(
                false,
                5,
                [AudioRealizationFact::NaturalCompletionOneShot {
                    fact_id: 4,
                    sequence: 2,
                    signal_handle: 7,
                }],
            )
            .expect("idempotent retry");
        bridge.begin_call();
        assert_eq!(
            bridge
                .read_realization()
                .expect("updated realization readout")
                .evicted_fact_count,
            5
        );
        bridge.end_call();
        bridge.reset_realized_feedback();
        bridge.begin_call();
        let replaced = bridge
            .read_realization()
            .expect("replacement owner readout");
        assert_eq!((replaced.facts_len, replaced.evicted_fact_count), (0, 0));
    }

    #[test]
    fn reopening_a_clip_reuses_its_content_identity_under_any_filename() {
        const PATH: &str = "audio/ß #1 звук.wav";
        let content = RuntimeContentBridge::new(BTreeMap::from([(PATH.to_owned(), wav())]));
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.bind_content(&content);
        bridge.begin_call();
        let request = NativeAudioClipRequest {
            path: NativeUtf8Slice {
                bytes: PATH.as_ptr(),
                len: PATH.len(),
            },
        };
        let hashes = crate::content::tests::body_hashes();
        let first = bridge.open_clip(&request).unwrap();
        let second = bridge.open_clip(&request).unwrap();
        let preloaded = bridge.preload_optional(&request).unwrap();
        assert_eq!(crate::content::tests::body_hashes(), hashes + 1);
        assert_eq!([second, preloaded.clip], [first; 2]);
        let state = &bridge.staged_ref().unwrap().state;
        let clip = &state.clips[&first.value];
        assert_eq!(clip.owners, 3);
        assert_eq!(clip.resource.path(), format!("content/{PATH}"));
        assert!(clip
            .resource
            .shared_bytes()
            .same(&content.retained_path(PATH).unwrap().bytes));
    }

    #[test]
    fn admits_content_references_after_selection_and_releases_shared_clips() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/bundle.wav".to_owned(), wav());
        let mut content = Box::new(RuntimeContentBridge::new(resources));
        let content_api = crate::content::api(&mut content);
        let mut reference = NativeContentReferenceHandle::default();
        let path = b"audio/bundle.wav";
        assert_eq!(
            unsafe {
                (content_api.open_reference)(
                    content_api.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.bind_content(&content);
        bridge.seal_resource_selection();
        bridge.begin_call();
        let first = bridge
            .open_clip_from_content(NativeAudioClipFromContentRequest { content: reference })
            .expect("reference admission after Create selection");
        let second = bridge
            .open_clip_from_content(NativeAudioClipFromContentRequest { content: reference })
            .expect("same immutable clip has another owner");
        assert_eq!(first, second);
        assert_eq!(
            unsafe { (content_api.destroy_reference)(content_api.context, reference) },
            ABI_OK,
            "audio has copied its Engine-owned retained resource"
        );
        let voice = bridge
            .create_voice(descriptor(first, NativeAudioBus::Sfx))
            .expect("retained voice");
        bridge.destroy_clip(first).expect("first owner releases");
        // The final owner releases it while a voice still plays it; the
        // voice goes on, as the mixer holds its decoded clip.
        bridge
            .destroy_clip(second)
            .expect("final owner releases resource");
        // It still moves and changes level, every update.
        for step in 1..=2 {
            bridge
                .update_voice(NativeAudioVoiceUpdateRequest {
                    voice,
                    descriptor: NativeAudioSourceDescriptor {
                        volume: 0.1 * step as f32,
                        emitter_kind: NativeAudioEmitterKind::World3d,
                        position: NativeVec3 {
                            x: step as f32,
                            y: 0.0,
                            z: 0.0,
                        },
                        ..descriptor(first, NativeAudioBus::Sfx)
                    },
                })
                .expect("a voice of a released clip updates");
        }
        // Playing the released clip anew refuses.
        assert_eq!(
            bridge
                .create_voice(descriptor(first, NativeAudioBus::Sfx))
                .expect_err("released clip")
                .code(),
            "CSHARP_AUDIO_CLIP_HANDLE"
        );
        bridge.destroy_voice(voice).expect("voice release");
        let call = bridge.take_staged_call().expect("staged resource release");
        bridge.commit(call);
        assert_eq!(bridge.render_resources().count(), 0);
    }

    #[test]
    fn waits_for_one_shot_completion_before_releasing_final_clip_owner() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(resources);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("clip");
        let signal = bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"release-after-completion".as_ptr(),
                    len: b"release-after-completion".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        let call = bridge.take_staged_call().expect("initial call");
        bridge.commit(call);
        bridge.begin_call();
        assert!(
            bridge.destroy_clip(clip).is_err(),
            "pending one-shot owns final clip"
        );
        bridge.end_call();
        bridge
            .ingest_realized_feedback(
                false,
                0,
                [AudioRealizationFact::NaturalCompletionOneShot {
                    fact_id: 1,
                    sequence: 0,
                    signal_handle: signal.value,
                }],
            )
            .expect("completion feedback");
        bridge.begin_call();
        bridge
            .destroy_clip(clip)
            .expect("completed signal releases clip");
        let call = bridge.take_staged_call().expect("release call");
        bridge.commit(call);
        assert_eq!(bridge.render_resources().count(), 0);
    }

    #[test]
    fn retires_pending_one_shot_before_releasing_final_clip_owner() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(resources);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("clip");
        let signal = bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"retire-before-release".as_ptr(),
                    len: b"retire-before-release".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        bridge.end_call();

        bridge.begin_call();
        bridge
            .retire_one_shot(signal)
            .expect("pending one-shot retires");
        bridge
            .retire_one_shot(signal)
            .expect("repeated retirement is idempotent");
        bridge
            .destroy_clip(clip)
            .expect("retirement releases the pending clip owner");
        let call = bridge.take_staged_call().expect("retirement call");
        let frame = call.frame.as_ref().expect("retirement projection");
        assert!(matches!(
            frame.ops.as_slice(),
            [PresentationOp::Audio {
                op: AudioProjectionOp::Retire { signal_handle },
                ..
            }] if signal_handle.raw() == signal.value
        ));
        bridge.commit(call);
        assert_eq!(bridge.render_resources().count(), 0);
    }

    #[test]
    fn retiring_completed_one_shot_is_idempotent() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(resources);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("clip");
        let signal = bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"retire-after-completion".as_ptr(),
                    len: b"retire-after-completion".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        bridge.end_call();
        bridge
            .ingest_realized_feedback(
                false,
                0,
                [AudioRealizationFact::NaturalCompletionOneShot {
                    fact_id: 1,
                    sequence: 0,
                    signal_handle: signal.value,
                }],
            )
            .expect("completion feedback");
        bridge.begin_call();
        bridge
            .retire_one_shot(signal)
            .expect("completed one-shot is already retired");
        bridge
            .destroy_clip(clip)
            .expect("completed signal releases clip");
        let call = bridge.take_staged_call().expect("release call");
        assert!(
            call.frame.is_none(),
            "no operation is needed after completion"
        );
        bridge.commit(call);
        assert_eq!(bridge.render_resources().count(), 0);
    }

    #[test]
    fn terminal_one_shot_diagnostic_releases_only_its_matching_clip() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(resources);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("clip");
        let signal = bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"failed-one-shot".as_ptr(),
                    len: b"failed-one-shot".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        let call = bridge.take_staged_call().expect("initial call");
        bridge.commit(call);
        bridge
            .ingest_realized_feedback(
                false,
                0,
                [AudioRealizationFact::Diagnostic {
                    fact_id: 1,
                    code: NativeAudioDiagnosticCode::DecodeFailed,
                    sequence: 0,
                    signal_handle: Some(signal.value),
                    voice_handle: None,
                }],
            )
            .expect("terminal signal diagnostic");
        bridge.begin_call();
        let result = bridge.read_realization().expect("diagnostic readout");
        assert_eq!(
            copied(result.facts, result.facts_len)[0].signal_handle,
            signal.value,
            "the public realization receipt retains the terminal signal identity"
        );
        bridge
            .destroy_clip(clip)
            .expect("signal-specific terminal diagnostic releases clip");
    }

    #[test]
    fn admits_distinct_content_versions_at_one_path_as_distinct_audio_assets() {
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        let first = wav();
        let mut second = first.to_vec();
        second[44] = 7;
        bridge.begin_call();
        let first = bridge
            .admit_clip(("audio/revision.wav".to_owned(), first, Default::default()))
            .expect("first content version");
        let second = bridge
            .admit_clip((
                "audio/revision.wav".to_owned(),
                crate::ContentBytes::from(second),
                Default::default(),
            ))
            .expect("second content version");
        assert_ne!(
            first, second,
            "path does not alias immutable content versions"
        );
        let state = &bridge.staged_ref().expect("audio call").state;
        assert_eq!(state.digests.len(), 2);
        assert_ne!(
            state.clips[&first.value].asset, state.clips[&second.value].asset,
            "render assets are keyed by immutable body identity"
        );
    }

    #[test]
    fn feedback_overflow_requires_owner_reset_before_pending_one_shot_release() {
        let mut resources = BTreeMap::new();
        resources.insert("audio/trial.wav".to_owned(), wav());
        let mut bridge = RuntimeAudioBridge::new(resources);
        bridge.begin_call();
        let path = b"audio/trial.wav";
        let clip = bridge
            .open_clip(&NativeAudioClipRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
            })
            .expect("clip");
        bridge
            .emit(NativeAudioEmitRequest {
                signal_id: NativeUtf8Slice {
                    bytes: b"lost-terminal-fact".as_ptr(),
                    len: b"lost-terminal-fact".len(),
                },
                descriptor: descriptor(clip, NativeAudioBus::Ui),
            })
            .expect("one-shot");
        let call = bridge.take_staged_call().expect("initial call");
        bridge.commit(call);
        bridge
            .ingest_realized_feedback(false, 1, [])
            .expect("host feedback overflow observation");
        bridge.begin_call();
        let error = bridge
            .destroy_clip(clip)
            .expect_err("unknown terminal fact stays live");
        assert_eq!(error.code(), "CSHARP_AUDIO_CLIP_FEEDBACK_LOST");
        bridge.end_call();
        bridge.reset_realized_feedback();
        bridge.begin_call();
        bridge
            .destroy_clip(clip)
            .expect("owner reset cancels outstanding one-shots");
    }

    #[test]
    fn an_acoustic_space_names_a_live_session_and_a_query_answers_each_point() {
        let mut spatial_bridge = crate::spatial::RuntimeSpatialBridge::new();
        let spatial_api = crate::spatial::api(&mut spatial_bridge);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut bridge = RuntimeAudioBridge::new(BTreeMap::new());
        bridge.set_collision_source(spatial_bridge.collision_source());
        let audio = api(&mut bridge);
        let mut error: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let unknown = NativeAudioAcousticSpaceRequest {
            session: NativeSpatialSessionHandle { value: 999 },
            reverb_level: 1.0,
        };
        let bridge = unsafe { &mut *audio.context.cast::<RuntimeAudioBridge>() };
        bridge.begin_call();
        assert_eq!(
            unsafe { (audio.set_acoustic_space)(audio.context, &unknown, &mut error) },
            0
        );
        let named = NativeAudioAcousticSpaceRequest {
            session,
            reverb_level: 0.5,
        };
        assert_eq!(
            unsafe { (audio.set_acoustic_space)(audio.context, &named, &mut error) },
            ABI_OK
        );
        let near = NativeVec3 {
            x: 4.0,
            y: 0.0,
            z: 0.0,
        };
        let far = NativeVec3 {
            x: 40.0,
            y: 0.0,
            z: 0.0,
        };
        let points = [near, far];
        let request = NativeAudioArrivalRequest {
            session,
            source: NativeVec3::default(),
            range: 20.0,
            rolloff: NativeAudioRolloff::Linear,
            points: points.as_ptr(),
            points_len: points.len(),
        };
        let mut result = NativeAudioArrivalResult {
            arrivals: std::ptr::null(),
            arrivals_len: 0,
            cells_searched: 0,
            rays_cast: 0,
            truncated: false,
        };
        assert_eq!(
            unsafe { (audio.query_arrival)(audio.context, &request, &mut result, &mut error) },
            ABI_OK
        );
        let arrivals = copied(result.arrivals, result.arrivals_len);
        assert_eq!(arrivals.len(), 2);
        assert_eq!(arrivals[0].path, NativeAudioArrivalPath::Open);
        assert!((arrivals[0].gain - AudioRolloff::Linear.gain(20.0, 4.0)).abs() < 1e-6);
        assert_eq!(arrivals[0].low_pass_hz, crate::acoustics::OPEN_CUTOFF_HZ);
        assert_eq!(arrivals[1].path, NativeAudioArrivalPath::Silent);
        assert_eq!(arrivals[1].gain, 0.0);
        assert_eq!(result.cells_searched, 0);
        let many = [near; 65];
        let too_many = NativeAudioArrivalRequest {
            points: many.as_ptr(),
            points_len: many.len(),
            ..request
        };
        assert_eq!(
            unsafe { (audio.query_arrival)(audio.context, &too_many, &mut result, &mut error) },
            0
        );
        bridge.end_call();
        assert_eq!(
            bridge.acoustic_space(),
            Some(AcousticSpace {
                session: session.value,
                reverb_level: 0.5,
            })
        );
        bridge.begin_call();
        assert_eq!(
            unsafe {
                (audio.clear_acoustic_space)(
                    audio.context,
                    &NativeAudioClearAcousticSpaceRequest::default(),
                    &mut error,
                )
            },
            ABI_OK
        );
        bridge.end_call();
        assert_eq!(bridge.acoustic_space(), None);
    }
}
