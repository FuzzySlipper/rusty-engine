mod baselines;
mod bind;
mod content;
mod debug;
mod faults;
mod gameplay_time;
mod input_binding;
mod input_mappings;
mod native_input;
mod paused_input;
mod session;
mod shutdown;
mod tweens;

use super::*;
use crate::content::content_error;
use crate::exercise::{input_clear, payload_intent};
use crate::product_calls::ABI_OK;
use runtime_input::AxisValue;
use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering},
    Mutex, PoisonError,
};

/// The runtime under test has no outputs.
type CsharpProductRuntime = super::CsharpProductRuntime<()>;

/// A publication's kind with its graphics or presentation frame, as JSON
/// to inspect.
fn publication_value(output: &RuntimePublication) -> serde_json::Value {
    let kind = publication_kind(output);
    match output {
        RuntimePublication::Frame(frame) => serde_json::json!({ "kind": kind, "frame": frame }),
        RuntimePublication::Presentation(frame) => {
            serde_json::json!({ "kind": kind, "frame": frame })
        }
        _ => serde_json::json!({ "kind": kind }),
    }
}

fn publication_kind(output: &RuntimePublication) -> &'static str {
    match output {
        RuntimePublication::Binding { .. } => "binding",
        RuntimePublication::CompleteBaseline { .. } => "complete-baseline",
        RuntimePublication::Frame(_) => "frame",
        RuntimePublication::ViewComposition(_) => "view-composition",
        RuntimePublication::Presentation(_) => "presentation",
        RuntimePublication::UiProjection(_) => "ui-projection",
    }
}

static CONTENT_FIXTURE_SEQUENCE: AtomicU64 = AtomicU64::new(1);

static DROP_FIXTURE_GATE: Mutex<()> = Mutex::new(());
static DROP_CALLBACK_STATUS: AtomicI32 = AtomicI32::new(ABI_OK);
static UPDATE_CALLBACK_STATUS: AtomicI32 = AtomicI32::new(ABI_OK);
static UPDATE_CALLBACK_CALLS: AtomicUsize = AtomicUsize::new(0);
static UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC: AtomicBool = AtomicBool::new(false);
static UPDATE_CALLBACK_DIAGNOSTIC_STATUS: AtomicI32 = AtomicI32::new(0);
static UPDATE_CALLBACK_PUBLISH_UI: AtomicBool = AtomicBool::new(false);
static FIXTURE_UI_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static FIXTURE_UI_OPEN: AtomicUsize = AtomicUsize::new(0);
static FIXTURE_UI_PUBLISH: AtomicUsize = AtomicUsize::new(0);
/// The gameplay time table from the last fixture create.
struct FixtureGameplayTime(NativeGameplayTimeApi);

// SAFETY: tests serialize fixture products with DROP_FIXTURE_GATE and use
// the table only inside that product's callbacks.
unsafe impl Send for FixtureGameplayTime {}
static FIXTURE_GAMEPLAY_TIME: Mutex<Option<FixtureGameplayTime>> = Mutex::new(None);

static FIXTURE_DIAGNOSTICS_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static FIXTURE_DIAGNOSTICS_PUBLISH: AtomicUsize = AtomicUsize::new(0);
static AUDIO_DISPOSE_FIXTURE_ENABLED: AtomicBool = AtomicBool::new(false);
static AUDIO_DISPOSE_FIXTURE_ACTIVE: AtomicBool = AtomicBool::new(false);
static AUDIO_DISPOSE_AUDIO_CONTEXT: AtomicUsize = AtomicUsize::new(0);
static AUDIO_DISPOSE_AUDIO_DESTROY: AtomicUsize = AtomicUsize::new(0);
static AUDIO_DISPOSE_CLIP: AtomicU64 = AtomicU64::new(0);
static AUDIO_DISPOSE_DESTROY_STATUS: AtomicI32 = AtomicI32::new(-1);
static DROP_EVENTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

