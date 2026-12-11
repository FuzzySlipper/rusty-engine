use std::{
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
};

use csharp_engine_abi::*;
use render_presentation::{video_frame, VideoClipRef, VideoPlaybackHandle, VideoProjector};

use crate::{
    composition::{borrowed_utf8, ABI_OK},
    content::{ContentIdentity, RuntimeContentBridge},
    render_resources::CsharpRenderResource,
    CsharpEngineServicesError,
};

const MAX_VIDEO_FACTS: usize = 128;

#[derive(Clone, Default)]
struct VideoState {
    projector: VideoProjector,
    active: Option<(u64, CsharpRenderResource)>,
    next_handle: u64,
}

pub(crate) struct RuntimeVideoCall {
    state: VideoState,
    pub(crate) frame: Option<render_presentation::PresentationFrameDiff>,
}

/// Renderer realization observations are copied into this Engine owner between
/// admitted product calls. Renderer timing never mutates product policy.
#[derive(Clone, Copy)]
pub enum VideoRealizationFact {
    Completed {
        fact_id: u64,
        handle: u64,
    },
    Skipped {
        fact_id: u64,
        handle: u64,
    },
    Failed {
        fact_id: u64,
        handle: u64,
        failure: NativeVideoFailureCode,
    },
}

impl VideoRealizationFact {
    fn id(self) -> u64 {
        match self {
            Self::Completed { fact_id, .. }
            | Self::Skipped { fact_id, .. }
            | Self::Failed { fact_id, .. } => fact_id,
        }
    }
}

pub(crate) struct RuntimeVideoBridge {
    state: VideoState,
    content_resources: BTreeMap<String, crate::ContentBytes>,
    staged: Option<RuntimeVideoCall>,
    operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    facts: VecDeque<VideoRealizationFact>,
    evicted: u64,
    renderer_evicted: u64,
    accepted_through: Option<u64>,
    content: Option<*const RuntimeContentBridge>,
    diagnostics: Option<runtime_diagnostics::RuntimeDiagnosticsSink>,
    /// Backing of the latest borrowed Video result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
}

impl RuntimeVideoBridge {
    pub(crate) fn new(content_resources: BTreeMap<String, crate::ContentBytes>) -> Self {
        Self {
            state: VideoState {
                projector: VideoProjector::default(),
                active: None,
                next_handle: 1,
            },
            content_resources,
            staged: None,
            operation_diagnostics: Default::default(),
            facts: VecDeque::new(),
            evicted: 0,
            renderer_evicted: 0,
            accepted_through: None,
            content: None,
            diagnostics: None,
            borrowed: Default::default(),
        }
    }
    pub(crate) fn bind_diagnostics_sink(
        &mut self,
        sink: runtime_diagnostics::RuntimeDiagnosticsSink,
    ) {
        self.diagnostics = Some(sink);
    }

