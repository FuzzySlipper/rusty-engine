use super::*;
use crate::exercise::complete_voxel_baseline;
use csharp_engine_services::{CsharpAppearanceCallOutput, CsharpEngineCallOutput};

#[test]
fn fresh_graphics_and_voxel_baseline_uses_committed_world_without_product_callbacks() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    DROP_CALLBACK_STATUS.store(ABI_OK, Ordering::SeqCst);
    let (mut runtime, root) = drop_fixture_runtime_with_diagnostics(
        "presentation-world-baseline",
        ProductHostLog::new(Default::default()).unwrap(),
    );
    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    let (session, presentation) = commit_voxel_presentation_for_recovery(&mut runtime);
    runtime.services.begin_call(ui_binding(&runtime.lifecycle));
    let api = runtime.services.api();
    let mut appearance = NativeAppearanceHandle::default();
    assert_eq!(
        unsafe {
            (api.graphics.create_primitive)(
                api.graphics.context,
                NativePrimitiveAppearanceRequest {
                    geometry: NativePrimitiveGeometry::Cube,
                    wireframe: false,
                    color: NativeColor {
                        r: 1.0,
                        g: 0.5,
                        b: 0.25,
                        a: 1.0,
                    },
                },
                &mut appearance,
                std::ptr::null_mut(),
            )
        },
        ABI_OK
    );
    let fact = NativeAppearanceFact {
        object_id: 42,
        has_parent_object: false,
        parent_object_id: 0,
        appearance,
        visible: true,
        layer: NativeRenderLayer::Scene,
        transform: NativeTransform {
            translation: NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            rotation: NativeQuat {
                w: 1.0,
                ..Default::default()
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
        shadow_casting: Default::default(),
    };
    assert_eq!(
        unsafe {
            (api.graphics.publish_snapshot)(api.graphics.context, &fact, 1, std::ptr::null_mut())
        },
        ABI_OK
    );
    runtime.services.finish_call().unwrap();
    let callbacks = DROP_EVENTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let binding = runtime.binding();
    let shown = runtime.services.presentation_world_revision();
    let (_, first) = runtime.connect().unwrap().into_parts();
    let (_, second) = runtime.connect().unwrap().into_parts();
    assert_eq!(
        *DROP_EVENTS.lock().unwrap_or_else(PoisonError::into_inner),
        callbacks,
        "attachment invokes no product code"
    );
    assert_eq!(runtime.binding(), binding);
    assert_eq!(runtime.services.presentation_world_revision(), shown);
    assert_eq!(first, second);
    let baseline = complete_voxel_baseline(&first).unwrap();
    // All required operation kinds spread across separate frames must not
    // accidentally satisfy the single-frame fixture contract.
    let source_frame: render_model::RenderFrameDiff =
        serde_json::from_value(baseline.clone()).unwrap();
    let split: Vec<_> = source_frame
        .ops
        .iter()
        .map(|op| {
            RuntimePublication::Frame(render_model::RenderFrameDiff::from_ops(vec![op.clone()]))
        })
        .collect();
    let error = complete_voxel_baseline(&split).unwrap_err().to_string();
    assert!(error.contains("observed [defineMaterial], missing [create, replaceMeshPayload]"));
    assert!(error.contains("observed [create], missing [defineMaterial, replaceMeshPayload]"));
    assert!(error.contains("observed [replaceMeshPayload], missing [defineMaterial, create]"));
    assert!(
        baseline["ops"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["create"]["node"]["metadata"]["sourceEntity"] == 42),
        "ordinary graphics joins voxel baseline"
    );

    runtime.services.begin_call(ui_binding(&runtime.lifecycle));
    let api = runtime.services.api();
    let edit = NativeVoxelEdit {
        state: 0,
        kind: NativeVoxelEditKind::Set,
        address: NativeVoxelAddress { x: 1, y: 0, z: 0 },
        material_slot: 1,
    };
    let mut receipt = NativeVoxelEditReceipt::default();
    let mut error = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
    assert_eq!(
        unsafe {
            (api.voxel.apply_edits)(
                api.voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: &edit,
                    edits_len: 1,
                    ..Default::default()
                },
                &mut receipt,
                &mut error,
            )
        },
        ABI_OK
    );
    let mut readout = NativeVoxelScenePresentationReadout::default();
    assert_eq!(
        unsafe {
            (api.voxel_scene_presentation.refresh_scene)(
                api.voxel_scene_presentation.context,
                presentation,
                &mut readout,
                &mut std::mem::zeroed::<NativeOperationErrorReceipt>(),
            )
        },
        ABI_OK
    );
    let mut call = runtime.services.finish_call().unwrap();
    let output = call.take_output();
    let delta = output
        .frames
        .iter()
        .find(|frame| !frame.ops.is_empty())
        .unwrap();
    assert!(runtime.services.presentation_world_revision() > shown);
    assert!(serde_json::to_value(delta).unwrap()["ops"]
        .as_array()
        .unwrap()
        .iter()
        .any(|op| op["replaceMeshPayload"].is_object()));
    let (_, latest) = runtime.connect().unwrap().into_parts();
    assert_ne!(complete_voxel_baseline(&latest).unwrap(), baseline);
    assert_eq!(
        *DROP_EVENTS.lock().unwrap_or_else(PoisonError::into_inner),
        callbacks
    );
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn voxel_exercise_diagnostic_distinguishes_absent_and_empty_frames() {
    let absent = complete_voxel_baseline(&[]).unwrap_err().to_string();
    assert!(absent.contains("no frame publications observed"));
    assert!(absent.contains("missing [defineMaterial, create, replaceMeshPayload]"));
    assert!(absent.contains("Products without voxel content should launch without --exercise"));
    let empty = RuntimePublication::Frame(render_model::RenderFrameDiff::new());
    let error = complete_voxel_baseline(&[empty]).unwrap_err().to_string();
    assert!(error
        .contains("frame 1: observed [], missing [defineMaterial, create, replaceMeshPayload]"));
    assert!(!error.contains("no frame publications observed"));
}

#[test]
fn configured_runtime_incarnation_reaches_readout_and_binding() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let root = content_fixture_root("configured-runtime-incarnation");
    fs::create_dir_all(&root).expect("create fixture content root");
    let content = staged_content(&root).expect("admit fixture content");
    let runtime = CsharpProductRuntime::load_admitted_with(
        content,
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(77),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        ),
        || Ok(drop_fixture_api()),
    )
    .expect("load configured fixture runtime");

    assert_eq!(runtime.readout().runtime().instance_id.get(), 77);
    assert_eq!(runtime.binding().instance_id.get(), 77);

    drop(runtime);
    fs::remove_dir_all(root).expect("remove fixture content");
}