static DIRECT_INPUT_FIXTURE_GATE: Mutex<()> = Mutex::new(());
static DIRECT_INPUT_CALLBACK_EVENTS: Mutex<Vec<Vec<DirectInputCallbackEvent>>> =
    Mutex::new(Vec::new());

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectInputCallbackEvent {
    kind: NativeInputEventKind,
    provenance: NativeInputProvenance,
    phase: NativeInputPhase,
    sequence: u64,
    intent: Vec<u8>,
    payload_contract: Vec<u8>,
    payload_data: Vec<u8>,
}

unsafe fn copy_callback_bytes(bytes: *const u8, len: usize) -> Vec<u8> {
    if len == 0 {
        return Vec::new();
    }
    // SAFETY: the generated callback borrows every input slice for this
    // call, and this fixture copies the requested non-empty range before
    // returning.
    unsafe { std::slice::from_raw_parts(bytes, len).to_vec() }
}

unsafe extern "C" fn direct_input_fixture_update(
    _handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    // SAFETY: the runtime supplies valid callback arguments for this
    // immediate generated-boundary fixture invocation.
    let args = unsafe { args.as_ref().expect("direct-input update arguments") };
    DIRECT_INPUT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        // SAFETY: `events` is borrowed for this callback with the declared
        // count.
        .push(unsafe { capture_callback_events(args.events, args.event_count) });
    // SAFETY: the fixture owns the callback result pointer.
    unsafe { *result = NativeProductUpdateResult::None };
    ABI_OK
}

static PAUSED_INTENT_CALLBACK_EVENTS: Mutex<Vec<Vec<DirectInputCallbackEvent>>> =
    Mutex::new(Vec::new());
static PAUSED_INTENT_CALLBACK_STATUS: AtomicI32 = AtomicI32::new(ABI_OK);

unsafe extern "C" fn paused_intent_fixture(
    _handle: *mut c_void,
    events: *const NativeInputEvent,
    count: usize,
) -> i32 {
    PAUSED_INTENT_CALLBACK_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        // SAFETY: `events` is borrowed for this callback with the declared
        // count.
        .push(unsafe { capture_callback_events(events, count) });
    PAUSED_INTENT_CALLBACK_STATUS.load(Ordering::SeqCst)
}

/// # Safety
/// `events` points to `count` events whose byte slices stay valid for the
/// call; the fixture copies them before returning.
unsafe fn capture_callback_events(
    events: *const NativeInputEvent,
    count: usize,
) -> Vec<DirectInputCallbackEvent> {
    // SAFETY: guaranteed by the caller.
    let events = unsafe { std::slice::from_raw_parts(events, count) };
    events
        .iter()
        .map(|event| DirectInputCallbackEvent {
            kind: event.kind,
            provenance: event.provenance,
            phase: event.phase,
            sequence: event.sequence.value,
            // SAFETY: these byte slices remain valid for this callback.
            intent: unsafe { copy_callback_bytes(event.intent, event.intent_len) },
            // SAFETY: these byte slices remain valid for this callback.
            payload_contract: unsafe {
                copy_callback_bytes(event.payload_contract, event.payload_contract_len)
            },
            // SAFETY: these byte slices remain valid for this callback.
            payload_data: unsafe {
                copy_callback_bytes(event.payload_data, event.payload_data_len)
            },
        })
        .collect()
}

fn record_drop_event(event: &'static str) {
    DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
}

fn fixture_utf8(bytes: &'static [u8]) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: bytes.as_ptr(),
        len: bytes.len(),
    }
}