    pub(crate) fn bind_content(&mut self, content: &RuntimeContentBridge) {
        self.content = Some(content as *const RuntimeContentBridge);
    }
    pub(crate) fn begin_call(&mut self) {
        // The call owns the state until it finishes; nothing is copied.
        self.staged = Some(RuntimeVideoCall {
            state: std::mem::take(&mut self.state),
            frame: None,
        });
    }
    pub(crate) fn take_staged_call(
        &mut self,
    ) -> Result<RuntimeVideoCall, CsharpEngineServicesError> {
        self.staged.take().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VIDEO_CALL",
                "video service was called outside a product call",
            )
        })
    }
    pub(crate) fn commit(&mut self, call: RuntimeVideoCall) {
        self.state = call.state;
    }
    /// Ends the open call, keeping its state.
    #[cfg(test)]
    pub(crate) fn end_call(&mut self) {
        let call = self.take_staged_call().expect("an open video call");
        self.commit(call);
    }
    pub(crate) fn render_resources(&self) -> impl Iterator<Item = &CsharpRenderResource> {
        self.state.active.iter().map(|(_, resource)| resource)
    }
    /// Current playback baseline for a fresh attachment.
    pub(crate) fn snapshot_frame(&self) -> render_presentation::PresentationFrameDiff {
        #[cfg(test)]
        crate::appearance::MEDIA_SNAPSHOT_READS.with(|count| count.set(count.get() + 1));
        video_frame(self.state.projector.snapshot())
    }
    pub(crate) fn ingest_realized_feedback(
        &mut self,
        replace: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = VideoRealizationFact>,
    ) -> Result<(), CsharpEngineServicesError> {
        if replace {
            self.facts.clear();
            self.evicted = 0;
            self.renderer_evicted = 0;
            self.accepted_through = None;
        }
        self.renderer_evicted = self.renderer_evicted.max(evicted_fact_count);
        for fact in facts {
            if self.accepted_through.is_some_and(|id| fact.id() <= id) {
                continue;
            }
            if self.facts.len() == MAX_VIDEO_FACTS {
                self.facts.pop_front();
                self.evicted += 1;
            }
            self.accepted_through = Some(fact.id());
            self.facts.push_back(fact);
        }
        Ok(())
    }
    pub(crate) fn reset_realized_feedback(&mut self) {
        let _ = self.ingest_realized_feedback(true, 0, []);
    }
    fn staged(&mut self) -> Result<&mut RuntimeVideoCall, CsharpEngineServicesError> {
        self.staged.as_mut().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VIDEO_CALL",
                "video service was called outside a product call",
            )
        })
    }
    fn play_selected(
        &mut self,
        path: &str,
        bytes: crate::ContentBytes,
        identity: &ContentIdentity,
    ) -> Result<NativeVideoPlaybackHandle, CsharpEngineServicesError> {
        let content_hash = identity.content_hash(&bytes);
        let resource = CsharpRenderResource::admit_video(
            format!("content/{path}"),
            bytes,
            content_hash,
            self.diagnostics.as_ref(),
        )?;
        let staged = self.staged()?;
        let handle = staged.state.next_handle;
        staged.state.next_handle = handle + 1;
        let clip = VideoClipRef {
            asset: resource.identity().to_owned(),
            content_hash: resource.content_hash().to_owned(),
            media_type: "video/webm".to_owned(),
        };
        let op = staged
            .state
            .projector
            .play(VideoPlaybackHandle::new(handle), clip)
            .map_err(|detail| CsharpEngineServicesError::new("CSHARP_VIDEO_PLAY", detail))?;
        staged.state.active = Some((handle, resource));
        staged.frame = Some(video_frame([op]));
        Ok(NativeVideoPlaybackHandle { value: handle })
    }
    fn play(
        &mut self,
        request: &NativePlayVideoRequest,
    ) -> Result<NativeVideoPlaybackHandle, CsharpEngineServicesError> {
        let path =
            unsafe { borrowed_utf8(request.path.bytes, request.path.len, "video resource path")? };
        if let Some(content) = self
            .content
            .and_then(|pointer| unsafe { pointer.as_ref() })
            .and_then(|content| content.retained_path(path))
        {
            return self.play_selected(path, content.bytes, &content.identity);
        }
        let bytes = self.content_resources.get(path).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VIDEO_RESOURCE_UNKNOWN",
                format!("product content has no video resource `{path}`"),
            )
        })?;
        self.play_selected(path, bytes, &ContentIdentity::default())
    }
    fn play_from_content(
        &mut self,
        request: NativePlayVideoFromContentRequest,
    ) -> Result<NativeVideoPlaybackHandle, CsharpEngineServicesError> {
        let retained = self
            .content
            .and_then(|pointer| unsafe { pointer.as_ref() })
            .and_then(|content| content.retained_content(request.content))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VIDEO_CONTENT",
                    "video content reference is not retained",
                )
            })?;
        self.play_selected(&retained.path, retained.bytes, &retained.identity)
    }
    fn stop(
        &mut self,
        handle: NativeVideoPlaybackHandle,
        skip: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged()?;
        let op = if skip {
            staged
                .state
                .projector
                .skip(VideoPlaybackHandle::new(handle.value))
        } else {
            staged
                .state
                .projector
                .stop(VideoPlaybackHandle::new(handle.value))
        }
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VIDEO_HANDLE",
                "video operation does not name active playback",
            )
        })?;
        staged.state.active = None;
        staged.frame = Some(video_frame([op]));
        Ok(())
    }
    fn read(&mut self) -> Result<NativeVideoReadout, CsharpEngineServicesError> {
        let active = self
            .staged()?
            .state
            .active
            .as_ref()
            .map(|(handle, _)| *handle);
        Ok(NativeVideoReadout {
            active: active.is_some(),
            active_handle: NativeVideoPlaybackHandle {
                value: active.unwrap_or(0),
            },
        })
    }
    fn read_realization(
        &mut self,
    ) -> Result<NativeVideoRealizationResult, CsharpEngineServicesError> {
        let _ = self.staged()?;
        let facts = self
            .facts
            .iter()
            .map(|fact| match *fact {
                VideoRealizationFact::Completed { fact_id, handle } => NativeVideoRealizationFact {
                    kind: NativeVideoRealizationFactKind::Completed,
                    fact_id,
                    handle: NativeVideoPlaybackHandle { value: handle },
                    failure: NativeVideoFailureCode::None,
                },
                VideoRealizationFact::Skipped { fact_id, handle } => NativeVideoRealizationFact {
                    kind: NativeVideoRealizationFactKind::Skipped,
                    fact_id,
                    handle: NativeVideoPlaybackHandle { value: handle },
                    failure: NativeVideoFailureCode::None,
                },
                VideoRealizationFact::Failed {
                    fact_id,
                    handle,
                    failure,
                } => NativeVideoRealizationFact {
                    kind: NativeVideoRealizationFactKind::Failed,
                    fact_id,
                    handle: NativeVideoPlaybackHandle { value: handle },
                    failure,
                },
            })
            .collect::<Box<[_]>>();
        let result = NativeVideoRealizationResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            evicted_fact_count: self.evicted.saturating_add(self.renderer_evicted),
        };
        self.borrowed.hold(facts);
        Ok(result)
    }
}