/// What a host's renderer and its sound are handed, in order, and whether the
/// renderer was last told that time is held.
#[derive(Default)]
struct Handed {
    order: Vec<&'static str>,
    held: std::cell::Cell<bool>,
    /// The numbers of the calls it was handed.
    updates: Vec<u64>,
}

impl RuntimeOutputs for Handed {
    fn draws(&self) -> bool {
        true
    }

    fn realize_frames(&mut self, _services: &EngineServiceSet, call: SceneCall) {
        self.order.push("call");
        self.updates.push(call.state.update);
        self.held.set(call.state.held);
    }

    fn rebaseline_frames(&mut self, _services: &EngineServiceSet, baseline: SceneCall) {
        self.order.push("world");
        self.held.set(baseline.state.held);
    }

    fn rebaseline_audio(&mut self, _services: &EngineServiceSet) {
        self.order.push("sound");
    }

    fn follow_simulation(&self, simulation: Simulation) {
        self.held.set(simulation.held);
    }
}

/// A renderer that replaced the first as the product starts would make every
/// pipeline of its own again, and drop those its workers make for what Create
/// published.
#[test]
fn one_renderer_goes_from_create_into_start() {
    let _guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let root = content_fixture_root("one-renderer-from-create");
    fs::create_dir_all(&root).expect("create fixture content root");
    let mut runtime = crate::CsharpProductRuntime::<Handed>::load_admitted_with(
        staged_content(&root).expect("admit fixture content"),
        CsharpProductRuntimeConfig::new(
            RuntimeInstanceId::new(1),
            CsharpProductRuntime::standard_realtime_config(),
            Vec::new(),
        ),
        || Ok(drop_fixture_api()),
    )
    .expect("load a runtime that draws");
    assert_eq!(runtime.outputs().order, ["call"]);
    assert!(runtime.outputs().held.get(), "nothing runs before Start");

    runtime
        .lifecycle(ProductHostLifecycleOperation::Start)
        .unwrap();
    assert_eq!(runtime.outputs().order, ["call", "call", "sound"]);
    assert!(!runtime.outputs().held.get(), "and time runs from Start on");

    runtime
        .lifecycle(ProductHostLifecycleOperation::Restart)
        .unwrap();
    assert_eq!(runtime.outputs().order[3..], ["call", "sound", "world"]);
    assert_eq!(runtime.outputs().updates, [1, 2, 3], "a restart counts on");
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn lifecycle_baseline_reconstructs_effects_without_replaying_their_delta_revision() {
    let _guard = DIRECT_INPUT_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _drop_guard = DROP_FIXTURE_GATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut runtime, root) = direct_input_fixture_runtime("effect-baseline-frontier");
    runtime.services.begin_call(ui_binding(&runtime.lifecycle));
    let api = runtime.services.api();
    assert_eq!(
        unsafe {
            (api.audio.set_bus_muted)(
                api.audio.context,
                &NativeAudioBusMutedRequest {
                    bus: NativeAudioBus::Sfx,
                    muted: true,
                },
                std::ptr::null_mut(),
            )
        },
        1
    );
    let mut call = runtime.services.finish_call().unwrap();
    let deltas = service_outputs(call.take_output()).unwrap();
    let baseline = runtime.tag_complete_baseline(deltas).unwrap();
    let encoded = baseline.iter().map(publication_value).collect::<Vec<_>>();
    assert!(encoded
        .iter()
        .filter(|output| output["kind"] == "presentation")
        .all(|output| output["frame"].get("publication").is_none()));
    assert!(encoded.iter().any(|output| {
        output["kind"] == "presentation"
            && output["frame"]["ops"]
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op["audio"]["op"]["control"]["muted"] == true)
    }));
    assert!(encoded.iter().any(|output| output["kind"] == "frame"));
    assert_eq!(runtime.services.presentation_world_revision(), 1);
    drop(runtime);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn service_frame_storage_moves_into_its_publication() {
    let frame = render_model::RenderFrameDiff::from_ops(vec![render_model::RenderDiff::Create {
        handle: render_model::RenderHandle::new(1),
        parent: None,
        node: render_model::RenderNode::new(render_model::Geometry::Cube),
    }]);
    let operations = frame.ops.as_ptr();
    let output = CsharpEngineCallOutput {
        frames: vec![frame],
        ..Default::default()
    };
    let publication = service_outputs(output).unwrap().pop().unwrap();
    let RuntimePublication::Frame(frame) = publication else {
        panic!("frame publication");
    };
    assert_eq!(
        frame.ops.as_ptr(),
        operations,
        "owned operations must not be deep-copied in transit"
    );
}

#[test]
fn service_outputs_preserve_appearance_frame_and_presentation_order() {
    let output = CsharpEngineCallOutput {
        render_output: Vec::new(),
        appearance: vec![
            CsharpAppearanceCallOutput::Presentation(
                render_presentation::PresentationFrameDiff::new(),
            ),
            CsharpAppearanceCallOutput::Frame(Default::default()),
        ],
        frames: Vec::new(),
        view_composition: None,
        ui: Vec::new(),
        presentation: Vec::new(),
    };
    let encoded = service_outputs(output)
        .expect("ordered service output")
        .into_iter()
        .map(|output| publication_kind(&output).to_owned())
        .collect::<Vec<_>>();
    assert_eq!(encoded, ["presentation", "frame"]);
}