unsafe extern "C" fn drop_fixture_create(
    args: *const NativeProductCreateArgs,
    handle: *mut *mut c_void,
    _error: *mut NativeProductCallError,
) -> i32 {
    // SAFETY: product creation receives the live Engine service table;
    // this fixture copies only the one diagnostics function/context needed
    // by its immediate update callback.
    let diagnostics = unsafe { (*args).engine.diagnostics };
    FIXTURE_DIAGNOSTICS_CONTEXT.store(diagnostics.context as usize, Ordering::SeqCst);
    FIXTURE_DIAGNOSTICS_PUBLISH.store(diagnostics.publish as usize, Ordering::SeqCst);
    *FIXTURE_GAMEPLAY_TIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        Some(FixtureGameplayTime(unsafe { (*args).engine.gameplay_time }));
    let ui = unsafe { (*args).engine.ui };
    FIXTURE_UI_CONTEXT.store(ui.context as usize, Ordering::SeqCst);
    FIXTURE_UI_OPEN.store(ui.open_stream as usize, Ordering::SeqCst);
    FIXTURE_UI_PUBLISH.store(ui.publish_projection as usize, Ordering::SeqCst);
    let audio = unsafe { (*args).engine.audio };
    AUDIO_DISPOSE_AUDIO_CONTEXT.store(audio.context as usize, Ordering::SeqCst);
    AUDIO_DISPOSE_AUDIO_DESTROY.store(audio.destroy_clip as usize, Ordering::SeqCst);
    if AUDIO_DISPOSE_FIXTURE_ENABLED.swap(false, Ordering::SeqCst) {
        let path = b"audio/dispose.wav";
        let request = NativeAudioClipRequest {
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
        };
        let open: NativeOpenAudioClip = unsafe { std::mem::transmute(audio.open_clip as usize) };
        let mut clip = NativeAudioClipHandle::default();
        let mut operation_error = unsafe { std::mem::zeroed() };
        let open_status = unsafe { open(audio.context, &request, &mut clip, &mut operation_error) };
        if open_status != ABI_OK {
            return open_status;
        }
        let signal_id = b"dispose-one-shot";
        let emit: NativeEmitAudio = unsafe { std::mem::transmute(audio.emit as usize) };
        let mut signal = NativeAudioSignalHandle::default();
        let mut operation_error = unsafe { std::mem::zeroed() };
        let emit_status = unsafe {
            emit(
                audio.context,
                &NativeAudioEmitRequest {
                    signal_id: NativeUtf8Slice {
                        bytes: signal_id.as_ptr(),
                        len: signal_id.len(),
                    },
                    descriptor: NativeAudioSourceDescriptor {
                        clip,
                        bus: NativeAudioBus::Sfx,
                        volume: 0.5,
                        pitch: 1.0,
                        looping: false,
                        spatial_blend: 0.0,
                        max_distance: 1.0,
                        rolloff: NativeAudioRolloff::Linear,
                        pan: 0.0,
                        emitter_kind: NativeAudioEmitterKind::Global2d,
                        position: NativeVec3::default(),
                        entity: 0,
                        offset: NativeVec3::default(),
                        acoustics: NativeAudioAcoustics::World,
                    },
                },
                &mut signal,
                &mut operation_error,
            )
        };
        if emit_status != ABI_OK {
            return emit_status;
        }
        AUDIO_DISPOSE_CLIP.store(clip.value, Ordering::SeqCst);
        AUDIO_DISPOSE_DESTROY_STATUS.store(-1, Ordering::SeqCst);
        AUDIO_DISPOSE_FIXTURE_ACTIVE.store(true, Ordering::SeqCst);
    }
    // SAFETY: the fixture provides a non-null opaque value which is never
    // dereferenced by its callbacks.
    unsafe { *handle = std::ptr::NonNull::<u8>::dangling().as_ptr().cast() };
    ABI_OK
}

unsafe extern "C" fn drop_fixture_action(_handle: *mut c_void) -> i32 {
    ABI_OK
}

unsafe extern "C" fn drop_fixture_shutdown(_handle: *mut c_void) -> i32 {
    record_drop_event("shutdown");
    DROP_CALLBACK_STATUS.load(Ordering::SeqCst)
}