macro_rules! call { ($name:ident, $method:ident $(, $arg:ident : $ty:ty )* => $out:ty) => { pub(crate) unsafe extern "C" fn $name(context: *mut c_void, $($arg: $ty,)* result: *mut $out, operation_error: *mut NativeOperationErrorReceipt) -> i32 { if !operation_error.is_null() { unsafe { *operation_error = std::mem::zeroed() }; } if context.is_null() || result.is_null() { return 0; } let bridge = unsafe { &mut *context.cast::<RuntimeVideoBridge>() }; match bridge.$method($($arg),*) { Ok(value) => { unsafe { *result = value; } ABI_OK }, Err(error) => { bridge.operation_diagnostics.retain(&error, operation_error); 0 } } } }; }
pub(crate) unsafe extern "C" fn play_video(
    context: *mut c_void,
    request: *const NativePlayVideoRequest,
    result: *mut NativeVideoPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if request.is_null() {
        return 0;
    }
    unsafe { play_video_call(context, &*request, result, operation_error) }
}
pub(crate) unsafe extern "C" fn play_video_from_content(
    context: *mut c_void,
    request: *const NativePlayVideoFromContentRequest,
    result: *mut NativeVideoPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVideoBridge>() };
    match bridge.play_from_content(unsafe { *request }) {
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
call!(play_video_call, play, request: &NativePlayVideoRequest => NativeVideoPlaybackHandle);
pub(crate) unsafe extern "C" fn stop_video(
    context: *mut c_void,
    handle: NativeVideoPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVideoBridge>() };
    match bridge.stop(handle, false) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
pub(crate) unsafe extern "C" fn skip_video(
    context: *mut c_void,
    handle: NativeVideoPlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    if !operation_error.is_null() {
        unsafe { *operation_error = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVideoBridge>() };
    match bridge.stop(handle, true) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, operation_error);
            0
        }
    }
}
call!(read_video, read => NativeVideoReadout);
call!(read_video_realization, read_realization => NativeVideoRealizationResult);

pub(crate) fn api(bridge: &mut RuntimeVideoBridge) -> NativeVideoApi {
    NativeVideoApi {
        context: (bridge as *mut RuntimeVideoBridge).cast(),
        play: play_video,
        play_from_content: play_video_from_content,
        stop: stop_video,
        skip: skip_video,
        read: read_video,
        read_realization: read_video_realization,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn plays_a_retained_content_reference_without_a_path_resource_map() {
        let mut files = BTreeMap::new();
        files.insert(
            "cinematic.webm".to_owned(),
            crate::ContentBytes::from(&[0x1a, 0x45, 0xdf, 0xa3, b'w', b'e', b'b', b'm'][..]),
        );
        let mut content = RuntimeContentBridge::new(files);
        let content_api = crate::content::api(&mut content);
        let path = b"cinematic.webm";
        let mut reference = NativeContentReferenceHandle::default();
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
        let mut bridge = RuntimeVideoBridge::new(BTreeMap::new());
        bridge.bind_content(&content);
        bridge.begin_call();
        let handle = bridge
            .play_from_content(NativePlayVideoFromContentRequest { content: reference })
            .expect("retained video content plays");
        assert_ne!(handle.value, 0);
        assert_eq!(
            bridge.render_resources().count(),
            0,
            "uncommitted calls do not publish resources"
        );
        let call = bridge.take_staged_call().expect("staged video call");
        bridge.commit(call);
        assert_eq!(bridge.render_resources().count(), 1);
    }

    #[test]
    fn renderer_and_runtime_evictions_accumulate_independently() {
        let mut bridge = RuntimeVideoBridge::new(BTreeMap::new());
        bridge
            .ingest_realized_feedback(
                true,
                2,
                (1..=129).map(|fact_id| VideoRealizationFact::Completed {
                    fact_id,
                    handle: fact_id,
                }),
            )
            .unwrap();
        bridge.ingest_realized_feedback(false, 4, []).unwrap();
        bridge.begin_call();
        assert_eq!(bridge.read_realization().unwrap().evicted_fact_count, 5);
        bridge.end_call();
        bridge.ingest_realized_feedback(false, 4, []).unwrap();
        bridge.begin_call();
        assert_eq!(bridge.read_realization().unwrap().evicted_fact_count, 5);
    }

    #[test]
    fn realization_readout_preserves_renderer_eviction_count_and_reset_clears_it() {
        let mut bridge = RuntimeVideoBridge::new(BTreeMap::new());
        bridge
            .ingest_realized_feedback(
                true,
                3,
                [VideoRealizationFact::Completed {
                    fact_id: 7,
                    handle: 2,
                }],
            )
            .expect("bounded renderer feedback");
        bridge.begin_call();
        let readout = bridge.read_realization().expect("read realization");
        assert_eq!(readout.facts_len, 1);
        let fact = unsafe { *readout.facts };
        assert_eq!(fact.fact_id, 7);
        assert_eq!(readout.evicted_fact_count, 3);
        bridge.end_call();

        bridge.reset_realized_feedback();
        bridge.begin_call();
        let reset = bridge.read_realization().expect("read reset realization");
        assert_eq!(reset.facts_len, 0);
        assert_eq!(reset.evicted_fact_count, 0);
    }
}