unsafe extern "C" fn drop_fixture_update(
    _handle: *mut c_void,
    _args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    UPDATE_CALLBACK_CALLS.fetch_add(1, Ordering::SeqCst);
    if UPDATE_CALLBACK_PUBLISH_DIAGNOSTIC.swap(false, Ordering::SeqCst) {
        let publish = FIXTURE_DIAGNOSTICS_PUBLISH.load(Ordering::SeqCst);
        let context = FIXTURE_DIAGNOSTICS_CONTEXT.load(Ordering::SeqCst);
        let request = NativeDiagnosticsPublishRequest {
            severity: NativeDiagnosticsSeverity::Info,
            disposition: NativeDiagnosticsDisposition::Accepted,
            source: fixture_utf8(b"fixture"),
            code: fixture_utf8(b"FIXTURE_IMMEDIATE_MUTATION"),
            message: fixture_utf8(b"committed before callback escape"),
            correlation: fixture_utf8(b"fixture-update"),
        };
        // SAFETY: `drop_fixture_create` captured this function table from
        // the currently loaded runtime; the call occurs synchronously
        // inside its update callback while the service set remains live.
        let publish: NativePublishDiagnostics = unsafe { std::mem::transmute(publish) };
        let status = unsafe { publish(context as *mut c_void, &request, std::ptr::null_mut()) };
        UPDATE_CALLBACK_DIAGNOSTIC_STATUS.store(status, Ordering::SeqCst);
    }
    if UPDATE_CALLBACK_PUBLISH_UI.swap(false, Ordering::SeqCst) {
        publish_fixture_ui_projection();
    }
    // SAFETY: the fixture owns the provided writable result pointer.
    unsafe { *result = NativeProductUpdateResult::None };
    UPDATE_CALLBACK_STATUS.load(Ordering::SeqCst)
}

/// Opens one UI stream and publishes `true` on it, as a product HUD would.
fn publish_fixture_ui_projection() {
    let context = FIXTURE_UI_CONTEXT.load(Ordering::SeqCst) as *mut c_void;
    // SAFETY: `drop_fixture_create` captured these functions from the
    // loaded runtime; this runs synchronously inside its update callback.
    let open: NativeOpenUiStream =
        unsafe { std::mem::transmute(FIXTURE_UI_OPEN.load(Ordering::SeqCst)) };
    let publish: NativePublishUiProjection =
        unsafe { std::mem::transmute(FIXTURE_UI_PUBLISH.load(Ordering::SeqCst)) };
    let request = NativeUiStreamRequest {
        stream: fixture_utf8(b"fixture.hud"),
        contract: fixture_utf8(b"fixture.hud.v1"),
    };
    let mut stream = NativeUiStreamHandle::default();
    let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe { open(context, &request, &mut stream, &mut receipt) },
        ABI_OK
    );
    let node = NativeStructuredValueNode {
        kind: NativeStructuredValueKind::Bool,
        bool_value: 1,
        number_value: 0.0,
        key_offset: 0,
        key_len: 0,
        text_offset: 0,
        text_len: 0,
        first_edge: 0,
        child_count: 0,
    };
    let projection = NativeUiProjection {
        stream,
        value: NativeStructuredValue {
            nodes: &node,
            node_count: 1,
            edges: std::ptr::null(),
            edge_count: 0,
            root: 0,
            utf8: std::ptr::null(),
            utf8_len: 0,
        },
    };
    assert_eq!(
        unsafe { publish(context, &projection, &mut receipt) },
        ABI_OK
    );
}

unsafe extern "C" fn drop_fixture_destroy(_handle: *mut c_void) {
    if AUDIO_DISPOSE_FIXTURE_ACTIVE.swap(false, Ordering::SeqCst) {
        let destroy: NativeDestroyAudioClip =
            unsafe { std::mem::transmute(AUDIO_DISPOSE_AUDIO_DESTROY.load(Ordering::SeqCst)) };
        let mut operation_error = unsafe { std::mem::zeroed() };
        let status = unsafe {
            destroy(
                AUDIO_DISPOSE_AUDIO_CONTEXT.load(Ordering::SeqCst) as *mut c_void,
                NativeAudioClipHandle {
                    value: AUDIO_DISPOSE_CLIP.load(Ordering::SeqCst),
                },
                &mut operation_error,
            )
        };
        AUDIO_DISPOSE_DESTROY_STATUS.store(status, Ordering::SeqCst);
    }
    record_drop_event("destroy");
}

const FIXTURE_DEBUG_CATALOG: &[u8] = br#"{"available":true,"commands":[]}"#;

unsafe extern "C" fn fixture_describe_debug(
    _handle: *mut c_void,
    result: *mut NativeProductDebugResult,
) -> i32 {
    // SAFETY: the fixture receives the call helper's writable result and
    // exposes a static catalog until its matching release.
    unsafe {
        *result = NativeProductDebugResult {
            succeeded: 1,
            message: NativeUtf8Slice {
                bytes: FIXTURE_DEBUG_CATALOG.as_ptr(),
                len: FIXTURE_DEBUG_CATALOG.len(),
            },
        };
    }
    ABI_OK
}

unsafe extern "C" fn fixture_release_debug_result(
    _handle: *mut c_void,
    _result: *const NativeProductDebugResult,
) {
}

unsafe extern "C" fn fixture_observe_runtime(
    _handle: *mut c_void,
    _facts: *const NativeProductRuntimeFacts,
) {
}

unsafe extern "C" fn fixture_read_call_error(
    _handle: *mut c_void,
    result: *mut NativeProductCallError,
) -> i32 {
    // SAFETY: the fixture receives the call helper's writable result.
    unsafe { *result = NativeProductCallError::default() };
    ABI_OK
}

unsafe extern "C" fn fixture_release_call_error(
    _handle: *mut c_void,
    _result: *const NativeProductCallError,
) {
}

fn drop_fixture_api() -> LoadedProductApi {
    LoadedProductApi {
        host: LoadedProductHost::Released(Box::new(())),
        create: drop_fixture_create,
        start: drop_fixture_action,
        update: drop_fixture_update,
        paused_intents: paused_intent_fixture,
        pause: drop_fixture_action,
        resume: drop_fixture_action,
        restart: drop_fixture_action,
        shutdown: drop_fixture_shutdown,
        destroy: drop_fixture_destroy,
        execute_debug: debug_semantic_failure,
        describe_debug: fixture_describe_debug,
        release_debug_result: fixture_release_debug_result,
        observe_runtime: fixture_observe_runtime,
        read_call_error: fixture_read_call_error,
        release_call_error: fixture_release_call_error,
    }
}

fn direct_input_fixture_api() -> LoadedProductApi {
    let mut api = drop_fixture_api();
    api.update = direct_input_fixture_update;
    api
}

fn drop_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    drop_fixture_runtime_with_config(label, CsharpProductRuntime::standard_realtime_config())
}

fn realtime_drop_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    let config = RuntimeLifecycleConfig::new(30, 2).expect("realtime fixture config");
    drop_fixture_runtime_with_config(label, config)
}

fn drop_fixture_runtime_with_config(
    label: &str,
    lifecycle_config: RuntimeLifecycleConfig,
) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("drop fixture content root");
    let content = staged_content(&root).expect("drop fixture content");
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(RuntimeInstanceId::new(1), lifecycle_config, Vec::new()),
        || Ok(drop_fixture_api()),
    )
    .expect("drop fixture runtime");
    (runtime, root)
}

fn drop_fixture_runtime_with_diagnostics(
    label: &str,
    diagnostics: ProductHostLog,
) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("drop fixture content root");
    let content = staged_content(&root).expect("drop fixture content");
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        )
        .with_diagnostics(diagnostics),
        || Ok(drop_fixture_api()),
    )
    .expect("drop fixture runtime");
    (runtime, root)
}

fn direct_input_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("direct-input fixture content root");
    let content = staged_content(&root).expect("direct-input fixture content");
    let descriptor = DirectInputIntentDescriptor::product_payload(
        "fixture.product.payload",
        "fixture.product.payload.v1",
    );
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            vec![descriptor],
        ),
        || Ok(direct_input_fixture_api()),
    )
    .expect("direct-input fixture runtime");
    (runtime, root)
}

fn remapping_fixture_runtime(label: &str) -> (CsharpProductRuntime, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("remapping fixture content root");
    let content = staged_content(&root).expect("remapping fixture content");
    let descriptor = DirectInputIntentDescriptor::new("fixture.attack", IntentValueKind::Digital)
        .expect("remapping descriptor");
    let old_mapping = RuntimeInputMapping::new(
        "attack-w",
        "fixture.attack",
        RuntimeInputTrigger::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: InputEdge::Pressed,
            chord: Vec::new(),
            context: None,
        },
    );
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            vec![descriptor],
        )
        .with_physical_mappings(vec![old_mapping]),
        || Ok(direct_input_fixture_api()),
    )
    .expect("remapping fixture runtime");
    (runtime, root)
}

fn commit_voxel_presentation_for_recovery(
    runtime: &mut CsharpProductRuntime,
) -> (
    NativeSpatialSessionHandle,
    NativeVoxelScenePresentationHandle,
) {
    runtime.services.begin_call(ui_binding(&runtime.lifecycle));
    let api = runtime.services.api();
    let mut session = NativeSpatialSessionHandle::default();
    assert_eq!(
        unsafe {
            (api.spatial.create_session)(
                api.spatial.context,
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
    let set = [NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address: NativeVoxelAddress { x: 0, y: 0, z: 0 },
        material_slot: 1,
    }];
    let mut voxel_receipt = NativeVoxelEditReceipt::default();
    let mut voxel_error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.voxel.apply_edits)(
                api.voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: set.as_ptr(),
                    edits_len: set.len(),
                    ..Default::default()
                },
                &mut voxel_receipt,
                &mut voxel_error,
            )
        },
        ABI_OK
    );
    let mut material = NativeMaterialHandle::default();
    assert_eq!(
        unsafe {
            (api.graphics.create_material)(
                api.graphics.context,
                NativeMaterialRequest {
                    texture_scale: NativeVec2::default(),
                    texture_offset: NativeVec2::default(),
                    stochastic_tiling: 0.0,
                    shader: Default::default(),
                    triplanar_sharpness: 0.0,
                    color: NativeColor {
                        r: 0.25,
                        g: 0.5,
                        b: 0.75,
                        a: 1.0,
                    },
                    texture: NativeRenderResourceReference::default(),
                    roughness: 1.0,
                    metalness: 0.0,
                    normal_map: NativeRenderResourceReference::default(),
                    normal_scale: 1.0,
                    texture_tint: NativeColor {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    emission_color: NativeVec3::default(),
                    emission_intensity: 0.0,
                    double_sided: false,
                    alpha_mode: NativeMaterialAlphaMode::Opaque,
                    alpha_cutoff: 0.5,
                    emission_map: Default::default(),
                    occlusion_map: Default::default(),
                    orm_map: Default::default(),
                    occlusion_strength: 0.0,
                    unlit: false,
                    flat_shading: false,
                    keep_dry: false,
                    sinks_under_snow: false,
                    billboard: Default::default(),
                    wind_bend: 0.0,
                    wind_flutter: 0.0,
                    wind_bow: 0.0,
                    water: Default::default(),
                    translucent_shadow: false,
                    screen_reflection: 0.0,
                    foliage: Default::default(),
                    refraction: 0.0,
                    shadow_transmission: NativeVec3::default(),
                },
                &mut material,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let bindings = [NativeVoxelSceneMaterialBinding {
        material_slot: 1,
        material,
    }];
    let mut presentation = NativeVoxelScenePresentationHandle::default();
    assert_eq!(
        unsafe {
            (api.voxel_scene_presentation.project_scene)(
                api.voxel_scene_presentation.context,
                &NativeProjectVoxelSceneRequest {
                    session,
                    materials: bindings.as_ptr(),
                    materials_len: bindings.len(),
                },
                &mut presentation,
                &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
            )
        },
        ABI_OK
    );
    let mut staged = runtime
        .services
        .finish_call()
        .expect("initial voxel projection");
    assert!(service_outputs(staged.take_output())
        .expect("initial output")
        .iter()
        .any(|output| publication_kind(output) == "frame"));
    (session, presentation)
}

unsafe extern "C" fn debug_semantic_failure(
    _handle: *mut c_void,
    _command: *const NativeUtf8Slice,
    result: *mut NativeProductDebugResult,
) -> i32 {
    let message = b"unknown command";
    // SAFETY: fixture receives the call helper's writable out pointer and
    // exposes a static byte string until its matching fixture release.
    unsafe {
        *result = NativeProductDebugResult {
            succeeded: 0,
            message: NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
        };
    }
    ABI_OK
}

/// Writes the content index staging would for every file under `root`
/// (a test stands in for the SDK's stage), then admits `root`.
fn staged_content(root: &Path) -> Result<CsharpProductContent, CsharpProductRuntimeError> {
    use sha2::Digest as _;
    let source = ProductSource::open(root).map_err(content_error)?;
    let files: Vec<serde_json::Value> = source
        .files("")
        .map_err(content_error)?
        .into_iter()
        .filter(|path| path != ".rusty-bundles.json" && path != product_container::CONTENT_INDEX)
        .map(|path| {
            let bytes = fs::read(root.join(&path)).unwrap();
            serde_json::json!({"path": path, "byteLength": bytes.len(),
                "sha256": format!("{:x}", sha2::Sha256::digest(&bytes))})
        })
        .collect();
    fs::write(
        root.join(product_container::CONTENT_INDEX),
        serde_json::to_vec(&serde_json::json!({ "files": files })).unwrap(),
    )
    .unwrap();
    CsharpProductContent::admit(root)
}

fn content_fixture_root(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "csharp-product-runtime-{label}-{}-{}",
        std::process::id(),
        CONTENT_FIXTURE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
}

static MANUAL_UPDATE_FACTS: Mutex<Vec<NativeProductUpdateFacts>> = Mutex::new(Vec::new());

unsafe extern "C" fn manual_time_fixture_update(
    _handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    // SAFETY: the runtime supplies live update arguments and a writable result for this callback.
    unsafe {
        MANUAL_UPDATE_FACTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((*args).facts);
        *result = NativeProductUpdateResult::None;
    }
    ABI_OK
}

/// What the gameplay-time fixture product asks for in its next update.
#[derive(Clone, Copy)]
enum FixtureTimeRequest {
    Rate(f64),
    Advance(f64, f64),
}

static GAMEPLAY_FIXTURE_REQUEST: Mutex<Option<FixtureTimeRequest>> = Mutex::new(None);
static GAMEPLAY_FIXTURE_STATUS: Mutex<Vec<(i32, NativeGameplayTimeReadout)>> =
    Mutex::new(Vec::new());

/// Records its facts like the manual-time fixture, then makes the one
/// scripted gameplay time request through the generated service table,
/// as product policy would from live state.
unsafe extern "C" fn gameplay_time_fixture_update(
    handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    unsafe { manual_time_fixture_update(handle, args, result) };
    let request = GAMEPLAY_FIXTURE_REQUEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(request) = request else {
        return ABI_OK;
    };
    let api = FIXTURE_GAMEPLAY_TIME
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .expect("fixture gameplay time table")
        .0;
    let mut readout = NativeGameplayTimeReadout::default();
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    // SAFETY: the table and its context are live for this product call.
    let status = unsafe {
        match request {
            FixtureTimeRequest::Rate(rate) => (api.select_rate)(
                api.context,
                &NativeGameplayTimeRateRequest { rate },
                &mut readout,
                &mut error,
            ),
            FixtureTimeRequest::Advance(seconds, rate) => (api.advance)(
                api.context,
                &NativeGameplayTimeAdvanceRequest { seconds, rate },
                &mut readout,
                &mut error,
            ),
        }
    };
    GAMEPLAY_FIXTURE_STATUS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((status, readout));
    ABI_OK
}

/// The host observation at which a 30 Hz realtime run owes `steps` steps.
fn at_30_hz(steps: u64) -> u64 {
    (steps * 1_000_000_000).div_ceil(30)
}

struct GameplayTimeRun {
    runtime: CsharpProductRuntime,
    observed: u64,
}

impl GameplayTimeRun {
    fn request(&self, request: FixtureTimeRequest) {
        *GAMEPLAY_FIXTURE_REQUEST
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(request);
    }

    /// Observes host time `steps` 30 Hz steps later and returns the
    /// updates the product received.
    fn observe(&mut self, steps: u64) -> Vec<NativeProductUpdateFacts> {
        MANUAL_UPDATE_FACTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.observed += steps;
        self.runtime
            .advance_realtime(CanonicalU64::new(at_30_hz(self.observed)))
            .unwrap();
        MANUAL_UPDATE_FACTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn admitted(&self) -> u64 {
        self.runtime.lifecycle.readout().admitted_simulation_steps()
    }
}

/// One event as the gameplay-input fixture product saw it.
#[derive(Debug, Clone, PartialEq)]
struct SeenEvent {
    kind: NativeInputEventKind,
    sequence: u64,
    keyboard: NativeKeyboardControl,
    edge: NativeInputEdge,
    intent: Vec<u8>,
    x: f32,
}

static GAMEPLAY_INPUT_EVENTS: Mutex<Vec<Vec<SeenEvent>>> = Mutex::new(Vec::new());

unsafe extern "C" fn gameplay_input_fixture_update(
    handle: *mut c_void,
    args: *const NativeProductUpdateArgs,
    result: *mut NativeProductUpdateResult,
) -> i32 {
    // SAFETY: the runtime supplies live update arguments for this call.
    let args = unsafe { &*args };
    let events = unsafe { std::slice::from_raw_parts(args.events, args.event_count) };
    GAMEPLAY_INPUT_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(
            events
                .iter()
                .map(|event| SeenEvent {
                    kind: event.kind,
                    sequence: event.sequence.value,
                    keyboard: event.keyboard,
                    edge: event.edge,
                    intent: unsafe { copy_callback_bytes(event.intent, event.intent_len) },
                    x: event.x,
                })
                .collect(),
        );
    unsafe { gameplay_time_fixture_update(handle, args, result) }
}

fn gameplay_input_run(label: &str) -> (GameplayTimeRun, PathBuf) {
    let root = content_fixture_root(label);
    fs::create_dir_all(&root).expect("gameplay input fixture content root");
    let content = staged_content(&root).expect("gameplay input fixture content");
    let attack = DirectInputIntentDescriptor::new("fixture.attack", IntentValueKind::Digital)
        .expect("attack descriptor");
    let look = DirectInputIntentDescriptor::new("fixture.look", IntentValueKind::Axis)
        .expect("look descriptor");
    let held = |intent: &str, mapping: &str, code| {
        (
            DirectInputIntentDescriptor::new(intent, IntentValueKind::Digital)
                .expect("held descriptor"),
            RuntimeInputMapping::new(
                mapping,
                intent,
                RuntimeInputTrigger::Key {
                    code,
                    edge: InputEdge::Held,
                    chord: Vec::new(),
                    context: None,
                },
            ),
        )
    };
    let (forward, forward_w) = held(
        "fixture.forward",
        "forward-w",
        runtime_input_model::KeyboardControl::KeyW,
    );
    let (back, back_s) = held(
        "fixture.back",
        "back-s",
        runtime_input_model::KeyboardControl::KeyS,
    );
    let mappings = vec![
        RuntimeInputMapping::new(
            "attack-e",
            "fixture.attack",
            RuntimeInputTrigger::Key {
                code: runtime_input_model::KeyboardControl::KeyE,
                edge: InputEdge::Pressed,
                chord: Vec::new(),
                context: None,
            },
        ),
        RuntimeInputMapping::new(
            "look-stick",
            "fixture.look",
            RuntimeInputTrigger::ControllerAxis {
                axis: runtime_input_model::ControllerAxis::Axis2,
                context: None,
            },
        ),
        forward_w,
        back_s,
    ];
    let mut runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            RuntimeLifecycleConfig::new(30, 2).expect("realtime fixture config"),
            vec![attack, look, forward, back],
        )
        .with_physical_mappings(mappings),
        || Ok(drop_fixture_api()),
    )
    .expect("gameplay input fixture runtime");
    runtime.api.update = gameplay_input_fixture_update;
    GAMEPLAY_FIXTURE_STATUS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    runtime.advance_realtime(CanonicalU64::new(0)).unwrap();
    (
        GameplayTimeRun {
            runtime,
            observed: 0,
        },
        root,
    )
}

fn physical(
    binding: RuntimeInputBinding,
    sequence: u64,
    fact: RuntimeInputFact,
) -> RuntimeInputEvent {
    RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        sequence,
        standard_input_context(),
        fact,
    ))
}

fn take_seen() -> Vec<Vec<SeenEvent>> {
    std::mem::take(
        &mut *GAMEPLAY_INPUT_EVENTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    )
}

fn mapped(updates: &[Vec<SeenEvent>], intent: &[u8]) -> Vec<f32> {
    updates
        .iter()
        .flatten()
        .filter(|event| event.intent == intent)
        .map(|event| event.x)
        .collect()
}
