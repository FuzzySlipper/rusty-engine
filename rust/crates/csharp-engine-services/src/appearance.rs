use crate::composition::{borrowed_slice, borrowed_utf8, CsharpEngineServicesError, ABI_OK};

mod animation_pose;
mod characters;
mod deformed;
mod parts_rigs;
pub(crate) use characters::api as characters_api;
pub(crate) use deformed::DeformedShape;
#[cfg(test)]
pub(crate) use deformed::{material_for_test, show_for_test};
pub(crate) use parts_rigs::api as parts_rigs_api;
mod model_surface;
pub(crate) use animation_pose::evaluate_poses;
pub(crate) use animation_pose::RagdollSource;
#[cfg(test)]
pub(crate) use animation_pose::{
    character_for_test, cuts_for_test, end_call_posed, place_character_for_test,
    ragdoll_layer_for_test, release_appearance_for_test,
};
#[cfg(test)]
pub(crate) use characters::tests::{characters_content_for_test, portrait_for_test};

use crate::diagnostics::warn_on_admission;
use crate::render_resources::{
    CsharpRenderResource, CsharpRenderResourceKind, GeneratedMeshes, RenderResourceImports,
    RenderResourceRegistry,
};
use csharp_engine_abi::*;
use render_model::*;
use render_presentation::{
    validate_animation_catalog, AnimationCatalog, AnimationClipAsset, AnimationCondition,
    AnimationControllerService, AnimationGraphDefinition, AnimationMotionDefinition,
    AnimationParameterDefinition, AnimationParameterKind, AnimationParameterValue,
    AnimationProjectionDescriptor, AnimationProjectionTarget, AnimationProjector,
    AnimationStateDefinition, AnimationTransitionDefinition, AnimationTransitionFactMoment,
    BillboardAlignment, BillboardAnchor, BillboardContent, BillboardDescriptor,
    BillboardEdgeBehavior, BillboardFontRef, BillboardHandle, BillboardIndicator, BillboardLayer,
    BillboardLayoutPolicy, BillboardLayoutSizing, BillboardMeter, BillboardMeterFillDirection,
    BillboardOverlapBehavior, BillboardPatch, BillboardProjectionDiagnosticCode,
    BillboardProjectionOp, BillboardProjector, BillboardSafeArea, BillboardStatusCue,
    BillboardStyle, BillboardTextureRef, GhostPlateAnchorPolicy, GhostPlateCaptureLighting,
    GhostPlateCaptureLightingMode, GhostPlateCaptureSettings, GhostPlateConfig,
    GhostPlateDescriptor, GhostPlateHandle, GhostPlateMapping, GhostPlatePatch,
    GhostPlatePlacement, GhostPlateProjectionOp, GhostPlateProjector, GhostPlateShellMode,
    ParticleAnchor, ParticleBlendMode, ParticleCollisionDescriptor, ParticleCollisionLimitBehavior,
    ParticleCollisionVolume, ParticleEmissionAdmissionOutcome, ParticleEmitterDescriptor,
    ParticleEmitterHandle, ParticleEmitterPatch, ParticleProjectionDiagnosticCode,
    ParticleProjectionOp, ParticleProjector, ParticleSizeMode, ParticleSpriteRef, ParticleVisual,
    PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_projection::{
    Appearance, MissingReference, RuntimeAppearanceCatalog, RuntimeAppearanceFact,
    RuntimeAppearanceProjector, RuntimeLightFact,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::c_void,
    sync::Arc,
};

// Admission policy for immutable bundle-backed resource files. Generated mesh
// definitions remain typed and do not use this file-resource byte ceiling.
const MAX_ANIMATION_REALIZATION_FACTS: usize = 128;
const MAX_SPRITE_PLAYBACK_TRANSITIONS_PER_ADVANCE: usize = 16_384;
/// The duration a playback frame given none that is positive is shown for:
/// a zero or negative one would cross every frame of a looping sequence
/// until the transition bound refused each update.
const MIN_SPRITE_PLAYBACK_FRAME_SECONDS: f64 = 1.0 / 1_000.0;

/// What a request's checks perceived and went on past, each with the code
/// its one warning carries.
type Perceived = Vec<(&'static str, String)>;

/// Latest bounded renderer realization snapshot for one opaque ghost owner.
/// It is observation only: product callbacks continue to own all ghost policy.
#[derive(Clone, Copy, Debug)]
pub struct GhostPlateRealizationFact {
    pub handle: u64,
    pub source_matches: bool,
    pub current_sector: u32,
    pub local_angular_offset_degrees: Option<f32>,
    pub limitation_mask: NativeGhostPlateLimitationMask,
    pub preparation_cpu_milliseconds: Option<f64>,
    pub capture_cpu_submission_milliseconds: Option<f64>,
    pub retained_sector_count: u32,
    pub retained_mesh_count: u32,
    pub retained_material_count: u32,
    pub retained_borrowed_texture_count: u32,
}

#[derive(Clone)]
pub enum AnimationRealizationFact {
    MeshInspection {
        object_id: u64,
        generation: u64,
        request: u32,
        bounds_min: [f32; 3],
        bounds_max: [f32; 3],
        has_bounds: bool,
        voxel_normal_meshes: u32,
    },
    Playback {
        object_id: u64,
        generation: u64,
        sequence: u32,
        status: String,
        clip: Option<String>,
        sampled_millis: Option<u64>,
    },
    NaturalCompletion {
        object_id: u64,
        generation: u64,
        clip: String,
    },
    Diagnostic {
        object_id: Option<u64>,
        generation: Option<u64>,
        code: String,
        sequence: u32,
    },
    Stopped {
        object_id: u64,
        generation: u64,
        sequence: u32,
        reason: String,
    },
}

impl RuntimeAppearanceData {
    fn unindex_light_parent(&mut self, handle: u64, fact: &RuntimeLightFact) {
        let Some(parent) = fact.parent_object_id else {
            return;
        };
        if let Some(lights) = self.parented_lights.get_mut(&parent) {
            lights.remove(&handle);
            if lights.is_empty() {
                self.parented_lights.remove(&parent);
            }
        }
    }

    /// The catalog material id of a live material handle.
    pub(crate) fn material_id(&self, material: u64) -> Option<&str> {
        self.materials.get(&material).map(String::as_str)
    }

    /// Adds a generated mesh definition to the renderer catalog.
    pub(crate) fn project_static_mesh(&mut self, definition: Arc<StaticMeshAsset>) {
        self.projector
            .resources_mut()
            .static_meshes
            .push(definition);
    }
}

impl RuntimeAppearanceState {
    pub(crate) fn output_object_handle(
        &self,
        id: u64,
    ) -> Result<RenderHandle, CsharpEngineServicesError> {
        self.projector.object_handle(id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_OUTPUT_SOURCE",
                "output source object is absent from the retained appearance snapshot",
            )
        })
    }
}

/// A product's light, with what it perceived and drew as given, for the
/// caller to warn of once the request is applied.
pub(crate) fn native_light_descriptor(
    descriptor: NativeLightDescriptor,
) -> Result<(LightDescriptor, Option<String>), CsharpEngineServicesError> {
    let shadow_intent = match descriptor.shadow_intent {
        NativeLightShadowIntent::Disabled => LightShadowIntent::Disabled,
        NativeLightShadowIntent::Requested => LightShadowIntent::Requested,
    };
    let color = native_vec3_array(descriptor.color);
    let position = native_vec3_array(descriptor.position);
    let direction = native_vec3_array(descriptor.direction);
    let range = descriptor.has_range.then_some(descriptor.range);
    let shadow = LightShadowSettings {
        resolution: descriptor.shadow_resolution,
        priority: descriptor.shadow_priority,
        soft: descriptor.shadow_soft,
    };
    let light = match descriptor.kind {
        NativeLightKind::Ambient => LightDescriptor::Ambient {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            range,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Hemisphere => LightDescriptor::Hemisphere {
            color,
            ground_color: native_vec3_array(descriptor.ground_color),
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
        },
        NativeLightKind::Directional => LightDescriptor::Directional {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            direction,
            range,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Point => LightDescriptor::Point {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            position,
            range,
            decay: descriptor.decay,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Spot => LightDescriptor::Spot {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            position,
            direction,
            range,
            decay: descriptor.decay,
            outer_angle_radians: descriptor.outer_angle_radians,
            penumbra: descriptor.penumbra,
            shadow_intent,
            shadow,
        },
    };
    let perceived = light.validate().map_err(|error| {
        CsharpEngineServicesError::new(
            "CSHARP_LIGHT_DESCRIPTOR",
            format!("invalid light descriptor: {error:?}"),
        )
    })?;
    Ok((
        light,
        perceived.map(|perceived| format!("light is drawn as given: {perceived:?}")),
    ))
}

#[cfg(test)]
fn atlas_sprite_request(
    atlas: NativeSpriteAtlasHandle,
    frame_id: u32,
) -> NativeSpriteFromAtlasRequest {
    NativeSpriteFromAtlasRequest {
        atlas,
        frame_id,
        pivot: NativeVec2::default(),
        size: NativeVec2 { x: 1.0, y: 1.0 },
        billboard: NativeBillboardMode::Spherical,
        size_mode: NativeSpriteSizeMode::World,
        render_order: 3,
        depth: NativeSpriteDepthPolicy::Default,
        tint: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        material: NativeSpriteMaterialDescriptor::default(),
    }
}

#[cfg(test)]
fn legacy_sprite_request(texture: NativeRenderResourceHandle) -> NativeSpriteAppearanceRequest {
    NativeSpriteAppearanceRequest {
        texture,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        pivot: NativeVec2::default(),
        size: NativeVec2 { x: 1.0, y: 1.0 },
        billboard: NativeBillboardMode::None,
        size_mode: NativeSpriteSizeMode::World,
        render_order: 0,
        depth: NativeSpriteDepthPolicy::Default,
        tint: NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        },
        material: NativeSpriteMaterialDescriptor::default(),
    }
}

#[cfg(test)]
#[test]
fn sprite_atlas_admits_more_frames_than_the_former_cap() {
    // 5,000 frames: past the former 4,096.
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let frames: Vec<_> = (0..5_000_u32)
        .map(|frame_id| NativeSpriteAtlasFrame {
            frame_id,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        })
        .collect();
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    unsafe {
        bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
            texture,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
        })
    }
    .expect("a 5,000-frame atlas");
    bridge.end_call();
}

/// How many warnings `sink` holds under `code`.
#[cfg(test)]
fn warned(sink: &RuntimeDiagnosticsSink, code: &str) -> usize {
    sink.snapshot()
        .events
        .iter()
        .filter(|event| event.code() == code)
        .count()
}

#[cfg(test)]
#[test]
fn a_sprite_batch_is_one_appearance_object_and_draw_over_shared_instances() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let frames = [4_u32, 7].map(|frame_id| NativeSpriteAtlasFrame {
        frame_id,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    });
    let instances: Vec<_> = (0..10_000_u32)
        .map(|index| NativeSpriteBatchInstance {
            position: NativeVec3 {
                x: (index % 100) as f32,
                y: 0.0,
                z: (index / 100) as f32,
            },
            scale: 1.0 + (index % 3) as f32 * 0.25,
            frame_id: if index % 2 == 0 { 4 } else { 7 },
        })
        .collect();
    let shared = atlas_sprite_request(NativeSpriteAtlasHandle::default(), 4);
    let request = |atlas, instances: &[NativeSpriteBatchInstance]| NativeSpriteBatchRequest {
        atlas,
        instances: instances.as_ptr(),
        instances_len: instances.len(),
        pivot: shared.pivot,
        size: shared.size,
        billboard: NativeBillboardMode::Cylindrical,
        render_order: 0,
        depth: shared.depth,
        tint: shared.tint,
        material: shared.material,
    };
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
            texture,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
        })
    }
    .expect("atlas");
    let batch = unsafe { bridge.create_sprite_batch(&request(atlas, &instances)) }
        .expect("a 10,000-sprite batch");
    // An undefined frame (the whole texture) or a non-positive scale is
    // drawn as given and warned of once.
    let mut wrong = instances[..3].to_vec();
    wrong[2].frame_id = 5;
    for _ in 0..2 {
        unsafe { bridge.create_sprite_batch(&request(atlas, &wrong)) }
            .expect("an undefined frame draws the whole texture");
    }
    wrong[2] = NativeSpriteBatchInstance {
        scale: 0.0,
        ..instances[0]
    };
    unsafe { bridge.create_sprite_batch(&request(atlas, &wrong)) }
        .expect("a zero scale draws nothing");
    assert_eq!(warned(&sink, "CSHARP_SPRITE_ATLAS_FRAME"), 1);
    assert_eq!(warned(&sink, "CSHARP_SPRITE_BATCH"), 1);
    let fact = tests::appearance_fact(batch);
    unsafe { bridge.stage_snapshot(&fact, 1) }.expect("publish the batch");
    let call = bridge.take_staged_call();
    let created: Vec<_> = call
        .render_ops()
        .into_iter()
        .filter_map(|op| match op {
            RenderDiff::CreateSpriteBatch { batch, .. } => Some(batch),
            RenderDiff::CreateSprite { .. } => panic!("a batch draws no single sprites"),
            _ => None,
        })
        .collect();
    assert_eq!(created.len(), 1, "one renderer node");
    assert_eq!(created[0].instances.len(), 10_000);
    assert_eq!(created[0].sprite.billboard, BillboardMode::Cylindrical);
    assert_eq!(created[0].instances[1].frame, 7);
    // A few bytes per instance, shared by the catalog and the renderer op.
    assert_eq!(std::mem::size_of::<SpriteBatchInstance>(), 20);
    let identity = &call.state.appearances[&batch.value];
    let Some(Appearance::SpriteBatch { batch: retained }) =
        call.state.projector.appearance(identity)
    else {
        panic!("a sprite batch appearance");
    };
    assert!(Arc::ptr_eq(&retained.instances, &created[0].instances));
    bridge.commit(call);
    assert_eq!(bridge.state.projector.retained_objects(), 1);

    bridge.begin_call();
    // Released under its batch, which draws white quads until it goes.
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("release the atlas in use");
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove the batch");
    bridge.destroy_appearance(batch).expect("dispose the batch");
    bridge.end_call();
}

#[cfg(test)]
#[test]
fn sprite_atlas_copies_frames_resolves_readout_and_releases_with_appearance() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: true,
            size: NativeVec2 { x: 16.0, y: 32.0 },
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    assert_eq!(
        unsafe {
            bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture: NativeRenderResourceHandle::default(),
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
        }
        .expect_err("zero cannot alias the first admitted texture")
        .code(),
        "CSHARP_RENDER_RESOURCE_HANDLE"
    );
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("atlas sprite");
    assert_eq!(
        bridge.read_sprite(sprite).expect("initial frame").size.x,
        16.0
    );
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 9,
        })
        .expect("select second frame");
    let readout = bridge.read_sprite(sprite).expect("selected frame");
    assert_eq!(readout.atlas.value, atlas.value);
    assert_eq!(readout.frame_id, 9);
    assert_eq!(readout.uv_min.x, 0.5);
    assert!(!readout.has_size);
    // Released under its sprite: the sprite's own calls refuse, as the
    // atlas handle is never reused, and the sprite itself still disposes.
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("release the atlas in use");
    assert_eq!(
        bridge.read_sprite(sprite).unwrap_err().code(),
        "CSHARP_SPRITE_ATLAS_HANDLE"
    );
    bridge
        .destroy_appearance(sprite)
        .expect("release sprite lease");
}

#[cfg(test)]
#[test]
fn sprite_viewport_updates_retain_valid_placement_and_clear_it_when_disabled() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 7,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: true,
        size: NativeVec2 { x: 16.0, y: 8.0 },
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("atlas sprite");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: true,
            minimum: NativeVec2 { x: -0.1, y: 0.0 },
            size: NativeVec2 { x: 0.5, y: 0.25 },
            alignment: NativeVec2 { x: 0.5, y: 0.0 },
            fit: NativeSpriteViewportFit::Contain,
        })
        .expect("valid overscan placement");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: true,
            minimum: NativeVec2::default(),
            size: NativeVec2 { x: 0.0, y: 1.0 },
            alignment: NativeVec2::default(),
            fit: NativeSpriteViewportFit::Stretch,
        })
        .expect("a zero size is drawn as given");
    bridge
        .set_sprite_viewport(NativeSpriteViewportUpdateRequest {
            appearance: sprite,
            enabled: false,
            minimum: NativeVec2::default(),
            size: NativeVec2::default(),
            alignment: NativeVec2::default(),
            fit: NativeSpriteViewportFit::Stretch,
        })
        .expect("disabled placement clears the optional fact");
}

#[cfg(test)]
#[test]
fn atlas_sprite_failures_and_legacy_replacement_leave_or_release_the_lease() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let frames = [NativeSpriteAtlasFrame {
        frame_id: 4,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
            })
            .expect("atlas")
    };
    let sprite = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 4))
        .expect("atlas sprite");
    // A frame the atlas lacks draws, and reads back, the whole texture.
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 99,
        })
        .expect("an unknown frame draws the whole texture");
    let whole = bridge.read_sprite(sprite).expect("whole-texture sprite");
    assert_eq!(
        (whole.frame_id, whole.uv_max.x, whole.has_size),
        (99, 1.0, false)
    );
    bridge
        .set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: sprite,
            frame_id: 4,
        })
        .expect("a known frame");
    let sprite = bridge
        .replace_sprite_from_atlas(NativeSpriteFromAtlasReplaceRequest {
            appearance: sprite,
            replacement: atlas_sprite_request(atlas, 99),
        })
        .expect("an unknown replacement frame draws the whole texture");
    assert_eq!(bridge.read_sprite(sprite).expect("replaced").frame_id, 99);
    let sprite = bridge
        .replace_sprite_from_atlas(NativeSpriteFromAtlasReplaceRequest {
            appearance: sprite,
            replacement: atlas_sprite_request(atlas, 4),
        })
        .expect("replaced again");
    // A NaN tint reaches the shaded colour: refused, the sprite left as it was.
    let mut invalid_descriptor = atlas_sprite_request(atlas, 7);
    invalid_descriptor.tint.r = f32::NAN;
    assert_eq!(
        bridge
            .replace_sprite_from_atlas(NativeSpriteFromAtlasReplaceRequest {
                appearance: sprite,
                replacement: invalid_descriptor,
            })
            .expect_err("invalid replacement descriptor")
            .code(),
        "CSHARP_SPRITE_ATLAS_FRAME"
    );
    assert_eq!(
        bridge
            .read_sprite(sprite)
            .expect("invalid descriptor left sprite intact")
            .frame_id,
        4
    );
    let primitive = bridge
        .create_primitive(tests::primitive_request())
        .expect("primitive");
    assert_eq!(
        bridge
            .set_sprite_frame(NativeSpriteFrameUpdateRequest {
                appearance: primitive,
                frame_id: 4,
            })
            .expect_err("wrong appearance kind")
            .code(),
        "CSHARP_SPRITE_ATLAS_APPEARANCE"
    );
    let mut invalid_legacy = legacy_sprite_request(texture);
    invalid_legacy.tint.a = f32::INFINITY;
    assert_eq!(
        bridge
            .replace_sprite(NativeSpriteAppearanceReplaceRequest {
                appearance: sprite,
                replacement: invalid_legacy,
            })
            .expect_err("an infinite tint is refused")
            .code(),
        "CSHARP_SPRITE_FRAME"
    );
    assert_eq!(
        bridge
            .read_sprite(sprite)
            .expect("a refused legacy replacement leaves the sprite")
            .frame_id,
        4
    );
    let replacement = bridge
        .replace_sprite(NativeSpriteAppearanceReplaceRequest {
            appearance: sprite,
            replacement: legacy_sprite_request(texture),
        })
        .expect("legacy replacement validates before releasing atlas sprite");
    assert_ne!(replacement.value, sprite.value);
    bridge
        .destroy_sprite_atlas(atlas)
        .expect("legacy replacement released atlas lease");
}

#[cfg(test)]
fn realtime_sprite_update(step: u64, delta: f64) -> NativeProductUpdateFacts {
    NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Running,
        generation: 1,
        control_revision: 1,
        observed_host_time_nanoseconds: step * 1_000_000,
        simulation_step: step,
        fixed_step_hz: 4,
        admitted_step_count: 1,
        dropped_step_count: 0,
        fixed_delta_seconds: delta,
        gameplay_time_selected: false,
        gameplay_rate: 1.0,
        gameplay_advance_remaining_steps: 0,
        host_elapsed_seconds: 0.0,
    }
}

#[cfg(test)]
fn sprite_appearance_fact(appearance: NativeAppearanceHandle) -> NativeAppearanceFact {
    NativeAppearanceFact {
        object_id: 71,
        has_parent_object: false,
        parent_object_id: 0,
        transform: NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        },
        appearance,
        visible: true,
        layer: NativeRenderLayer::Scene,
        shadow_casting: Default::default(),
    }
}

#[cfg(test)]
#[test]
fn sprite_playback_advances_repeated_frames_once_and_controls_lifetime() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let atlas_frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let frames = [
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 9,
            duration_seconds: 0.25,
        },
    ];
    let markers = [
        NativeSpritePlaybackMarker {
            marker_id: 11,
            frame_index: 1,
        },
        NativeSpritePlaybackMarker {
            marker_id: 12,
            frame_index: 2,
        },
    ];
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::OneShot,
                playback_rate: 1.0,
            })
            .expect("playback")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    let appearance_fact = sprite_appearance_fact(appearance);
    unsafe { bridge.stage_snapshot(&appearance_fact, 1) }.expect("initial retained snapshot");
    let initial_call = bridge.take_staged_call();
    bridge.commit(initial_call);
    bridge.begin_call();
    assert_eq!(
        bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect_err("non-update callback cannot advance")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_UPDATE"
    );
    bridge.end_call();
    bridge.begin_update_call(realtime_sprite_update(1, 0.25));
    let first = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("exact first boundary");
    let first_crossings =
        unsafe { std::slice::from_raw_parts(first.crossings, first.crossings_len) };
    assert_eq!(first.readout.frame_index, 1);
    assert_eq!(first.readout.frame_id, 7);
    assert_eq!(first_crossings.len(), 1);
    assert_eq!(first_crossings[0].marker_id, 11);
    let duplicate = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("duplicate is idempotent");
    assert!(!duplicate.advanced);
    assert_eq!(duplicate.crossings_len, 0);
    assert_eq!(duplicate.readout.revision, first.readout.revision);
    let first_call = bridge.take_staged_call();
    bridge.commit(first_call);
    bridge.begin_update_call(realtime_sprite_update(2, 0.25));
    let second = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("second boundary");
    assert_eq!(second.readout.frame_id, 9);
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("renderer fact")
            .frame_id,
        9
    );
    bridge
        .set_sprite_emission(NativeSpriteEmissionUpdateRequest {
            appearance,
            intensity: 2.5,
        })
        .expect("retained emission");
    assert_eq!(
        bridge
            .set_sprite_emission(NativeSpriteEmissionUpdateRequest {
                appearance,
                intensity: f32::NAN,
            })
            .expect_err("NaN light")
            .code(),
        "CSHARP_SPRITE_EMISSION"
    );
    unsafe { bridge.stage_snapshot(&appearance_fact, 1) }.expect("updated retained snapshot");
    let updated_call = bridge.take_staged_call();
    let ops: Vec<_> = updated_call
        .render_frames()
        .iter()
        .flat_map(|frame| frame.ops.iter())
        .collect();
    assert!(ops.iter().any(|operation| matches!(
        operation,
        render_model::RenderDiff::UpdateSprite {
            frame: Some(9),
            emission_intensity: Some(2.5),
            ..
        }
    )));
    // The frame and the emission change the retained sprite: it stays.
    assert!(!ops
        .iter()
        .any(|operation| matches!(operation, render_model::RenderDiff::CreateSprite { .. })));
    bridge.commit(updated_call);
    bridge.begin_update_call(realtime_sprite_update(3, 0.25));
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Pause,
        })
        .expect("pause");
    let paused = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("paused update");
    assert!(!paused.advanced);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Resume,
        })
        .expect("resume");
    let paused_call = bridge.take_staged_call();
    bridge.commit(paused_call);
    bridge.begin_update_call(realtime_sprite_update(4, 0.25));
    let completed = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("one shot completion");
    assert!(completed.readout.completed);
    assert_eq!(
        completed.readout.state,
        NativeSpritePlaybackState::Completed
    );
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart after completion");
    let after_restart = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("restart preserves consumed update identity");
    assert!(!after_restart.advanced);
    assert_eq!(after_restart.crossings_len, 0);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Stop,
        })
        .expect("stop after restart");
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start after stop");
    let after_stop_start = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("stop and start preserve consumed update identity");
    assert!(!after_stop_start.advanced);
    assert_eq!(after_stop_start.crossings_len, 0);
    unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove retained sprite");
    let removal_call = bridge.take_staged_call();
    bridge.commit(removal_call);
    bridge.begin_call();
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart");
    // Released under its playback, whose frame selection then refuses.
    bridge
        .destroy_appearance(appearance)
        .expect("dispose the sprite in use");
    assert_eq!(
        bridge
            .select_sprite_playback_frame(NativeSpritePlaybackFrameSelectionRequest {
                playback,
                frame_index: 0,
            })
            .unwrap_err()
            .code(),
        "CSHARP_SPRITE_ATLAS_APPEARANCE"
    );
    // A playing playback stops advancing, quietly, every update.
    let released = bridge.take_staged_call();
    bridge.commit(released);
    for step in 5..7 {
        bridge.begin_update_call(realtime_sprite_update(step, 0.25));
        let held = bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect("a playback of a released sprite advances nothing");
        assert!(!held.advanced);
        assert_eq!(held.readout.frame_index, 0);
        let call = bridge.take_staged_call();
        bridge.commit(call);
    }
    bridge.begin_call();
    bridge
        .destroy_sprite_playback(playback)
        .expect("dispose playback");
    bridge.destroy_sprite_atlas(atlas).expect("dispose atlas");
}

/// Only the call that releases a live appearance warns about what still
/// uses it: a replacement's old handle, disposed again, does not.
#[cfg(test)]
#[test]
fn an_appearance_released_under_a_scatter_warns_once() {
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    bridge.begin_call();
    let appearance = bridge
        .create_primitive(tests::primitive_request())
        .expect("appearance");
    bridge
        .hold_for_scatter(appearance.value, true)
        .expect("scatter grows it");
    bridge
        .replace_primitive(NativePrimitiveAppearanceReplaceRequest {
            appearance,
            replacement: tests::primitive_request(),
        })
        .expect("replaced under its scatter");
    bridge
        .destroy_appearance(appearance)
        .expect("disposed again");
    bridge.destroy_appearance(appearance).expect("and again");
    let warned = sink
        .snapshot()
        .events
        .iter()
        .filter(|event| event.code() == "CSHARP_SCATTER_APPEARANCE_IN_USE")
        .count();
    assert_eq!(warned, 1);
}

#[cfg(test)]
#[test]
fn sprite_playback_advances_again_after_a_product_pause_and_resume() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let atlas_frames = [7, 9].map(|frame_id| NativeSpriteAtlasFrame {
        frame_id,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    });
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let frames = [7, 9, 7].map(|frame_id| NativeSpritePlaybackFrame {
        frame_id,
        duration_seconds: 0.25,
    });
    // Markers may share an id; each crossing reports it.
    let markers = [1, 2].map(|frame_index| NativeSpritePlaybackMarker {
        marker_id: 5,
        frame_index,
    });
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 1.0,
            })
            .expect("markers sharing an id are accepted")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    bridge.end_call();

    let advance = |bridge: &mut RuntimeAppearanceBridge, facts| {
        bridge.begin_update_call(facts);
        let result = bridge
            .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
            .expect("advance");
        let crossings: Vec<u64> = if result.crossings_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.crossings, result.crossings_len) }
                .iter()
                .map(|crossing| crossing.marker_id)
                .collect()
        };
        bridge.end_call();
        (result.advanced, result.readout.frame_index, crossings)
    };
    assert_eq!(
        advance(&mut bridge, realtime_sprite_update(1, 0.25)),
        (true, 1, vec![5])
    );
    // The product pauses: its updates admit no steps and change nothing.
    let paused = NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Paused,
        control_revision: 2,
        admitted_step_count: 0,
        ..realtime_sprite_update(1, 0.25)
    };
    assert_eq!(advance(&mut bridge, paused), (false, 1, vec![]));
    // Resumed, the next admitted step advances from where it stopped.
    let resumed = NativeProductUpdateFacts {
        control_revision: 3,
        ..realtime_sprite_update(2, 0.25)
    };
    assert_eq!(advance(&mut bridge, resumed), (true, 2, vec![5]));
}

#[cfg(test)]
#[test]
fn sprite_playback_loop_sampling_restart_and_creation_drawn_as_given() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let atlas_frames = [NativeSpriteAtlasFrame {
        frame_id: 4,
        uv_min: NativeVec2::default(),
        uv_max: NativeVec2 { x: 1.0, y: 1.0 },
        has_size: false,
        size: NativeVec2::default(),
    }];
    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 4))
        .expect("sprite");
    let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
    bridge.bind_diagnostics_sink(sink.clone());
    let create = |bridge: &mut RuntimeAppearanceBridge,
                  frames: &[NativeSpritePlaybackFrame],
                  playback_rate: f64| unsafe {
        bridge.create_sprite_playback(&NativeSpritePlaybackCreateRequest {
            appearance,
            atlas,
            frames: frames.as_ptr(),
            frames_len: frames.len(),
            markers: std::ptr::null(),
            markers_len: 0,
            loop_mode: NativeSpritePlaybackLoopMode::Loop,
            playback_rate,
        })
    };
    // A frame the atlas lacks draws the whole texture, a frame of no time is
    // shown for the shortest (so an update crosses a bounded number of
    // frames), and a rate of 0 holds.
    let drawn = [
        NativeSpritePlaybackFrame {
            frame_id: 99,
            duration_seconds: 0.5,
        },
        NativeSpritePlaybackFrame {
            frame_id: 4,
            duration_seconds: 0.0,
        },
    ];
    let as_given = create(&mut bridge, &drawn, 0.0).expect("drawn as given");
    assert_eq!(
        bridge
            .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
                playback: as_given,
                elapsed_seconds: -1.0,
            })
            .expect("a negative time samples the start")
            .frame_id,
        99
    );
    for code in [
        "CSHARP_SPRITE_PLAYBACK_FRAME",
        "CSHARP_SPRITE_PLAYBACK_DURATION",
        "CSHARP_SPRITE_PLAYBACK_RATE",
        "CSHARP_SPRITE_PLAYBACK_SAMPLE",
    ] {
        assert_eq!(warned(&sink, code), 1, "{code}");
    }
    // A value that is not finite is refused.
    assert_eq!(
        bridge
            .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
                playback: as_given,
                elapsed_seconds: f64::NAN,
            })
            .expect_err("a NaN time")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_SAMPLE"
    );
    bridge
        .destroy_sprite_playback(as_given)
        .expect("destroy the playback");
    for (frames, rate, code) in [
        (&drawn[..], f64::INFINITY, "CSHARP_SPRITE_PLAYBACK_RATE"),
        (
            &[NativeSpritePlaybackFrame {
                frame_id: 4,
                duration_seconds: f64::INFINITY,
            }][..],
            1.0,
            "CSHARP_SPRITE_PLAYBACK_DURATION",
        ),
    ] {
        assert_eq!(
            create(&mut bridge, frames, rate)
                .expect_err("not finite")
                .code(),
            code
        );
    }
    // An empty sequence has no frame to show: refused, nothing created.
    assert_eq!(
        create(&mut bridge, &[], 1.0)
            .expect_err("empty sequence")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_FRAMES"
    );
    assert!(bridge
        .staged_ref()
        .unwrap()
        .state
        .sprite_playbacks
        .is_empty());
    let frames = [NativeSpritePlaybackFrame {
        frame_id: 4,
        duration_seconds: 0.5,
    }];
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: std::ptr::null(),
                markers_len: 0,
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 2.0,
            })
            .expect("loop playback")
    };
    let sample = bridge
        .sample_sprite_playback(NativeSpritePlaybackSampleRequest {
            playback,
            elapsed_seconds: 1.25,
        })
        .expect("sample");
    assert_eq!(sample.cycle, 5);
    assert_eq!(sample.frame_id, 4);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Restart,
        })
        .expect("restart starts from zero");
    let setup_call = bridge.take_staged_call();
    bridge.commit(setup_call);
    bridge.begin_update_call(realtime_sprite_update(1, 0.5));
    let looped = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("loop advance");
    assert_eq!(looped.readout.cycle, 2);
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Stop,
        })
        .expect("stop");
    let stopped = bridge.read_sprite_playback(playback).expect("readback");
    assert_eq!(stopped.state, NativeSpritePlaybackState::Stopped);
    assert_eq!(stopped.frame_index, 0);
}

#[cfg(test)]
#[test]
fn sprite_playback_frame_selection_updates_cursor_and_renderer_atomically() {
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "atlas.png".to_owned(),
        crate::ContentBytes::from(tests::RGBA_PNG),
    );
    let mut bridge =
        RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
    let atlas_frames = [
        NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
        NativeSpriteAtlasFrame {
            frame_id: 9,
            uv_min: NativeVec2 { x: 0.5, y: 0.0 },
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        },
    ];
    let frames = [
        NativeSpritePlaybackFrame {
            frame_id: 7,
            duration_seconds: 0.25,
        },
        NativeSpritePlaybackFrame {
            frame_id: 9,
            duration_seconds: 0.25,
        },
    ];
    let markers = [NativeSpritePlaybackMarker {
        marker_id: 11,
        frame_index: 0,
    }];

    bridge.begin_call();
    let texture = bridge
        .open_resource(&tests::resource_request("atlas.png"))
        .expect("atlas texture")
        .handle;
    let atlas = unsafe {
        bridge
            .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture,
                frames: atlas_frames.as_ptr(),
                frames_len: atlas_frames.len(),
            })
            .expect("atlas")
    };
    let appearance = bridge
        .create_sprite_from_atlas(atlas_sprite_request(atlas, 7))
        .expect("sprite");
    let playback = unsafe {
        bridge
            .create_sprite_playback(&NativeSpritePlaybackCreateRequest {
                appearance,
                atlas,
                frames: frames.as_ptr(),
                frames_len: frames.len(),
                markers: markers.as_ptr(),
                markers_len: markers.len(),
                loop_mode: NativeSpritePlaybackLoopMode::Loop,
                playback_rate: 1.0,
            })
            .expect("loop playback")
    };
    bridge
        .control_sprite_playback(NativeSpritePlaybackControlRequest {
            playback,
            control: NativeSpritePlaybackControl::Start,
        })
        .expect("start");
    let setup = bridge.take_staged_call();
    bridge.commit(setup);

    bridge.begin_update_call(realtime_sprite_update(1, 0.5));
    let looped = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("loop once");
    assert_eq!(looped.readout.cycle, 1);
    assert_eq!(looped.readout.frame_index, 0);
    assert_eq!(looped.crossings_len, 1);
    let mut selected = std::mem::MaybeUninit::<NativeSpritePlaybackReadout>::uninit();
    assert_eq!(
        unsafe {
            select_sprite_playback_frame(
                (&mut bridge as *mut RuntimeAppearanceBridge).cast(),
                NativeSpritePlaybackFrameSelectionRequest {
                    playback,
                    frame_index: 1,
                },
                selected.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        },
        ABI_OK,
        "generated ABI callback selects the sequence entry"
    );
    let selected = unsafe { selected.assume_init() };
    assert_eq!(selected.state, NativeSpritePlaybackState::Playing);
    assert_eq!(selected.frame_index, 1);
    assert_eq!(selected.frame_id, 9);
    assert_eq!(selected.elapsed_in_frame_seconds, 0.0);
    assert_eq!(
        selected.cycle, 1,
        "selection preserves the current loop cycle"
    );
    assert_eq!(selected.revision, looped.readout.revision + 1);
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("selected sprite")
            .frame_id,
        9
    );
    let duplicate = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("same admitted update stays consumed");
    assert!(!duplicate.advanced);
    assert_eq!(duplicate.crossings_len, 0);
    assert_eq!(duplicate.readout.frame_index, 1);
    let selected_call = bridge.take_staged_call();
    bridge.commit(selected_call);

    bridge.begin_update_call(realtime_sprite_update(2, 0.25));
    let continued = bridge
        .advance_sprite_playback(NativeSpritePlaybackAdvanceRequest { playback })
        .expect("advance from selected cursor");
    assert!(continued.advanced);
    assert_eq!(continued.readout.frame_index, 0);
    assert_eq!(continued.readout.cycle, 2);
    let continued_crossings =
        unsafe { std::slice::from_raw_parts(continued.crossings, continued.crossings_len) };
    assert_eq!(continued_crossings.len(), 1);
    assert_eq!(continued_crossings[0].marker_id, 11);

    let before_invalid = bridge
        .read_sprite_playback(playback)
        .expect("before invalid");
    let before_invalid_sprite = bridge
        .read_sprite(appearance)
        .expect("before invalid sprite");
    assert_eq!(
        bridge
            .select_sprite_playback_frame(NativeSpritePlaybackFrameSelectionRequest {
                playback,
                frame_index: 2,
            })
            .expect_err("selection never wraps")
            .code(),
        "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX"
    );
    assert_eq!(
        bridge
            .read_sprite_playback(playback)
            .expect("after invalid")
            .frame_index,
        before_invalid.frame_index
    );
    assert_eq!(
        bridge
            .read_sprite(appearance)
            .expect("after invalid sprite")
            .frame_id,
        before_invalid_sprite.frame_id
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Stopped),
        NativeSpritePlaybackState::Stopped
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Playing),
        NativeSpritePlaybackState::Playing
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Paused),
        NativeSpritePlaybackState::Paused
    );
    assert_eq!(
        sprite_playback_state_after_selection(NativeSpritePlaybackState::Completed),
        NativeSpritePlaybackState::Paused
    );
}

#[cfg(test)]
thread_local! {
    pub(crate) static GRAPHICS_SNAPSHOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static MEDIA_SNAPSHOT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static RESOURCE_INVENTORY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static MODEL_SURFACE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CHARACTER_BODY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Graphics state. A product call owns it for the call's duration, so the
/// first write never copies it.
#[derive(Clone)]
pub(crate) struct RuntimeAppearanceState(Arc<RuntimeAppearanceData>);
impl From<RuntimeAppearanceData> for RuntimeAppearanceState {
    fn from(value: RuntimeAppearanceData) -> Self {
        Self(Arc::new(value))
    }
}
impl std::ops::Deref for RuntimeAppearanceState {
    type Target = RuntimeAppearanceData;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for RuntimeAppearanceState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Clone)]
pub(crate) struct RuntimeAppearanceData {
    pub(crate) projector: RuntimeAppearanceProjector,
    /// The latest batch of deferred textures and meshes: one per call that
    /// opens any (`NativeResourcePreparationReadout`).
    pub(crate) preparation_batch: u64,
    appearances: BTreeMap<u64, String>,
    /// Appearances released while published objects showed them, with
    /// their identity and value: what they draw stays held, joints and all,
    /// until no object shows them (`release_unshown_appearances`).
    shown_released: BTreeMap<u64, (String, Option<Appearance>)>,
    next_appearance: u64,
    pub(crate) generated_meshes: GeneratedMeshes,
    mesh_appearances: BTreeMap<u64, u64>,
    /// Appearances drawing each mesh resource, with how many.
    mesh_resource_appearances: BTreeMap<u64, u32>,
    lights: BTreeMap<u64, RuntimeLightFact>,
    /// The live light owning each logical light id.
    light_owners: BTreeMap<u64, u64>,
    /// Live lights whose parent object is not in the published scene: they
    /// are not projected and show once a snapshot publishes the parent.
    pending_lights: BTreeSet<u64>,
    /// Live lights by parent object.
    parented_lights: BTreeMap<u64, BTreeSet<u64>>,
    next_light: u64,
    materials: BTreeMap<u64, String>,
    appearance_materials: BTreeMap<u64, BTreeSet<u64>>,
    /// Appearances binding each material, by material handle, with how many.
    material_appearances: BTreeMap<u64, u32>,
    next_material: u64,
    pub(crate) render_resources: RenderResourceRegistry,
    /// Direct users hold exact resource handles, never projector catalog entries.
    appearance_resources: HeldResources,
    material_resources: HeldResources,
    sprite_atlas_resources: HeldResources,
    animation_graph_resources: HeldResources,
    animation_clip_pack_resources: HeldResources,
    billboard_resources: HeldResources,
    emitter_resources: HeldResources,
    parts_rig_resources: HeldResources,
    /// The garment textures each character body holds for the soft garments
    /// it handed over, so a material can draw them after the bundle closes.
    character_body_resources: HeldResources,
    sprite_atlases: BTreeMap<u64, RuntimeSpriteAtlas>,
    sprite_atlas_appearances: BTreeMap<u64, BTreeSet<u64>>,
    sprite_appearance_atlases: BTreeMap<u64, u64>,
    next_sprite_atlas: u64,
    sprite_playbacks: BTreeMap<u64, RuntimeSpritePlayback>,
    sprite_playbacks_by_atlas: BTreeMap<u64, BTreeSet<u64>>,
    sprite_playbacks_by_appearance: BTreeMap<u64, BTreeSet<u64>>,
    /// Static-mesh appearances voxel scatters grow, with how many do.
    scatter_appearances: BTreeMap<u64, u32>,
    /// Heightfields drawing with each material, by material handle: a
    /// material a heightfield draws with is not disposed under it.
    engine_surface_materials: BTreeMap<u64, u32>,
    next_sprite_playback: u64,
    animated_appearances: BTreeMap<u64, u64>,
    /// Materials an animated mesh's embedded slots take when an appearance
    /// of it is created, by resource handle: a parahuman body's wardrobe
    /// slots take its bundle's piece materials.
    animated_default_materials: BTreeMap<u64, Vec<(u16, u64)>>,
    /// Each open character bundle's shared skin & piece materials.
    character_materials: BTreeMap<characters::CharacterMaterialKey, u64>,
    /// Character materials whose bundle closed while appearances still wore
    /// them; reaped automatically once their last appearance is disposed.
    retired_character_materials: BTreeSet<u64>,
    /// Each open character bundle's staged wardrobe piece texture resource
    /// handle, keyed by `(bundle, piece_index, dye_tint_srgb)` so identical
    /// shadow-preserving dye tints share one GPU texture across crowds.
    character_piece_textures: BTreeMap<(u64, usize, Option<[u8; 3]>), u64>,
    /// Each open character bundle's staged garment texture resource handle,
    /// keyed by `(bundle, garment_index, dye_tint_srgb)` so identical
    /// shadow-preserving dye tints share one GPU texture across crowds.
    character_garment_textures: BTreeMap<(u64, usize, Option<[u8; 3]>), u64>,
    /// Built character bodies, by mesh handle.
    character_bodies: BTreeMap<u64, characters::CharacterBodyState>,
    animation_instances: BTreeMap<u64, AnimationInstance>,
    /// What each animated render node plays, and its pose as the Engine
    /// last evaluated it for every realizer.
    pub(crate) poses: ::animation_pose::AnimatedScene,
    /// The parts rigs the Engine poses, and their players.
    pub(crate) parts_rigs: parts_rigs::PartsRigScene,
    /// The animation instance on each product object.
    animation_objects: BTreeMap<u64, u64>,
    /// Animation instances on each appearance, with how many.
    appearance_animation_instances: BTreeMap<u64, u32>,
    animation_graphs: BTreeMap<u64, AnimationGraphBuilder>,
    animation_transitions: BTreeMap<u64, AnimationTransitionRef>,
    animation_controllers: BTreeMap<u64, AnimationController>,
    /// Every controller's projection, keyed by its instance's object, so
    /// projection handles are unique across controllers as the renderer and
    /// the presentation world key them.
    animation_projector: AnimationProjector,
    next_animation_instance: u64,
    next_animation_graph: u64,
    next_animation_transition: u64,
    next_animation_controller: u64,
    billboard_projector: BillboardProjector,
    particle_projector: ParticleProjector,
    billboards: BTreeMap<u64, BillboardHandle>,
    emitters: BTreeMap<u64, ParticleEmitterHandle>,
    ghost_plate_projector: GhostPlateProjector,
    ghost_plates: BTreeMap<u64, RuntimeGhostPlatePresentation>,
    /// Ghost plates shutdown retired; the product's destroy still succeeds.
    retired_ghost_plates: BTreeSet<u64>,
    next_ghost_plate: u64,
    pub(crate) tweens: crate::tween::RuntimeTweens,
}

#[derive(Clone)]
struct RuntimeGhostPlatePresentation {
    source_object_id: u64,
    placement: GhostPlatePlacement,
    capture: GhostPlateCaptureSettings,
    config: GhostPlateConfig,
}

/// A material create that every refusal has passed, ready to install.
struct BuiltMaterial {
    descriptor: RenderMaterialDescriptor,
    textures: Vec<TextureDescriptor>,
    shader: Option<render_model::ShaderDescriptor>,
    held: BTreeSet<u64>,
    /// What the request asked for outside its range, drawn as given.
    perceived: Option<String>,
}

/// A sprite appearance create that every refusal has passed, ready to
/// install under the next appearance handle.
struct BuiltSprite {
    appearance: Appearance,
    /// Texture definitions it draws, in catalog order.
    textures: Vec<TextureDescriptor>,
    /// A legacy sprite's own one-frame atlas.
    own_atlas: Option<SpriteAtlasDescriptor>,
    /// The retained atlas an atlas-backed sprite draws from.
    retained_atlas: Option<u64>,
    held: BTreeSet<u64>,
    /// What the request asked for outside its range, drawn as given.
    perceived: Perceived,
}

#[derive(Clone)]
struct RuntimeSpriteAtlas {
    asset: String,
    texture_asset: String,
    frames: BTreeMap<u32, SpriteFrameRect>,
}

#[derive(Clone)]
struct RuntimeSpritePlayback {
    appearance: u64,
    atlas: u64,
    frames: Vec<NativeSpritePlaybackFrame>,
    markers: Vec<NativeSpritePlaybackMarker>,
    loop_mode: NativeSpritePlaybackLoopMode,
    playback_rate: f64,
    state: NativeSpritePlaybackState,
    frame_index: usize,
    elapsed_in_frame_seconds: f64,
    cycle: u64,
    revision: u64,
    next_crossing_sequence: u64,
    last_update: Option<SpritePlaybackUpdateIdentity>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct SpritePlaybackUpdateIdentity {
    generation: u64,
    control_revision: u64,
    simulation_step: u64,
    admitted_step_count: u32,
}

#[derive(Clone)]
pub(crate) struct RuntimeAppearanceCall {
    pub(crate) state: RuntimeAppearanceState,
    admitted_update: Option<NativeProductUpdateFacts>,
    /// The retained resources changed outside an object publication (a
    /// release, a deferred admission): they are reconciled, and their
    /// definitions and releases published, when the call ends.
    pub(crate) reconcile_resources: bool,
    pub(crate) release_error: Option<CsharpEngineServicesError>,
    /// Typed renderer realization work in the order the C# product invoked the
    /// owning appearance APIs. This remains call-local: it is not a general
    /// output transport and only represents this service family's existing
    /// renderer and presentation outputs.
    pub(crate) outputs: Vec<RuntimeAppearanceCallOutput>,
    /// Presentation frames emitted in this call; their sequence numbers.
    presentation_frames: u32,
    /// The presentation timeline at the call's start, which its outputs
    /// take effect at, and at its end, which its poses are evaluated at.
    clock: (f64, f64),
    /// Unscaled host seconds the call advances presentation by, whatever
    /// the gameplay rate and while gameplay time is held: an update's or
    /// the Engine's tween call's `TweenTime::host_seconds`, none otherwise.
    /// Portraits play by it.
    host_seconds: f64,
    /// This call opened a deferred resource or published a new object:
    /// `state.preparation_batch` is its.
    preparation_batched: bool,
    /// Caller handles released this call while the sky, a moon, the star
    /// field or the decal atlas named them: the camera view republishes
    /// those without them when the call ends.
    pub(crate) sky_released: Vec<u64>,
}

impl RuntimeAppearanceCall {
    /// This call's work the renderer prepares on its workers forms its
    /// preparation batch.
    pub(crate) fn join_preparation_batch(&mut self) {
        if !self.preparation_batched {
            self.preparation_batched = true;
            self.state.preparation_batch += 1;
        }
    }

    /// A material shaded by a product shader: the renderer compiles the
    /// shader's variants on its workers, with this call's batch, from when
    /// the call ends, whether or not anything draws the material yet.
    fn compile_product_shader(&mut self) {
        self.join_preparation_batch();
        self.reconcile_resources = true;
    }
}

#[derive(Clone)]
pub(crate) enum RuntimeAppearanceCallOutput {
    Frame(render_model::RenderFrameDiff),
    Presentation(PresentationFrameDiff),
}

const MAX_PRESENTATION_DIAGNOSTICS: usize = 128;

#[derive(Clone, Copy)]
struct StoredPresentationDiagnostic {
    domain: NativePresentationDiagnosticDomain,
    receipt: NativePresentationDiagnostic,
}

/// A value an animation instance holds for its object's node, as last sent
/// to the renderer. A new node has the default.
#[derive(Clone)]
struct SentValue<T>(Option<(RenderHandle, T)>);

impl<T> Default for SentValue<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Clone + Default + PartialEq> SentValue<T> {
    /// What node `shown` has to be told so that it has `value`, or the
    /// default while the node is not the instance's (`None`): nothing when
    /// it has it already.
    fn change(&mut self, shown: RenderHandle, value: Option<Cow<'_, T>>) -> Option<T> {
        let rest = T::default();
        let has = match &self.0 {
            Some((node, sent)) if *node == shown => sent,
            _ => &rest,
        };
        if *has == *value.as_deref().unwrap_or(&rest) {
            return None;
        }
        let value = value.map_or(rest, Cow::into_owned);
        self.0 = Some((shown, value.clone()));
        Some(value)
    }

    /// Whether node `shown` has a value of the instance's to lose.
    fn is_on(&self, shown: RenderHandle) -> bool {
        matches!(&self.0, Some((node, sent)) if *node == shown && *sent != T::default())
    }
}

#[derive(Clone)]
struct AnimationInstance {
    appearance: u64,
    /// The projector's name for the appearance, which an object still shows
    /// after the appearance is released.
    appearance_name: String,
    /// The mesh the appearance draws.
    resource: u64,
    object_id: u64,
    asset: String,
    identity: String,
    /// What it plays, as a node that plays nothing yet is told it.
    direct_playback: Option<AnimatedMeshPlaybackCommand>,
    /// Where `direct_playback` is on the node that plays it.
    playback_timeline: AnimatedMeshPlaybackTimeline,
    pending_playback: bool,
    last_playback_target: Option<RenderHandle>,
    controller: Option<u64>,
    /// The product's pose controls (`SetPose`).
    pose: AnimatedMeshPose,
    /// The product's clip layers (`SetLayers`), laid under the controls.
    clip_layers: Vec<ClipLayer>,
    /// The layer a Dynamics ragdoll places its bones with.
    ragdoll: Option<PlacedPoseLayer>,
    /// The joints Dynamics severed parts cut off, by part handle.
    cuts: BTreeMap<u64, JointCut>,
    /// The product's controls, then the ragdoll's layer.
    pose_sent: SentValue<AnimatedMeshPose>,
    /// Its splats' Gaussian group tints (`SetSplatGroupTint`), each a
    /// different group, in the order first set.
    splat_groups: Vec<render_model::SplatGroupTint>,
    splat_groups_sent: SentValue<Vec<render_model::SplatGroupTint>>,
    /// The colour set its splats draw (`SetSplatColorSet`).
    splat_color_set: u32,
    splat_color_set_sent: SentValue<u32>,
    /// Its product shader value (`SetInstanceParameter`).
    instance_parameter: [f32; 4],
    instance_parameter_sent: SentValue<[f32; 4]>,
    /// Its morph target weights (`SetMorphWeights`), each from 0 to 1.
    morph_weights: Vec<f32>,
    /// The portrait the Engine plays on it (`Characters.SetPortrait`).
    portrait: Option<Box<characters::Portrait>>,
    /// Where a character body's eyes look, relative to its head, before a
    /// portrait's eye dart (`Characters.SetGaze`).
    gaze: parahuman_core::EyeLookState,
}

impl AnimationInstance {
    /// Takes a playback command given at `now`. A pause or resume says
    /// nothing to a node that plays nothing, so what it leaves playing is
    /// held instead: the clip, how far in it is, and whether it is paused.
    /// One that changes nothing, as a resume of a running clip, leaves what
    /// was held. While its node does not play it (`plays`), it has not begun.
    fn command_playback(&mut self, command: &AnimatedMeshPlaybackCommand, now: f64, plays: bool) {
        if !plays {
            self.begin_playback(now);
        }
        let before = self.playback_timeline.clone();
        // Refused only for a time that is not finite, which the Engine's is.
        let _ = self.playback_timeline.apply_command(command, now);
        let holds = match command {
            AnimatedMeshPlaybackCommand::Pause | AnimatedMeshPlaybackCommand::Resume => {
                if self.playback_timeline == before {
                    self.direct_playback.take()
                } else {
                    self.playback_timeline.snapshot_command(now).ok().flatten()
                }
            }
            _ => None,
        };
        self.direct_playback = Some(holds.unwrap_or_else(|| command.clone()));
    }

    /// Starts what it plays at `now`, on a node that plays nothing yet, and
    /// returns what that node is told.
    fn begin_playback(&mut self, now: f64) -> Option<AnimatedMeshPlaybackCommand> {
        self.playback_timeline = AnimatedMeshPlaybackTimeline::default();
        let playback = self.direct_playback.clone()?;
        let _ = self.playback_timeline.apply_command(&playback, now);
        Some(playback)
    }
}

#[derive(Clone)]
struct AnimationGraphBuilder {
    resource: u64,
    definition: AnimationGraphDefinition,
    state_order: Vec<String>,
    /// The transition handles that name this graph.
    transitions: Vec<u64>,
    /// How many live controllers drive this graph.
    controllers: u32,
}

#[derive(Clone, Copy)]
struct AnimationTransitionRef {
    graph: u64,
    index: usize,
}

#[derive(Clone)]
struct AnimationController {
    graph: u64,
    instance: u64,
    tick_duration_millis: u32,
    service: AnimationControllerService,
    projected: bool,
    last_target: Option<RenderHandle>,
    last_revision: Option<u64>,
    /// The projection detached because its target left the scene or was
    /// recreated; the next flush that finds the target recreates it there
    /// with the same clip phases.
    detached: Option<AnimationProjectionDescriptor>,
}

#[cfg(test)]
impl RuntimeAppearanceCall {
    /// Render frames emitted in this call, in order.
    pub(crate) fn render_frames(&self) -> Vec<&render_model::RenderFrameDiff> {
        self.outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(frame) => Some(frame),
                _ => None,
            })
            .collect()
    }

    /// Every render operation emitted in this call, in order.
    pub(crate) fn render_ops(&self) -> Vec<RenderDiff> {
        self.render_frames()
            .into_iter()
            .flat_map(|frame| frame.ops.iter().cloned())
            .collect()
    }

    /// Presentation frames emitted in this call, in order.
    pub(crate) fn presentation(&self) -> Vec<&PresentationFrameDiff> {
        self.outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Presentation(frame) => Some(frame),
                _ => None,
            })
            .collect()
    }
}

impl RuntimeAppearanceCall {
    /// Defines a texture the camera view names through the projector, which
    /// releases it with its resource as it does a material's: the
    /// definition goes out unless the renderer already holds it.
    pub(crate) fn define_view_texture(
        &mut self,
        texture: TextureDescriptor,
        operations: &mut Vec<RenderDiff>,
    ) {
        if self.state.projector.hold_defined_texture(&texture) {
            operations.push(RenderDiff::DefineTexture { texture });
        }
    }

    /// Defines an image effect's shader through the projector, as
    /// [`Self::define_view_texture`] defines a texture.
    pub(crate) fn define_view_shader(
        &mut self,
        shader: render_model::ShaderDescriptor,
        operations: &mut Vec<RenderDiff>,
    ) {
        if self.state.projector.hold_defined_shader(&shader) {
            operations.push(RenderDiff::DefineShader { shader });
        }
    }

    /// The decal atlas's textures, to define, and the atlas naming them.
    pub(crate) fn decal_atlas(
        &self,
        request: csharp_engine_abi::NativeDecalAtlasRequest,
    ) -> Result<
        Option<(Vec<TextureDescriptor>, render_model::DecalAtlasDescriptor)>,
        CsharpEngineServicesError,
    > {
        // A texture released under the atlas resolves to none: the atlas goes
        // without its normals or emission, and without its colour the decals
        // go undrawn.
        let texture = |reference: csharp_engine_abi::NativeRenderResourceReference| match self
            .state
            .render_resources
            .caller_owned(reference.value)
        {
            None => Ok(None),
            Some(resource) => resource.texture().cloned().map(Some).ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_DECAL_ATLAS",
                    "a decal atlas, its normals and its emission must be texture resources",
                )
            }),
        };
        let Some(color) = texture(request.color)? else {
            return Ok(None);
        };
        let normals = texture(request.normals)?;
        let emission = texture(request.emission)?;
        let atlas = render_model::DecalAtlasDescriptor {
            color: color.id.clone(),
            normals: normals.as_ref().map(|texture| texture.id.clone()),
            emission: emission.as_ref().map(|texture| texture.id.clone()),
        };
        Ok(Some((
            std::iter::once(color)
                .chain(normals)
                .chain(emission)
                .collect(),
            atlas,
        )))
    }

    /// An image effect's shader, its textures and its descriptor, from the
    /// resources the product opened: none when the product holds no
    /// resource under the shader's handle, and the effect is off.
    #[allow(clippy::type_complexity)]
    pub(crate) fn image_effect(
        &self,
        request: csharp_engine_abi::NativeImageEffectRequest,
    ) -> Result<
        Option<(
            render_model::ShaderDescriptor,
            Vec<TextureDescriptor>,
            render_model::ImageEffectDescriptor,
        )>,
        CsharpEngineServicesError,
    > {
        let refused =
            |message: &'static str| CsharpEngineServicesError::new("CSHARP_IMAGE_EFFECT", message);
        // The effect names the caller's handle, as the sky does: a shader the
        // caller released, even one a material still holds, or never opened
        // resolves to none, so the effect never names a shader the Engine
        // lets go.
        let Some(resource) = self
            .state
            .render_resources
            .caller_owned(request.shader.value)
        else {
            return Ok(None);
        };
        let shader = resource.shader().ok_or_else(|| {
            refused("an image effect's shader must be a resource opened from a .wgsl file")
        })?;
        // A texture released under the effect resolves to none: the effect
        // samples nothing there.
        let mut textures = Vec::new();
        let mut texture = |reference: csharp_engine_abi::NativeRenderResourceReference| {
            let Some(resource) = self.state.render_resources.caller_owned(reference.value) else {
                return Ok(None);
            };
            let texture = resource
                .texture()
                .cloned()
                .ok_or_else(|| refused("an image effect's textures must be texture resources"))?;
            let id = texture.id.clone();
            textures.push(texture);
            Ok::<_, CsharpEngineServicesError>(Some(id))
        };
        let row = |value: csharp_engine_abi::NativeVec4| [value.x, value.y, value.z, value.w];
        let effect = render_model::ImageEffectDescriptor {
            shader: shader.id.clone(),
            parameters: [
                row(request.parameter_0),
                row(request.parameter_1),
                row(request.parameter_2),
                row(request.parameter_3),
            ],
            textures: [texture(request.texture_a)?, texture(request.texture_b)?],
        };
        Ok(Some((shader, textures, effect)))
    }

    /// The star field `request` asks for: its band's texture, when it has
    /// one, and the field naming its catalogue's resource.
    /// The texture a moon draws, if it has one.
    pub(crate) fn moon_texture(
        &self,
        texture: NativeRenderResourceReference,
    ) -> Result<Option<TextureDescriptor>, CsharpEngineServicesError> {
        // None, or released under the moon: it draws white.
        let Some(resource) = self.state.render_resources.caller_owned(texture.value) else {
            return Ok(None);
        };
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MOON",
                "a moon's texture must be a texture resource",
            ));
        }
        Ok(resource.texture().cloned())
    }

    pub(crate) fn star_field(
        &self,
        request: csharp_engine_abi::NativeStarsRequest,
    ) -> Result<
        Option<(Option<TextureDescriptor>, render_model::StarsDescriptor)>,
        CsharpEngineServicesError,
    > {
        // A catalogue released under the field takes the field away; a
        // released band leaves the stars without it.
        let Some(catalogue) = self
            .state
            .render_resources
            .caller_owned(request.catalogue.value)
        else {
            return Ok(None);
        };
        if catalogue.kind() != CsharpRenderResourceKind::StarCatalogue {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STARS",
                "a star field's catalogue must be a resource opened from a .stars.json file",
            ));
        }
        let band = match self.state.render_resources.caller_owned(request.band.value) {
            None => None,
            Some(resource) => {
                if resource.kind() != CsharpRenderResourceKind::Texture {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_STARS",
                        "a star field's band must be a texture resource",
                    ));
                }
                resource.texture().cloned()
            }
        };
        let orientation = request.orientation;
        let stars = render_model::StarsDescriptor {
            catalogue: catalogue.resource().to_owned(),
            band: band.as_ref().map(|texture| texture.id.clone()),
            orientation: [orientation.x, orientation.y, orientation.z, orientation.w],
            limiting_magnitude: request.limiting_magnitude,
            brightness: request.brightness,
            band_strength: request.band_strength,
            twinkle: request.twinkle,
        };
        Ok(Some((band, stars)))
    }

    /// A sky background's texture, or none once it is released.
    pub(crate) fn texture_descriptor(
        &self,
        handle: u64,
    ) -> Result<Option<TextureDescriptor>, CsharpEngineServicesError> {
        let Some(resource) = self.state.render_resources.caller_owned(handle) else {
            return Ok(None);
        };
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SKY_TEXTURE",
                "sky background requires a selected texture resource",
            ));
        }
        resource.texture().cloned().map(Some).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SKY_TEXTURE",
                "sky background texture descriptor is not retained",
            )
        })
    }
}

/// Engine-owned appearance admission and retained projection for trusted C# products.
/// `Create` selects the immutable resources the renderer reads; calls stage resource
/// selection, newly admitted appearances, and snapshots so a failure cannot partly advance
/// renderer-visible state.
pub(crate) struct RuntimeAppearanceBridge {
    pub(crate) state: RuntimeAppearanceState,
    /// Held in `state` while a product call owns the real state.
    idle_state: RuntimeAppearanceState,
    content_resources: crate::StagedContent,
    imports: RenderResourceImports,
    /// Parahuman character bundles the product opened (`Characters`).
    characters: characters::CharacterLibrary,
    operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    /// Backing of the latest borrowed appearance result.
    pub(crate) borrowed: crate::operation_diagnostics::BorrowedResult,
    content: Option<*const crate::content::RuntimeContentBridge>,
    camera_view: Option<*const crate::camera_view::RuntimeCameraViewBridge>,
    staged: Option<RuntimeAppearanceCall>,
    operation_error: Option<CsharpEngineServicesError>,
    presentation_diagnostics: Vec<StoredPresentationDiagnostic>,
    ghost_plate_realization: BTreeMap<u64, GhostPlateRealizationFact>,
    /// Each fact with the id it was given when it arrived.
    animation_realization_facts: VecDeque<(u64, AnimationRealizationFact)>,
    next_animation_fact_id: u64,
    animation_realization_evicted: u64,
    /// The overlay sets' landmark pairs as the renderer last measured them,
    /// and the step the measured scene showed.
    landmarks: (u64, BTreeMap<String, LandmarkSetReport>),
    authored_content: Option<*const crate::authored_content::RuntimeAuthoredContentBridge>,
    diagnostics_sink: Option<RuntimeDiagnosticsSink>,
    reported_recoverable_codes: BTreeSet<&'static str>,
    pub(crate) request_warnings: crate::diagnostics::RequestWarnings,
    /// The world time tweens last saw owed toward the next step.
    tween_owed_seconds: f64,
    /// The presentation timeline when the next call starts, and how far that
    /// call advances it (`set_presentation_clock`).
    presentation_clock: (f64, f64),
    /// How far the renderer's deferred preparation is, as it last reported;
    /// `None` while no renderer reports, when nothing waits for one.
    pub(crate) renderer_preparation: Option<crate::RendererPreparation>,
    /// Deferred mesh partitions being cut on workers.
    pub(crate) partition_cuts: Vec<crate::render_resources::PartitionCut>,
    /// Deferred mesh partitions whose cut failed.
    pub(crate) failed_partition_cuts: u64,
}

impl RuntimeAppearanceBridge {
    pub(crate) fn new(
        catalog: RuntimeAppearanceCatalog,
        content_resources: impl Into<crate::StagedContent>,
    ) -> Self {
        let content_resources = content_resources.into();
        let state = RuntimeAppearanceState::from(RuntimeAppearanceData {
            projector: RuntimeAppearanceProjector::new(catalog),
            preparation_batch: 0,
            appearances: BTreeMap::new(),
            next_appearance: 1,
            generated_meshes: GeneratedMeshes::default(),
            mesh_appearances: BTreeMap::new(),
            mesh_resource_appearances: BTreeMap::new(),
            lights: BTreeMap::new(),
            light_owners: BTreeMap::new(),
            pending_lights: BTreeSet::new(),
            parented_lights: BTreeMap::new(),
            next_light: 1,
            materials: BTreeMap::new(),
            appearance_materials: BTreeMap::new(),
            material_appearances: BTreeMap::new(),
            next_material: 1,
            render_resources: RenderResourceRegistry::default(),
            appearance_resources: HeldResources::default(),
            material_resources: HeldResources::default(),
            sprite_atlas_resources: HeldResources::default(),
            animation_graph_resources: HeldResources::default(),
            animation_clip_pack_resources: HeldResources::default(),
            billboard_resources: HeldResources::default(),
            emitter_resources: HeldResources::default(),
            parts_rig_resources: HeldResources::default(),
            character_body_resources: HeldResources::default(),
            sprite_atlases: BTreeMap::new(),
            sprite_atlas_appearances: BTreeMap::new(),
            sprite_appearance_atlases: BTreeMap::new(),
            next_sprite_atlas: 1,
            sprite_playbacks: BTreeMap::new(),
            sprite_playbacks_by_atlas: BTreeMap::new(),
            sprite_playbacks_by_appearance: BTreeMap::new(),
            scatter_appearances: BTreeMap::new(),
            shown_released: BTreeMap::new(),
            engine_surface_materials: BTreeMap::new(),
            next_sprite_playback: 1,
            animated_appearances: BTreeMap::new(),
            animated_default_materials: BTreeMap::new(),
            character_materials: BTreeMap::new(),
            retired_character_materials: BTreeSet::new(),
            character_piece_textures: BTreeMap::new(),
            character_garment_textures: BTreeMap::new(),
            character_bodies: BTreeMap::new(),
            animation_instances: BTreeMap::new(),
            poses: Default::default(),
            parts_rigs: Default::default(),
            animation_objects: BTreeMap::new(),
            appearance_animation_instances: BTreeMap::new(),
            animation_graphs: BTreeMap::new(),
            animation_transitions: BTreeMap::new(),
            animation_controllers: BTreeMap::new(),
            animation_projector: AnimationProjector::new(),
            next_animation_instance: 1,
            next_animation_graph: 1,
            next_animation_transition: 1,
            next_animation_controller: 1,
            billboard_projector: BillboardProjector::default(),
            particle_projector: ParticleProjector::default(),
            billboards: BTreeMap::new(),
            emitters: BTreeMap::new(),
            ghost_plate_projector: GhostPlateProjector::default(),
            ghost_plates: BTreeMap::new(),
            retired_ghost_plates: BTreeSet::new(),
            next_ghost_plate: 1,
            tweens: Default::default(),
        });
        Self {
            idle_state: state.clone(),
            state,
            content_resources,
            imports: RenderResourceImports::default(),
            characters: Default::default(),
            operation_diagnostics: Default::default(),
            borrowed: Default::default(),
            content: None,
            camera_view: None,
            staged: None,
            operation_error: None,
            presentation_diagnostics: Vec::new(),
            ghost_plate_realization: BTreeMap::new(),
            animation_realization_facts: VecDeque::new(),
            next_animation_fact_id: 1,
            animation_realization_evicted: 0,
            landmarks: (0, BTreeMap::new()),
            authored_content: None,
            diagnostics_sink: None,
            reported_recoverable_codes: BTreeSet::new(),
            request_warnings: Default::default(),
            tween_owed_seconds: 0.0,
            presentation_clock: (0.0, 0.0),
            renderer_preparation: None,
            partition_cuts: Vec::new(),
            failed_partition_cuts: 0,
        }
    }

    pub(crate) fn bind_content(&mut self, content: &crate::content::RuntimeContentBridge) {
        self.content = Some(content);
    }

    pub(crate) fn bind_camera_view(
        &mut self,
        camera_view: &crate::camera_view::RuntimeCameraViewBridge,
    ) {
        // The composed service set owns this boxed bridge for Appearance's lifetime.
        self.camera_view = Some(camera_view);
    }

    fn content_reference(
        &self,
        reference: NativeContentReferenceHandle,
    ) -> Result<crate::content::RetainedContent, CsharpEngineServicesError> {
        // EngineServiceSet keeps the boxed content bridge alive and immobile.
        self.content
            .and_then(|content| unsafe { &*content }.retained_content(reference))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_CONTENT_REFERENCE",
                    "renderer content reference is not live",
                )
            })
    }

    pub(crate) fn content_path(
        &self,
        path: &str,
    ) -> Result<crate::content::RetainedContent, CsharpEngineServicesError> {
        if let Some(content) = self
            .content
            .and_then(|content| unsafe { &*content }.retained_path(path))
        {
            return Ok(content);
        }
        let file = self.content_resources.get(path).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_RENDER_RESOURCE_UNKNOWN",
                format!("product content has no renderer resource `{path}`"),
            )
        })?;
        Ok(crate::content::RetainedContent {
            path: path.to_owned(),
            identity: file.identity,
            bytes: file.bytes,
            transient: false,
            files: self.content_resources.files(),
        })
    }

    pub(crate) fn bind_authored_content(
        &mut self,
        authored_content: &crate::authored_content::RuntimeAuthoredContentBridge,
    ) {
        self.authored_content = Some(authored_content);
    }

    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.imports.bind_diagnostics(sink.clone());
        self.request_warnings.bind(sink.clone());
        self.diagnostics_sink = Some(sink);
    }

    #[cfg(test)]
    pub(crate) fn begin_call(&mut self) {
        self.begin_call_with_update(None, None);
    }

    #[cfg(test)]
    pub(crate) fn begin_update_call(&mut self, facts: NativeProductUpdateFacts) {
        self.begin_call_with_update(
            Some(facts),
            Some(crate::tween::TweenTime::of_update(&facts)),
        );
    }

    pub(crate) fn tweens_playing(&self) -> bool {
        crate::tween::playing(&self.state)
    }

    /// The presentation timeline the next call starts at and how far it
    /// advances it, as the composition admits it.
    pub(crate) fn set_presentation_clock(&mut self, start: f64, advance: f64) {
        self.presentation_clock = (start, start + advance);
    }

    /// Begins a call; with a `clock` (an update, or the Engine's own tween
    /// call) its tweens advance first.
    pub(crate) fn begin_call_with_update(
        &mut self,
        admitted_update: Option<NativeProductUpdateFacts>,
        clock: Option<crate::tween::TweenTime>,
    ) {
        // Move the state into the call and leave the idle placeholder behind,
        // so the call's first write does not copy the whole graphics state.
        let mut state = std::mem::replace(&mut self.state, self.idle_state.clone());
        let host_seconds = clock.map_or(0.0, |clock| clock.host_seconds);
        // Checked first so that a call with nothing released does not write.
        if state.render_resources.recently_released().next().is_some() {
            state.render_resources.begin_call();
        }
        if let Some(clock) = clock {
            let admitted_seconds = admitted_update.as_ref().map_or(0.0, |facts| {
                facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
            });
            let dropped = crate::tween::advance(
                &mut state,
                &mut self.tween_owed_seconds,
                admitted_seconds,
                clock,
                admitted_update.is_some(),
            );
            if dropped {
                self.request_warnings.warn("CSHARP_TWEEN_DEFINITION", || {
                    format!(
                        "a tween crossed more than {} iterations in one advance: only the last {} report their markers",
                        render_presentation::MAX_CROSSED_ITERATIONS,
                        render_presentation::MAX_CROSSED_ITERATIONS
                    )
                });
            }
        }
        if admitted_update.is_some() {
            parts_rigs::begin_update(&mut state);
        }
        self.staged = Some(RuntimeAppearanceCall {
            state,
            admitted_update,
            reconcile_resources: false,
            release_error: None,
            outputs: Vec::new(),
            presentation_frames: 0,
            clock: self.presentation_clock,
            host_seconds,
            preparation_batched: false,
            sky_released: Vec::new(),
        });
        self.operation_error = None;
        self.take_in_partition_cuts();
        self.take_in_character_bodies();
    }

    pub(crate) fn ingest_animation_realization_feedback(
        &mut self,
        replace_owner: bool,
        evicted_fact_count: u64,
        facts: impl IntoIterator<Item = AnimationRealizationFact>,
    ) {
        if replace_owner {
            self.animation_realization_facts.clear();
            self.animation_realization_evicted = evicted_fact_count;
        }
        self.animation_realization_evicted =
            self.animation_realization_evicted.max(evicted_fact_count);
        for fact in facts {
            if self.animation_realization_facts.len() == MAX_ANIMATION_REALIZATION_FACTS {
                self.animation_realization_facts.pop_front();
                self.animation_realization_evicted =
                    self.animation_realization_evicted.saturating_add(1);
            }
            let id = self.next_animation_fact_id;
            self.next_animation_fact_id += 1;
            self.animation_realization_facts.push_back((id, fact));
        }
    }

    fn read_animation_realization(
        &mut self,
    ) -> Result<NativeAnimationRealizationResult, CsharpEngineServicesError> {
        if self.staged.is_none() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CALL",
                "animation service was called outside a product call",
            ));
        }
        let facts = self
            .animation_realization_facts
            .iter()
            .map(|(id, fact)| animation_realization_receipt(*id, fact))
            .collect::<Box<[_]>>();
        let result = NativeAnimationRealizationResult {
            facts: facts.as_ptr(),
            facts_len: facts.len(),
            evicted_fact_count: self.animation_realization_evicted,
        };
        self.borrowed.hold(facts);
        Ok(result)
    }

    /// Makes the open call fail its end-of-call settlement, as a deferred
    /// resource-release failure does.
    #[cfg(test)]
    pub(crate) fn fail_settlement_for_test(&mut self) {
        self.staged.as_mut().expect("an open call").release_error =
            Some(CsharpEngineServicesError::new(
                "CSHARP_RESOURCE_RELEASE",
                "injected settlement failure",
            ));
    }

    /// Takes the finished call, with the renderer releases for resources it
    /// released. A release failure is kept on the call for the caller.
    pub(crate) fn take_staged_call(&mut self) -> RuntimeAppearanceCall {
        self.operation_error = None;
        // A resource its product released while still held goes with the
        // call that lets go of its last holder.
        if let Some(call) = self.staged.as_mut() {
            if release_unowned_internal_resources(&mut call.state) {
                call.reconcile_resources = true;
            }
        }
        let pending = self
            .staged
            .as_mut()
            .is_some_and(|call| std::mem::take(&mut call.reconcile_resources));
        if pending {
            if let Err(error) = self.reconcile_resources_now() {
                self.staged
                    .as_mut()
                    .expect("every product call begins an appearance call")
                    .release_error = Some(error);
            }
        }
        // After every other write of the call, so tweens show over them.
        let staged = self
            .staged
            .as_mut()
            .expect("every product call begins an appearance call");
        if let Err(error) = crate::tween::settle(staged) {
            staged.release_error.get_or_insert(error);
        }
        if let Err(error) = animation_pose::settle_poses(staged) {
            staged.release_error.get_or_insert(error);
        }
        self.staged
            .take()
            .expect("every product call begins an appearance call")
    }

    pub(crate) fn commit(&mut self, call: RuntimeAppearanceCall) {
        self.state = call.state;
        // What the call's projections named and did not hold draws the
        // renderer's fallback. The state is kept even when settlement
        // failed, so its notes are reported with it; a refused projection
        // dropped its own.
        let (joints, missing): (Vec<_>, Vec<_>) = self
            .state
            .projector
            .take_missing_references()
            .into_iter()
            .partition(|missing| matches!(missing, MissingReference::Joint { .. }));
        // An object following a joint its parent does not have hangs at the
        // parent's origin.
        if let Some(joint) = joints.first() {
            self.request_warnings
                .warn("CSHARP_JOINT_ATTACHMENT", || joint.to_string());
        }
        if let (false, Some(sink)) = (missing.is_empty(), self.diagnostics_sink.as_ref()) {
            // One event per call, since a warning is a flushed write.
            let names = missing.iter().map(ToString::to_string).collect::<Vec<_>>();
            // A warning must not fail the call it describes.
            let _ = sink.publish(runtime_diagnostics::RuntimeDiagnosticEvent::new(
                runtime_diagnostics::RuntimeDiagnosticSeverity::Warning,
                runtime_diagnostics::RuntimeDiagnosticDisposition::Accepted,
                "appearance",
                "CSHARP_APPEARANCE_MISSING_REFERENCE",
                names.join("; "),
            ));
        }
    }

    /// Ends the open call, keeping its state.
    #[cfg(test)]
    pub(crate) fn end_call(&mut self) {
        let call = self.take_staged_call();
        self.commit(call);
    }

    pub(crate) fn seal_resource_selection(&mut self) {
        // Product content has moved to RuntimeContentBridge. This only drops
        // the legacy constructor snapshot after composition is complete.
        self.content_resources.clear();
    }

    /// Reconstructs retained non-graphics presentation state for a fresh
    /// realization. Ordinary appearance `RenderFrameDiff` state belongs to
    /// the canonical graphics world and is intentionally not regenerated
    /// here, preserving its stable renderer identities.
    ///
    /// The result contains only retained creates. Direct particle emissions
    /// and animation realization events are historical signals and are
    /// deliberately excluded.
    pub(crate) fn snapshot_presentation(&self) -> Vec<PresentationFrameDiff> {
        Self::snapshot_presentation_state(&self.state)
    }

    fn snapshot_presentation_state(state: &RuntimeAppearanceState) -> Vec<PresentationFrameDiff> {
        #[cfg(test)]
        GRAPHICS_SNAPSHOT_READS.with(|count| count.set(count.get() + 1));
        let mut ops = Vec::new();
        for (handle, descriptor) in state.billboard_projector.active_billboards() {
            ops.push(PresentationOp::Billboard {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: BillboardProjectionOp::Create {
                    handle,
                    descriptor: descriptor.clone(),
                },
            });
        }
        for (handle, descriptor) in state.particle_projector.active_emitters() {
            ops.push(PresentationOp::Particle {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: ParticleProjectionOp::Create {
                    handle,
                    descriptor: {
                        let mut retained = descriptor.clone();
                        // Continuous emissions resume; creation bursts are historical.
                        retained.burst_count = 0;
                        retained
                    },
                },
            });
        }
        for (handle, descriptor) in state.ghost_plate_projector.active_plates() {
            ops.push(PresentationOp::GhostPlate {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: GhostPlateProjectionOp::Create {
                    handle,
                    descriptor: descriptor.clone(),
                },
            });
        }
        for (handle, descriptor) in state.animation_projector.active_projections() {
            ops.push(PresentationOp::Animation {
                meta: PresentationOpMeta::new(ops.len() as u32),
                op: render_presentation::AnimationProjectionOp::Create {
                    handle,
                    descriptor: descriptor.clone(),
                },
            });
        }
        if ops.is_empty() {
            return Vec::new();
        }
        vec![PresentationFrameDiff::from_ops(ops)]
    }

    pub(crate) fn presentation_create_billboard(
        &mut self,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        self.presentation_create_billboard_descriptor(
            request.logical_id,
            self.presentation_billboard_descriptor(request)?,
            resource_set([request.texture.value, request.font_asset.value]),
        )
    }

    pub(crate) fn presentation_create_structured_billboard(
        &mut self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        };
        let mut resources = resource_set([request.icon.value, request.font_asset.value]);
        resources.extend(
            status_cues
                .iter()
                .filter(|cue| cue.has_icon)
                .map(|cue| cue.icon.value),
        );
        self.presentation_create_billboard_descriptor(
            request.logical_id,
            self.presentation_structured_billboard_descriptor(request)?,
            resources,
        )
    }

    fn presentation_create_billboard_descriptor(
        &mut self,
        logical_id: u64,
        descriptor: BillboardDescriptor,
        resources: BTreeSet<u64>,
    ) -> Result<NativePresentationBillboardHandle, CsharpEngineServicesError> {
        if logical_id == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_BILLBOARD",
                "billboard logical id must be nonzero",
            ));
        }
        let handle = BillboardHandle::new(logical_id);
        self.stage_billboard(BillboardProjectionOp::Create { handle, descriptor })?;
        self.staged_mut()?
            .state
            .billboards
            .insert(handle.raw(), handle);
        self.staged_mut()?
            .state
            .set_held(Holder::Billboard, logical_id, resources);
        Ok(NativePresentationBillboardHandle { value: logical_id })
    }

    pub(crate) fn presentation_update_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        self.presentation_update_billboard_descriptor(
            owner,
            request.logical_id,
            self.presentation_billboard_descriptor(request)?,
            resource_set([request.texture.value, request.font_asset.value]),
        )
    }

    pub(crate) fn presentation_update_structured_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        };
        let mut resources = resource_set([request.icon.value, request.font_asset.value]);
        resources.extend(
            status_cues
                .iter()
                .filter(|cue| cue.has_icon)
                .map(|cue| cue.icon.value),
        );
        self.presentation_update_billboard_descriptor(
            owner,
            request.logical_id,
            self.presentation_structured_billboard_descriptor(request)?,
            resources,
        )
    }

    fn presentation_update_billboard_descriptor(
        &mut self,
        owner: NativePresentationBillboardHandle,
        logical_id: u64,
        descriptor: BillboardDescriptor,
        resources: BTreeSet<u64>,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .staged_mut()?
            .state
            .billboards
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    "billboard owner is not live",
                )
            })?;
        if logical_id != owner.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_BILLBOARD",
                "full billboard update must retain its logical id",
            ));
        }
        let patch = BillboardPatch {
            anchor: Some(descriptor.anchor),
            content: Some(descriptor.content),
            font: Some(descriptor.font),
            height_pixels: Some(descriptor.height_pixels),
            color: Some(descriptor.color),
            background: Some(descriptor.background),
            max_distance: Some(descriptor.max_distance),
            layer: Some(descriptor.layer),
            visible: Some(descriptor.visible),
            layout: descriptor.layout,
        };
        self.stage_billboard(BillboardProjectionOp::Update { handle, patch })?;
        self.staged_mut()?
            .state
            .set_held(Holder::Billboard, owner.value, resources);
        Ok(())
    }

    pub(crate) fn presentation_destroy_billboard(
        &mut self,
        owner: NativePresentationBillboardHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .staged_mut()?
            .state
            .billboards
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    "billboard owner is not live",
                )
            })?;
        self.stage_billboard(BillboardProjectionOp::Destroy { handle })?;
        self.staged_mut()?.state.billboards.remove(&owner.value);
        self.staged_mut()?
            .state
            .release_held(Holder::Billboard, owner.value);
        Ok(())
    }

    pub(crate) fn presentation_emit_particles(
        &mut self,
        signal_id: NativeUtf8Slice,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<NativePresentationParticleEmissionReceipt, CsharpEngineServicesError> {
        let signal_id =
            unsafe { borrowed_utf8(signal_id.bytes, signal_id.len, "particle signal id")? }
                .to_owned();
        let descriptor = self.presentation_particle_descriptor(request)?;
        let result = {
            let state = &mut *self.staged_mut()?.state;
            state.particle_projector.project_optional_emit(
                &state.render_resources,
                PresentationOpMeta::new(0),
                signal_id,
                descriptor,
            )
        };
        match result {
            Ok((admission, projected)) => {
                if let Some(projected) = projected {
                    let mut frame = PresentationFrameDiff::new();
                    frame.ops.push(projected);
                    push_presentation_frame(self.staged_mut()?, frame);
                }
                self.warn_particle_perceived(admission.perceived);
                let outcome = match admission.outcome {
                    ParticleEmissionAdmissionOutcome::Admitted => {
                        NativePresentationParticleEmissionOutcome::Admitted
                    }
                    ParticleEmissionAdmissionOutcome::Dropped => {
                        self.report_particle_recoverable(
                            "CSHARP_PARTICLE_EMISSION_DROPPED",
                            "optional particle emission was dropped because the retained particle budget is exhausted or its maximum is 0",
                        );
                        NativePresentationParticleEmissionOutcome::Dropped
                    }
                    ParticleEmissionAdmissionOutcome::Clamped => {
                        self.report_particle_recoverable(
                            "CSHARP_PARTICLE_EMISSION_CLAMPED",
                            "optional particle emission was clamped to its maximum particles or the remaining retained particle budget",
                        );
                        NativePresentationParticleEmissionOutcome::Clamped
                    }
                };
                Ok(NativePresentationParticleEmissionReceipt {
                    outcome,
                    requested_particles: admission.requested_particles,
                    admitted_particles: admission.admitted_particles,
                    reserved_particles: admission.reserved_particles,
                    max_reserved_particles: admission.max_reserved_particles,
                })
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    NativePresentationDiagnosticDomain::Particle,
                    native_particle_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    0,
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    diagnostic.message,
                ))
            }
        }
    }

    fn warn_particle_perceived(&mut self, perceived: Option<&'static str>) {
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_PRESENTATION_PARTICLE", || {
                    format!("particle emitter is drawn as given: {perceived}")
                });
        }
    }

    fn report_particle_recoverable(&mut self, code: &'static str, message: &'static str) {
        if let Some(sink) = self.diagnostics_sink.as_ref() {
            crate::diagnostics::publish_recoverable_once(
                sink,
                &mut self.reported_recoverable_codes,
                "presentation",
                code,
                message,
            );
        }
    }

    pub(crate) fn presentation_create_emitter(
        &mut self,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<NativePresentationEmitterHandle, CsharpEngineServicesError> {
        if request.logical_id == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_PARTICLE",
                "particle emitter logical id must be nonzero",
            ));
        }
        let descriptor = self.presentation_particle_descriptor(request)?;
        let handle = ParticleEmitterHandle::new(request.logical_id);
        self.stage_particle(ParticleProjectionOp::Create { handle, descriptor })?;
        self.staged_mut()?
            .state
            .emitters
            .insert(handle.raw(), handle);
        self.staged_mut()?.state.set_held(
            Holder::Emitter,
            handle.raw(),
            matches!(request.visual, NativePresentationParticleVisual::Billboard)
                .then_some(request.sprite.value)
                .into_iter()
                .collect(),
        );
        Ok(NativePresentationEmitterHandle {
            value: request.logical_id,
        })
    }

    pub(crate) fn presentation_update_emitter(
        &mut self,
        owner: NativePresentationEmitterHandle,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        let descriptor = self.presentation_particle_descriptor(request)?;
        let handle = self
            .staged_mut()?
            .state
            .emitters
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    "emitter owner is not live",
                )
            })?;
        if request.logical_id != owner.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_PARTICLE",
                "full particle update must retain its logical id",
            ));
        }
        let patch = ParticleEmitterPatch {
            anchor: Some(descriptor.anchor),
            visual: Some(descriptor.visual),
            sprite: None,
            size_mode: Some(descriptor.size_mode),
            blend: Some(descriptor.blend),
            softness_metres: Some(descriptor.softness_metres),
            rate_per_second: Some(descriptor.rate_per_second),
            burst_count: Some(descriptor.burst_count),
            lifetime_seconds: Some(descriptor.lifetime_seconds),
            velocity_min: Some(descriptor.velocity_min),
            velocity_max: Some(descriptor.velocity_max),
            acceleration: Some(descriptor.acceleration),
            size_curve: Some(descriptor.size_curve),
            color_curve: Some(descriptor.color_curve),
            flipbook_frames_per_second: Some(descriptor.flipbook_frames_per_second),
            max_particles: Some(descriptor.max_particles),
            visible: Some(descriptor.visible),
            collision: Some(descriptor.collision),
        };
        self.stage_particle(ParticleProjectionOp::Update { handle, patch })?;
        self.staged_mut()?.state.set_held(
            Holder::Emitter,
            owner.value,
            matches!(request.visual, NativePresentationParticleVisual::Billboard)
                .then_some(request.sprite.value)
                .into_iter()
                .collect(),
        );
        Ok(())
    }

    pub(crate) fn presentation_destroy_emitter(
        &mut self,
        owner: NativePresentationEmitterHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .staged_mut()?
            .state
            .emitters
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    "emitter owner is not live",
                )
            })?;
        self.stage_particle(ParticleProjectionOp::Destroy { handle })?;
        self.staged_mut()?.state.emitters.remove(&owner.value);
        self.staged_mut()?
            .state
            .release_held(Holder::Emitter, owner.value);
        Ok(())
    }

    pub(crate) fn presentation_readout(&mut self) -> NativePresentationFactsResult {
        let state = self
            .staged
            .as_ref()
            .map(|call| &call.state)
            .unwrap_or(&self.state);
        let billboards = state.billboard_projector.readout();
        let particles = state.particle_projector.readout();
        let diagnostics = |domain| {
            self.presentation_diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.domain == domain)
                .map(|diagnostic| diagnostic.receipt)
                .collect::<Box<[_]>>()
        };
        let billboard_diagnostics = diagnostics(NativePresentationDiagnosticDomain::Billboard);
        let particle_diagnostics = diagnostics(NativePresentationDiagnosticDomain::Particle);
        let result = NativePresentationFactsResult {
            billboard_diagnostics: billboard_diagnostics.as_ptr(),
            billboard_diagnostics_len: billboard_diagnostics.len(),
            particle_diagnostics: particle_diagnostics.as_ptr(),
            particle_diagnostics_len: particle_diagnostics.len(),
            active_billboards: billboards.active_billboards,
            active_emitters: particles.active_emitters,
            reserved_particles: particles.reserved_particles,
            emitted_bursts: particles.emitted_bursts,
        };
        self.borrowed
            .hold((billboard_diagnostics, particle_diagnostics));
        result
    }

    /// Replaces the renderer-owned latest ghost snapshot for the active
    /// runtime binding. This is deliberately not a command or event queue.
    pub(crate) fn ingest_ghost_plate_realization(
        &mut self,
        replace_owner: bool,
        facts: impl IntoIterator<Item = GhostPlateRealizationFact>,
    ) {
        // Every admitted report is a complete latest snapshot. `replace_owner`
        // remains the explicit binding-reset marker at the host boundary, but
        // an ordinary empty renderer snapshot must also clear disposed plates.
        let _ = replace_owner;
        self.ghost_plate_realization.clear();
        for fact in facts {
            self.ghost_plate_realization.insert(fact.handle, fact);
        }
    }

    pub(crate) fn presentation_create_ghost_plate(
        &mut self,
        request: NativeCreateGhostPlatePresentationRequest,
    ) -> Result<NativeGhostPlatePresentationHandle, CsharpEngineServicesError> {
        let presentation = RuntimeGhostPlatePresentation {
            source_object_id: request.source_object_id,
            placement: native_ghost_plate_placement(request.placement)?,
            capture: native_ghost_plate_capture(request.capture),
            config: native_ghost_plate_config(request.config),
        };
        let handle = {
            let staged = self.staged_mut()?;
            let value = staged.state.next_ghost_plate;
            staged.state.next_ghost_plate = value + 1;
            value
        };
        let source = self.ghost_plate_source(&presentation)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Create {
                handle: GhostPlateHandle::new(handle),
                descriptor: ghost_plate_descriptor(&presentation, source),
            },
        )?;
        self.staged_mut()?
            .state
            .ghost_plates
            .insert(handle, presentation);
        self.warn_ghost_plate_perceived(perceived);
        Ok(NativeGhostPlatePresentationHandle { value: handle })
    }

    pub(crate) fn presentation_update_ghost_plate(
        &mut self,
        request: NativeUpdateGhostPlatePresentationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.presentation.value;
        let mut next = self.ghost_plate(handle)?;
        next.placement = native_ghost_plate_placement(request.placement)?;
        next.config = native_ghost_plate_config(request.config);
        // The renderer applies this patch as one retained replacement,
        // recapturing when the sector count changes.
        let source = self.ghost_plate_source(&next)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Update {
                handle: GhostPlateHandle::new(handle),
                patch: GhostPlatePatch {
                    placement: Some(next.placement.clone()),
                    config: Some(next.config.clone()),
                },
            },
        )?;
        self.staged_mut()?.state.ghost_plates.insert(handle, next);
        self.warn_ghost_plate_perceived(perceived);
        Ok(())
    }

    pub(crate) fn presentation_recapture_ghost_plate(
        &mut self,
        request: NativeRecaptureGhostPlatePresentationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.presentation.value;
        let mut next = self.ghost_plate(handle)?;
        next.capture = native_ghost_plate_capture(request.capture);
        let source = self.ghost_plate_source(&next)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Recapture {
                handle: GhostPlateHandle::new(handle),
                capture: Some(next.capture.clone()),
                captured_scene: None,
            },
        )?;
        self.staged_mut()?.state.ghost_plates.insert(handle, next);
        self.warn_ghost_plate_perceived(perceived);
        Ok(())
    }

    pub(crate) fn presentation_read_ghost_plate(
        &self,
        presentation: NativeGhostPlatePresentationHandle,
    ) -> Result<NativeGhostPlatePresentationReadout, CsharpEngineServicesError> {
        let staged = self.staged_ref()?;
        let ghost = staged
            .state
            .ghost_plates
            .get(&presentation.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_HANDLE",
                    "ghost plate presentation is not live",
                )
            })?;
        let source_present = staged
            .state
            .projector
            .object_handle(ghost.source_object_id)
            .is_some();
        let observed = self.ghost_plate_realization.get(&presentation.value);
        Ok(NativeGhostPlatePresentationReadout {
            source_object_id: ghost.source_object_id,
            source_present,
            has_renderer_observation: observed.is_some(),
            source_matches: observed.is_some_and(|fact| fact.source_matches),
            current_sector: observed.map_or(0, |fact| fact.current_sector),
            has_local_angular_offset: observed
                .and_then(|fact| fact.local_angular_offset_degrees)
                .is_some(),
            local_angular_offset_degrees: observed
                .and_then(|fact| fact.local_angular_offset_degrees)
                .unwrap_or_default(),
            limitation_mask: observed.map_or(NativeGhostPlateLimitationMask::None, |fact| {
                fact.limitation_mask
            }),
            has_preparation_cpu_milliseconds: observed
                .and_then(|fact| fact.preparation_cpu_milliseconds)
                .is_some(),
            preparation_cpu_milliseconds: observed
                .and_then(|fact| fact.preparation_cpu_milliseconds)
                .unwrap_or_default(),
            has_capture_cpu_submission_milliseconds: observed
                .and_then(|fact| fact.capture_cpu_submission_milliseconds)
                .is_some(),
            capture_cpu_submission_milliseconds: observed
                .and_then(|fact| fact.capture_cpu_submission_milliseconds)
                .unwrap_or_default(),
            retained_sector_count: observed.map_or(u32::from(ghost.config.sector_count), |fact| {
                fact.retained_sector_count
            }),
            retained_mesh_count: observed.map_or(0, |fact| fact.retained_mesh_count),
            retained_material_count: observed.map_or(0, |fact| fact.retained_material_count),
            retained_borrowed_texture_count: observed
                .map_or(0, |fact| fact.retained_borrowed_texture_count),
            capture: native_ghost_plate_capture_readout(&ghost.capture),
            config: native_ghost_plate_config_readout(&ghost.config),
        })
    }

    pub(crate) fn presentation_destroy_ghost_plate(
        &mut self,
        presentation: NativeGhostPlatePresentationHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = presentation.value;
        if self
            .staged_mut()?
            .state
            .retired_ghost_plates
            .remove(&handle)
        {
            return Ok(());
        }
        self.ghost_plate(handle)?;
        // Destroying reads no source: a plate goes whether or not its
        // source is still drawn.
        self.stage_ghost_plate(
            handle,
            None,
            GhostPlateProjectionOp::Destroy {
                handle: GhostPlateHandle::new(handle),
            },
        )?;
        self.staged_mut()?.state.ghost_plates.remove(&handle);
        self.ghost_plate_realization.remove(&handle);
        Ok(())
    }

    pub(crate) fn record_operation_error(&mut self, error: CsharpEngineServicesError) {
        self.operation_error = Some(error);
    }

    fn record_presentation_diagnostic(
        &mut self,
        domain: NativePresentationDiagnosticDomain,
        code: NativePresentationDiagnosticCode,
        sequence: u32,
        logical_id: u64,
    ) {
        if self.presentation_diagnostics.len() == MAX_PRESENTATION_DIAGNOSTICS {
            self.presentation_diagnostics.remove(0);
        }
        self.presentation_diagnostics
            .push(StoredPresentationDiagnostic {
                domain,
                receipt: NativePresentationDiagnostic {
                    code,
                    sequence,
                    logical_id,
                },
            });
    }

    /// Resolves one live C# material into an Engine-owned descriptor for a
    /// separate retained presentation family. The caller copies the returned
    /// value; it never retains this Appearance handle or any product pointer.
    /// A live material for a voxel presentation, with the textures and
    /// product shader its definition names.
    pub(crate) fn voxel_material_projection(
        &mut self,
        material: NativeMaterialHandle,
    ) -> Result<
        (
            RenderMaterialDescriptor,
            Vec<TextureDescriptor>,
            Option<render_model::ShaderDescriptor>,
        ),
        CsharpEngineServicesError,
    > {
        let staged = self.staged_mut()?;
        let state = &*staged.state;
        let id = state.materials.get(&material.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_MATERIAL",
                "voxel material handle is not live",
            )
        })?;
        let resources = state.projector.resources();
        let material = resources.materials.get(id).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_MATERIAL",
                "voxel material descriptor is not retained",
            )
        })?;
        let textures = material
            .textures()
            .map(|identity| {
                resources.textures.get(identity).cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_VOXEL_PRESENTATION_TEXTURE",
                        "voxel material texture descriptor is not retained",
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let shader = material
            .shader
            .as_ref()
            .map(|used| {
                resources.shaders.get(&used.shader).cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_VOXEL_PRESENTATION_SHADER",
                        "voxel material shader is not retained",
                    )
                })
            })
            .transpose()?;
        Ok((material, textures, shader))
    }

    /// The static mesh a static-mesh appearance draws, and its material
    /// slots, for a voxel scatter (#9546).
    pub(crate) fn scatter_mesh(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<(String, BTreeSet<u16>), CsharpEngineServicesError> {
        let refusal = |message: &str| {
            CsharpEngineServicesError::new("CSHARP_VOXEL_SCATTER_APPEARANCE", message.to_owned())
        };
        let staged = self.staged_mut()?;
        let state = &*staged.state;
        let identity = state
            .appearances
            .get(&appearance.value)
            .ok_or_else(|| refusal("scatter appearance handle is not live"))?;
        let Some(render_projection::Appearance::StaticMesh { asset, .. }) =
            state.projector.appearance(identity)
        else {
            return Err(refusal("a scatter grows a static mesh appearance"));
        };
        let mesh = state
            .projector
            .resources()
            .static_meshes
            .get(asset)
            .ok_or_else(|| refusal("scatter appearance mesh is not retained"))?;
        let slots = mesh
            .material_slots
            .iter()
            .map(|slot| slot.slot)
            .chain(mesh.payload.groups.iter().map(|group| group.material_slot))
            .collect();
        Ok((asset.clone(), slots))
    }

    /// Count a scatter growing `appearance` (or one fewer): an appearance
    /// a scatter grows is not disposed under it.
    pub(crate) fn hold_for_scatter(
        &mut self,
        appearance: u64,
        held: bool,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        if held {
            // The mesh is defined with the catalog's pending changes, which
            // publish with this call even when no snapshot does.
            staged.reconcile_resources = true;
        }
        let holds = &mut staged.state.scatter_appearances;
        if held {
            *holds.entry(appearance).or_default() += 1;
        } else if let Some(count) = holds.get_mut(&appearance) {
            *count -= 1;
            if *count == 0 {
                holds.remove(&appearance);
            }
        }
        Ok(())
    }

    /// Count an Engine-drawn surface (a heightfield, a water field) drawing
    /// with `material`, and return its catalog id. A material released under
    /// it warns, and the surface draws the lit fallback.
    pub(crate) fn hold_for_engine_surface(
        &mut self,
        material: u64,
    ) -> Result<String, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let id = staged
            .state
            .material_id(material)
            .map(str::to_owned)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SURFACE_MATERIAL",
                    "a heightfield's or water field's material must be live",
                )
            })?;
        // The surface's meshes name the material, defined with the catalog's
        // pending changes, which publish with this call even when no snapshot
        // does.
        staged.reconcile_resources = true;
        count_user(&mut staged.state.engine_surface_materials, material, true);
        Ok(id)
    }

    /// A heightfield or water field no longer draws with `material`. It
    /// looks nothing up, so a surface lets go of a material that was already
    /// released.
    pub(crate) fn release_for_engine_surface(
        &mut self,
        material: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        count_user(
            &mut self.staged_mut()?.state.engine_surface_materials,
            material,
            false,
        );
        Ok(())
    }

    pub(crate) fn staged_mut(
        &mut self,
    ) -> Result<&mut RuntimeAppearanceCall, CsharpEngineServicesError> {
        self.staged.as_mut().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_APPEARANCE_CALL",
                "appearance service was called outside a product call",
            )
        })
    }

    pub(crate) fn staged_ref(&self) -> Result<&RuntimeAppearanceCall, CsharpEngineServicesError> {
        self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_APPEARANCE_CALL",
                "appearance service was called outside a product call",
            )
        })
    }

    fn presentation_billboard_descriptor(
        &self,
        request: &NativePresentationBillboardDescriptor,
    ) -> Result<BillboardDescriptor, CsharpEngineServicesError> {
        let key = native_presentation_text(request.localization_key, "billboard localization key")?;
        let fallback = native_presentation_text(request.fallback_text, "billboard fallback text")?;
        let value = native_presentation_text(request.value, "billboard value")?;
        let unit_key = native_presentation_optional_text(request.unit_key, "billboard unit key")?;
        let fallback_unit =
            native_presentation_optional_text(request.fallback_unit, "billboard fallback unit")?;
        let (content, layout) = match request.content_kind {
            NativeBillboardContentKind::Text => (
                BillboardContent::Text {
                    localization_key: key,
                    fallback_text: fallback,
                    arguments: Vec::new(),
                },
                None,
            ),
            NativeBillboardContentKind::Value => (
                BillboardContent::Value {
                    label_key: key,
                    fallback_label: fallback,
                    value,
                    unit_key,
                    fallback_unit,
                },
                None,
            ),
            NativeBillboardContentKind::Icon => (
                BillboardContent::Icon {
                    texture: self.presentation_texture_ref(request.texture)?,
                    alt_key: key,
                    fallback_alt: fallback,
                },
                None,
            ),
        };
        Ok(BillboardDescriptor {
            anchor: native_presentation_billboard_anchor(request.anchor),
            content,
            font: self.presentation_font_ref(
                request.font_kind,
                request.font_asset,
                request.font_family,
            )?,
            height_pixels: request.height_pixels,
            color: native_color(request.color),
            background: native_color(request.background),
            max_distance: request.max_distance,
            layer: match request.layer {
                NativePresentationBillboardLayer::AlwaysOnTop => BillboardLayer::AlwaysOnTop,
                NativePresentationBillboardLayer::DepthTested => BillboardLayer::DepthTested,
                NativePresentationBillboardLayer::Occluded => BillboardLayer::Occluded,
            },
            visible: request.visible,
            layout,
        })
    }

    fn presentation_structured_billboard_descriptor(
        &self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<BillboardDescriptor, CsharpEngineServicesError> {
        Ok(BillboardDescriptor {
            anchor: native_presentation_billboard_anchor(request.anchor),
            content: BillboardContent::Structured {
                indicator: self.presentation_structured_indicator(request)?,
            },
            font: self.presentation_font_ref(
                request.font_kind,
                request.font_asset,
                request.font_family,
            )?,
            height_pixels: request.height_pixels,
            color: native_color(request.color),
            background: native_color(request.background),
            max_distance: request.max_distance,
            layer: match request.layer {
                NativePresentationBillboardLayer::AlwaysOnTop => BillboardLayer::AlwaysOnTop,
                NativePresentationBillboardLayer::DepthTested => BillboardLayer::DepthTested,
                NativePresentationBillboardLayer::Occluded => BillboardLayer::Occluded,
            },
            visible: request.visible,
            layout: Some(native_presentation_billboard_layout(request.layout)),
        })
    }

    fn presentation_structured_indicator(
        &self,
        request: &NativePresentationStructuredBillboardDescriptor,
    ) -> Result<BillboardIndicator, CsharpEngineServicesError> {
        let label = request
            .has_label
            .then(|| {
                native_presentation_localized_text(
                    request.label_key,
                    request.label_fallback_text,
                    "structured billboard label",
                )
            })
            .transpose()?;
        let icon = request
            .has_icon
            .then(|| self.presentation_texture_ref(request.icon))
            .transpose()?;
        let meters = unsafe {
            borrowed_slice(
                request.meters,
                request.meters_len,
                "structured billboard meters",
            )?
        }
        .iter()
        .map(|meter| self.presentation_billboard_meter(*meter))
        .collect::<Result<Vec<_>, _>>()?;
        let status_cues = unsafe {
            borrowed_slice(
                request.status_cues,
                request.status_cues_len,
                "structured billboard status cues",
            )?
        }
        .iter()
        .map(|cue| self.presentation_billboard_status_cue(*cue))
        .collect::<Result<Vec<_>, _>>()?;
        Ok(BillboardIndicator {
            label,
            icon,
            accessible_label: native_presentation_localized_text(
                request.accessible_label_key,
                request.accessible_fallback_text,
                "structured billboard accessible label",
            )?,
            meters,
            status_cues,
            width_pixels: request.width_pixels,
            spacing_pixels: request.spacing_pixels,
            alignment: match request.alignment {
                NativePresentationBillboardAlignment::Start => BillboardAlignment::Start,
                NativePresentationBillboardAlignment::Center => BillboardAlignment::Center,
                NativePresentationBillboardAlignment::End => BillboardAlignment::End,
            },
            style: BillboardStyle {
                opacity: request.style.opacity,
                backing: native_color(request.style.backing),
                border: native_color(request.style.border),
                radius_pixels: request.style.radius_pixels,
            },
        })
    }

    fn presentation_billboard_meter(
        &self,
        meter: NativePresentationBillboardMeter,
    ) -> Result<BillboardMeter, CsharpEngineServicesError> {
        Ok(BillboardMeter {
            id: native_presentation_text(meter.id, "structured billboard meter id")?,
            accessible_label: native_presentation_localized_text(
                meter.accessible_label_key,
                meter.accessible_fallback_text,
                "structured billboard meter label",
            )?,
            current: meter.current,
            min: meter.minimum,
            max: meter.maximum,
            preview: meter.has_preview.then_some(meter.preview),
            fill_direction: match meter.fill_direction {
                NativePresentationBillboardMeterFillDirection::LeftToRight => {
                    BillboardMeterFillDirection::LeftToRight
                }
                NativePresentationBillboardMeterFillDirection::RightToLeft => {
                    BillboardMeterFillDirection::RightToLeft
                }
                NativePresentationBillboardMeterFillDirection::BottomToTop => {
                    BillboardMeterFillDirection::BottomToTop
                }
                NativePresentationBillboardMeterFillDirection::TopToBottom => {
                    BillboardMeterFillDirection::TopToBottom
                }
            },
            segments: meter.segments,
            fill: native_color(meter.fill),
            preview_fill: native_color(meter.preview_fill),
            back: native_color(meter.back),
            border: native_color(meter.border),
        })
    }

    fn presentation_billboard_status_cue(
        &self,
        cue: NativePresentationBillboardStatusCue,
    ) -> Result<BillboardStatusCue, CsharpEngineServicesError> {
        Ok(BillboardStatusCue {
            id: native_presentation_text(cue.id, "structured billboard status cue id")?,
            label: native_presentation_localized_text(
                cue.label_key,
                cue.label_fallback_text,
                "structured billboard status cue label",
            )?,
            icon: cue
                .has_icon
                .then(|| self.presentation_texture_ref(cue.icon))
                .transpose()?,
        })
    }

    fn presentation_particle_descriptor(
        &self,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<ParticleEmitterDescriptor, CsharpEngineServicesError> {
        let visual = match request.visual {
            NativePresentationParticleVisual::Billboard => ParticleVisual::Billboard {
                sprite: ParticleSpriteRef {
                    asset: self.presentation_texture_ref(request.sprite)?.asset,
                    identity: self.presentation_texture_ref(request.sprite)?.identity,
                    frame_count: request.sprite_frame_count,
                },
            },
            NativePresentationParticleVisual::Cube => ParticleVisual::Cube,
        };
        let size_curve = unsafe {
            borrowed_slice(
                request.size_curve,
                request.size_curve_len,
                "particle size curve",
            )?
        }
        .iter()
        .map(|key| render_presentation::ParticleScalarKey {
            age: key.age,
            value: key.value,
        })
        .collect();
        let color_curve = unsafe {
            borrowed_slice(
                request.color_curve,
                request.color_curve_len,
                "particle color curve",
            )?
        }
        .iter()
        .map(|key| render_presentation::ParticleColorKey {
            age: key.age,
            color: native_color(key.color),
        })
        .collect();
        let collision = request
            .has_collision
            .then(|| {
                let volumes = unsafe {
                    borrowed_slice(
                        request.collision_volumes,
                        request.collision_volumes_len,
                        "particle collision volumes",
                    )?
                }
                .iter()
                .map(|volume| match volume.kind {
                    NativePresentationParticleCollisionVolumeKind::Plane => {
                        ParticleCollisionVolume::Plane {
                            normal: native_vec3_array(volume.normal),
                            offset: volume.offset,
                        }
                    }
                    NativePresentationParticleCollisionVolumeKind::Aabb => {
                        ParticleCollisionVolume::Aabb {
                            minimum: native_vec3_array(volume.minimum),
                            maximum: native_vec3_array(volume.maximum),
                        }
                    }
                })
                .collect();
                Ok(ParticleCollisionDescriptor {
                    radius: request.collision.radius,
                    restitution: request.collision.restitution,
                    friction: request.collision.friction,
                    maximum_impacts: request.collision.maximum_impacts,
                    sleep_speed: request.collision.sleep_speed,
                    limit_behavior: match request.collision.limit_behavior {
                        NativePresentationParticleCollisionLimitBehavior::Sleep => {
                            ParticleCollisionLimitBehavior::Sleep
                        }
                        NativePresentationParticleCollisionLimitBehavior::Kill => {
                            ParticleCollisionLimitBehavior::Kill
                        }
                    },
                    volumes,
                })
            })
            .transpose()?;
        Ok(ParticleEmitterDescriptor {
            anchor: native_presentation_particle_anchor(request.anchor),
            visual,
            size_mode: match request.size_mode {
                NativePresentationParticleSizeMode::Screen => ParticleSizeMode::Screen,
                NativePresentationParticleSizeMode::World => ParticleSizeMode::World,
            },
            blend: match request.blend {
                NativePresentationParticleBlendMode::Alpha => ParticleBlendMode::Alpha,
                NativePresentationParticleBlendMode::Additive => ParticleBlendMode::Additive,
            },
            softness_metres: request.softness_metres,
            rate_per_second: request.rate_per_second,
            burst_count: request.burst_count,
            lifetime_seconds: [request.lifetime_min_seconds, request.lifetime_max_seconds],
            velocity_min: native_vec3_array(request.velocity_min),
            velocity_max: native_vec3_array(request.velocity_max),
            acceleration: native_vec3_array(request.acceleration),
            size_curve,
            color_curve,
            flipbook_frames_per_second: request.flipbook_frames_per_second,
            seed: request.seed,
            max_particles: request.max_particles,
            visible: request.visible,
            // Spawn-relative collision is the world's; backdrop particles
            // take none.
            collision: collision.filter(|_| !request.backdrop),
            backdrop: request.backdrop,
        })
    }

    fn presentation_texture_ref(
        &self,
        resource: NativeRenderResourceReference,
    ) -> Result<BillboardTextureRef, CsharpEngineServicesError> {
        let resource = self.resource(resource.value)?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_TEXTURE",
                "billboard and particle sprites require an admitted texture resource",
            ));
        }
        Ok(BillboardTextureRef {
            asset: resource.asset_identity().to_owned(),
            identity: resource.identity().to_owned(),
        })
    }

    fn presentation_font_ref(
        &self,
        kind: NativePresentationFontKind,
        asset: NativeRenderResourceReference,
        family: NativeUtf8Slice,
    ) -> Result<BillboardFontRef, CsharpEngineServicesError> {
        let family = native_presentation_text(family, "billboard font family")?;
        match kind {
            NativePresentationFontKind::System => Ok(BillboardFontRef::System { family }),
            NativePresentationFontKind::Asset => {
                let resource = self.resource(asset.value)?;
                if resource.kind() != CsharpRenderResourceKind::Font {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_PRESENTATION_FONT",
                        "asset billboard font requires an admitted WOFF2 font resource",
                    ));
                }
                Ok(BillboardFontRef::Asset {
                    asset: resource.resource().to_owned(),
                    identity: resource.identity().to_owned(),
                    family,
                })
            }
        }
    }

    fn stage_billboard(
        &mut self,
        op: BillboardProjectionOp,
    ) -> Result<(), CsharpEngineServicesError> {
        let logical_id = billboard_operation_handle(&op).map_or(0, BillboardHandle::raw);
        let result = {
            let state = &mut *self.staged_mut()?.state;
            state.billboard_projector.project(
                &state.render_resources,
                PresentationOpMeta::new(0),
                op,
            )
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(self.staged_mut()?, frame);
                if let Some(perceived) = perceived {
                    self.request_warnings
                        .warn("CSHARP_PRESENTATION_BILLBOARD", || {
                            format!("billboard is drawn as given: {perceived}")
                        });
                }
                Ok(())
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    NativePresentationDiagnosticDomain::Billboard,
                    native_billboard_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    diagnostic.handle.map_or(logical_id, BillboardHandle::raw),
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_BILLBOARD",
                    diagnostic.message,
                ))
            }
        }
    }

    fn stage_particle(
        &mut self,
        op: ParticleProjectionOp,
    ) -> Result<(), CsharpEngineServicesError> {
        let logical_id = particle_operation_handle(&op).map_or(0, ParticleEmitterHandle::raw);
        let result = {
            let state = &mut *self.staged_mut()?.state;
            state.particle_projector.project(
                &state.render_resources,
                PresentationOpMeta::new(0),
                op,
            )
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(self.staged_mut()?, frame);
                self.warn_particle_perceived(perceived);
                Ok(())
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    NativePresentationDiagnosticDomain::Particle,
                    native_particle_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    diagnostic
                        .handle
                        .map_or(logical_id, ParticleEmitterHandle::raw),
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    diagnostic.message,
                ))
            }
        }
    }

    fn ghost_plate(
        &self,
        handle: u64,
    ) -> Result<RuntimeGhostPlatePresentation, CsharpEngineServicesError> {
        self.staged_ref()?
            .state
            .ghost_plates
            .get(&handle)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_HANDLE",
                    "ghost plate presentation is not live",
                )
            })
    }

    fn warn_ghost_plate_perceived(&mut self, perceived: Option<&'static str>) {
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_GHOST_PLATE", || {
                format!("ghost plate is drawn as given: {perceived}")
            });
        }
    }

    fn ghost_plate_source(
        &self,
        presentation: &RuntimeGhostPlatePresentation,
    ) -> Result<RenderHandle, CsharpEngineServicesError> {
        self.staged_ref()?
            .state
            .projector
            .object_handle(presentation.source_object_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_SOURCE",
                    "ghost plate source object must be present in the current Appearance snapshot",
                )
            })
    }

    /// Projects and stages a plate op against its source (`ghost_plate_source`),
    /// returning what the projector perceived for the caller to warn of once
    /// it has applied the request.
    fn stage_ghost_plate(
        &mut self,
        handle: u64,
        source: Option<RenderHandle>,
        op: GhostPlateProjectionOp,
    ) -> Result<Option<&'static str>, CsharpEngineServicesError> {
        let result = {
            let staged = self.staged_mut()?;
            let targets: BTreeSet<RenderHandle> = source.into_iter().collect();
            staged
                .state
                .ghost_plate_projector
                .project(&targets, PresentationOpMeta::new(0), op)
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(self.staged_mut()?, frame);
                Ok(perceived)
            }
            Err(diagnostic) => Err(CsharpEngineServicesError::new(
                "CSHARP_GHOST_PLATE",
                format!("ghost plate {handle} was rejected: {}", diagnostic.message),
            )),
        }
    }

    fn open_resource(
        &mut self,
        request: &NativeRenderResourceRequest,
    ) -> Result<NativeRenderResourceInfo, CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct callback returns.
        let requested_path = unsafe {
            borrowed_utf8(request.path.bytes, request.path.len, "resource path")?.to_owned()
        };
        let content = self.content_path(&requested_path)?;
        // SAFETY: the borrowed keywords are copied before the call returns.
        let keywords = unsafe { shader_keywords(request.shader_keywords)? };
        self.admit_resource(
            content,
            request.filter,
            request.wrap,
            request.color_space,
            &keywords,
            false,
        )
    }

    pub(crate) fn admit_resource(
        &mut self,
        content: crate::content::RetainedContent,
        filter: NativeTextureFilter,
        wrap: NativeTextureWrap,
        color_space: NativeTextureColorSpace,
        shader_keywords: &[String],
        deferred: bool,
    ) -> Result<NativeRenderResourceInfo, CsharpEngineServicesError> {
        let (mut resource, warning) =
            self.imports
                .file(content, filter, wrap, color_space, shader_keywords)?;
        let deferred = deferred && resource.defer();
        if deferred {
            self.join_preparation_batch()?;
        }
        let sink = self.diagnostics_sink.clone();
        let state = &mut self.staged_mut()?.state;
        // Its warning is published once, when the body is first staged; a
        // re-open shares the staged asset and says nothing new.
        if let Some(warning) = warning.filter(|_| !state.render_resources.is_staged(&resource)) {
            warn_on_admission(sink.as_ref(), warning.code, warning.message);
        }
        let handle = state.render_resources.admit(resource)?;
        let info = state.render_resources.info(handle)?;
        if deferred {
            // Published when this call ends, so the renderer prepares it with
            // this call's batch, before anything samples it. Removing the
            // resource releases it.
            if let Some(texture) = state.render_resources.resource(handle)?.texture().cloned() {
                retain_texture_descriptor(&mut state.projector.resources_mut().textures, texture);
            }
            self.staged_mut()?.reconcile_resources = true;
        }
        Ok(info)
    }

    fn destroy_resource(
        &mut self,
        resource: NativeRenderResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = resource.value;
        let sky_uses_resource = self
            .camera_view
            .is_some_and(|camera_view| unsafe { (&*camera_view).uses_sky_texture(handle) });
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        // A body still building, or failed, has nothing to remove.
        if staged.state.render_resources.release_reserved(handle) {
            return Ok(());
        }
        if !staged.state.render_resources.release_owner(handle)? {
            return Ok(());
        }
        if sky_uses_resource {
            // The sky names the caller's handles. Released, whether or not an
            // Engine holder keeps the resource alive, it resolves to none,
            // and the camera view republishes what named it when the call
            // ends: the sky draws without it from this call on.
            let name = staged
                .state
                .render_resources
                .resource(handle)?
                .asset_identity()
                .to_owned();
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_RENDER_RESOURCE_IN_USE",
                format!(
                    "renderer resource `{name}` is released while the sky, a moon, the star \
                     field, the decal atlas or the image effect uses it; they draw without it"
                ),
            );
            staged.sky_released.push(handle);
        }
        if let Some(owner) = resource_live_owner(&staged.state, handle) {
            // The caller's ownership ends now; the resource lives on for its
            // holders, and the call that releases the last of them frees it
            // (`unhold` queues it, `release_unowned_internal_resources`).
            let registry = &mut staged.state.render_resources;
            let name = registry.resource(handle)?.asset_identity().to_owned();
            let holders = registry.disown(handle);
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_RENDER_RESOURCE_IN_USE",
                format!(
                    "renderer resource `{name}` is still held {holders} time(s), first by a live \
                     {owner}; it is released when the last holder lets go"
                ),
            );
            return Ok(());
        }
        remove_resource(&mut staged.state, handle)?;
        reap_retired_character_materials(&mut staged.state);
        release_unowned_internal_resources(&mut staged.state);
        staged.reconcile_resources = true;
        Ok(())
    }

    fn resource(&self, handle: u64) -> Result<&CsharpRenderResource, CsharpEngineServicesError> {
        let state = self
            .staged
            .as_ref()
            .map(|staged| &staged.state)
            .unwrap_or(&self.state);
        state.render_resources.resource(handle)
    }

    fn allocate_appearance(
        &mut self,
        appearance: Appearance,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let handle = staged.state.next_appearance;
        staged.state.next_appearance = handle + 1;
        let identity = appearance_identity(handle);
        staged
            .state
            .projector
            .insert_appearance(identity.clone(), appearance);
        staged.state.appearances.insert(handle, identity);
        Ok(NativeAppearanceHandle { value: handle })
    }

    fn set_appearance_resources(
        &mut self,
        appearance: u64,
        resources: impl IntoIterator<Item = u64>,
    ) -> Result<(), CsharpEngineServicesError> {
        let resources = resources
            .into_iter()
            .filter(|handle| *handle != 0)
            .collect::<BTreeSet<_>>();
        let staged = self.staged_mut()?;
        for resource in &resources {
            if staged.state.render_resources.get(*resource).is_none() {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "appearance selected an unavailable resource",
                ));
            }
        }
        staged
            .state
            .set_held(Holder::Appearance, appearance, resources);
        Ok(())
    }

    fn create_light(
        &mut self,
        request: NativeLightRequest,
    ) -> Result<NativeLightHandle, CsharpEngineServicesError> {
        let (fact, perceived) = runtime_light_fact(request)?;
        let staged = self.staged_mut()?;
        if staged.state.light_owners.contains_key(&fact.light_id) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a live light",
            ));
        }
        let handle = staged.state.next_light;
        let next_light = handle + 1;
        set_light(staged, None, handle, fact)?;
        staged.state.next_light = next_light;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(NativeLightHandle { value: handle })
    }

    fn update_light(
        &mut self,
        request: NativeLightUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let (replacement, perceived) = runtime_light_fact(request.replacement)?;
        let staged = self.staged_mut()?;
        if !staged.state.lights.contains_key(&request.light.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_HANDLE",
                "light handle is not live",
            ));
        }
        if staged
            .state
            .light_owners
            .get(&replacement.light_id)
            .is_some_and(|owner| *owner != request.light.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a different live light",
            ));
        }
        set_light(
            staged,
            Some(request.light.value),
            request.light.value,
            replacement,
        )?;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(())
    }

    fn replace_light(
        &mut self,
        request: NativeLightUpdateRequest,
    ) -> Result<NativeLightHandle, CsharpEngineServicesError> {
        let (replacement, perceived) = runtime_light_fact(request.replacement)?;
        let staged = self.staged_mut()?;
        if staged
            .state
            .light_owners
            .get(&replacement.light_id)
            .is_some_and(|owner| *owner != request.light.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a live light",
            ));
        }
        let handle = staged.state.next_light;
        let next_light = handle + 1;
        let previous = staged
            .state
            .lights
            .contains_key(&request.light.value)
            .then_some(request.light.value);
        set_light(staged, previous, handle, replacement)?;
        staged.state.next_light = next_light;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(NativeLightHandle { value: handle })
    }

    fn destroy_light(&mut self, light: NativeLightHandle) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        if let Some(fact) = staged.state.lights.get(&light.value) {
            let id = fact.light_id;
            if !staged.state.pending_lights.contains(&light.value) {
                project_light_change(staged, &[], &[id])?;
            }
            if let Some(fact) = staged.state.lights.remove(&light.value) {
                staged.state.unindex_light_parent(light.value, &fact);
            }
            staged.state.light_owners.remove(&id);
            staged.state.pending_lights.remove(&light.value);
        }
        // A successful replacement turns the prior generated owner into a
        // tombstone, so a later IDisposable release is ordinary teardown.
        Ok(())
    }

    fn read_light(
        &mut self,
        light: NativeLightHandle,
    ) -> Result<NativeLightReadout, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_LIGHT_CALL",
                "light service was called outside a product call",
            )
        })?;
        let fact = staged.state.lights.get(&light.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_LIGHT_HANDLE", "light handle is not live")
        })?;
        Ok(native_light_readout(fact))
    }

    fn create_material(
        &mut self,
        request: NativeMaterialRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let built = self.build_material(request)?;
        Ok(self.install_material(built))
    }

    /// Everything a material create can refuse, resolved under the handle
    /// [`Self::install_material`] will give it.
    fn build_material(
        &self,
        request: NativeMaterialRequest,
    ) -> Result<BuiltMaterial, CsharpEngineServicesError> {
        let state = &self.staged_ref()?.state;
        let resources = &state.render_resources;
        let (descriptor, perceived) =
            material_descriptor(runtime_material_id(state.next_material), request, resources)?;
        let textures = texture_descriptors_for_material(&descriptor, resources)?;
        let shader = material_shader(resources, request.shader)?.map(|(_, shader)| shader);
        Ok(BuiltMaterial {
            descriptor,
            textures,
            shader,
            held: material_request_resources(&request),
            perceived,
        })
    }

    fn install_material(&mut self, built: BuiltMaterial) -> NativeMaterialHandle {
        if let Some(perceived) = &built.perceived {
            self.request_warnings
                .warn("CSHARP_MATERIAL", || perceived.clone());
        }
        let staged = self
            .staged
            .as_mut()
            .expect("a built material installs in its call");
        let handle = staged.state.next_material;
        staged.state.next_material = handle + 1;
        let id = built.descriptor.id.clone();
        let resources = staged.state.projector.resources_mut();
        for texture in built.textures {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        let shaded = built.shader.is_some();
        if let Some(shader) = built.shader {
            retain_shader_descriptor(&mut resources.shaders, shader);
        }
        resources.materials.push(built.descriptor);
        if shaded {
            staged.compile_product_shader();
        }
        staged.state.materials.insert(handle, id);
        staged.state.set_held(Holder::Material, handle, built.held);
        NativeMaterialHandle { value: handle }
    }

    fn create_authored_material(
        &mut self,
        request: NativeAuthoredMaterialAppearanceRequest,
        material_id: &str,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let authored = unsafe {
            self.authored_content
                .and_then(|authored_content| authored_content.as_ref())
        }
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL_COMPOSITION",
                "authored content is not composed with Appearance",
            )
        })?;
        let mut material = authored.project_renderer_material(request.catalog, material_id)?;
        let staged = self.staged_mut()?;
        let handle = staged.state.next_material;
        staged.state.next_material = handle + 1;
        material.id = format!("material/csharp-authored-{handle}");

        let texture = match material.texture.as_deref() {
            None => {
                if request.texture.value != 0 {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "untextured authored material cannot select a texture resource",
                    ));
                }
                None
            }
            Some(_) => {
                if request.texture.value == 0 {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "textured authored material requires a selected texture resource",
                    ));
                }
                let resource = staged
                    .state
                    .render_resources
                    .get(request.texture.value)
                    .ok_or_else(|| {
                        CsharpEngineServicesError::new(
                            "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                            "authored material texture handle is not live",
                        )
                    })?;
                if resource.kind() != CsharpRenderResourceKind::Texture {
                    return Err(CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "authored material texture must be an admitted texture resource",
                    ));
                }
                let mut texture = resource.texture().cloned().ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_AUTHORED_MATERIAL_TEXTURE",
                        "selected texture descriptor is not retained",
                    )
                })?;
                texture.id = format!("texture/csharp-authored-{handle}");
                if let Some(surface) = material.voxel_surface.as_mut() {
                    texture.filter = surface.filter;
                    texture.wrap = surface.wrap;
                    texture.version = authored_voxel_texture_version(surface);
                    retarget_voxel_surface(surface, &texture.id);
                }
                material.texture = Some(texture.id.clone());
                Some(texture)
            }
        };
        material.normal_map = normal_map_descriptor(
            &staged.state.render_resources,
            request.normal_map,
            request.normal_scale,
        )?;
        material.triplanar = triplanar_descriptor(request.triplanar_sharpness);
        material.water = water_descriptor(
            &staged.state.render_resources,
            request.water,
            request.normal_scale,
        )?;
        let shader = material_shader(&staged.state.render_resources, request.shader)?;
        material.shader = shader.as_ref().map(|(used, _)| used.clone());
        // The shader's own textures, beside the selected and normal ones.
        let shader_textures = texture_descriptors_for_material(
            &RenderMaterialDescriptor {
                texture: None,
                normal_map: None,
                ..material.clone()
            },
            &staged.state.render_resources,
        )?;
        let normal_texture = match &material.normal_map {
            Some(map) => Some(
                texture_descriptors_for_material(
                    &RenderMaterialDescriptor {
                        texture: Some(map.texture.clone()),
                        normal_map: None,
                        triplanar: None,
                        ..material.clone()
                    },
                    &staged.state.render_resources,
                )?
                .remove(0),
            ),
            None => None,
        };
        let perceived = material.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_AUTHORED_MATERIAL",
                format!("projected authored material is invalid: {error:?}"),
            )
        })?;
        let resources = staged.state.projector.resources_mut();
        for texture in texture
            .into_iter()
            .chain(normal_texture)
            .chain(shader_textures)
        {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        if let Some((_, shader)) = shader {
            retain_shader_descriptor(&mut resources.shaders, shader);
        }
        resources.materials.push(material.clone());
        staged.state.materials.insert(handle, material.id);
        staged.state.set_held(
            Holder::Material,
            handle,
            resource_set(
                [request.texture.value, request.normal_map.value]
                    .into_iter()
                    .chain(material_shader_resources(request.shader))
                    .chain(material_water_resources(request.water)),
            ),
        );
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_AUTHORED_MATERIAL", || {
                format!("authored material is drawn as given: {perceived:?}")
            });
        }
        Ok(NativeMaterialHandle { value: handle })
    }

    fn create_terrain_layer_material(
        &mut self,
        request: NativeTerrainLayerMaterialRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        let invalid = |message: &str| {
            CsharpEngineServicesError::new("CSHARP_TERRAIN_LAYER_MATERIAL", message.to_owned())
        };
        let staged = self.staged_mut()?;
        let state = &*staged.state;
        let surface_material = |handle: NativeMaterialHandle| {
            let id = state
                .materials
                .get(&handle.value)
                .ok_or_else(|| invalid("a layer material handle is not live"))?;
            let descriptor = state
                .projector
                .resources()
                .materials
                .get(id)
                .ok_or_else(|| invalid("a layer material descriptor is not retained"))?;
            if descriptor.voxel_surface.is_none() || descriptor.terrain_layers.is_some() {
                return Err(invalid(
                    "every layer must be a voxel surface material without layers of its own",
                ));
            }
            Ok(descriptor.clone())
        };
        let mut material = surface_material(request.base)?;
        let handles = unsafe {
            crate::composition::borrowed_slice(
                request.layers,
                request.layers_len,
                "terrain layer materials",
            )
        }?;
        let layers = handles
            .iter()
            .map(|handle| {
                surface_material(*handle).map(|layer| {
                    render_model::MaterialTerrainLayerDescriptor {
                        voxel_surface: layer.voxel_surface.expect("checked above"),
                        normal_map: layer.normal_map,
                    }
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        // The layers' textures stay live while this material holds them.
        let resources = std::iter::once(request.base)
            .chain(handles.iter().copied())
            .flat_map(|handle| {
                state
                    .material_resources
                    .get(handle.value)
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        let handle = state.next_material;
        let next_material = handle + 1;
        material.id = runtime_material_id(handle);
        material.terrain_layers = Some(render_model::MaterialTerrainLayersDescriptor {
            layers,
            contrast: request.contrast,
        });
        let perceived = material.validate().map_err(|error| {
            invalid(&format!(
                "the terrain layer material is invalid ({error:?}): the contrast must be finite and above 0"
            ))
        })?;
        staged.state.next_material = next_material;
        staged
            .state
            .projector
            .resources_mut()
            .materials
            .push(material.clone());
        staged.state.materials.insert(handle, material.id);
        staged.state.set_held(Holder::Material, handle, resources);
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_TERRAIN_LAYER_MATERIAL", || {
                    format!(
                        "terrain layer material is drawn as given ({perceived:?}): 1 to 31 layers and a contrast of 1 or more are the range"
                    )
                });
        }
        Ok(NativeMaterialHandle { value: handle })
    }

    fn update_material(
        &mut self,
        request: NativeMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let id = staged
            .state
            .materials
            .get(&request.material.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_MATERIAL_HANDLE",
                    "material handle is not live",
                )
            })?;
        let (descriptor, perceived) = material_descriptor(
            id.clone(),
            request.replacement,
            &staged.state.render_resources,
        )?;
        let textures =
            texture_descriptors_for_material(&descriptor, &staged.state.render_resources)?;
        let shader = material_shader(&staged.state.render_resources, request.replacement.shader)?;
        let resources = staged.state.projector.resources_mut();
        for texture in textures {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        let shaded = shader.is_some();
        if let Some((_, shader)) = shader {
            retain_shader_descriptor(&mut resources.shaders, shader);
        }
        let material = resources.materials.get_mut(&id).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_MATERIAL", "material catalog drifted")
        })?;
        *material = descriptor;
        if shaded {
            staged.compile_product_shader();
        }
        staged.state.set_held(
            Holder::Material,
            request.material.value,
            material_request_resources(&request.replacement),
        );
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_MATERIAL", || perceived);
        }
        Ok(())
    }

    fn replace_material(
        &mut self,
        request: NativeMaterialUpdateRequest,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError> {
        // A call keeps what it did, so the replacement is refused before the
        // prior material is released.
        let built = self.build_material(request.replacement)?;
        self.destroy_material(request.material)?;
        Ok(self.install_material(built))
    }

    fn destroy_material(
        &mut self,
        material: NativeMaterialHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        let Some(id) = staged.state.materials.remove(&material.value) else {
            // A successful replacement turns the prior generated owner into a
            // tombstone. Its later IDisposable release is normal teardown.
            return Ok(());
        };
        // What still names it draws the lit fallback (af8d922fc): slots and
        // surfaces name the catalog id, and a surface lets go of it without a
        // lookup (`release_for_engine_surface`). Material handles are never
        // reused (`next_material`).
        let state = &staged.state;
        let appearances = state.material_appearances.get(&material.value).copied();
        let surfaces = state.engine_surface_materials.get(&material.value).copied();
        let meshes = state.generated_meshes.uses_material(material.value);
        if appearances.is_some() || surfaces.is_some() || meshes {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_MATERIAL_IN_USE",
                format!(
                    "material `{id}` is released while {} appearance(s), {} heightfield or water \
                     surface(s){} still draw with it; they draw the lit fallback",
                    appearances.unwrap_or(0),
                    surfaces.unwrap_or(0),
                    if meshes { " and generated meshes" } else { "" },
                ),
            );
        }
        let resources = staged.state.projector.resources_mut();
        resources.materials.remove(&id);
        staged.state.release_held(Holder::Material, material.value);
        staged.reconcile_resources = true;
        Ok(())
    }

    pub(crate) fn destroy_appearance(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        // Released while the published scene shows it, its objects keep what
        // they showed until a fact names another appearance or removes them.
        let shown = staged
            .state
            .appearances
            .get(&appearance.value)
            .map_or(0, |identity| {
                staged.state.projector.appearance_users(identity)
            });
        if shown > 0 {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_APPEARANCE_IN_USE",
                format!(
                    "appearance {} is released while {shown} published object(s) show it; \
                     they keep what they showed until a fact names another appearance",
                    appearance.value
                ),
            );
        }
        // Released while these still name it, they keep their own handles,
        // which no later appearance reuses: an animation instance's pose and
        // playback calls, a sprite playback's frame selection and a
        // scatter's re-set refuse, a sprite playback stops advancing, and a
        // scatter draws nothing. Only the call that releases a live
        // appearance warns.
        let state = &staged.state;
        let live = state.appearances.contains_key(&appearance.value);
        let uses = [
            (
                "CSHARP_ANIMATION_APPEARANCE_IN_USE",
                state
                    .appearance_animation_instances
                    .get(&appearance.value)
                    .copied(),
                "animation instance(s)",
            ),
            (
                "CSHARP_SPRITE_PLAYBACK_APPEARANCE_IN_USE",
                state
                    .sprite_playbacks_by_appearance
                    .get(&appearance.value)
                    .map(|playbacks| playbacks.len() as u32)
                    .filter(|count| *count > 0),
                "sprite playback(s)",
            ),
            (
                "CSHARP_SCATTER_APPEARANCE_IN_USE",
                state.scatter_appearances.get(&appearance.value).copied(),
                "scatter(s)",
            ),
        ];
        let named = uses
            .iter()
            .filter_map(|(code, count, users)| {
                count.map(|count| (*code, format!("{count} {users}")))
            })
            .collect::<Vec<_>>();
        if let Some((code, _)) = named.first().filter(|_| live) {
            let users = named
                .iter()
                .map(|(_, users)| users.as_str())
                .collect::<Vec<_>>();
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                code,
                format!(
                    "appearance {} is released while {} still use it",
                    appearance.value,
                    users.join(", ")
                ),
            );
        }
        let Some(identity) = staged.state.appearances.remove(&appearance.value) else {
            // Match the other generated retained owners: replacement-first
            // then owner disposal is safe and has no renderer side channel.
            return Ok(());
        };
        // The handle is dead: what its own calls consult goes now.
        staged.state.animated_appearances.remove(&appearance.value);
        staged
            .state
            .sprite_playbacks_by_appearance
            .remove(&appearance.value);
        if let Some(atlas) = staged
            .state
            .sprite_appearance_atlases
            .remove(&appearance.value)
        {
            if let Some(appearances) = staged.state.sprite_atlas_appearances.get_mut(&atlas) {
                appearances.remove(&appearance.value);
            }
        }
        let removed = staged.state.projector.remove_appearance(&identity);
        if let Some(Appearance::PartsRig { .. }) = removed {
            staged.state.forget_parts_rig_appearance(appearance.value);
        }
        // What it draws stays defined while published objects show it, so
        // they keep exactly what they showed, an animated mesh's joints
        // included, until a fact names another appearance or removes them.
        if shown > 0 {
            staged
                .state
                .shown_released
                .insert(appearance.value, (identity, removed));
        } else {
            release_appearance_holds(&mut staged.state, appearance.value, removed);
        }
        reap_retired_character_materials(&mut staged.state);
        release_unowned_internal_resources(&mut staged.state);
        staged.reconcile_resources = true;
        Ok(())
    }

    fn replace_primitive(
        &mut self,
        request: NativePrimitiveAppearanceReplaceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        self.destroy_appearance(request.appearance)?;
        self.create_primitive(request.replacement)
    }

    unsafe fn update_static_mesh_materials(
        &mut self,
        request: &NativeStaticMeshMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bindings = borrowed_slice(
            request.bindings,
            request.bindings_len,
            "static mesh material bindings",
        )?;
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        // A repeated slot takes its last binding.
        let mut by_slot = BTreeMap::new();
        for binding in bindings {
            let slot = u16::try_from(binding.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            by_slot.insert(slot, binding.material);
        }
        let mut material_overrides = Vec::with_capacity(by_slot.len());
        let mut material_handles = BTreeSet::new();
        for (slot, handle) in by_slot {
            let material = staged
                .state
                .materials
                .get(&handle.value)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_HANDLE",
                        "material handle is not live",
                    )
                })?;
            material_overrides.push(MeshMaterialSlot { slot, material });
            material_handles.insert(handle.value);
        }
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::StaticMesh {
                material_overrides: current,
                ..
            }) => {
                *current = material_overrides;
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_APPEARANCE",
                    "material bindings require a live static mesh appearance",
                ));
            }
        }
        staged
            .state
            .bind_appearance_materials(request.appearance.value, material_handles);
        if reap_retired_character_materials(&mut staged.state) {
            release_unowned_internal_resources(&mut staged.state);
            staged.reconcile_resources = true;
        }
        Ok(())
    }

    /// Replaces the per-slot factors of a static mesh appearance: base
    /// colour, texture tint and emission over each slot's material, so
    /// instances of one mesh tint apart with one material.
    unsafe fn update_static_mesh_material_factors(
        &mut self,
        request: &NativeStaticMeshMaterialFactorsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let factors = borrowed_slice(
            request.factors,
            request.factors_len,
            "static mesh material factors",
        )?;
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        let mut parameters = BTreeMap::new();
        let mut perceived = false;
        for factor in factors {
            let slot = u16::try_from(factor.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            let value =
                mesh_material_parameters(factor, "CSHARP_STATIC_MESH_FACTORS", &mut perceived)?;
            parameters.insert(slot, value);
        }
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::StaticMesh {
                material_parameters: current,
                ..
            }) => *current = parameters,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_APPEARANCE",
                    "material factors require a live static mesh appearance",
                ))
            }
        }
        if perceived {
            self.request_warnings
                .warn("CSHARP_STATIC_MESH_FACTORS", || {
                    MESH_FACTORS_PERCEIVED.to_owned()
                });
        }
        Ok(())
    }

    fn set_mesh_inspection(
        &mut self,
        request: &NativeAnimatedMeshInspectionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh { inspection, .. }) => {
                *inspection = render_model::AnimatedMeshInspection {
                    wireframe: request.wireframe,
                    matte: request.matte,
                    whole_voxel_normals: request.whole_voxel_normals,
                    bounds_request: request.bounds_request,
                };
                Ok(())
            }
            _ => Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATED_MESH_APPEARANCE",
                "inspection requires an animated mesh appearance",
            )),
        }
    }

    unsafe fn update_animated_mesh_materials(
        &mut self,
        request: &NativeAnimatedMeshMaterialUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let bindings = borrowed_slice(
            request.bindings,
            request.bindings_len,
            "animated mesh material bindings",
        )?;
        let staged = self.staged_mut()?;
        let (identity, embedded_slots) =
            animated_appearance_slots(staged, request.appearance, "material bindings")?;
        // The resource's default slot materials stand under the bindings; a
        // repeated slot takes its last binding.
        let mut by_slot: BTreeMap<u16, NativeMaterialHandle> = staged
            .state
            .animated_appearances
            .get(&request.appearance.value)
            .and_then(|resource| staged.state.animated_default_materials.get(resource))
            .into_iter()
            .flatten()
            .filter(|(_, handle)| staged.state.materials.contains_key(handle))
            .map(|&(slot, value)| (slot, NativeMaterialHandle { value }))
            .collect();
        for binding in bindings {
            let slot = u16::try_from(binding.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_SLOT",
                    "animated mesh material slot exceeded u16",
                )
            })?;
            if !embedded_slots.contains(&slot) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_SLOT",
                    "animated mesh material binding names an unbound embedded slot",
                ));
            }
            by_slot.insert(slot, binding.material);
        }
        let mut material_overrides = Vec::with_capacity(by_slot.len());
        let mut material_handles = BTreeSet::new();
        for (slot, handle) in by_slot {
            let material = staged
                .state
                .materials
                .get(&handle.value)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_HANDLE",
                        "material handle is not live",
                    )
                })?;
            material_overrides.push(MeshMaterialSlot { slot, material });
            material_handles.insert(handle.value);
        }
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh {
                material_overrides: current,
                ..
            }) => {
                *current = material_overrides;
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "material bindings require a live animated mesh appearance",
                ));
            }
        }
        staged
            .state
            .bind_appearance_materials(request.appearance.value, material_handles);
        if reap_retired_character_materials(&mut staged.state) {
            release_unowned_internal_resources(&mut staged.state);
            staged.reconcile_resources = true;
        }
        Ok(())
    }

    /// Replaces the factor overrides of an animated appearance's embedded
    /// material slots.
    unsafe fn update_animated_mesh_material_factors(
        &mut self,
        request: &NativeAnimatedMeshMaterialFactorsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let factors = borrowed_slice(
            request.factors,
            request.factors_len,
            "animated mesh material factors",
        )?;
        let staged = self.staged_mut()?;
        let (identity, embedded_slots) =
            animated_appearance_slots(staged, request.appearance, "material factors")?;
        let mut parameters = BTreeMap::new();
        let mut perceived = false;
        for factor in factors {
            let slot = u16::try_from(factor.material_slot)
                .ok()
                .filter(|slot| embedded_slots.contains(slot))
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATED_MESH_SLOT",
                        "animated mesh material factors name an unbound embedded slot",
                    )
                })?;
            let value =
                mesh_material_parameters(factor, "CSHARP_ANIMATED_MESH_FACTORS", &mut perceived)?;
            parameters.insert(slot, value);
        }
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh {
                material_parameters: current,
                ..
            }) => *current = parameters,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "material factors require a live animated mesh appearance",
                ))
            }
        }
        if perceived {
            self.request_warnings
                .warn("CSHARP_ANIMATED_MESH_FACTORS", || {
                    MESH_FACTORS_PERCEIVED.to_owned()
                });
        }
        Ok(())
    }

    fn create_primitive(
        &mut self,
        request: NativePrimitiveAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let geometry = match request.geometry {
            NativePrimitiveGeometry::Cube => Geometry::Cube,
            NativePrimitiveGeometry::Sphere => Geometry::Sphere,
            NativePrimitiveGeometry::Quad => Geometry::Quad,
            NativePrimitiveGeometry::Point => Geometry::Point,
            NativePrimitiveGeometry::Group => Geometry::Group,
            NativePrimitiveGeometry::Line => Geometry::Line {
                a: [0.0, 0.0, 0.0],
                b: [0.0, 1.0, 0.0],
            },
        };
        let (color, perceived) = product_color(request.color, "CSHARP_PRIMITIVE_COLOR")?;
        let appearance = self.allocate_appearance(Appearance::Primitive {
            geometry,
            material: Material {
                color,
                wireframe: request.wireframe,
            },
        })?;
        self.warn_product_color("CSHARP_PRIMITIVE_COLOR", color, perceived);
        Ok(appearance)
    }

    fn create_mesh_appearance(
        &mut self,
        resource: NativeMeshResourceHandle,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let asset = self
            .staged_ref()?
            .state
            .generated_meshes
            .asset(resource.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_MESH_HANDLE", "mesh resource is not live")
            })?
            .to_owned();
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        let state = &mut *self.staged_mut()?.state;
        state
            .mesh_appearances
            .insert(appearance.value, resource.value);
        count_user(&mut state.mesh_resource_appearances, resource.value, true);
        Ok(appearance)
    }

    fn destroy_mesh_resource(
        &mut self,
        resource: NativeMeshResourceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        let Some(asset) = staged.state.generated_meshes.asset(resource.value) else {
            return Ok(());
        };
        let asset = asset.to_owned();
        // Its appearances draw nothing for the mesh from now on; nothing on
        // the services side resolves the resource through them again.
        if let Some(count) = staged.state.mesh_resource_appearances.get(&resource.value) {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_MESH_IN_USE",
                format!("mesh `{asset}` is released while {count} appearance(s) still show it"),
            );
        }
        staged
            .state
            .projector
            .resources_mut()
            .static_meshes
            .remove(&asset);
        staged.state.generated_meshes.remove(resource.value);
        // The release is published with the call's other resource changes.
        staged.reconcile_resources = true;
        Ok(())
    }

    unsafe fn create_static_mesh(
        &mut self,
        request: &NativeStaticMeshAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let resource = self.resource(request.resource.value)?.clone();
        if resource.kind() != CsharpRenderResourceKind::Mesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_RESOURCE",
                "static mesh appearance requires a mesh resource",
            ));
        }
        let native_groups = borrowed_slice(request.groups, request.groups_len, "mesh groups")?;
        let mut groups = Vec::with_capacity(native_groups.len());
        let mut slots = BTreeMap::new();
        for group in native_groups {
            let material_slot = u16::try_from(group.material_slot).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_SLOT",
                    "mesh material slot exceeded u16",
                )
            })?;
            groups.push(MeshGroupDescriptor {
                material_slot,
                start: group.start,
                count: group.count,
            });
            slots.insert(material_slot, ());
        }
        let (color, perceived) = product_color(request.color, "CSHARP_STATIC_MESH_COLOR")?;
        let handle = self.staged_mut()?.state.next_appearance;
        let mesh_id = format!("mesh/native-{handle}");
        let mut material_slots = Vec::with_capacity(slots.len());
        let mut materials = Vec::with_capacity(slots.len());
        for slot in slots.keys().copied() {
            let material = format!("material/native-{handle}-{slot}");
            material_slots.push(MeshMaterialSlot {
                slot,
                material: material.clone(),
            });
            materials.push(render_material(material, request.color));
        }
        let uvs = (request.uvs_byte_offset != 0).then_some(request.uvs_byte_offset);
        let colors = (request.colors_byte_offset != 0).then_some(request.colors_byte_offset);
        let mut attributes = vec![
            MeshAttribute {
                name: MeshAttributeName::Position,
                components: 3,
                kind: MeshAttributeKind::F32,
            },
            MeshAttribute {
                name: MeshAttributeName::Normal,
                components: 3,
                kind: MeshAttributeKind::F32,
            },
        ];
        if uvs.is_some() {
            attributes.push(MeshAttribute {
                name: MeshAttributeName::Uv,
                components: 2,
                kind: MeshAttributeKind::F32,
            });
        }
        if colors.is_some() {
            attributes.push(MeshAttribute {
                name: MeshAttributeName::Color,
                components: 4,
                kind: MeshAttributeKind::F32,
            });
        }
        let encoding = match request.encoding {
            1 => MeshResourceEncoding::PackedStreamsLeV1,
            2 => MeshResourceEncoding::PackedStreamsLeV2,
            3 => MeshResourceEncoding::PackedStreamsLeV3,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_STATIC_MESH_ENCODING",
                    "unknown packed mesh encoding",
                ));
            }
        };
        let byte_length = u32::try_from(resource.bytes().len()).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_SIZE",
                "mesh resource byte length exceeded u32",
            )
        })?;
        let asset = StaticMeshAsset {
            asset: mesh_id.clone(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: request.vertex_count,
                    index_count: request.index_count,
                    index_width: MeshIndexWidth::U32,
                    attributes,
                },
                groups,
                bounds: MeshBoundsDescriptor {
                    min: native_vec3_array(request.bounds_min),
                    max: native_vec3_array(request.bounds_max),
                },
                source: MeshPayloadSource::Resource {
                    resource: resource.resource().to_owned(),
                    identity: resource.identity().to_owned(),
                    byte_length,
                    encoding,
                    positions_byte_offset: request.positions_byte_offset,
                    normals_byte_offset: request.normals_byte_offset,
                    uvs_byte_offset: uvs,
                    colors_byte_offset: colors,
                    indices_byte_offset: request.indices_byte_offset,
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
            },
            material_slots: material_slots.clone(),
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        };
        // Admission: the projection retains catalog meshes as they are.
        asset.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_STATIC_MESH_LAYOUT", format!("{error:?}"))
        })?;
        // The validated descriptor keeps the index stream inside the bytes.
        if let Some(index) = crate::render_resources::resource_index_outside_vertices(
            resource.bytes(),
            request.indices_byte_offset as usize,
            &asset.payload.layout,
        ) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_STATIC_MESH_LAYOUT",
                format!(
                    "static mesh index {index} is outside its {} vertices",
                    request.vertex_count
                ),
            ));
        }
        {
            let resources = self.staged_mut()?.state.projector.resources_mut();
            resources.materials.extend(materials);
            resources.static_meshes.push(Arc::new(asset));
        }
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset: mesh_id,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        self.set_appearance_resources(appearance.value, [request.resource.value])?;
        self.warn_product_color("CSHARP_STATIC_MESH_COLOR", color, perceived);
        Ok(appearance)
    }

    fn create_static_mesh_from_content(
        &mut self,
        request: &NativeStaticMeshContentAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        // SAFETY: the borrowed path is copied before the direct callback returns.
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "static mesh content path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_static_mesh(content, request.color, false)
    }

    /// This call's deferred textures and meshes form its preparation batch.
    pub(crate) fn join_preparation_batch(&mut self) -> Result<(), CsharpEngineServicesError> {
        self.staged_mut()?.join_preparation_batch();
        Ok(())
    }

    /// The latest preparation batch, the current call's included.
    pub(crate) fn preparation_batch(&self) -> u64 {
        self.staged
            .as_ref()
            .map_or(&self.state, |call| &call.state)
            .preparation_batch
    }

    /// How far the renderer's deferred preparation is; `None` without a
    /// renderer.
    pub(crate) fn ingest_renderer_preparation(
        &mut self,
        preparation: Option<crate::RendererPreparation>,
    ) {
        // A batch once drawn stays drawn: a renderer rebuilt from the
        // committed world prepares its deferred resources again without
        // reopening finished batches.
        let completed = self
            .renderer_preparation
            .map_or(0, |previous| previous.completed_batch);
        self.renderer_preparation = preparation.map(|preparation| crate::RendererPreparation {
            completed_batch: preparation.completed_batch.max(completed),
            ..preparation
        });
    }

    fn resource_preparation(&self) -> csharp_engine_abi::NativeResourcePreparationReadout {
        let last_batch = self.preparation_batch();
        // A batch with a partition still being cut is not done, renderer or not.
        let (oldest_cut, cuts) = self.partitions_cutting();
        // Nor one with a character body building, or not yet drawable.
        let (oldest_body, bodies, failed_bodies) = self.character_bodies_preparing();
        let cut = oldest_cut
            .into_iter()
            .chain(oldest_body)
            .min()
            .map_or(last_batch, |batch| batch - 1);
        let cuts = cuts + bodies;
        let failed_cuts = self.failed_partition_cuts + failed_bodies;
        match self.renderer_preparation {
            Some(renderer) => csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: renderer.completed_batch.min(last_batch).min(cut),
                last_batch,
                pending_resources: renderer.pending + cuts,
                failed_resources: renderer.failed + failed_cuts,
            },
            // Nothing prepares or draws the textures and meshes, so they
            // wait for nothing.
            None => csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: cut.min(last_batch),
                last_batch,
                pending_resources: cuts,
                failed_resources: failed_cuts,
            },
        }
    }

    fn admit_static_mesh(
        &mut self,
        content: crate::content::RetainedContent,
        color: NativeColor,
        deferred: bool,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let (payload, source_material_slots, resource) = self.imports.static_mesh(content)?;
        // Admission, before anything is retained: the product's colour. The
        // payload is the packed resource's, read when the content was
        // imported; a group whose slot names no material draws with the lit
        // fallback.
        let (shown, perceived) = product_color(color, "CSHARP_STATIC_MESH_COLOR")?;
        let handle = self.staged_mut()?.state.next_appearance;
        let mesh_id = format!("mesh/native-{handle}");
        let mut material_slots = Vec::with_capacity(source_material_slots.len());
        let mut materials = Vec::with_capacity(source_material_slots.len());
        for source_slot in source_material_slots {
            let material = format!("material/native-{handle}-{}", source_slot.slot);
            material_slots.push(MeshMaterialSlot {
                slot: source_slot.slot,
                material: material.clone(),
            });
            materials.push(render_material(material, color));
        }
        let asset = StaticMeshAsset {
            asset: mesh_id.clone(),
            payload,
            material_slots,
            collision: MeshCollisionPolicy::VisualOnly,
            deferred,
        };
        if deferred {
            self.join_preparation_batch()?;
        }
        let staged = self.staged_mut()?;
        // A deferred mesh is published when this call ends, with its batch,
        // whether or not an object shows it yet.
        staged.reconcile_resources |= deferred;
        let resource = staged.state.render_resources.stage(resource)?;
        let resources = staged.state.projector.resources_mut();
        resources.materials.extend(materials);
        resources.static_meshes.push(Arc::new(asset));
        let appearance = self.allocate_appearance(Appearance::StaticMesh {
            asset: mesh_id,
            material_overrides: Vec::new(),
            material_parameters: Default::default(),
            deformed: None,
        })?;
        self.set_appearance_resources(appearance.value, [resource])?;
        self.warn_product_color("CSHARP_STATIC_MESH_COLOR", shown, perceived);
        Ok(appearance)
    }

    unsafe fn create_sprite_atlas(
        &mut self,
        request: &NativeSpriteAtlasCreateRequest,
    ) -> Result<NativeSpriteAtlasHandle, CsharpEngineServicesError> {
        let frames = borrowed_slice(request.frames, request.frames_len, "sprite atlas frames")?;
        if frames.is_empty() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_ATLAS_FRAMES",
                "sprite atlas must contain at least one frame",
            ));
        }
        let resource = self.resource(request.texture.value)?.clone();
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_ATLAS_RESOURCE",
                "sprite atlas requires a texture resource",
            ));
        }
        let handle = self.staged_mut()?.state.next_sprite_atlas;
        let texture_asset = format!("texture/atlas-{handle}");
        let asset = format!("sprite/atlas-{handle}");
        let texture = sprite_texture_descriptor(&resource, texture_asset.clone())?;
        let atlas = SpriteAtlasDescriptor {
            id: asset.clone(),
            texture: texture_asset.clone(),
            frames: frames
                .iter()
                .map(|frame| SpriteFrameRect {
                    frame: frame.frame_id,
                    uv_min: native_vec2(frame.uv_min),
                    uv_max: native_vec2(frame.uv_max),
                    size: frame.has_size.then(|| native_vec2(frame.size)),
                })
                .collect(),
        };
        let perceived = atlas.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_FRAME", format!("{error:?}"))
        })?;
        let copied_frames = atlas
            .frames
            .iter()
            .cloned()
            .map(|frame| (frame.frame, frame))
            .collect();
        let staged = self.staged_mut()?;
        staged.state.next_sprite_atlas = handle + 1;
        staged
            .state
            .projector
            .resources_mut()
            .textures
            .push(texture);
        staged
            .state
            .projector
            .resources_mut()
            .sprite_atlases
            .push(atlas);
        staged.state.sprite_atlases.insert(
            handle,
            RuntimeSpriteAtlas {
                asset,
                texture_asset,
                frames: copied_frames,
            },
        );
        staged
            .state
            .sprite_atlas_appearances
            .insert(handle, BTreeSet::new());
        staged.state.set_held(
            Holder::SpriteAtlas,
            handle,
            BTreeSet::from([request.texture.value]),
        );
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_SPRITE_ATLAS_FRAME", || atlas_perceived(perceived));
        }
        Ok(NativeSpriteAtlasHandle { value: handle })
    }

    fn destroy_sprite_atlas(
        &mut self,
        atlas: NativeSpriteAtlasHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let staged = self.staged_mut()?;
        let entry = staged
            .state
            .sprite_atlases
            .get(&atlas.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        // Its sprites draw a white quad; their frame, read and playback
        // calls refuse with `CSHARP_SPRITE_ATLAS_HANDLE`, as atlas handles
        // are never reused.
        let count = |users: Option<&BTreeSet<u64>>| users.map_or(0, BTreeSet::len);
        let appearances = count(staged.state.sprite_atlas_appearances.get(&atlas.value));
        let playbacks = count(staged.state.sprite_playbacks_by_atlas.get(&atlas.value));
        if appearances + playbacks > 0 {
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                if appearances > 0 {
                    "CSHARP_SPRITE_ATLAS_IN_USE"
                } else {
                    "CSHARP_SPRITE_PLAYBACK_ATLAS_IN_USE"
                },
                format!(
                    "sprite atlas `{}` is released while {appearances} appearance(s) and \
                     {playbacks} sprite playback(s) still use it",
                    entry.asset
                ),
            );
        }
        staged.state.sprite_atlases.remove(&atlas.value);
        staged.state.release_held(Holder::SpriteAtlas, atlas.value);
        staged.state.sprite_atlas_appearances.remove(&atlas.value);
        staged.state.sprite_playbacks_by_atlas.remove(&atlas.value);
        let resources = staged.state.projector.resources_mut();
        resources.sprite_atlases.remove(&entry.asset);
        resources.textures.remove(&entry.texture_asset);
        staged.reconcile_resources = true;
        Ok(())
    }

    fn sprite_atlas(
        &self,
        atlas: NativeSpriteAtlasHandle,
    ) -> Result<&RuntimeSpriteAtlas, CsharpEngineServicesError> {
        let state = self
            .staged
            .as_ref()
            .map(|call| &call.state)
            .unwrap_or(&self.state);
        state.sprite_atlases.get(&atlas.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_HANDLE", "sprite atlas is not live")
        })
    }

    fn sprite_material_descriptor(
        &self,
        value: NativeSpriteMaterialDescriptor,
    ) -> Result<SpriteMaterialDescriptor, CsharpEngineServicesError> {
        let resolve_texture = |handle: NativeRenderResourceReference,
                               label: &str|
         -> Result<Option<String>, CsharpEngineServicesError> {
            if handle.value == 0 {
                return Ok(None);
            }
            let resource = self.resource(handle.value)?;
            if resource.kind() != CsharpRenderResourceKind::Texture {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_MATERIAL_TEXTURE",
                    format!("sprite {label} texture must be an admitted texture resource"),
                ));
            }
            Ok(Some(resource.asset_identity().to_owned()))
        };
        let descriptor = SpriteMaterialDescriptor {
            lighting: match value.lighting {
                NativeSpriteLightingMode::Unlit => SpriteLightingMode::Unlit,
                NativeSpriteLightingMode::AuthoredNormal => SpriteLightingMode::AuthoredNormal,
                NativeSpriteLightingMode::AuthoredDepth => SpriteLightingMode::AuthoredDepth,
                NativeSpriteLightingMode::DerivedGradient => SpriteLightingMode::DerivedGradient,
                NativeSpriteLightingMode::Synthetic => SpriteLightingMode::Synthetic,
            },
            normal_texture: resolve_texture(value.normal_texture, "normal")?,
            depth_texture: resolve_texture(value.depth_texture, "depth")?,
            normal_strength: value.normal_strength,
            normal_bias: value.normal_bias,
            alpha: match value.alpha_mode {
                NativeSpriteAlphaMode::Opaque => SpriteAlphaMode::Opaque,
                NativeSpriteAlphaMode::Mask => SpriteAlphaMode::Mask {
                    cutoff: value.alpha_cutoff,
                },
                NativeSpriteAlphaMode::Blend => SpriteAlphaMode::Blend,
            },
            shadow: match value.shadow {
                NativeSpriteShadowPolicy::None => SpriteShadowPolicy::None,
                NativeSpriteShadowPolicy::Cast => SpriteShadowPolicy::Cast,
                NativeSpriteShadowPolicy::Receive => SpriteShadowPolicy::Receive,
                NativeSpriteShadowPolicy::CastAndReceive => SpriteShadowPolicy::CastAndReceive,
            },
            blend: match value.blend {
                NativeSpriteBlendMode::Alpha => SpriteBlendMode::Alpha,
                NativeSpriteBlendMode::Additive => SpriteBlendMode::Additive,
            },
            softness_metres: value.softness_metres,
            tint_mask: resolve_texture(value.tint_mask, "tint mask")?,
            emission_color: native_vec3_array(value.emission_color),
            emission_intensity: value.emission_intensity,
            emission_map: resolve_texture(value.emission_map, "emission map")?,
            wind_bend: value.wind_bend,
            wind_whole_texels: value.wind_whole_texels,
            authored_facing: value.authored_facing,
        };
        // What else it perceives, the sprite's own check returns.
        descriptor.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_MATERIAL",
                format!("sprite material is invalid: {error:?}"),
            )
        })?;
        Ok(descriptor)
    }

    /// The texture definitions a sprite material draws. Resource admission
    /// alone does not publish a texture definition.
    fn sprite_material_textures(
        &self,
        material: NativeSpriteMaterialDescriptor,
    ) -> Result<Vec<TextureDescriptor>, CsharpEngineServicesError> {
        [
            material.normal_texture,
            material.depth_texture,
            material.tint_mask,
            material.emission_map,
        ]
        .into_iter()
        .filter(|handle| handle.value != 0)
        .map(|handle| {
            // Descriptor validation has already established the resource kind.
            self.resource(handle.value)?
                .texture()
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_SPRITE_MATERIAL_TEXTURE",
                        "sprite material texture is unavailable",
                    )
                })
        })
        .collect()
    }

    /// Warns of what a request's checks perceived, once it is applied: a
    /// refused request warns of nothing.
    fn warn_perceived(&mut self, perceived: Perceived) {
        for (code, message) in perceived {
            self.request_warnings.warn(code, || message);
        }
    }

    /// Installs a built sprite under the next appearance handle, then warns
    /// of what its request perceived.
    fn install_sprite(&mut self, built: BuiltSprite) -> NativeAppearanceHandle {
        let BuiltSprite {
            appearance,
            textures,
            own_atlas,
            retained_atlas,
            held,
            perceived,
        } = built;
        let staged = self
            .staged
            .as_mut()
            .expect("a built sprite installs in its call");
        let state = &mut *staged.state;
        let resources = state.projector.resources_mut();
        for texture in textures {
            retain_texture_descriptor(&mut resources.textures, texture);
        }
        if let Some(atlas) = own_atlas {
            resources.sprite_atlases.push(atlas);
        }
        let handle = state.next_appearance;
        state.next_appearance = handle + 1;
        let identity = appearance_identity(handle);
        state
            .projector
            .insert_appearance(identity.clone(), appearance);
        state.appearances.insert(handle, identity);
        state.set_held(Holder::Appearance, handle, held);
        if let Some(atlas) = retained_atlas {
            state
                .sprite_atlas_appearances
                .entry(atlas)
                .or_default()
                .insert(handle);
            state.sprite_appearance_atlases.insert(handle, atlas);
        }
        self.warn_perceived(perceived);
        NativeAppearanceHandle { value: handle }
    }

    /// An appearance drawing from a retained atlas, which it holds with its
    /// material's textures.
    fn build_atlas_appearance(
        &self,
        atlas: NativeSpriteAtlasHandle,
        material: NativeSpriteMaterialDescriptor,
        appearance: Appearance,
        perceived: Perceived,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        // Installing needs the call.
        self.staged_ref()?;
        Ok(BuiltSprite {
            appearance,
            textures: self.sprite_material_textures(material)?,
            own_atlas: None,
            retained_atlas: Some(atlas.value),
            held: resource_set([
                material.normal_texture.value,
                material.depth_texture.value,
                material.tint_mask.value,
                material.emission_map.value,
            ]),
            perceived,
        })
    }

    /// A sprite drawing `request`'s atlas frame, with what its checks
    /// perceived: a frame the atlas lacks draws the whole texture.
    fn sprite_from_atlas(
        &self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<(SpriteInstanceDescriptor, Perceived), CsharpEngineServicesError> {
        let atlas = self.sprite_atlas(request.atlas)?;
        let mut perceived = Perceived::new();
        if !atlas.frames.contains_key(&request.frame_id) {
            perceived.push(missing_atlas_frame(request.frame_id));
        }
        let sprite = sprite_instance_descriptor(
            atlas.asset.clone(),
            request.frame_id,
            request.pivot,
            request.size,
            request.billboard,
            request.size_mode,
            request.render_order,
            request.depth,
            request.tint,
            self.sprite_material_descriptor(request.material)?,
        );
        let checked = sprite.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_FRAME", format!("{error:?}"))
        })?;
        perceived.extend(checked.map(|error| sprite_perceived("CSHARP_SPRITE_ATLAS_FRAME", error)));
        Ok((sprite, perceived))
    }

    fn build_sprite_from_atlas(
        &self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        let (sprite, perceived) = self.sprite_from_atlas(request)?;
        self.build_atlas_appearance(
            request.atlas,
            request.material,
            Appearance::Sprite { sprite },
            perceived,
        )
    }

    fn create_sprite_from_atlas(
        &mut self,
        request: NativeSpriteFromAtlasRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let built = self.build_sprite_from_atlas(request)?;
        Ok(self.install_sprite(built))
    }

    unsafe fn create_sprite_batch(
        &mut self,
        request: &NativeSpriteBatchRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let instances = unsafe {
            borrowed_slice(
                request.instances,
                request.instances_len,
                "sprite batch instances",
            )
        }?;
        let atlas = self.sprite_atlas(request.atlas)?;
        // An instance naming a frame the atlas lacks draws the whole texture.
        let missing = instances
            .iter()
            .find(|instance| !atlas.frames.contains_key(&instance.frame_id))
            .map(|instance| missing_atlas_frame(instance.frame_id));
        let instances = instances
            .iter()
            .map(|instance| SpriteBatchInstance {
                position: native_vec3_array(instance.position),
                scale: instance.scale,
                frame: instance.frame_id,
            })
            .collect();
        // The shared descriptor names a frame the atlas has; instances keep
        // their own.
        let shared_frame = *atlas
            .frames
            .keys()
            .next()
            .expect("an atlas has at least one frame");
        let (sprite, mut perceived) = self.sprite_from_atlas(NativeSpriteFromAtlasRequest {
            atlas: request.atlas,
            frame_id: shared_frame,
            pivot: request.pivot,
            size: request.size,
            billboard: request.billboard,
            size_mode: NativeSpriteSizeMode::World,
            render_order: request.render_order,
            depth: request.depth,
            tint: request.tint,
            material: request.material,
        })?;
        let batch = SpriteBatchDescriptor { sprite, instances };
        let checked = batch.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_BATCH", format!("{error:?}"))
        })?;
        perceived.extend(missing);
        perceived.extend(checked.map(|error| {
            (
                "CSHARP_SPRITE_BATCH",
                format!("sprite batch is drawn as given: {error:?}"),
            )
        }));
        let built = self.build_atlas_appearance(
            request.atlas,
            request.material,
            Appearance::SpriteBatch { batch },
            perceived,
        )?;
        Ok(self.install_sprite(built))
    }

    fn replace_sprite_from_atlas(
        &mut self,
        request: NativeSpriteFromAtlasReplaceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        // A call keeps what it did, so the replacement is refused before the
        // prior appearance is released.
        let built = self.build_sprite_from_atlas(request.replacement)?;
        self.ensure_live_appearance(request.appearance)?;
        self.destroy_appearance(request.appearance)?;
        Ok(self.install_sprite(built))
    }

    fn set_sprite_frame(
        &mut self,
        request: NativeSpriteFrameUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let atlas_handle = *staged
            .state
            .sprite_appearance_atlases
            .get(&request.appearance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        let atlas = staged
            .state
            .sprite_atlases
            .get(&atlas_handle)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        let missing = (!atlas.frames.contains_key(&request.frame_id))
            .then(|| missing_atlas_frame(request.frame_id));
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite.frame = request.frame_id,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        }
        self.warn_perceived(missing.into_iter().collect());
        Ok(())
    }

    fn set_sprite_viewport(
        &mut self,
        request: NativeSpriteViewportUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let placement = if request.enabled {
            Some(render_model::SpriteViewportPlacement {
                minimum: native_vec2(request.minimum),
                size: native_vec2(request.size),
                alignment: native_vec2(request.alignment),
                fit: match request.fit {
                    NativeSpriteViewportFit::Stretch => render_model::SpriteViewportFit::Stretch,
                    NativeSpriteViewportFit::Contain => render_model::SpriteViewportFit::Contain,
                },
            })
        } else {
            None
        };
        let perceived = placement
            .map(|placement| placement.validate())
            .transpose()
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_SPRITE_VIEWPORT", format!("{error:?}"))
            })?
            .flatten();
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite.viewport_placement = placement,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_VIEWPORT_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        }
        if let Some(error) = perceived {
            self.request_warnings.warn("CSHARP_SPRITE_VIEWPORT", || {
                format!("sprite viewport placement is drawn as given: {error:?}")
            });
        }
        Ok(())
    }

    fn set_sprite_emission(
        &mut self,
        request: NativeSpriteEmissionUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // A non-finite intensity reaches the shaded colour.
        if !request.intensity.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_EMISSION",
                "sprite emission intensity must be finite",
            ));
        }
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
            })?;
        let sprite = match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::Sprite { sprite }) => sprite,
            Some(Appearance::SpriteBatch { batch }) => &mut batch.sprite,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_EMISSION_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        };
        sprite.material.emission_intensity = request.intensity;
        if request.intensity < 0.0 {
            self.request_warnings.warn("CSHARP_SPRITE_EMISSION", || {
                format!(
                    "sprite emission intensity {} is drawn as given: it is not negative",
                    request.intensity
                )
            });
        }
        Ok(())
    }

    fn read_sprite(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<NativeSpriteReadout, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state = &*staged.state;
        let atlas_handle = *state
            .sprite_appearance_atlases
            .get(&appearance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        let atlas = state.sprite_atlases.get(&atlas_handle).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_ATLAS_HANDLE", "sprite atlas is not live")
        })?;
        let identity = state.appearances.get(&appearance.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_APPEARANCE_HANDLE", "appearance is not live")
        })?;
        let frame_id = match state.projector.appearance(identity) {
            Some(Appearance::Sprite { sprite }) => sprite.frame,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not a sprite",
                ));
            }
        };
        // A frame the atlas lacks draws the whole texture.
        let whole = SpriteFrameRect {
            frame: frame_id,
            uv_min: [0.0; 2],
            uv_max: [1.0; 2],
            size: None,
        };
        let frame = atlas.frames.get(&frame_id).unwrap_or(&whole);
        Ok(NativeSpriteReadout {
            atlas: NativeSpriteAtlasReference {
                value: atlas_handle,
            },
            frame_id,
            uv_min: NativeVec2 {
                x: frame.uv_min[0],
                y: frame.uv_min[1],
            },
            uv_max: NativeVec2 {
                x: frame.uv_max[0],
                y: frame.uv_max[1],
            },
            has_size: frame.size.is_some(),
            size: frame
                .size
                .map(|size| NativeVec2 {
                    x: size[0],
                    y: size[1],
                })
                .unwrap_or_default(),
        })
    }

    unsafe fn create_sprite_playback(
        &mut self,
        request: &NativeSpritePlaybackCreateRequest,
    ) -> Result<NativeSpritePlaybackHandle, CsharpEngineServicesError> {
        let frames = borrowed_slice(request.frames, request.frames_len, "sprite playback frames")?;
        let markers = borrowed_slice(
            request.markers,
            request.markers_len,
            "sprite playback markers",
        )?;
        // The sequence's first entry is shown and indexed from.
        if frames.is_empty() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_FRAMES",
                "sprite playback must contain at least one sequence entry",
            ));
        }
        // A rate or duration that is not finite is refused: an infinite
        // rate would cross frames without end. A rate of 0 or less holds the
        // frame.
        if !request.playback_rate.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_RATE",
                "sprite playback rate must be finite",
            ));
        }
        if !frames
            .iter()
            .all(|frame| frame.duration_seconds.is_finite())
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_DURATION",
                "sprite playback frame duration must be finite",
            ));
        }
        let playback_rate = request.playback_rate;
        let mut perceived = Perceived::new();
        if playback_rate <= 0.0 {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_RATE",
                format!("sprite playback rate {playback_rate} is not positive: it holds its frame"),
            ));
        }
        let state = &self.staged_ref()?.state;
        let atlas = state
            .sprite_atlases
            .get(&request.atlas.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_HANDLE",
                    "sprite atlas is not live",
                )
            })?;
        let appearance_atlas = state
            .sprite_appearance_atlases
            .get(&request.appearance.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_ATLAS_APPEARANCE",
                    "appearance is not an atlas-backed sprite",
                )
            })?;
        if appearance_atlas != request.atlas.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_ATLAS",
                "sprite playback atlas does not own the supplied appearance",
            ));
        }
        if let Some(frame) = frames.iter().find(|frame| frame.duration_seconds <= 0.0) {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_DURATION",
                format!(
                    "sprite playback frame duration {} is not positive: it is shown for {MIN_SPRITE_PLAYBACK_FRAME_SECONDS} s",
                    frame.duration_seconds
                ),
            ));
        }
        // A frame shown for no time or less is shown for the shortest, so an
        // advance makes progress.
        let frames: Vec<NativeSpritePlaybackFrame> = frames
            .iter()
            .map(|frame| NativeSpritePlaybackFrame {
                duration_seconds: if frame.duration_seconds > 0.0 {
                    frame.duration_seconds
                } else {
                    MIN_SPRITE_PLAYBACK_FRAME_SECONDS
                },
                ..*frame
            })
            .collect();
        if let Some(frame) = frames
            .iter()
            .find(|frame| !atlas.frames.contains_key(&frame.frame_id))
        {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_FRAME",
                format!(
                    "sprite playback frame {} is absent from the atlas: the whole texture is drawn",
                    frame.frame_id
                ),
            ));
        }
        // A marker past the sequence never fires.
        if let Some(marker) = markers
            .iter()
            .find(|marker| marker.frame_index as usize >= frames.len())
        {
            perceived.push((
                "CSHARP_SPRITE_PLAYBACK_MARKER",
                format!(
                    "sprite playback marker {} names frame index {}, outside the sequence: it never fires",
                    marker.marker_id, marker.frame_index
                ),
            ));
        }
        let handle = state.next_sprite_playback;
        let first_frame = frames[0].frame_id;
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: request.appearance,
            frame_id: first_frame,
        })?;
        let staged = self.staged_mut()?;
        let state = &mut *staged.state;
        state.next_sprite_playback = handle + 1;
        state.sprite_playbacks.insert(
            handle,
            RuntimeSpritePlayback {
                appearance: request.appearance.value,
                atlas: request.atlas.value,
                frames,
                markers: markers.to_vec(),
                loop_mode: request.loop_mode,
                playback_rate,
                state: NativeSpritePlaybackState::Stopped,
                frame_index: 0,
                elapsed_in_frame_seconds: 0.0,
                cycle: 0,
                revision: 0,
                next_crossing_sequence: 1,
                last_update: None,
            },
        );
        state
            .sprite_playbacks_by_atlas
            .entry(request.atlas.value)
            .or_default()
            .insert(handle);
        state
            .sprite_playbacks_by_appearance
            .entry(request.appearance.value)
            .or_default()
            .insert(handle);
        self.warn_perceived(perceived);
        Ok(NativeSpritePlaybackHandle { value: handle })
    }

    fn destroy_sprite_playback(
        &mut self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let Some(value) = staged.state.sprite_playbacks.remove(&playback.value) else {
            return Ok(());
        };
        if let Some(values) = staged.state.sprite_playbacks_by_atlas.get_mut(&value.atlas) {
            values.remove(&playback.value);
        }
        if let Some(values) = staged
            .state
            .sprite_playbacks_by_appearance
            .get_mut(&value.appearance)
        {
            values.remove(&playback.value);
        }
        Ok(())
    }

    fn control_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackControlRequest,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        let mut playback = self.sprite_playback(request.playback)?;
        match request.control {
            NativeSpritePlaybackControl::Start
                if playback.state == NativeSpritePlaybackState::Stopped =>
            {
                playback.state = NativeSpritePlaybackState::Playing;
            }
            NativeSpritePlaybackControl::Pause
                if playback.state == NativeSpritePlaybackState::Playing =>
            {
                playback.state = NativeSpritePlaybackState::Paused;
            }
            NativeSpritePlaybackControl::Resume
                if playback.state == NativeSpritePlaybackState::Paused =>
            {
                playback.state = NativeSpritePlaybackState::Playing;
            }
            NativeSpritePlaybackControl::Stop
                if matches!(
                    playback.state,
                    NativeSpritePlaybackState::Playing
                        | NativeSpritePlaybackState::Paused
                        | NativeSpritePlaybackState::Completed
                ) =>
            {
                reset_sprite_playback(&mut playback, NativeSpritePlaybackState::Stopped);
            }
            NativeSpritePlaybackControl::Restart => {
                reset_sprite_playback(&mut playback, NativeSpritePlaybackState::Playing);
            }
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_TRANSITION",
                    "sprite playback control is invalid for the current state",
                ));
            }
        }
        playback.revision += 1;
        let frame_id = playback.frames[playback.frame_index].frame_id;
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: NativeAppearanceHandle {
                value: playback.appearance,
            },
            frame_id,
        })?;
        let readout = sprite_playback_readout(&playback);
        self.staged_mut()?
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        Ok(readout)
    }

    fn select_sprite_playback_frame(
        &mut self,
        request: NativeSpritePlaybackFrameSelectionRequest,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        let mut playback = self.sprite_playback(request.playback)?;
        let frame_index = usize::try_from(request.frame_index).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX",
                "sprite playback frame index is outside the admitted sequence",
            )
        })?;
        let frame_id = playback
            .frames
            .get(frame_index)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_FRAME_INDEX",
                    "sprite playback frame index is outside the admitted sequence",
                )
            })?
            .frame_id;
        let revision = playback.revision + 1;

        // Validate and update the renderer-owned sprite before committing the
        // copied playback cursor. Because both mutations live in the staged
        // appearance call, callback failure still rolls the pair back.
        self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
            appearance: NativeAppearanceHandle {
                value: playback.appearance,
            },
            frame_id,
        })?;
        playback.frame_index = frame_index;
        playback.elapsed_in_frame_seconds = 0.0;
        playback.revision = revision;
        playback.state = sprite_playback_state_after_selection(playback.state);
        let readout = sprite_playback_readout(&playback);
        self.staged_mut()?
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        Ok(readout)
    }

    fn advance_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackAdvanceRequest,
    ) -> Result<NativeSpritePlaybackAdvanceResult, CsharpEngineServicesError> {
        let facts = self.staged_ref()?.admitted_update.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_UPDATE",
                "sprite playback can advance only during the active Product.Update callback",
            )
        })?;
        let mut playback = self.sprite_playback(request.playback)?;
        // Its appearance or atlas released, a playback stops advancing,
        // quietly: the release warned.
        let state = &self.staged_ref()?.state;
        let drawn = state.appearances.contains_key(&playback.appearance)
            && state
                .sprite_appearance_atlases
                .get(&playback.appearance)
                .is_some_and(|atlas| state.sprite_atlases.contains_key(atlas));
        if !drawn {
            return Ok(NativeSpritePlaybackAdvanceResult {
                crossings: std::ptr::null(),
                crossings_len: 0,
                readout: sprite_playback_readout(&playback),
                advanced: false,
            });
        }
        // The facts are the Engine's own: their identity only grows, and
        // their realtime step is positive.
        let identity = SpritePlaybackUpdateIdentity {
            generation: facts.generation,
            control_revision: facts.control_revision,
            simulation_step: facts.simulation_step,
            admitted_step_count: facts.admitted_step_count,
        };
        let duplicate = playback.last_update == Some(identity);
        let mut crossings = Vec::new();
        let mut advanced = false;
        if !duplicate {
            playback.last_update = Some(identity);
            if playback.state == NativeSpritePlaybackState::Playing && facts.admitted_step_count > 0
            {
                let mut remaining = facts.fixed_delta_seconds
                    * f64::from(facts.admitted_step_count)
                    * playback.playback_rate;
                advanced = remaining > 0.0;
                let mut transitions = 0usize;
                while remaining > 0.0 && playback.state == NativeSpritePlaybackState::Playing {
                    let duration = playback.frames[playback.frame_index].duration_seconds;
                    let until_boundary = duration - playback.elapsed_in_frame_seconds;
                    if remaining < until_boundary {
                        playback.elapsed_in_frame_seconds += remaining;
                        remaining = 0.0;
                        continue;
                    }
                    remaining -= until_boundary;
                    transitions += 1;
                    if transitions > MAX_SPRITE_PLAYBACK_TRANSITIONS_PER_ADVANCE {
                        return Err(CsharpEngineServicesError::new(
                            "CSHARP_SPRITE_PLAYBACK_ADVANCE",
                            "one admitted update crossed too many sprite playback frames",
                        ));
                    }
                    if playback.frame_index + 1 == playback.frames.len() {
                        match playback.loop_mode {
                            NativeSpritePlaybackLoopMode::OneShot => {
                                playback.elapsed_in_frame_seconds = duration;
                                playback.state = NativeSpritePlaybackState::Completed;
                                remaining = 0.0;
                                continue;
                            }
                            NativeSpritePlaybackLoopMode::Loop => {
                                playback.frame_index = 0;
                                playback.cycle += 1;
                            }
                        }
                    } else {
                        playback.frame_index += 1;
                    }
                    playback.elapsed_in_frame_seconds = 0.0;
                    append_sprite_playback_markers(&mut playback, &mut crossings)?;
                }
                if advanced {
                    playback.revision += 1;
                }
            }
        }
        let frame_id = playback.frames[playback.frame_index].frame_id;
        if advanced {
            self.set_sprite_frame(NativeSpriteFrameUpdateRequest {
                appearance: NativeAppearanceHandle {
                    value: playback.appearance,
                },
                frame_id,
            })?;
        }
        let readout = sprite_playback_readout(&playback);
        let boxed = crossings.into_boxed_slice();
        let crossings_pointer = if boxed.is_empty() {
            std::ptr::null()
        } else {
            boxed.as_ptr()
        };
        let result = NativeSpritePlaybackAdvanceResult {
            crossings: crossings_pointer,
            crossings_len: boxed.len(),
            readout,
            advanced,
        };
        self.staged_mut()?
            .state
            .sprite_playbacks
            .insert(request.playback.value, playback);
        self.borrowed.hold(boxed);
        Ok(result)
    }

    /// The frame a playback shows `elapsed_seconds` after it starts. A time
    /// that is not finite is refused; a negative one samples the start.
    fn sample_sprite_playback(
        &mut self,
        request: NativeSpritePlaybackSampleRequest,
    ) -> Result<NativeSpritePlaybackSample, CsharpEngineServicesError> {
        let elapsed = request.elapsed_seconds;
        if !elapsed.is_finite() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_PLAYBACK_SAMPLE",
                "sprite playback sample time must be finite",
            ));
        }
        let playback = self.sprite_playback(request.playback)?;
        // A held or reversed rate samples the start.
        let sample = sample_sprite_playback_at(
            &playback,
            (elapsed.max(0.0) * playback.playback_rate).max(0.0),
        );
        if elapsed < 0.0 {
            self.request_warnings
                .warn("CSHARP_SPRITE_PLAYBACK_SAMPLE", || {
                    format!(
                        "sprite playback sample time {elapsed} is negative: it samples the start"
                    )
                });
        }
        Ok(sample)
    }

    fn read_sprite_playback(
        &self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<NativeSpritePlaybackReadout, CsharpEngineServicesError> {
        Ok(sprite_playback_readout(&self.sprite_playback(playback)?))
    }

    fn sprite_playback(
        &self,
        playback: NativeSpritePlaybackHandle,
    ) -> Result<RuntimeSpritePlayback, CsharpEngineServicesError> {
        self.staged_ref()?
            .state
            .sprite_playbacks
            .get(&playback.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_SPRITE_PLAYBACK_HANDLE",
                    "sprite playback is not live",
                )
            })
    }

    fn ensure_live_appearance(
        &mut self,
        appearance: NativeAppearanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if self
            .staged_mut()?
            .state
            .appearances
            .contains_key(&appearance.value)
        {
            Ok(())
        } else {
            Err(CsharpEngineServicesError::new(
                "CSHARP_APPEARANCE_HANDLE",
                "appearance is not live",
            ))
        }
    }

    fn create_sprite(
        &mut self,
        request: NativeSpriteAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let built = self.build_sprite(request)?;
        Ok(self.install_sprite(built))
    }

    /// A legacy sprite: its texture as a one-frame atlas of its own, named
    /// after the appearance handle it will be installed under.
    fn build_sprite(
        &self,
        request: NativeSpriteAppearanceRequest,
    ) -> Result<BuiltSprite, CsharpEngineServicesError> {
        let resource = self.resource(request.texture.value)?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_SPRITE_RESOURCE",
                "sprite appearance requires a texture resource",
            ));
        }
        let handle = self.staged_ref()?.state.next_appearance;
        let texture_id = format!("texture/native-{handle}");
        let atlas_id = format!("sprite/native-{handle}");
        let texture = sprite_texture_descriptor(resource, texture_id.clone())?;
        let atlas = SpriteAtlasDescriptor {
            id: atlas_id.clone(),
            texture: texture_id,
            frames: vec![SpriteFrameRect {
                frame: 0,
                uv_min: native_vec2(request.uv_min),
                uv_max: native_vec2(request.uv_max),
                size: None,
            }],
        };
        let sprite = sprite_instance_descriptor(
            atlas_id,
            0,
            request.pivot,
            request.size,
            request.billboard,
            request.size_mode,
            request.render_order,
            request.depth,
            request.tint,
            self.sprite_material_descriptor(request.material)?,
        );
        let checked = sprite.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_FRAME", format!("{error:?}"))
        })?;
        let atlas_checked = atlas.validate().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_SPRITE_FRAME", format!("{error:?}"))
        })?;
        let perceived = checked
            .map(|error| sprite_perceived("CSHARP_SPRITE_FRAME", error))
            .into_iter()
            .chain(atlas_checked.map(|error| ("CSHARP_SPRITE_FRAME", atlas_perceived(error))))
            .collect();
        let mut textures = self.sprite_material_textures(request.material)?;
        textures.push(texture);
        Ok(BuiltSprite {
            appearance: Appearance::Sprite { sprite },
            textures,
            own_atlas: Some(atlas),
            retained_atlas: None,
            held: resource_set([
                request.texture.value,
                request.material.normal_texture.value,
                request.material.depth_texture.value,
                request.material.tint_mask.value,
                request.material.emission_map.value,
            ]),
            perceived,
        })
    }

    fn replace_sprite(
        &mut self,
        request: NativeSpriteAppearanceReplaceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        // A call keeps what it did, so the replacement is refused before the
        // prior appearance is released.
        let built = self.build_sprite(request.replacement)?;
        self.ensure_live_appearance(request.appearance)?;
        self.destroy_appearance(request.appearance)?;
        Ok(self.install_sprite(built))
    }

    fn open_animated_mesh(
        &mut self,
        request: &NativeAnimatedMeshResourceRequest,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "animated mesh resource path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_animated_mesh(content, request.deferred)
    }

    /// Admits an animated GLB; `deferred`, the renderer prepares it off the
    /// update with this call's preparation batch.
    pub(crate) fn admit_animated_mesh(
        &mut self,
        content: crate::content::RetainedContent,
        deferred: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        if !deferred {
            return self.admit_animated_content(content, false);
        }
        let resource = self.imports.animated(content, false)?;
        self.admit_imported_animated_mesh(resource, true)
    }

    /// Admits an imported animated mesh; `deferred`, as
    /// [`Self::admit_animated_mesh`].
    pub(crate) fn admit_imported_animated_mesh(
        &mut self,
        mut resource: CsharpRenderResource,
        deferred: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        if !deferred {
            let handle = self.staged_mut()?.state.render_resources.admit(resource)?;
            return Ok(NativeRenderResourceHandle { value: handle });
        }
        resource.defer();
        let handle = self.staged_mut()?.state.render_resources.admit(resource)?;
        self.define_deferred_animated_mesh(handle)?;
        Ok(NativeRenderResourceHandle { value: handle })
    }

    /// Defines a live deferred animated mesh when this call ends, with its
    /// preparation batch, whether or not an appearance shows it yet.
    pub(crate) fn define_deferred_animated_mesh(
        &mut self,
        handle: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        self.join_preparation_batch()?;
        let staged = self.staged_mut()?;
        let mesh = animated_mesh_asset(&staged.state.render_resources, handle)?.clone();
        let catalog = &mut staged.state.projector.resources_mut().animated_meshes;
        if !catalog.contains(&mesh.asset) {
            catalog.push(Arc::new(mesh));
        }
        staged.reconcile_resources = true;
        Ok(())
    }

    fn open_animation_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackResourceRequest,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let requested_path = unsafe {
            borrowed_utf8(
                request.path.bytes,
                request.path.len,
                "animation clip-pack resource path",
            )?
            .to_owned()
        };
        let content = self.content_path(&requested_path)?;
        self.admit_animation_clip_pack(content)
    }

    fn admit_animation_clip_pack(
        &mut self,
        content: crate::content::RetainedContent,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        self.admit_animated_content(content, true)
    }

    fn admit_animated_content(
        &mut self,
        content: crate::content::RetainedContent,
        clip_pack: bool,
    ) -> Result<NativeRenderResourceHandle, CsharpEngineServicesError> {
        let resource = self.imports.animated(content, clip_pack)?;
        let handle = self.staged_mut()?.state.render_resources.admit(resource)?;
        Ok(NativeRenderResourceHandle { value: handle })
    }

    fn associate_animation_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackAssociationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.associate_clip_pack(request, AnimationClipPackBinding::Rig)
    }

    fn associate_clip_pack(
        &mut self,
        request: &NativeAnimationClipPackAssociationRequest,
        binding: AnimationClipPackBinding,
    ) -> Result<(), CsharpEngineServicesError> {
        let producer = borrowed_request_utf8(request.producer, "animation clip-pack producer")?;
        let license = borrowed_request_utf8(request.license, "animation clip-pack license")?;

        let primary = self.resource(request.primary_mesh.value)?.clone();
        if primary.kind() != CsharpRenderResourceKind::AnimatedMesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY",
                "clip-pack association requires an admitted primary animated mesh",
            ));
        }
        let pack = self.resource(request.clip_pack.value)?.clone();
        if pack.kind() != CsharpRenderResourceKind::AnimationClipPack {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RESOURCE_KIND",
                "clip-pack association requires an admitted animation clip-pack resource",
            ));
        }
        let asset = format!(
            "animation-clip-pack/{}",
            render_model::content_name(pack.identity())
        );
        // Every open of one model is the same resource, so a later opener
        // associates what an earlier one did, and may do so once an appearance
        // has closed association to anything new.
        if primary
            .animated_mesh()
            .is_some_and(|mesh| mesh.clip_packs.iter().any(|carried| carried.asset == asset))
        {
            return Ok(());
        }
        let primary_mesh = primary.animated_mesh().cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY",
                "primary animated mesh resource did not retain an animated descriptor",
            )
        })?;
        let pack_mesh = pack.animated_mesh().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RESOURCE_KIND",
                "clip-pack resource did not retain an imported animated descriptor",
            )
        })?;
        let primary_rig = primary_mesh.rig.clone().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_PRIMARY_RIG",
                "primary animated mesh has no importer-derived named skin rig",
            )
        })?;
        let pack_rig = pack_mesh.rig.clone().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_RIG",
                "animation clip-pack has no importer-derived named skin rig",
            )
        })?;
        // Both bindings bind a pack's channels to the primary's nodes by name
        // (`animation_pose::asset_clips`), never by joint index, so a
        // mismatch cannot read out of range: it is reported, and the pack
        // binds. A primary joint the pack does not animate stays at rest. The
        // early return above makes this once per pack and primary.
        match binding {
            AnimationClipPackBinding::Rig if !primary_rig.is_clip_compatible_with(&pack_rig) => {
                warn_on_admission(
                    self.diagnostics_sink.as_ref(),
                    "CSHARP_ANIMATION_CLIP_PACK_RIG",
                    format!(
                        "clip pack `{}` binds to `{}` by rig, but their importer-derived rig signatures differ",
                        pack.path(),
                        primary.path()
                    ),
                );
            }
            AnimationClipPackBinding::JointNames => {
                let optional = primary.optional_joints();
                let missing = primary_rig
                    .joints
                    .iter()
                    .filter(|joint| {
                        !optional.iter().any(|opt| opt == &joint.id)
                            && !pack_rig.joints.iter().any(|named| named.id == joint.id)
                    })
                    .map(|joint| format!("`{}`", joint.id))
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    warn_on_admission(
                        self.diagnostics_sink.as_ref(),
                        "CSHARP_ANIMATION_CLIP_PACK_RIG",
                        format!(
                            "clip pack `{}` does not name {} of `{}`'s joints, which stay at rest: {}",
                            pack.path(),
                            missing.len(),
                            primary.path(),
                            missing.join(", ")
                        ),
                    );
                }
            }
            AnimationClipPackBinding::Rig => {}
        }
        // A pack clip whose id the primary already plays (its own or an
        // earlier pack's) replaces it: `animation_pose::asset_clips` keys
        // clips by id, own clips first and then each pack in association
        // order, so the last association's clip of an id plays.
        let shared = pack_mesh
            .clips
            .iter()
            .filter(|clip| mesh_clip_ids(&primary_mesh).any(|id| id == clip.id))
            .map(|clip| format!("`{}`", clip.id))
            .collect::<Vec<_>>();
        if !shared.is_empty() {
            warn_on_admission(
                self.diagnostics_sink.as_ref(),
                "CSHARP_ANIMATION_CLIP_PACK_CLIP_ID",
                format!(
                    "clip pack `{}` carries clips `{}` already plays, and the pack's play in their place: {}",
                    pack.path(),
                    primary.path(),
                    shared.join(", ")
                ),
            );
        }
        let clip_pack = AnimationClipPack {
            asset,
            runtime_format: pack_mesh.runtime_format,
            identity: pack.identity().to_owned(),
            rig: pack_rig,
            clips: pack_mesh.clips.clone(),
            provenance: AnimationClipPackProvenance {
                producer,
                source_identity: pack.identity().to_owned(),
                target_identity: primary.identity().to_owned(),
                license,
            },
            binding,
            translation_fits: Vec::new(),
        };
        let mut assembled = primary_mesh;
        assembled.clip_packs.push(clip_pack);

        let staged = self.staged_mut()?;
        // Animated appearances and graphs are what hold an animated mesh.
        if staged
            .state
            .render_resources
            .held(request.primary_mesh.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED",
                "associate clip packs before creating an animated appearance or graph for the primary mesh",
            ));
        }
        *staged
            .state
            .render_resources
            .animated_mesh_mut(request.primary_mesh.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "unknown primary animated mesh resource handle",
                )
            })? = assembled;
        staged.state.add_held(
            Holder::AnimationClipPack,
            request.primary_mesh.value,
            request.clip_pack.value,
        );
        Ok(())
    }

    fn fit_animation_clip_translation(
        &mut self,
        request: &NativeAnimationClipTranslationFitRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clip = borrowed_request_utf8(request.clip, "fitted clip")?;
        let joint = borrowed_request_utf8(request.joint, "fitted joint")?;
        let scale = [request.scale.x, request.scale.y, request.scale.z];
        let offset = [request.offset.x, request.offset.y, request.offset.z];
        if !scale.iter().chain(&offset).all(|value| value.is_finite()) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                "a clip translation fit's scale and offset are finite",
            ));
        }
        let pack = self.resource(request.clip_pack.value)?.clone();
        let asset = format!(
            "animation-clip-pack/{}",
            render_model::content_name(pack.identity())
        );
        let staged = self.staged_mut()?;
        if staged
            .state
            .render_resources
            .held(request.primary_mesh.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED",
                "fit clips before creating an animated appearance or graph for the primary mesh",
            ));
        }
        let mesh = staged
            .state
            .render_resources
            .animated_mesh_mut(request.primary_mesh.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_RENDER_RESOURCE_HANDLE",
                    "unknown primary animated mesh resource handle",
                )
            })?;
        let carried = mesh
            .clip_packs
            .iter_mut()
            .find(|carried| carried.asset == asset)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CLIP_FIT",
                    "fit a clip of a pack associated with the primary mesh",
                )
            })?;
        if !carried.clips.iter().any(|descriptor| descriptor.id == clip) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                format!("the clip pack has no clip `{clip}`"),
            ));
        }
        if !carried.rig.joints.iter().any(|named| named.id == joint) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP_FIT",
                format!("the clip pack has no joint `{joint}`"),
            ));
        }
        carried
            .translation_fits
            .retain(|fit| fit.clip != clip || fit.joint != joint);
        carried.translation_fits.push(AnimationClipTranslationFit {
            clip,
            joint,
            scale,
            offset,
        });
        Ok(())
    }

    fn set_splat_appearance(
        &mut self,
        request: &NativeSplatAppearanceRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let palette =
            unsafe { borrowed_slice(request.palette, request.palette_len, "splat palette") }?
                .iter()
                .map(|color| [color.r, color.g, color.b])
                .collect();
        let appearance = render_model::SplatAppearance {
            multiplier: [
                request.multiplier.x,
                request.multiplier.y,
                request.multiplier.z,
            ],
            pixel_grid: request.pixel_grid,
            pixel_coverage: request.pixel_coverage,
            palette,
            pose_rate: request.pose_rate,
            lighting: match request.lighting {
                NativeSplatLighting::Unlit => render_model::SplatLighting::Unlit,
                NativeSplatLighting::Lit => render_model::SplatLighting::Lit,
            },
            light_floor: request.light_floor,
            shadow_caster: match request.shadow_caster {
                NativeSplatShadowCaster::None => render_model::SplatShadowCaster::None,
                NativeSplatShadowCaster::Splats => render_model::SplatShadowCaster::Splats,
                NativeSplatShadowCaster::Ellipsoids => render_model::SplatShadowCaster::Ellipsoids,
                NativeSplatShadowCaster::Core => render_model::SplatShadowCaster::Core,
            },
            fade_near: request.fade_near,
            fade_far: request.fade_far,
            surface_bias: request.surface_bias,
            material: request.material,
            close_near: request.close_near,
            close_far: request.close_far,
            close_bias: request.close_bias,
            diffuse_wrap: request.diffuse_wrap,
            transparency: request.transparency,
        };
        let mut appearance = appearance;
        let perceived = appearance.validate().map_err(|refusal| {
            CsharpEngineServicesError::new("CSHARP_SPLAT_APPEARANCE", refusal)
        })?;
        // At -1 the wrapped light divides 0 by 0 into the colour history, and
        // below it turns the facing over.
        appearance.diffuse_wrap = appearance.diffuse_wrap.clamp(0.0, 1.0);
        let staged = self.staged_mut()?;
        let identity = staged
            .state
            .appearances
            .get(&request.appearance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_APPEARANCE_HANDLE",
                    "appearance handle is not live",
                )
            })?;
        match staged.state.projector.appearance_mut(&identity) {
            Some(Appearance::AnimatedMesh { splat, .. }) => *splat = appearance,
            _ => {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_ANIMATED_MESH_APPEARANCE",
                    "a splat appearance requires an animated mesh appearance",
                ))
            }
        }
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_SPLAT_APPEARANCE", || {
                format!("{perceived}; the splats are drawn as given")
            });
        }
        Ok(())
    }

    fn set_splat_group_tint(
        &mut self,
        request: &NativeSplatGroupTintRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let mut tint = render_model::SplatGroupTint {
            group: request.group,
            target: [request.target.r, request.target.g, request.target.b],
            weight: request.weight,
        };
        let perceived = tint.validate().map_err(|message| {
            CsharpEngineServicesError::new("CSHARP_SPLAT_GROUP_TINT", message)
        })?;
        // A huge one would mix the colour past any finite value.
        tint.target = tint.target.map(|value| value.clamp(0.0, 1.0));
        tint.weight = tint.weight.clamp(0.0, 1.0);
        let tints = &mut self
            .staged_mut()?
            .state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?
            .splat_groups;
        let mut perceived = perceived.map(str::to_owned);
        match tints.iter().position(|held| held.group == tint.group) {
            Some(at) if tint.weight == 0.0 => {
                tints.remove(at);
            }
            Some(at) => tints[at] = tint,
            None if tint.weight == 0.0 => {}
            None => {
                // The renderer draws the first 8; groups are at most 255.
                if tints.len() >= render_model::SPLAT_GROUP_TINTS_MAX {
                    perceived.get_or_insert_with(|| {
                        format!(
                            "an instance tints at most {} Gaussian groups at once; group {} is held but not drawn until one is cleared",
                            render_model::SPLAT_GROUP_TINTS_MAX,
                            tint.group
                        )
                    });
                }
                tints.push(tint);
            }
        }
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_SPLAT_GROUP_TINT", || perceived);
        }
        Ok(())
    }

    fn set_splat_color_set(
        &mut self,
        request: &NativeSplatColorSetRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut *self.staged_mut()?.state;
        let instance = state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        instance.splat_color_set = request.set;
        if request.set == 0 {
            return Ok(());
        }
        // Held for as long as an object shows the appearance, released or
        // not; without it nothing draws the set.
        let resource = instance.resource;
        let Some(body) = state.render_resources.get(resource) else {
            return Ok(());
        };
        let sets = body.animated_mesh().map_or(0, |mesh| mesh.splat_color_sets);
        if request.set > sets {
            let path = body.path().to_owned();
            self.request_warnings.warn_for_part(
                "CSHARP_SPLAT_COLOR_SET",
                resource,
                request.set,
                || {
                    format!(
                        "`{path}` has {sets} splat colour sets past its base and no set {}: its instances asking for it draw the base colours",
                        request.set
                    )
                },
            );
        }
        Ok(())
    }

    fn set_instance_parameter(
        &mut self,
        request: &NativeInstanceParameterRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let value = request.value;
        self.staged_mut()?
            .state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?
            .instance_parameter = [value.x, value.y, value.z, value.w];
        Ok(())
    }

    fn create_animated_mesh_appearance(
        &mut self,
        request: NativeAnimatedMeshAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        let asset = {
            let state = &mut *self.staged_mut()?.state;
            let mesh = animated_mesh_asset(&state.render_resources, request.resource.value)?;
            let catalog = &mut state.projector.resources_mut().animated_meshes;
            if !catalog.contains(&mesh.asset) {
                catalog.push(Arc::new(mesh.clone()));
            }
            mesh.asset.clone()
        };
        // Default slot materials still live; a disposed one leaves its slot
        // drawing as its GLB material does.
        let defaults: Vec<(u16, u64, String)> = {
            let state = &self.staged_ref()?.state;
            state
                .animated_default_materials
                .get(&request.resource.value)
                .into_iter()
                .flatten()
                .filter_map(|&(slot, handle)| {
                    Some((slot, handle, state.materials.get(&handle)?.clone()))
                })
                .collect()
        };
        let appearance = self.allocate_appearance(Appearance::AnimatedMesh {
            splat: Default::default(),
            inspection: Default::default(),
            asset,
            material_overrides: defaults
                .iter()
                .map(|(slot, _, material)| MeshMaterialSlot {
                    slot: *slot,
                    material: material.clone(),
                })
                .collect(),
            playback: None,
            material_parameters: BTreeMap::new(),
        })?;
        let state = &mut self.staged_mut()?.state;
        state
            .animated_appearances
            .insert(appearance.value, request.resource.value);
        if !defaults.is_empty() {
            state.bind_appearance_materials(
                appearance.value,
                defaults.iter().map(|(_, handle, _)| *handle).collect(),
            );
        }
        self.set_appearance_resources(appearance.value, [request.resource.value])?;
        Ok(appearance)
    }

    fn replace_animated_mesh_appearance(
        &mut self,
        appearance: NativeAppearanceHandle,
        request: NativeAnimatedMeshAppearanceRequest,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError> {
        // Refuse an unusable replacement before the prior appearance is released.
        animated_mesh_asset(
            &self.staged_ref()?.state.render_resources,
            request.resource.value,
        )?;
        self.destroy_appearance(appearance)?;
        self.create_animated_mesh_appearance(request)
    }

    fn create_animation_instance(
        &mut self,
        request: NativeAnimationInstanceRequest,
    ) -> Result<NativeAnimationInstanceHandle, CsharpEngineServicesError> {
        let (resource, asset, identity) = self.animation_instance_mesh(request, None)?;
        let state = &mut *self.staged_mut()?.state;
        let handle = state.next_animation_instance;
        state.next_animation_instance = handle + 1;
        count_user(
            &mut state.appearance_animation_instances,
            request.appearance.value,
            true,
        );
        state.animation_objects.insert(request.object_id, handle);
        state.animation_instances.insert(
            handle,
            AnimationInstance {
                appearance: request.appearance.value,
                appearance_name: appearance_identity(request.appearance.value),
                resource,
                object_id: request.object_id,
                asset,
                identity,
                direct_playback: None,
                playback_timeline: AnimatedMeshPlaybackTimeline::default(),
                pending_playback: false,
                last_playback_target: None,
                controller: None,
                pose: AnimatedMeshPose::default(),
                clip_layers: Vec::new(),
                ragdoll: None,
                cuts: BTreeMap::new(),
                pose_sent: SentValue::default(),
                splat_groups: Vec::new(),
                splat_groups_sent: SentValue::default(),
                splat_color_set: 0,
                splat_color_set_sent: SentValue::default(),
                instance_parameter: [0.0; 4],
                instance_parameter_sent: SentValue::default(),
                morph_weights: Vec::new(),
                portrait: None,
                gaze: Default::default(),
            },
        );
        Ok(NativeAnimationInstanceHandle { value: handle })
    }

    /// Resolves the animated asset for an instance request. `replacing` names
    /// the instance being replaced, which may keep its object identity.
    fn animation_instance_mesh(
        &self,
        request: NativeAnimationInstanceRequest,
        replacing: Option<u64>,
    ) -> Result<(u64, String, String), CsharpEngineServicesError> {
        let state = &self.staged_ref()?.state;
        let resource = state
            .animated_appearances
            .get(&request.appearance.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_APPEARANCE",
                    "animation instances require a live animated-mesh appearance",
                )
            })?;
        if state
            .animation_objects
            .get(&request.object_id)
            .is_some_and(|holder| Some(*holder) != replacing)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_OBJECT",
                "a product object may have only one retained animation instance",
            ));
        }
        let mesh = state
            .render_resources
            .get(resource)
            .and_then(CsharpRenderResource::animated_mesh)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_RESOURCE",
                    "animated appearance resource is unavailable",
                )
            })?;
        Ok((
            resource,
            mesh.asset.clone(),
            mesh.identity.clone().unwrap_or_default(),
        ))
    }

    fn destroy_animation_instance(
        &mut self,
        handle: NativeAnimationInstanceHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.release_animation_instance(handle)?;
        Ok(())
    }

    /// Removes an instance, returning its object.
    fn release_animation_instance(
        &mut self,
        handle: NativeAnimationInstanceHandle,
    ) -> Result<u64, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let instance = staged
            .state
            .animation_instances
            .get(&handle.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        // Kept: a controller's parameter, trigger and tick calls look its
        // instance up with `expect("controller instance remains live")`, and
        // its flush would fail every later snapshot.
        if instance.controller.is_some() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_IN_USE",
                "dispose the animation controller before disposing its instance",
            ));
        }
        // Leave a node that outlives the instance without what it held. A
        // node a prior snapshot removed or replaced has lost it already.
        if let Some(target) = staged.state.projector.object_handle(instance.object_id) {
            let mut ops = Vec::new();
            if instance.last_playback_target == Some(target) {
                ops.push(render_model::RenderDiff::SetAnimatedMeshPlayback {
                    handle: target,
                    playback: AnimatedMeshPlaybackCommand::Stop { fade_seconds: None },
                });
            }
            if instance.pose_sent.is_on(target) {
                ops.push(render_model::RenderDiff::SetAnimatedMeshPose {
                    handle: target,
                    pose: AnimatedMeshPose::default(),
                });
            }
            if instance.instance_parameter_sent.is_on(target) {
                ops.push(render_model::RenderDiff::SetAnimatedMeshInstanceParameter {
                    handle: target,
                    parameter: [0.0; 4],
                });
            }
            if instance.splat_groups_sent.is_on(target) {
                ops.push(render_model::RenderDiff::SetSplatGroupTints {
                    handle: target,
                    tints: Vec::new(),
                });
            }
            if instance.splat_color_set_sent.is_on(target) {
                ops.push(render_model::RenderDiff::SetSplatColorSet {
                    handle: target,
                    set: 0,
                });
            }
            if !ops.is_empty() {
                push_extra_frame(staged, render_model::RenderFrameDiff::from_ops(ops));
            }
        }
        staged.state.animation_instances.remove(&handle.value);
        staged.state.animation_objects.remove(&instance.object_id);
        count_user(
            &mut staged.state.appearance_animation_instances,
            instance.appearance,
            false,
        );
        Ok(instance.object_id)
    }

    fn replace_animation_instance(
        &mut self,
        prior: NativeAnimationInstanceHandle,
        request: NativeAnimationInstanceRequest,
    ) -> Result<NativeAnimationInstanceHandle, CsharpEngineServicesError> {
        // Refuse an unusable replacement before the prior instance is released.
        self.animation_instance_mesh(request, Some(prior.value))?;
        self.release_animation_instance(prior)?;
        self.create_animation_instance(request)
    }

    fn create_animation_graph(
        &mut self,
        request: &NativeAnimationGraphCreateRequest,
    ) -> Result<NativeAnimationGraphHandle, CsharpEngineServicesError> {
        let graph_id = unsafe {
            borrowed_utf8(
                request.graph_id.bytes,
                request.graph_id.len,
                "animation graph id",
            )?
        }
        .to_owned();
        let initial_state_id = unsafe {
            borrowed_utf8(
                request.initial_state_id.bytes,
                request.initial_state_id.len,
                "animation initial state id",
            )?
        }
        .to_owned();
        let resource = self.resource(request.resource.value)?;
        if resource.kind() != CsharpRenderResourceKind::AnimatedMesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_GRAPH_RESOURCE",
                "animation graph requires an admitted primary animated GLB",
            ));
        }
        let asset_id = resource
            .animated_mesh()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH_RESOURCE",
                    "animation graph requires an admitted animated GLB",
                )
            })?
            .asset
            .clone();
        let staged = self.staged_mut()?;
        let handle = staged.state.next_animation_graph;
        staged.state.next_animation_graph = handle + 1;
        staged.state.animation_graphs.insert(
            handle,
            AnimationGraphBuilder {
                resource: request.resource.value,
                definition: AnimationGraphDefinition {
                    graph_id,
                    version: request.version,
                    asset_id,
                    initial_state_id,
                    parameters: Vec::new(),
                    states: Vec::new(),
                    transitions: Vec::new(),
                },
                state_order: Vec::new(),
                transitions: Vec::new(),
                controllers: 0,
            },
        );
        staged.state.set_held(
            Holder::AnimationGraph,
            handle,
            BTreeSet::from([request.resource.value]),
        );
        Ok(NativeAnimationGraphHandle { value: handle })
    }

    fn destroy_animation_graph(
        &mut self,
        graph: NativeAnimationGraphHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let sink = self.diagnostics_sink.clone();
        let state = &mut *self.staged_mut()?.state;
        let Some(builder) = state.animation_graphs.get(&graph.value) else {
            return Ok(());
        };
        if builder.controllers > 0 {
            // Each controller runs on its own copy of the graph's catalog;
            // only reading a controller back names the graph, and that
            // refuses with `CSHARP_ANIMATION_GRAPH`.
            warn_released_in_use(
                sink.as_ref(),
                "appearance",
                "CSHARP_ANIMATION_GRAPH_IN_USE",
                format!(
                    "animation graph {} is released while {} controller(s) still run it",
                    graph.value, builder.controllers
                ),
            );
        }
        let builder = state
            .animation_graphs
            .remove(&graph.value)
            .expect("checked graph");
        state.release_held(Holder::AnimationGraph, graph.value);
        for transition in builder.transitions {
            state.animation_transitions.remove(&transition);
        }
        Ok(())
    }

    fn define_animation_parameter(
        &mut self,
        request: &NativeAnimationParameterDefinitionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation parameter id",
            )?
        }
        .to_owned();
        let kind = match request.kind {
            NativeAnimationParameterKind::Float => AnimationParameterKind::Float,
            NativeAnimationParameterKind::Bool => AnimationParameterKind::Bool,
            NativeAnimationParameterKind::Trigger => AnimationParameterKind::Trigger,
        };
        let default_value = match kind {
            AnimationParameterKind::Float => {
                AnimationParameterValue::Float(request.float_default_milli)
            }
            AnimationParameterKind::Bool => AnimationParameterValue::Bool(request.bool_default),
            AnimationParameterKind::Trigger => {
                AnimationParameterValue::Trigger(request.bool_default)
            }
        };
        let graph = self
            .staged_mut()?
            .state
            .animation_graphs
            .get_mut(&request.graph.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH",
                    "animation graph is not live",
                )
            })?;
        graph
            .definition
            .parameters
            .push(AnimationParameterDefinition {
                parameter_id,
                kind,
                default_value,
            });
        Ok(())
    }

    fn define_animation_state(
        &mut self,
        request: &NativeAnimationStateDefinitionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let state_id = unsafe {
            borrowed_utf8(
                request.state_id.bytes,
                request.state_id.len,
                "animation state id",
            )?
        }
        .to_owned();
        let clip_a =
            unsafe { borrowed_utf8(request.clip_a.bytes, request.clip_a.len, "animation clip a")? }
                .to_owned();
        let clip_b =
            unsafe { borrowed_utf8(request.clip_b.bytes, request.clip_b.len, "animation clip b")? }
                .to_owned();
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation blend parameter",
            )?
        }
        .to_owned();
        let motion = match request.motion_kind {
            NativeAnimationMotionKind::Clip => AnimationMotionDefinition::Clip {
                clip_id: clip_a,
                speed_milli: request.speed_milli,
            },
            NativeAnimationMotionKind::LinearBlend => AnimationMotionDefinition::LinearBlend {
                parameter_id,
                low_clip_id: clip_a,
                high_clip_id: clip_b,
                minimum_milli: request.minimum_milli,
                maximum_milli: request.maximum_milli,
                speed_milli: request.speed_milli,
            },
        };
        let graph = self
            .staged_mut()?
            .state
            .animation_graphs
            .get_mut(&request.graph.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH",
                    "animation graph is not live",
                )
            })?;
        graph.state_order.push(state_id.clone());
        graph
            .definition
            .states
            .push(AnimationStateDefinition { state_id, motion });
        Ok(())
    }

    fn define_animation_transition(
        &mut self,
        request: &NativeAnimationTransitionDefinitionRequest,
    ) -> Result<NativeAnimationTransitionHandle, CsharpEngineServicesError> {
        let transition_id = unsafe {
            borrowed_utf8(
                request.transition_id.bytes,
                request.transition_id.len,
                "animation transition id",
            )?
        }
        .to_owned();
        let from_state_id = unsafe {
            borrowed_utf8(
                request.from_state_id.bytes,
                request.from_state_id.len,
                "animation source state",
            )?
        }
        .to_owned();
        let to_state_id = unsafe {
            borrowed_utf8(
                request.to_state_id.bytes,
                request.to_state_id.len,
                "animation target state",
            )?
        }
        .to_owned();
        let staged = self.staged_mut()?;
        let graph = staged
            .state
            .animation_graphs
            .get_mut(&request.graph.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH",
                    "animation graph is not live",
                )
            })?;
        let priority = u16::try_from(request.priority).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_TRANSITION",
                "animation transition priority exceeded u16",
            )
        })?;
        graph
            .definition
            .transitions
            .push(AnimationTransitionDefinition {
                transition_id,
                from_state_id,
                to_state_id,
                priority,
                duration_ticks: request.duration_ticks,
                conditions: Vec::new(),
            });
        let index = graph.definition.transitions.len() - 1;
        let handle = staged.state.next_animation_transition;
        staged.state.next_animation_transition = handle + 1;
        staged.state.animation_transitions.insert(
            handle,
            AnimationTransitionRef {
                graph: request.graph.value,
                index,
            },
        );
        staged
            .state
            .animation_graphs
            .get_mut(&request.graph.value)
            .expect("graph found above")
            .transitions
            .push(handle);
        Ok(NativeAnimationTransitionHandle { value: handle })
    }

    fn define_animation_condition(
        &mut self,
        request: &NativeAnimationConditionDefinitionRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation condition parameter",
            )?
        }
        .to_owned();
        let condition = match request.kind {
            NativeAnimationConditionKind::FloatGreaterThan => {
                AnimationCondition::FloatGreaterThan {
                    parameter_id,
                    threshold_milli: request.threshold_milli,
                }
            }
            NativeAnimationConditionKind::FloatLessThanOrEqual => {
                AnimationCondition::FloatLessThanOrEqual {
                    parameter_id,
                    threshold_milli: request.threshold_milli,
                }
            }
            NativeAnimationConditionKind::BoolEquals => AnimationCondition::BoolEquals {
                parameter_id,
                value: request.bool_value,
            },
            NativeAnimationConditionKind::TriggerSet => {
                AnimationCondition::TriggerSet { parameter_id }
            }
        };
        let staged = self.staged_mut()?;
        let reference = staged
            .state
            .animation_transitions
            .get(&request.transition.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_TRANSITION",
                    "animation transition is not live",
                )
            })?;
        let transition = staged
            .state
            .animation_graphs
            .get_mut(&reference.graph)
            .and_then(|graph| graph.definition.transitions.get_mut(reference.index))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_TRANSITION",
                    "animation transition drifted from its graph",
                )
            })?;
        transition.conditions.push(condition);
        Ok(())
    }

    fn create_animation_controller(
        &mut self,
        request: NativeAnimationControllerCreateRequest,
    ) -> Result<NativeAnimationControllerHandle, CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let graph = staged
            .state
            .animation_graphs
            .get(&request.graph.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH",
                    "animation graph is not live",
                )
            })?;
        let instance = staged
            .state
            .animation_instances
            .get(&request.instance.value)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        if instance.controller.is_some() || instance.direct_playback.is_some() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_MODE",
                "an animation instance cannot mix direct playback with a controller",
            ));
        }
        let resource = staged
            .state
            .render_resources
            .get(graph.resource)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_RESOURCE",
                    "animation graph resource is unavailable",
                )
            })?;
        if resource.kind() != CsharpRenderResourceKind::AnimatedMesh {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_RESOURCE",
                "animation graph resource is not a primary animated GLB",
            ));
        }
        let mesh = resource.animated_mesh().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_RESOURCE",
                "animation graph resource is not an animated GLB",
            )
        })?;
        if graph.definition.asset_id != instance.asset || mesh.asset != instance.asset {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_GRAPH_ASSET",
                "animation graph and instance must reference the same animated GLB",
            ));
        }
        let catalog = validate_animation_catalog(
            AnimationCatalog {
                schema_version: 1,
                catalog_id: format!("csharp/{}", graph.definition.graph_id),
                assets: vec![AnimationClipAsset {
                    asset_id: mesh.asset.clone(),
                    identity: mesh.identity.clone().unwrap_or_default(),
                    clips: mesh_clip_ids(mesh).map(str::to_owned).collect(),
                }],
                graphs: vec![graph.definition.clone()],
            },
            &InstanceAsset(&instance.asset),
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_ANIMATION_GRAPH", error.to_string())
        })?;
        let held = catalog
            .perceived()
            .first()
            .map(|diagnostic| format!("{}: {}", diagnostic.path, diagnostic.message));
        let mut service = AnimationControllerService::new(catalog);
        service
            .attach(instance.object_id, graph.definition.graph_id.clone())
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        let handle = staged.state.next_animation_controller;
        staged.state.next_animation_controller = handle + 1;
        staged
            .state
            .animation_instances
            .get_mut(&request.instance.value)
            .expect("validated instance remains live")
            .controller = Some(handle);
        staged
            .state
            .animation_graphs
            .get_mut(&request.graph.value)
            .expect("validated graph remains live")
            .controllers += 1;
        staged.state.animation_controllers.insert(
            handle,
            AnimationController {
                graph: request.graph.value,
                instance: request.instance.value,
                tick_duration_millis: request.tick_duration_millis,
                service,
                projected: false,
                last_target: None,
                last_revision: None,
                detached: None,
            },
        );
        if let Some(held) = held {
            self.request_warnings.warn("CSHARP_ANIMATION_GRAPH", || {
                format!("{held}; the clip is held or played backwards")
            });
        }
        if request.tick_duration_millis == 0 {
            self.request_warnings
                .warn("CSHARP_ANIMATION_TICK_DURATION", || {
                    "an animation controller's tick duration of 0 holds its clock".to_owned()
                });
        }
        Ok(NativeAnimationControllerHandle { value: handle })
    }

    fn destroy_animation_controller(
        &mut self,
        handle: NativeAnimationControllerHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let Some(controller) = staged.state.animation_controllers.get(&handle.value) else {
            return Ok(());
        };
        let instance_handle = controller.instance;
        // Release the projection before the controller so a refusal leaves
        // the controller and its instance binding intact.
        let frame = if controller.projected {
            let sequence = staged.presentation_frames;
            let object_id = staged
                .state
                .animation_instances
                .get(&instance_handle)
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_INSTANCE",
                        "animation controller instance is not live",
                    )
                })?
                .object_id;
            let op = staged
                .state
                .animation_projector
                .destroy_entity(object_id, PresentationOpMeta::new(sequence))
                .map_err(|diagnostic| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_PROJECTION",
                        diagnostic.message,
                    )
                })?;
            let mut frame = PresentationFrameDiff::new();
            frame.ops.push(op);
            Some(frame)
        } else {
            None
        };
        if let Some(controller) = staged.state.animation_controllers.remove(&handle.value) {
            if let Some(graph) = staged.state.animation_graphs.get_mut(&controller.graph) {
                graph.controllers -= 1;
            }
        }
        if let Some(frame) = frame {
            push_presentation_frame(staged, frame);
        }
        if let Some(instance) = staged.state.animation_instances.get_mut(&instance_handle) {
            instance.controller = None;
        }
        Ok(())
    }

    fn set_animation_float(
        &mut self,
        request: &NativeAnimationSetFloatRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation float parameter",
            )?
        }
        .to_owned();
        let staged = self.staged_mut()?;
        let instance = staged
            .state
            .animation_controllers
            .get(&request.controller.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?
            .instance;
        let entity = staged
            .state
            .animation_instances
            .get(&instance)
            .expect("controller instance remains live")
            .object_id;
        let controller = staged
            .state
            .animation_controllers
            .get_mut(&request.controller.value)
            .expect("controller remains live");
        controller
            .service
            .set_float(entity, parameter_id, request.value_milli)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        self.flush_animation_controller(request.controller.value)
    }

    fn set_animation_bool(
        &mut self,
        request: &NativeAnimationSetBoolRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation bool parameter",
            )?
        }
        .to_owned();
        let staged = self.staged_mut()?;
        let instance = staged
            .state
            .animation_controllers
            .get(&request.controller.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?
            .instance;
        let entity = staged
            .state
            .animation_instances
            .get(&instance)
            .expect("controller instance remains live")
            .object_id;
        let controller = staged
            .state
            .animation_controllers
            .get_mut(&request.controller.value)
            .expect("controller remains live");
        controller
            .service
            .set_bool(entity, parameter_id, request.value)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        self.flush_animation_controller(request.controller.value)
    }

    fn fire_animation_trigger(
        &mut self,
        request: &NativeAnimationFireTriggerRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let parameter_id = unsafe {
            borrowed_utf8(
                request.parameter_id.bytes,
                request.parameter_id.len,
                "animation trigger parameter",
            )?
        }
        .to_owned();
        let staged = self.staged_mut()?;
        let instance = staged
            .state
            .animation_controllers
            .get(&request.controller.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?
            .instance;
        let entity = staged
            .state
            .animation_instances
            .get(&instance)
            .expect("controller instance remains live")
            .object_id;
        let controller = staged
            .state
            .animation_controllers
            .get_mut(&request.controller.value)
            .expect("controller remains live");
        controller
            .service
            .fire_trigger(entity, parameter_id)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        self.flush_animation_controller(request.controller.value)
    }

    fn tick_animation(
        &mut self,
        request: NativeAnimationTickRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let instance = staged
            .state
            .animation_controllers
            .get(&request.controller.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?
            .instance;
        let entity = staged
            .state
            .animation_instances
            .get(&instance)
            .expect("controller instance remains live")
            .object_id;
        let controller = staged
            .state
            .animation_controllers
            .get_mut(&request.controller.value)
            .expect("controller remains live");
        controller
            .service
            .tick(entity, request.tick)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        self.flush_animation_controller(request.controller.value)
    }

    fn set_animation_playback(
        &mut self,
        request: &NativeAnimationPlaybackRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clip = unsafe {
            borrowed_utf8(
                request.clip.bytes,
                request.clip.len,
                "animation playback clip",
            )?
        }
        .to_owned();
        let command = match request.kind {
            NativeAnimationPlaybackKind::Play => AnimatedMeshPlaybackCommand::Play {
                clip,
                r#loop: match request.loop_mode {
                    NativeAnimationLoopMode::Once => AnimationLoopMode::Once,
                    NativeAnimationLoopMode::Repeat => AnimationLoopMode::Repeat,
                    NativeAnimationLoopMode::PingPong => AnimationLoopMode::PingPong,
                },
                speed: request.speed,
                weight: request.weight,
                restart: request.restart,
                fade_seconds: request.has_fade.then_some(request.fade_seconds),
                start_offset_seconds: None,
                start_normalized_time: request.normalized_time,
                start_paused: false,
            },
            NativeAnimationPlaybackKind::Stop => AnimatedMeshPlaybackCommand::Stop {
                fade_seconds: request.has_fade.then_some(request.fade_seconds),
            },
            NativeAnimationPlaybackKind::Sample => AnimatedMeshPlaybackCommand::Sample {
                clip,
                normalized_time: request.normalized_time,
            },
            NativeAnimationPlaybackKind::Pause => AnimatedMeshPlaybackCommand::Pause,
            NativeAnimationPlaybackKind::Resume => AnimatedMeshPlaybackCommand::Resume,
        };
        let perceived = command.validate().map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_PLAYBACK",
                format!("invalid playback command: {error:?}"),
            )
        })?;
        let staged = self.staged_mut()?;
        let now = staged.clock.0;
        let state = &mut *staged.state;
        let instance = state
            .animation_instances
            .get_mut(&request.instance.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        if instance.controller.is_some() {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_INSTANCE_MODE",
                "direct playback cannot be mixed with a controller on one instance",
            ));
        }
        let clip_missing = command_clip(&command).is_some_and(|clip| {
            !instance_mesh(&state.render_resources, instance)
                .is_some_and(|mesh| mesh_clip_ids(mesh).any(|candidate| candidate == clip))
        });
        if clip_missing {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CLIP",
                "playback references a clip absent from the admitted animated GLB",
            ));
        }
        let node = state.projector.object_handle(instance.object_id);
        let plays = node.is_some() && instance.last_playback_target == node;
        instance.command_playback(&command, now, plays);
        instance.pending_playback = true;
        self.flush_direct_playback(request.instance.value, Some(command))?;
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_ANIMATION_PLAYBACK", || {
                format!("the playback command plays as given: {perceived:?}")
            });
        }
        Ok(())
    }

    /// Tells an instance's node what it plays: `command` itself when the
    /// node plays the instance's playback already, or else all of it, which
    /// waits for the object to show the instance's appearance. A node that
    /// has shown another since the last call settled plays it still, and is
    /// stopped as this one settles if it shows the other then.
    fn flush_direct_playback(
        &mut self,
        instance_handle: u64,
        command: Option<AnimatedMeshPlaybackCommand>,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let now = staged.clock.0;
        let state = &mut *staged.state;
        let instance = state
            .animation_instances
            .get_mut(&instance_handle)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation instance is not live",
                )
            })?;
        let Some(handle) = state.projector.object_handle(instance.object_id) else {
            return Ok(());
        };
        let playback = if instance.last_playback_target == Some(handle) {
            command
        } else if instance_target(&state.projector, instance).is_some() {
            instance.begin_playback(now)
        } else {
            None
        };
        let Some(playback) = playback else {
            return Ok(());
        };
        instance.pending_playback = false;
        instance.last_playback_target = Some(handle);
        let frame = render_model::RenderFrameDiff::from_ops(vec![
            render_model::RenderDiff::SetAnimatedMeshPlayback { handle, playback },
        ]);
        push_extra_frame(staged, frame);
        Ok(())
    }

    fn flush_animation_controller(
        &mut self,
        controller_handle: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let sequence = staged.presentation_frames;
        let data: &mut RuntimeAppearanceData = &mut staged.state;
        let controller = data
            .animation_controllers
            .get_mut(&controller_handle)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?;
        let instance = data
            .animation_instances
            .get(&controller.instance)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation controller instance is not live",
                )
            })?;
        let Some(target) = instance_target(&data.projector, instance) else {
            // A controller detaches when its target leaves, so this one is
            // not projected.
            return Ok(());
        };
        let state = controller
            .service
            .state(instance.object_id)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        if controller.projected
            && controller.last_target == Some(target)
            && controller.last_revision == Some(state.revision)
        {
            return Ok(());
        }
        // The instance's appearance holds its animated mesh, so the asset it
        // names is live.
        let asset = InstanceAsset(&instance.asset);
        let targets = BTreeSet::from([target]);
        let meta = PresentationOpMeta::new(sequence);
        if let Some(mut descriptor) = controller.detached.take() {
            // Its target was recreated: create the same projection on the new
            // target, then update it below if the state has since moved on.
            let revision = descriptor.controller.revision;
            descriptor.target = target;
            let op = data
                .animation_projector
                .create_from_descriptor(&asset, &targets, descriptor, meta)
                .map_err(|diagnostic| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_PROJECTION",
                        diagnostic.message,
                    )
                })?;
            controller.projected = true;
            controller.last_target = Some(target);
            controller.last_revision = Some(revision);
            let mut frame = PresentationFrameDiff::new();
            frame.ops.push(op);
            push_presentation_frame(staged, frame);
            return self.flush_animation_controller(controller_handle);
        }
        let op = if controller.projected {
            data.animation_projector
                .update_for_state(&asset, &targets, &state, meta)
        } else {
            data.animation_projector.create_for_state(
                &asset,
                &targets,
                AnimationProjectionTarget {
                    target,
                    identity: instance.identity.clone(),
                    tick_duration_millis: controller.tick_duration_millis,
                },
                &state,
                meta,
            )
        }
        .map_err(|diagnostic| {
            CsharpEngineServicesError::new("CSHARP_ANIMATION_PROJECTION", diagnostic.message)
        })?;
        controller.projected = true;
        controller.last_target = Some(target);
        controller.last_revision = Some(state.revision);
        let mut frame = PresentationFrameDiff::new();
        frame.ops.push(op);
        push_presentation_frame(staged, frame);
        Ok(())
    }

    fn flush_all_animations(&mut self) -> Result<(), CsharpEngineServicesError> {
        let (direct, controllers) = {
            let staged = self.staged.as_mut().ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CALL",
                    "animation service was called outside a product call",
                )
            })?;
            let state = &mut *staged.state;
            // Direct playback goes out again only to a new renderer object:
            // one created since the last flush. A command waiting for its
            // object is sent once that object is created.
            let created = state.projector.take_created_objects();
            (
                created
                    .iter()
                    .filter_map(|object| state.animation_objects.get(object))
                    .copied()
                    .filter(|handle| state.animation_instances[handle].direct_playback.is_some())
                    .collect::<Vec<_>>(),
                state
                    .animation_controllers
                    .keys()
                    .copied()
                    .collect::<Vec<_>>(),
            )
        };
        for instance in direct {
            self.flush_direct_playback(instance, None)?;
        }
        for controller in controllers {
            self.flush_animation_controller(controller)?;
        }
        Ok(())
    }

    fn read_animation_controller(
        &mut self,
        handle: NativeAnimationControllerHandle,
    ) -> Result<NativeAnimationControllerReadout, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CALL",
                "animation service was called outside a product call",
            )
        })?;
        let controller = staged
            .state
            .animation_controllers
            .get(&handle.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_CONTROLLER",
                    "animation controller is not live",
                )
            })?;
        let instance = staged
            .state
            .animation_instances
            .get(&controller.instance)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_INSTANCE",
                    "animation controller instance is not live",
                )
            })?;
        let graph = staged
            .state
            .animation_graphs
            .get(&controller.graph)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_ANIMATION_GRAPH",
                    "animation controller graph is not live",
                )
            })?;
        let state = controller
            .service
            .state(instance.object_id)
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_CONTROLLER", error.to_string())
            })?;
        let mesh = instance_mesh(&staged.state.render_resources, instance);
        let index = |values: &[String], value: &str| {
            values
                .iter()
                .position(|candidate| candidate == value)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(u32::MAX)
        };
        let clip_index = |clip: &str| {
            mesh.and_then(|mesh| mesh_clip_ids(mesh).position(|candidate| candidate == clip))
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(u32::MAX)
        };
        let (from, to, elapsed, duration) = state
            .transition
            .as_ref()
            .map(|transition| {
                (
                    index(&graph.state_order, &transition.from_state_id),
                    index(&graph.state_order, &transition.to_state_id),
                    transition.elapsed_ticks,
                    transition.duration_ticks,
                )
            })
            .unwrap_or((u32::MAX, u32::MAX, 0, 0));
        let moment = match state.transition_fact.as_ref().map(|fact| fact.moment) {
            Some(AnimationTransitionFactMoment::Started) => {
                NativeAnimationTransitionMoment::Started
            }
            Some(AnimationTransitionFactMoment::Completed) => {
                NativeAnimationTransitionMoment::Completed
            }
            None => NativeAnimationTransitionMoment::None,
        };
        Ok(NativeAnimationControllerReadout {
            state_index: index(&graph.state_order, &state.current_state_id),
            clip_a_index: clip_index(&state.motion.clip_a),
            clip_b_index: state
                .motion
                .clip_b
                .as_deref()
                .map(clip_index)
                .unwrap_or(u32::MAX),
            blend_weight_milli: state.motion.blend_weight_milli,
            speed_milli: state.motion.speed_milli,
            revision: state.revision,
            controller_tick: state.controller_tick,
            transition_from_state_index: from,
            transition_to_state_index: to,
            transition_elapsed_ticks: elapsed,
            transition_duration_ticks: duration,
            transition_moment: moment,
        })
    }

    fn read_animation(&mut self) -> Result<NativeAnimationReadout, CsharpEngineServicesError> {
        let staged = self.staged.as_ref().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_CALL",
                "animation service was called outside a product call",
            )
        })?;
        Ok(NativeAnimationReadout {
            admitted_meshes: u32::try_from(staged.state.render_resources.animated_meshes().count())
                .unwrap_or(u32::MAX),
            admitted_clip_packs: u32::try_from(staged.state.render_resources.clip_pack_count())
                .unwrap_or(u32::MAX),
            retained_clip_pack_associations: u32::try_from(
                staged
                    .state
                    .render_resources
                    .animated_meshes()
                    .filter(|mesh| mesh.runtime_format == AnimatedMeshRuntimeFormat::Glb)
                    .map(|mesh| mesh.clip_packs.len())
                    .sum::<usize>(),
            )
            .unwrap_or(u32::MAX),
            retained_instances: u32::try_from(staged.state.animation_instances.len())
                .unwrap_or(u32::MAX),
            retained_graphs: u32::try_from(staged.state.animation_graphs.len()).unwrap_or(u32::MAX),
            retained_controllers: u32::try_from(staged.state.animation_controllers.len())
                .unwrap_or(u32::MAX),
            pending_playback_commands: u32::try_from(
                staged
                    .state
                    .animation_instances
                    .values()
                    .filter(|instance| instance.pending_playback)
                    .count(),
            )
            .unwrap_or(u32::MAX),
        })
    }

    /// Empties the retained object set, as an empty snapshot does, so that
    /// product shutdown may dispose what it showed in any order. Ghost plates
    /// go first, as their sources must outlive them.
    pub(crate) fn retire_snapshot(&mut self) -> Result<(), CsharpEngineServicesError> {
        let ghosts: Vec<u64> = self
            .staged_ref()?
            .state
            .ghost_plates
            .keys()
            .copied()
            .collect();
        for handle in ghosts {
            self.presentation_destroy_ghost_plate(NativeGhostPlatePresentationHandle {
                value: handle,
            })?;
            self.staged_mut()?.state.retired_ghost_plates.insert(handle);
        }
        self.stage_changes(&[], None, &BTreeMap::new())
    }

    /// Makes the given facts the complete retained object set. A snapshot
    /// cannot name joints, so each object keeps its attachment.
    unsafe fn stage_snapshot(
        &mut self,
        facts: *const NativeAppearanceFact,
        fact_count: usize,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the callback is synchronous and the pointer/length pair came from C#.
        let facts = unsafe { borrowed_slice(facts, fact_count, "appearance facts") }?;
        let projector = &self.staged_ref()?.state.projector;
        let joints: BTreeMap<u64, String> = facts
            .iter()
            .filter_map(|fact| {
                let joint = projector.object_joint(fact.object_id)?;
                Some((fact.object_id, joint.to_owned()))
            })
            .collect();
        let attachments = joints
            .iter()
            .map(|(object, joint)| (*object, joint.as_str()))
            .collect();
        self.stage_changes(facts, None, &attachments)
    }

    /// Applies changed objects, removals and joint attachments to the
    /// retained scene. With no removal list the facts are the complete object
    /// set. Only the named objects are examined.
    fn stage_changes(
        &mut self,
        facts: &[NativeAppearanceFact],
        removals: Option<&[u64]>,
        attachments: &BTreeMap<u64, &str>,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let state: &mut RuntimeAppearanceData = &mut staged.state;
        // A fact naming a released (or never made) appearance goes to the
        // projector under the name that handle had, which it does not hold:
        // a new object is left out, a retained one keeps what it showed, and
        // the call warns once per object (`CSHARP_APPEARANCE_MISSING_REFERENCE`).
        // Handles are never reused, so the name is never a later appearance's.
        // One lookup per fact; the names of misses are made after.
        let mut misses = Vec::new();
        let mut owned = Vec::with_capacity(facts.len());
        for (index, fact) in facts.iter().enumerate() {
            let appearance = match state.appearances.get(&fact.appearance.value) {
                Some(identity) => identity.as_str(),
                None => {
                    misses.push(index);
                    ""
                }
            };
            owned.push(RuntimeAppearanceFact {
                object_id: fact.object_id,
                parent_object_id: fact.has_parent_object.then_some(fact.parent_object_id),
                appearance,
                transform: product_transform(fact.transform, "CSHARP_APPEARANCE_TRANSFORM")?,
                visible: fact.visible,
                layer: native_render_layer(fact.layer)?,
                shadow_casting: match fact.shadow_casting {
                    NativeShadowCasting::Cast => ShadowCasting::Cast,
                    NativeShadowCasting::None => ShadowCasting::None,
                },
                joint: attachments.get(&fact.object_id).copied(),
            });
        }
        let released: Vec<String> = misses
            .iter()
            .map(|index| appearance_identity(facts[*index].appearance.value))
            .collect();
        for (index, name) in misses.iter().zip(&released) {
            owned[*index].appearance = name;
        }
        let fact_ids: BTreeSet<u64> = owned.iter().map(|fact| fact.object_id).collect();
        for child in attachments.keys() {
            if !fact_ids.contains(child) {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_JOINT_ATTACHMENT",
                    format!("attachment child object {child} is not among the changed objects"),
                ));
            }
        }

        // A ghost plate's source must stay: its presentation is captured and
        // recaptured from the source node.
        for ghost in state.ghost_plates.values() {
            let source = ghost.source_object_id;
            let kept = fact_ids.contains(&source)
                || removals.is_some_and(|removals| !removals.contains(&source))
                    && state.projector.object_appearance(source).is_some();
            if !kept {
                return Err(CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_SNAPSHOT_ORDER",
                    "dispose ghost plate presentations before removing their source object",
                ));
            }
        }

        // Parented lights follow their parent in and out of the scene. A light
        // waits exactly while its parent is out of the published scene, so
        // only parents this change publishes or removes change their lights.
        let lights_of = |parent: &u64| {
            state
                .parented_lights
                .get(parent)
                .into_iter()
                .flatten()
                .copied()
        };
        let mut light_puts = Vec::new();
        let mut shown = Vec::new();
        for handle in fact_ids.iter().flat_map(lights_of) {
            if state.pending_lights.contains(&handle) {
                light_puts.push(state.lights[&handle].clone());
                shown.push(handle);
            }
        }
        let removed: BTreeSet<u64> = match removals {
            Some(removals) => removals.iter().copied().collect(),
            None => state.parented_lights.keys().copied().collect(),
        };
        let mut light_removals = Vec::new();
        let mut hidden = Vec::new();
        for handle in removed
            .iter()
            .filter(|parent| !fact_ids.contains(parent))
            .flat_map(lights_of)
        {
            if !state.pending_lights.contains(&handle) {
                light_removals.push(state.lights[&handle].light_id);
                hidden.push(handle);
            }
        }
        let projected =
            state
                .projector
                .change_with_lights(&owned, removals, &light_puts, &light_removals);
        let frame = projected.map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_VISUAL_SNAPSHOT", format!("{error:?}"))
        })?;
        // A light whose parent was left out (its fact named a released
        // appearance) waits with it.
        let state = &mut staged.state;
        for handle in shown {
            let parent = state.lights[&handle].parent_object_id;
            if parent.is_none_or(|parent| state.projector.object_handle(parent).is_some()) {
                state.pending_lights.remove(&handle);
            }
        }
        state.pending_lights.extend(hidden);
        if release_unshown_appearances(state) {
            reap_retired_character_materials(state);
            release_unowned_internal_resources(state);
            staged.reconcile_resources = true;
        }
        detach_retargeted_controllers(staged)?;
        push_extra_frame(staged, frame);
        self.flush_all_animations()?;
        Ok(())
    }

    /// Publishes the call's resource releases and any appearance changes
    /// still pending in the projector.
    fn reconcile_resources_now(&mut self) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_mut()?;
        let frame = staged.state.projector.reconcile().map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_RESOURCE_RELEASE", format!("{error:?}"))
        })?;
        detach_retargeted_controllers(staged)?;
        push_extra_frame(staged, frame);
        self.flush_all_animations()
    }
}

/// The one animated asset an animation projection names, resolved from its
/// instance.
struct InstanceAsset<'a>(&'a str);

impl render_presentation::PresentationAssetLookup for InstanceAsset<'_> {
    fn presentation_asset_kind(&self, id: &str) -> Option<RenderAssetKind> {
        (id == self.0).then_some(RenderAssetKind::AnimatedMesh)
    }
}

fn native_presentation_billboard_anchor(value: NativePresentationAnchor) -> BillboardAnchor {
    match value.kind {
        NativePresentationAnchorKind::World => BillboardAnchor::World {
            position: native_vec3_array(value.position),
        },
        NativePresentationAnchorKind::EntityAttached => BillboardAnchor::EntityAttached {
            entity: value.entity,
            offset: native_vec3_array(value.offset),
        },
    }
}

fn native_presentation_particle_anchor(value: NativePresentationAnchor) -> ParticleAnchor {
    match value.kind {
        NativePresentationAnchorKind::World => ParticleAnchor::World {
            position: native_vec3_array(value.position),
        },
        NativePresentationAnchorKind::EntityAttached => ParticleAnchor::EntityAttached {
            entity: value.entity,
            offset: native_vec3_array(value.offset),
        },
    }
}

fn billboard_operation_handle(operation: &BillboardProjectionOp) -> Option<BillboardHandle> {
    match operation {
        BillboardProjectionOp::Create { handle, .. }
        | BillboardProjectionOp::Update { handle, .. }
        | BillboardProjectionOp::Destroy { handle } => Some(*handle),
    }
}

fn particle_operation_handle(operation: &ParticleProjectionOp) -> Option<ParticleEmitterHandle> {
    match operation {
        ParticleProjectionOp::Emit { .. } => None,
        ParticleProjectionOp::Create { handle, .. }
        | ParticleProjectionOp::Update { handle, .. }
        | ParticleProjectionOp::Destroy { handle } => Some(*handle),
    }
}

fn native_presentation_text(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<String, CsharpEngineServicesError> {
    Ok(unsafe { borrowed_utf8(value.bytes, value.len, field)? }.to_owned())
}

fn native_presentation_optional_text(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<Option<String>, CsharpEngineServicesError> {
    if value.len == 0 {
        return Ok(None);
    }
    native_presentation_text(value, field).map(Some)
}

fn native_presentation_localized_text(
    localization_key: NativeUtf8Slice,
    fallback_text: NativeUtf8Slice,
    field: &'static str,
) -> Result<render_presentation::BillboardLocalizedText, CsharpEngineServicesError> {
    Ok(render_presentation::BillboardLocalizedText {
        localization_key: native_presentation_text(localization_key, field)?,
        fallback_text: native_presentation_text(fallback_text, field)?,
    })
}

fn native_presentation_billboard_layout(
    value: NativePresentationBillboardLayout,
) -> BillboardLayoutPolicy {
    BillboardLayoutPolicy {
        priority: value.priority,
        sizing: match value.sizing {
            NativePresentationBillboardLayoutSizing::ConstantPixels => {
                BillboardLayoutSizing::ConstantPixels
            }
            NativePresentationBillboardLayoutSizing::DistanceScaled => {
                BillboardLayoutSizing::DistanceScaled {
                    reference_distance: value.reference_distance,
                    min_scale: value.minimum_scale,
                    max_scale: value.maximum_scale,
                }
            }
        },
        safe_area: BillboardSafeArea {
            top_pixels: value.safe_area.top_pixels,
            right_pixels: value.safe_area.right_pixels,
            bottom_pixels: value.safe_area.bottom_pixels,
            left_pixels: value.safe_area.left_pixels,
        },
        edge_behavior: match value.edge_behavior {
            NativePresentationBillboardEdgeBehavior::Clamp => BillboardEdgeBehavior::Clamp,
            NativePresentationBillboardEdgeBehavior::Cull => BillboardEdgeBehavior::Cull,
        },
        overlap_behavior: match value.overlap_behavior {
            NativePresentationBillboardOverlapBehavior::Stack => BillboardOverlapBehavior::Stack,
            NativePresentationBillboardOverlapBehavior::Suppress => {
                BillboardOverlapBehavior::Suppress
            }
        },
    }
}

fn native_billboard_diagnostic_code(
    value: BillboardProjectionDiagnosticCode,
) -> NativePresentationDiagnosticCode {
    match value {
        BillboardProjectionDiagnosticCode::InvalidDescriptor => {
            NativePresentationDiagnosticCode::InvalidDescriptor
        }
        BillboardProjectionDiagnosticCode::AssetMissing => {
            NativePresentationDiagnosticCode::AssetMissing
        }
        BillboardProjectionDiagnosticCode::AssetKindMismatch => {
            NativePresentationDiagnosticCode::AssetKindMismatch
        }
        BillboardProjectionDiagnosticCode::UnknownHandle => {
            NativePresentationDiagnosticCode::UnknownHandle
        }
        BillboardProjectionDiagnosticCode::AnchorMissing => {
            NativePresentationDiagnosticCode::AnchorMissing
        }
        BillboardProjectionDiagnosticCode::UnavailableHost => {
            NativePresentationDiagnosticCode::UnavailableHost
        }
        BillboardProjectionDiagnosticCode::FontLoadFailed => {
            NativePresentationDiagnosticCode::FontLoadFailed
        }
        BillboardProjectionDiagnosticCode::IconLoadFailed => {
            NativePresentationDiagnosticCode::IconOrSpriteLoadFailed
        }
        BillboardProjectionDiagnosticCode::HostFailure => {
            NativePresentationDiagnosticCode::HostFailure
        }
    }
}

fn native_particle_diagnostic_code(
    value: ParticleProjectionDiagnosticCode,
) -> NativePresentationDiagnosticCode {
    match value {
        ParticleProjectionDiagnosticCode::InvalidDescriptor => {
            NativePresentationDiagnosticCode::InvalidDescriptor
        }
        ParticleProjectionDiagnosticCode::AssetMissing => {
            NativePresentationDiagnosticCode::AssetMissing
        }
        ParticleProjectionDiagnosticCode::AssetKindMismatch => {
            NativePresentationDiagnosticCode::AssetKindMismatch
        }
        ParticleProjectionDiagnosticCode::DuplicateSignal => {
            NativePresentationDiagnosticCode::DuplicateSignal
        }
        ParticleProjectionDiagnosticCode::UnknownHandle => {
            NativePresentationDiagnosticCode::UnknownHandle
        }
        ParticleProjectionDiagnosticCode::AnchorMissing => {
            NativePresentationDiagnosticCode::AnchorMissing
        }
        ParticleProjectionDiagnosticCode::BudgetExceeded => {
            NativePresentationDiagnosticCode::BudgetExceeded
        }
        ParticleProjectionDiagnosticCode::UnavailableHost => {
            NativePresentationDiagnosticCode::UnavailableHost
        }
        ParticleProjectionDiagnosticCode::SpriteLoadFailed => {
            NativePresentationDiagnosticCode::IconOrSpriteLoadFailed
        }
        ParticleProjectionDiagnosticCode::HostFailure => {
            NativePresentationDiagnosticCode::HostFailure
        }
    }
}

/// The primary animated mesh an animated appearance draws.
fn animated_mesh_asset(
    resources: &RenderResourceRegistry,
    resource: u64,
) -> Result<&AnimatedMeshAsset, CsharpEngineServicesError> {
    let resource = resources.resource(resource)?;
    if resource.kind() != CsharpRenderResourceKind::AnimatedMesh {
        return Err(CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_RESOURCE_KIND",
            "animated mesh appearance requires an admitted primary animated GLB resource",
        ));
    }
    resource.animated_mesh().ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_ANIMATION_RESOURCE_KIND",
            "animated mesh appearance requires an admitted animated GLB resource",
        )
    })
}

/// The animated mesh an instance plays. Its appearance holds it, released
/// or not, for as long as an object shows it.
fn instance_mesh<'a>(
    resources: &'a RenderResourceRegistry,
    instance: &AnimationInstance,
) -> Option<&'a AnimatedMeshAsset> {
    resources.get(instance.resource)?.animated_mesh()
}

/// Every clip an animated mesh plays: its own, then its clip packs'.
fn mesh_clip_ids(mesh: &AnimatedMeshAsset) -> impl Iterator<Item = &str> {
    mesh_clips(mesh).map(|(_, clip)| clip.id.as_str())
}

/// Every clip an animated mesh plays with its clip pack: 0 for its own,
/// then each pack's from 1, in association order (`ReadClips`).
pub(crate) fn mesh_clips(
    mesh: &AnimatedMeshAsset,
) -> impl Iterator<Item = (u32, &AnimationClipDescriptor)> {
    mesh.clips.iter().map(|clip| (0, clip)).chain(
        mesh.clip_packs
            .iter()
            .enumerate()
            .flat_map(|(pack, clips)| clips.clips.iter().map(move |clip| (pack as u32 + 1, clip))),
    )
}

fn command_clip(command: &AnimatedMeshPlaybackCommand) -> Option<&str> {
    match command {
        AnimatedMeshPlaybackCommand::Play { clip, .. }
        | AnimatedMeshPlaybackCommand::Sample { clip, .. } => Some(clip),
        AnimatedMeshPlaybackCommand::Stop { .. }
        | AnimatedMeshPlaybackCommand::SamplePose { .. }
        | AnimatedMeshPlaybackCommand::Pause
        | AnimatedMeshPlaybackCommand::Resume => None,
    }
}

/// A product transform where it enters the render path: every component
/// finite. A non-finite one would reach the renderer's aggregates (a run's
/// culling bounds, the indirect light bricks it marks), not only its own
/// object. Any finite value is admitted; a zero rotation draws as the
/// identity (render-wgpu `convert::rotation`).
pub(crate) fn product_transform(
    value: NativeTransform,
    code: &'static str,
) -> Result<Transform, CsharpEngineServicesError> {
    let transform = Transform {
        translation: [
            value.translation.x,
            value.translation.y,
            value.translation.z,
        ],
        rotation: [
            value.rotation.x,
            value.rotation.y,
            value.rotation.z,
            value.rotation.w,
        ],
        scale: [value.scale.x, value.scale.y, value.scale.z],
    };
    if !transform
        .translation
        .iter()
        .chain(&transform.rotation)
        .chain(&transform.scale)
        .all(|value| value.is_finite())
    {
        return Err(CsharpEngineServicesError::new(
            code,
            "a transform's translation, rotation and scale must be finite",
        ));
    }
    Ok(transform)
}

fn native_render_layer(value: NativeRenderLayer) -> Result<RenderLayer, CsharpEngineServicesError> {
    match value {
        NativeRenderLayer::Scene => Ok(RenderLayer::Scene),
        NativeRenderLayer::Debug => Ok(RenderLayer::Debug),
        NativeRenderLayer::Ui => Ok(RenderLayer::Ui),
        NativeRenderLayer::Viewmodel => Ok(RenderLayer::Viewmodel),
        NativeRenderLayer::Backdrop => Ok(RenderLayer::Backdrop),
    }
}

/// A projected controller whose target left the published snapshot cannot
fn runtime_material_id(handle: u64) -> String {
    format!("material/csharp-{handle}")
}

/// Projects changed lights. A refused change leaves the retained lights unchanged.
fn project_light_change(
    staged: &mut RuntimeAppearanceCall,
    facts: &[RuntimeLightFact],
    removals: &[u64],
) -> Result<(), CsharpEngineServicesError> {
    let frame = staged
        .state
        .projector
        .apply_lights(facts, removals)
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_LIGHT_PROJECTION", format!("{error:?}"))
        })?;
    push_extra_frame(staged, frame);
    Ok(())
}

/// Makes `fact` the light under `handle`, replacing the live light under
/// `previous` (the same handle for an update). A light whose parent object is
/// not in the published scene waits, unprojected, for a snapshot that
/// publishes it; a refused change leaves the lights as they were.
fn set_light(
    staged: &mut RuntimeAppearanceCall,
    previous: Option<u64>,
    handle: u64,
    fact: RuntimeLightFact,
) -> Result<(), CsharpEngineServicesError> {
    let state = &staged.state;
    let ready = fact
        .parent_object_id
        .is_none_or(|parent| state.projector.object_handle(parent).is_some());
    // A shown previous light leaves the scene when the replacement waits or
    // takes another logical id; otherwise the replacement updates it.
    let removals: Vec<u64> = previous
        .filter(|previous| !state.pending_lights.contains(previous))
        .and_then(|previous| state.lights.get(&previous))
        .map(|shown| shown.light_id)
        .filter(|id| !ready || *id != fact.light_id)
        .into_iter()
        .collect();
    // The descriptor was validated on entry, so a waiting light cannot fail
    // the publish that shows it.
    let puts = if ready {
        std::slice::from_ref(&fact)
    } else {
        &[]
    };
    if !puts.is_empty() || !removals.is_empty() {
        project_light_change(staged, puts, &removals)?;
    }
    let state = &mut staged.state;
    if let Some(previous) = previous {
        if let Some(shown) = state.lights.remove(&previous) {
            state.light_owners.remove(&shown.light_id);
            state.unindex_light_parent(previous, &shown);
        }
        state.pending_lights.remove(&previous);
    }
    if !ready {
        state.pending_lights.insert(handle);
    }
    if let Some(parent) = fact.parent_object_id {
        state
            .parented_lights
            .entry(parent)
            .or_default()
            .insert(handle);
    }
    state.light_owners.insert(fact.light_id, handle);
    state.lights.insert(handle, fact);
    Ok(())
}

/// Detaches every projected animation controller whose target the projector
/// has just removed, recreated or given another appearance. Its Destroy goes
/// out before the graphics frame that removes the old target, and it keeps
/// its descriptor: the next flush that finds the target recreates it there.
fn detach_retargeted_controllers(
    staged: &mut RuntimeAppearanceCall,
) -> Result<(), CsharpEngineServicesError> {
    let data: &mut RuntimeAppearanceData = &mut staged.state;
    let mut frame = PresentationFrameDiff::new();
    for controller in data.animation_controllers.values_mut() {
        if !controller.projected {
            continue;
        }
        let Some(instance) = data.animation_instances.get(&controller.instance) else {
            continue;
        };
        if instance_target(&data.projector, instance) == controller.last_target {
            continue;
        }
        let (op, descriptor) = data
            .animation_projector
            .detach_entity(
                instance.object_id,
                PresentationOpMeta::new(staged.presentation_frames),
            )
            .map_err(|diagnostic| {
                CsharpEngineServicesError::new("CSHARP_ANIMATION_PROJECTION", diagnostic.message)
            })?;
        frame.ops.push(op);
        controller.projected = false;
        controller.last_target = None;
        controller.last_revision = None;
        controller.detached = Some(descriptor);
    }
    if !frame.ops.is_empty() {
        push_presentation_frame(staged, frame);
    }
    Ok(())
}

/// The renderer node an animation instance animates: its object, while the
/// object shows the instance's appearance, released or not.
fn instance_target(
    projector: &RuntimeAppearanceProjector,
    instance: &AnimationInstance,
) -> Option<RenderHandle> {
    (projector.object_appearance(instance.object_id) == Some(instance.appearance_name.as_str()))
        .then(|| projector.object_handle(instance.object_id))
        .flatten()
}

/// Whether `op` gives the renderer something it has not drawn: a new
/// object, or a mesh for one. It can draw with pipelines not made yet,
/// which the renderer makes on its workers, so the call that stages it is a
/// preparation batch, as one that defers a resource is.
pub(crate) fn draws_anew(op: &RenderDiff) -> bool {
    matches!(
        op,
        RenderDiff::Create { .. }
            | RenderDiff::CreateStaticMeshInstance { .. }
            | RenderDiff::CreateAnimatedMeshInstance { .. }
            | RenderDiff::CreateScatterPatch { .. }
            | RenderDiff::ReplaceMeshPayload { .. }
            | RenderDiff::DefineStaticMesh { .. }
    )
}

pub(crate) fn push_extra_frame(
    staged: &mut RuntimeAppearanceCall,
    frame: render_model::RenderFrameDiff,
) {
    let now = staged.clock.0;
    staged.state.poses.observe_frame(&frame, now);
    staged.state.parts_rigs.observe_frame(&frame);
    // Joined here, as the product's call stages it, so the batch reads
    // back within the call; the frames other services stage join as the
    // call settles (`EngineServiceSet::settle_call`).
    if frame.ops.iter().any(draws_anew) {
        staged.join_preparation_batch();
    }
    staged
        .outputs
        .push(RuntimeAppearanceCallOutput::Frame(frame));
}

fn push_presentation_frame(staged: &mut RuntimeAppearanceCall, frame: PresentationFrameDiff) {
    let now = staged.clock.0;
    staged.state.poses.observe_presentation(&frame, now);
    staged.presentation_frames = staged.presentation_frames.saturating_add(1);
    staged
        .outputs
        .push(RuntimeAppearanceCallOutput::Presentation(frame));
}

fn runtime_light_fact(
    request: NativeLightRequest,
) -> Result<(RuntimeLightFact, Option<String>), CsharpEngineServicesError> {
    let (light, perceived) = native_light_descriptor(request.descriptor)?;
    let fact = RuntimeLightFact {
        light_id: request.logical_id,
        parent_object_id: request
            .has_parent_object
            .then_some(request.parent_object_id),
        light,
    };
    Ok((fact, perceived))
}

fn native_light_readout(fact: &RuntimeLightFact) -> NativeLightReadout {
    let (
        kind,
        color,
        intensity,
        enabled,
        position,
        direction,
        range,
        decay,
        outer_angle_radians,
        penumbra,
        shadow_intent,
        ground_color,
    ) = match &fact.light {
        LightDescriptor::Ambient {
            color,
            intensity,
            enabled,
            range,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Ambient,
            *color,
            *intensity,
            *enabled,
            [0.0; 3],
            [0.0; 3],
            *range,
            0.0,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Hemisphere {
            color,
            ground_color,
            intensity,
            enabled,
        } => (
            NativeLightKind::Hemisphere,
            *color,
            *intensity,
            *enabled,
            [0.0; 3],
            [0.0; 3],
            None,
            0.0,
            0.0,
            0.0,
            LightShadowIntent::Disabled,
            *ground_color,
        ),
        LightDescriptor::Directional {
            color,
            intensity,
            enabled,
            direction,
            range,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Directional,
            *color,
            *intensity,
            *enabled,
            [0.0; 3],
            *direction,
            *range,
            0.0,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Point {
            color,
            intensity,
            enabled,
            position,
            range,
            decay,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Point,
            *color,
            *intensity,
            *enabled,
            *position,
            [0.0; 3],
            *range,
            *decay,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Spot {
            color,
            intensity,
            enabled,
            position,
            direction,
            range,
            decay,
            outer_angle_radians,
            penumbra,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Spot,
            *color,
            *intensity,
            *enabled,
            *position,
            *direction,
            *range,
            *decay,
            *outer_angle_radians,
            *penumbra,
            *shadow_intent,
            [0.0; 3],
        ),
    };
    let shadow = fact.light.shadow_settings();
    NativeLightReadout {
        logical_id: fact.light_id,
        has_parent_object: fact.parent_object_id.is_some(),
        parent_object_id: fact.parent_object_id.unwrap_or_default(),
        descriptor: NativeLightDescriptor {
            kind,
            color: NativeVec3 {
                x: color[0],
                y: color[1],
                z: color[2],
            },
            intensity,
            enabled,
            position: NativeVec3 {
                x: position[0],
                y: position[1],
                z: position[2],
            },
            direction: NativeVec3 {
                x: direction[0],
                y: direction[1],
                z: direction[2],
            },
            has_range: range.is_some(),
            range: range.unwrap_or_default(),
            decay,
            outer_angle_radians,
            penumbra,
            shadow_intent: match shadow_intent {
                LightShadowIntent::Disabled => NativeLightShadowIntent::Disabled,
                LightShadowIntent::Requested => NativeLightShadowIntent::Requested,
            },
            shadow_resolution: shadow.resolution,
            shadow_priority: shadow.priority,
            shadow_soft: shadow.soft,
            ground_color: NativeVec3 {
                x: ground_color[0],
                y: ground_color[1],
                z: ground_color[2],
            },
        },
    }
}

fn reset_sprite_playback(playback: &mut RuntimeSpritePlayback, state: NativeSpritePlaybackState) {
    playback.state = state;
    playback.frame_index = 0;
    playback.elapsed_in_frame_seconds = 0.0;
    playback.cycle = 0;
}

fn sprite_playback_state_after_selection(
    state: NativeSpritePlaybackState,
) -> NativeSpritePlaybackState {
    match state {
        NativeSpritePlaybackState::Completed => NativeSpritePlaybackState::Paused,
        state => state,
    }
}

fn sprite_playback_readout(playback: &RuntimeSpritePlayback) -> NativeSpritePlaybackReadout {
    NativeSpritePlaybackReadout {
        frame_id: playback.frames[playback.frame_index].frame_id,
        frame_index: playback.frame_index as u32,
        state: playback.state,
        elapsed_in_frame_seconds: playback.elapsed_in_frame_seconds,
        cycle: playback.cycle,
        revision: playback.revision,
        completed: playback.state == NativeSpritePlaybackState::Completed,
    }
}

fn append_sprite_playback_markers(
    playback: &mut RuntimeSpritePlayback,
    crossings: &mut Vec<NativeSpritePlaybackMarkerCrossing>,
) -> Result<(), CsharpEngineServicesError> {
    for marker in playback
        .markers
        .iter()
        .filter(|marker| marker.frame_index as usize == playback.frame_index)
    {
        let sequence = playback.next_crossing_sequence;
        playback.next_crossing_sequence = sequence + 1;
        crossings.push(NativeSpritePlaybackMarkerCrossing {
            marker_id: marker.marker_id,
            frame_id: playback.frames[playback.frame_index].frame_id,
            frame_index: playback.frame_index as u32,
            cycle: playback.cycle,
            crossing_sequence: sequence,
        });
    }
    Ok(())
}

/// The frame at `elapsed_seconds`, not negative; past every frame (an
/// infinite time), the last.
fn sample_sprite_playback_at(
    playback: &RuntimeSpritePlayback,
    elapsed_seconds: f64,
) -> NativeSpritePlaybackSample {
    let total = playback
        .frames
        .iter()
        .map(|frame| frame.duration_seconds)
        .sum::<f64>();
    let (mut remaining, cycle, completed) = match playback.loop_mode {
        NativeSpritePlaybackLoopMode::OneShot if elapsed_seconds >= total => {
            (elapsed_seconds, 0, true)
        }
        NativeSpritePlaybackLoopMode::OneShot => (elapsed_seconds, 0, false),
        // Past `u64::MAX` cycles the count saturates.
        NativeSpritePlaybackLoopMode::Loop => (
            elapsed_seconds % total,
            (elapsed_seconds / total).floor() as u64,
            false,
        ),
    };
    if !completed {
        for (frame_index, frame) in playback.frames.iter().enumerate() {
            if remaining < frame.duration_seconds {
                return NativeSpritePlaybackSample {
                    frame_id: frame.frame_id,
                    frame_index: frame_index as u32,
                    elapsed_in_frame_seconds: remaining,
                    cycle,
                    completed,
                };
            }
            remaining -= frame.duration_seconds;
        }
    }
    let frame_index = playback.frames.len() - 1;
    NativeSpritePlaybackSample {
        frame_id: playback.frames[frame_index].frame_id,
        frame_index: frame_index as u32,
        elapsed_in_frame_seconds: playback.frames[frame_index].duration_seconds,
        cycle,
        completed,
    }
}

pub(crate) fn create(
    catalog: RuntimeAppearanceCatalog,
    content_resources: impl Into<crate::StagedContent>,
) -> RuntimeAppearanceBridge {
    RuntimeAppearanceBridge::new(catalog, content_resources)
}

pub(crate) unsafe extern "C" fn open_render_resource(
    context: *mut c_void,
    request: *const NativeRenderResourceRequest,
    result: *mut NativeRenderResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.open_resource(unsafe { &*request }) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn destroy_render_resource(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_resource(resource))
    })
}

pub(crate) unsafe extern "C" fn create_primitive_appearance(
    context: *mut c_void,
    request: NativePrimitiveAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| bridge.create_primitive(request))
    })
}

pub(crate) unsafe extern "C" fn replace_primitive_appearance(
    context: *mut c_void,
    request: NativePrimitiveAppearanceReplaceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| bridge.replace_primitive(request))
    })
}

pub(crate) unsafe extern "C" fn create_mesh_appearance(
    context: *mut c_void,
    resource: NativeMeshResourceHandle,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| {
            bridge.create_mesh_appearance(resource)
        })
    })
}

pub(crate) unsafe extern "C" fn destroy_mesh_resource(
    context: *mut c_void,
    resource: NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_mesh_resource(resource))
    })
}

pub(crate) unsafe extern "C" fn create_static_mesh_appearance(
    context: *mut c_void,
    request: *const NativeStaticMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        appearance_result(context, result, |bridge| unsafe {
            bridge.create_static_mesh(&*request)
        })
    })
}

pub(crate) unsafe extern "C" fn create_static_mesh_from_content_appearance(
    context: *mut c_void,
    request: *const NativeStaticMeshContentAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        appearance_result(context, result, |bridge| {
            bridge.create_static_mesh_from_content(unsafe { &*request })
        })
    })
}

pub(crate) unsafe extern "C" fn replace_static_mesh_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    request: *const NativeStaticMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        appearance_result(context, result, |bridge| unsafe {
            let request = &*request;
            bridge.destroy_appearance(appearance)?;
            bridge.create_static_mesh(request)
        })
    })
}

pub(crate) unsafe extern "C" fn replace_static_mesh_from_content_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    request: *const NativeStaticMeshContentAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        appearance_result(context, result, |bridge| {
            let request = unsafe { &*request };
            bridge.destroy_appearance(appearance)?;
            bridge.create_static_mesh_from_content(request)
        })
    })
}

pub(crate) unsafe extern "C" fn update_static_mesh_materials(
    context: *mut c_void,
    request: *const NativeStaticMeshMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        appearance_void(context, |bridge| unsafe {
            bridge.update_static_mesh_materials(&*request)
        })
    })
}

pub(crate) unsafe extern "C" fn update_static_mesh_material_factors(
    context: *mut c_void,
    request: *const NativeStaticMeshMaterialFactorsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        appearance_void(context, |bridge| unsafe {
            bridge.update_static_mesh_material_factors(&*request)
        })
    })
}

pub(crate) unsafe extern "C" fn create_sprite_appearance(
    context: *mut c_void,
    request: NativeSpriteAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| bridge.create_sprite(request))
    })
}

pub(crate) unsafe extern "C" fn replace_sprite_appearance(
    context: *mut c_void,
    request: NativeSpriteAppearanceReplaceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| bridge.replace_sprite(request))
    })
}

pub(crate) unsafe extern "C" fn create_sprite_atlas(
    context: *mut c_void,
    request: *const NativeSpriteAtlasCreateRequest,
    result: *mut NativeSpriteAtlasHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        sprite_atlas_result(context, result, |bridge| unsafe {
            bridge.create_sprite_atlas(&*request)
        })
    })
}

pub(crate) unsafe extern "C" fn destroy_sprite_atlas(
    context: *mut c_void,
    atlas: NativeSpriteAtlasHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_sprite_atlas(atlas))
    })
}

pub(crate) unsafe extern "C" fn create_sprite_batch(
    context: *mut c_void,
    request: *const NativeSpriteBatchRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        appearance_result(context, result, |bridge| unsafe {
            bridge.create_sprite_batch(&*request)
        })
    })
}

pub(crate) unsafe extern "C" fn create_sprite_from_atlas(
    context: *mut c_void,
    request: NativeSpriteFromAtlasRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| {
            bridge.create_sprite_from_atlas(request)
        })
    })
}

pub(crate) unsafe extern "C" fn replace_sprite_from_atlas(
    context: *mut c_void,
    request: NativeSpriteFromAtlasReplaceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_result(context, result, |bridge| {
            bridge.replace_sprite_from_atlas(request)
        })
    })
}

pub(crate) unsafe extern "C" fn set_sprite_frame(
    context: *mut c_void,
    request: NativeSpriteFrameUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.set_sprite_frame(request))
    })
}

pub(crate) unsafe extern "C" fn set_sprite_viewport(
    context: *mut c_void,
    request: NativeSpriteViewportUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.set_sprite_viewport(request))
    })
}

pub(crate) unsafe extern "C" fn set_sprite_emission(
    context: *mut c_void,
    request: NativeSpriteEmissionUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.set_sprite_emission(request))
    })
}

pub(crate) unsafe extern "C" fn read_sprite(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    result: *mut NativeSpriteReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.read_sprite(appearance) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn create_sprite_playback(
    context: *mut c_void,
    request: *const NativeSpritePlaybackCreateRequest,
    result: *mut NativeSpritePlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match unsafe { bridge.create_sprite_playback(&*request) } {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn destroy_sprite_playback(
    context: *mut c_void,
    playback: NativeSpritePlaybackHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_sprite_playback(playback))
    })
}

pub(crate) unsafe extern "C" fn control_sprite_playback(
    context: *mut c_void,
    request: NativeSpritePlaybackControlRequest,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.control_sprite_playback(request) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn select_sprite_playback_frame(
    context: *mut c_void,
    request: NativeSpritePlaybackFrameSelectionRequest,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.select_sprite_playback_frame(request) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn advance_sprite_playback(
    context: *mut c_void,
    request: *const NativeSpritePlaybackAdvanceRequest,
    result: *mut NativeSpritePlaybackAdvanceResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.advance_sprite_playback(unsafe { *request }) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn sample_sprite_playback(
    context: *mut c_void,
    request: NativeSpritePlaybackSampleRequest,
    result: *mut NativeSpritePlaybackSample,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.sample_sprite_playback(request) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn read_sprite_playback(
    context: *mut c_void,
    playback: NativeSpritePlaybackHandle,
    result: *mut NativeSpritePlaybackReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.read_sprite_playback(playback) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn destroy_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_appearance(appearance))
    })
}

pub(crate) unsafe extern "C" fn create_light(
    context: *mut c_void,
    request: NativeLightRequest,
    result: *mut NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        light_result(context, result, |bridge| bridge.create_light(request))
    })
}

pub(crate) unsafe extern "C" fn update_light(
    context: *mut c_void,
    request: NativeLightUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.update_light(request))
    })
}

pub(crate) unsafe extern "C" fn replace_light(
    context: *mut c_void,
    request: NativeLightUpdateRequest,
    result: *mut NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        light_result(context, result, |bridge| bridge.replace_light(request))
    })
}

pub(crate) unsafe extern "C" fn destroy_light(
    context: *mut c_void,
    light: NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_light(light))
    })
}

pub(crate) unsafe extern "C" fn read_light(
    context: *mut c_void,
    light: NativeLightHandle,
    result: *mut NativeLightReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        match bridge.read_light(light) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn create_material(
    context: *mut c_void,
    request: NativeMaterialRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        material_result(context, result, |bridge| bridge.create_material(request))
    })
}

pub(crate) unsafe extern "C" fn create_terrain_layer_material(
    context: *mut c_void,
    request: *const NativeTerrainLayerMaterialRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        let request = unsafe { *request };
        material_result(context, result, |bridge| {
            bridge.create_terrain_layer_material(request)
        })
    })
}

pub(crate) unsafe extern "C" fn create_authored_material(
    context: *mut c_void,
    request: *const NativeAuthoredMaterialAppearanceRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() || result.is_null() {
            return 0;
        }
        let request = unsafe { *request };
        let material_id = match unsafe {
            borrowed_utf8(
                request.material_id.bytes,
                request.material_id.len,
                "authored material id",
            )
        } {
            Ok(material_id) => material_id,
            Err(error) => {
                unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() }.operation_error =
                    Some(error);
                return 0;
            }
        };
        material_result(context, result, |bridge| {
            bridge.create_authored_material(request, material_id)
        })
    })
}

pub(crate) unsafe extern "C" fn update_material(
    context: *mut c_void,
    request: NativeMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.update_material(request))
    })
}

pub(crate) unsafe extern "C" fn replace_material(
    context: *mut c_void,
    request: NativeMaterialUpdateRequest,
    result: *mut NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        material_result(context, result, |bridge| bridge.replace_material(request))
    })
}

pub(crate) unsafe extern "C" fn destroy_material(
    context: *mut c_void,
    material: NativeMaterialHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        appearance_void(context, |bridge| bridge.destroy_material(material))
    })
}

fn appearance_result(
    context: *mut c_void,
    result: *mut NativeAppearanceHandle,
    action: impl FnOnce(
        &mut RuntimeAppearanceBridge,
    ) -> Result<NativeAppearanceHandle, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

fn light_result(
    context: *mut c_void,
    result: *mut NativeLightHandle,
    action: impl FnOnce(
        &mut RuntimeAppearanceBridge,
    ) -> Result<NativeLightHandle, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

fn material_result(
    context: *mut c_void,
    result: *mut NativeMaterialHandle,
    action: impl FnOnce(
        &mut RuntimeAppearanceBridge,
    ) -> Result<NativeMaterialHandle, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

fn sprite_atlas_result(
    context: *mut c_void,
    result: *mut NativeSpriteAtlasHandle,
    action: impl FnOnce(
        &mut RuntimeAppearanceBridge,
    ) -> Result<NativeSpriteAtlasHandle, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

pub(crate) fn appearance_void(
    context: *mut c_void,
    action: impl FnOnce(&mut RuntimeAppearanceBridge) -> Result<(), CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(()) => ABI_OK,
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn publish_appearance_snapshot(
    context: *mut c_void,
    facts: *const NativeAppearanceFact,
    fact_count: usize,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() {
            return 0;
        }
        // SAFETY: context points at a box retained by `CsharpProductRuntime`.
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        // SAFETY: callback inputs are copied/validated before this method returns.
        match unsafe { bridge.stage_snapshot(facts, fact_count) } {
            Ok(()) => ABI_OK,
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn read_presentation(
    context: *mut c_void,
    result: *mut NativePresentationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        let state = bridge
            .staged
            .as_ref()
            .map(|call| &call.state)
            .unwrap_or(&bridge.state);
        let count = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        unsafe {
            *result = NativePresentationReadout {
                retained_object_count: count(state.projector.retained_objects()),
                appearance_count: count(state.appearances.len()),
                material_count: count(state.materials.len()),
                resource_count: count(state.render_resources.len() + state.generated_meshes.len()),
            };
        }
        ABI_OK
    })
}

pub(crate) unsafe extern "C" fn read_resource_preparation(
    context: *mut c_void,
    result: *mut csharp_engine_abi::NativeResourcePreparationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &*context.cast::<RuntimeAppearanceBridge>() };
        unsafe { *result = bridge.resource_preparation() };
        ABI_OK
    })
}

pub(crate) fn animation_result<T: Copy>(
    context: *mut c_void,
    result: *mut T,
    action: impl FnOnce(&mut RuntimeAppearanceBridge) -> Result<T, CsharpEngineServicesError>,
) -> i32 {
    if context.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    match action(bridge) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_error = Some(error);
            0
        }
    }
}

fn animation_void(
    context: *mut c_void,
    action: impl FnOnce(&mut RuntimeAppearanceBridge) -> Result<(), CsharpEngineServicesError>,
) -> i32 {
    appearance_void(context, action)
}

pub(crate) unsafe extern "C" fn open_animated_mesh(
    context: *mut c_void,
    request: *const NativeAnimatedMeshResourceRequest,
    result: *mut NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.open_animated_mesh(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn open_animation_clip_pack(
    context: *mut c_void,
    request: *const NativeAnimationClipPackResourceRequest,
    result: *mut NativeRenderResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.open_animation_clip_pack(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn associate_animation_clip_pack(
    context: *mut c_void,
    request: *const NativeAnimationClipPackAssociationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.associate_animation_clip_pack(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn associate_animation_clip_pack_by_joint_names(
    context: *mut c_void,
    request: *const NativeAnimationClipPackAssociationRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.associate_clip_pack(unsafe { &*request }, AnimationClipPackBinding::JointNames)
        })
    })
}
pub(crate) unsafe extern "C" fn fit_animation_clip_translation(
    context: *mut c_void,
    request: *const NativeAnimationClipTranslationFitRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.fit_animation_clip_translation(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_splat_appearance(
    context: *mut c_void,
    request: *const NativeSplatAppearanceRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_splat_appearance(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_splat_group_tint(
    context: *mut c_void,
    request: *const NativeSplatGroupTintRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_splat_group_tint(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_splat_color_set(
    context: *mut c_void,
    request: *const NativeSplatColorSetRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_splat_color_set(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_instance_parameter(
    context: *mut c_void,
    request: *const NativeInstanceParameterRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_instance_parameter(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn create_animated_mesh_appearance(
    context: *mut c_void,
    request: *const NativeAnimatedMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.create_animated_mesh_appearance(unsafe { *request })
        })
    })
}
pub(crate) unsafe extern "C" fn replace_animated_mesh_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    request: *const NativeAnimatedMeshAppearanceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.replace_animated_mesh_appearance(appearance, unsafe { *request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_mesh_inspection(
    context: *mut c_void,
    request: *const NativeAnimatedMeshInspectionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| unsafe {
            bridge.set_mesh_inspection(&*request)
        })
    })
}
/// The projector identity and embedded material slots of a live animated
/// mesh appearance; `purpose` names the request in the refusal.
fn animated_appearance_slots(
    staged: &RuntimeAppearanceCall,
    appearance: NativeAppearanceHandle,
    purpose: &str,
) -> Result<(String, BTreeSet<u16>), CsharpEngineServicesError> {
    let identity = staged
        .state
        .appearances
        .get(&appearance.value)
        .cloned()
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_APPEARANCE_HANDLE",
                "appearance handle is not live",
            )
        })?;
    let resource_handle = staged
        .state
        .animated_appearances
        .get(&appearance.value)
        .copied()
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATED_MESH_APPEARANCE",
                format!("{purpose} require a live animated mesh appearance"),
            )
        })?;
    let embedded_slots = staged
        .state
        .render_resources
        .get(resource_handle)
        .and_then(CsharpRenderResource::animated_mesh)
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_ANIMATION_RESOURCE_KIND",
                "animated appearance no longer has its admitted mesh resource",
            )
        })?
        .embedded_material_slots
        .iter()
        .map(|binding| binding.slot)
        .collect();
    Ok((identity, embedded_slots))
}

pub(crate) unsafe extern "C" fn update_animated_mesh_materials(
    context: *mut c_void,
    request: *const NativeAnimatedMeshMaterialUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| unsafe {
            bridge.update_animated_mesh_materials(&*request)
        })
    })
}
pub(crate) unsafe extern "C" fn update_animated_mesh_material_factors(
    context: *mut c_void,
    request: *const NativeAnimatedMeshMaterialFactorsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| unsafe {
            bridge.update_animated_mesh_material_factors(&*request)
        })
    })
}
pub(crate) unsafe extern "C" fn destroy_animated_mesh_appearance(
    context: *mut c_void,
    appearance: NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_void(context, |bridge| bridge.destroy_appearance(appearance))
    })
}
pub(crate) unsafe extern "C" fn create_animation_instance(
    context: *mut c_void,
    request: *const NativeAnimationInstanceRequest,
    result: *mut NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.create_animation_instance(unsafe { *request })
        })
    })
}
pub(crate) unsafe extern "C" fn destroy_animation_instance(
    context: *mut c_void,
    value: NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_void(context, |bridge| bridge.destroy_animation_instance(value))
    })
}
pub(crate) unsafe extern "C" fn replace_animation_instance(
    context: *mut c_void,
    prior: NativeAnimationInstanceHandle,
    request: *const NativeAnimationInstanceRequest,
    result: *mut NativeAnimationInstanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.replace_animation_instance(prior, unsafe { *request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_animation_playback(
    context: *mut c_void,
    request: *const NativeAnimationPlaybackRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_animation_playback(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn create_animation_graph(
    context: *mut c_void,
    request: *const NativeAnimationGraphCreateRequest,
    result: *mut NativeAnimationGraphHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.create_animation_graph(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn destroy_animation_graph(
    context: *mut c_void,
    value: NativeAnimationGraphHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_void(context, |bridge| bridge.destroy_animation_graph(value))
    })
}
pub(crate) unsafe extern "C" fn define_animation_parameter(
    context: *mut c_void,
    request: *const NativeAnimationParameterDefinitionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.define_animation_parameter(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn define_animation_state(
    context: *mut c_void,
    request: *const NativeAnimationStateDefinitionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.define_animation_state(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn define_animation_transition(
    context: *mut c_void,
    request: *const NativeAnimationTransitionDefinitionRequest,
    result: *mut NativeAnimationTransitionHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.define_animation_transition(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn define_animation_condition(
    context: *mut c_void,
    request: *const NativeAnimationConditionDefinitionRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.define_animation_condition(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn create_animation_controller(
    context: *mut c_void,
    request: *const NativeAnimationControllerCreateRequest,
    result: *mut NativeAnimationControllerHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_result(context, result, |bridge| {
            bridge.create_animation_controller(unsafe { *request })
        })
    })
}
pub(crate) unsafe extern "C" fn destroy_animation_controller(
    context: *mut c_void,
    value: NativeAnimationControllerHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_void(context, |bridge| bridge.destroy_animation_controller(value))
    })
}
pub(crate) unsafe extern "C" fn set_animation_float(
    context: *mut c_void,
    request: *const NativeAnimationSetFloatRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_animation_float(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn set_animation_bool(
    context: *mut c_void,
    request: *const NativeAnimationSetBoolRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.set_animation_bool(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn fire_animation_trigger(
    context: *mut c_void,
    request: *const NativeAnimationFireTriggerRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| {
            bridge.fire_animation_trigger(unsafe { &*request })
        })
    })
}
pub(crate) unsafe extern "C" fn tick_animation(
    context: *mut c_void,
    request: *const NativeAnimationTickRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        animation_void(context, |bridge| bridge.tick_animation(unsafe { *request }))
    })
}
pub(crate) unsafe extern "C" fn read_animation_controller(
    context: *mut c_void,
    value: NativeAnimationControllerHandle,
    result: *mut NativeAnimationControllerReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_result(context, result, |bridge| {
            bridge.read_animation_controller(value)
        })
    })
}
pub(crate) unsafe extern "C" fn read_animation(
    context: *mut c_void,
    result: *mut NativeAnimationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_result(context, result, RuntimeAppearanceBridge::read_animation)
    })
}

pub(crate) unsafe extern "C" fn read_animation_realization(
    context: *mut c_void,
    result: *mut NativeAnimationRealizationResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_result(context, result, |bridge| {
            bridge.read_animation_realization()
        })
    })
}
pub(crate) fn animation_api(bridge: &mut RuntimeAppearanceBridge) -> NativeAnimationApi {
    NativeAnimationApi {
        context: (bridge as *mut RuntimeAppearanceBridge).cast(),
        read_mesh_info: read_animated_mesh_info,
        read_clips: read_animation_clips,
        read_joints: animation_pose::read_animation_joints,
        open_animated_mesh,
        open_animated_mesh_from_content,
        open_animation_clip_pack_from_content,
        open_animation_clip_pack,
        associate_animation_clip_pack,
        associate_animation_clip_pack_by_joint_names,
        fit_animation_clip_translation,
        create_animated_mesh_appearance,
        replace_animated_mesh_appearance,
        set_mesh_inspection,
        set_splat_appearance,
        set_splat_group_tint,
        set_splat_color_set,
        set_instance_parameter,
        update_animated_mesh_materials,
        update_animated_mesh_material_factors,
        destroy_appearance: destroy_animated_mesh_appearance,
        create_instance: create_animation_instance,
        destroy_instance: destroy_animation_instance,
        replace_instance: replace_animation_instance,
        set_playback: set_animation_playback,
        set_pose: animation_pose::set_animation_pose,
        set_layers: animation_pose::set_animation_layers,
        create_graph: create_animation_graph,
        destroy_graph: destroy_animation_graph,
        define_parameter: define_animation_parameter,
        define_state: define_animation_state,
        define_transition: define_animation_transition,
        define_condition: define_animation_condition,
        create_controller: create_animation_controller,
        destroy_controller: destroy_animation_controller,
        set_float: set_animation_float,
        set_bool: set_animation_bool,
        fire_trigger: fire_animation_trigger,
        tick: tick_animation,
        read_controller: read_animation_controller,
        read: read_animation,
        read_realization: read_animation_realization,
        read_joint_pose: animation_pose::read_animation_joint_pose,
        sample_joint_pose: animation_pose::sample_animation_joint_pose,
        sample_model_joint_pose: animation_pose::sample_animation_model_joint_pose,
        query_model_surface: model_surface::query_model_surface,
        cast_model_rays: model_surface::cast_model_rays,
        read_morph_targets: animation_pose::read_animation_morph_targets,
        set_morph_weights: animation_pose::set_animation_morph_weights,
    }
}

fn animation_feedback_text(value: &str) -> NativeAnimationFeedbackText {
    let bytes = value.as_bytes();
    debug_assert!(
        bytes.len() <= 96,
        "ProductHost ingress bounds inline animation text"
    );
    let mut out = NativeAnimationFeedbackText::default();
    let length = bytes.len();
    out.len = length as u32;
    out.bytes[..length].copy_from_slice(&bytes[..length]);
    out
}
fn animation_realization_receipt(
    fact_id: u64,
    fact: &AnimationRealizationFact,
) -> NativeAnimationRealizationFact {
    let mut out = NativeAnimationRealizationFact {
        fact_id,
        ..Default::default()
    };
    match fact {
        AnimationRealizationFact::Playback {
            object_id,
            generation,
            sequence,
            status,
            clip,
            sampled_millis,
        } => {
            out.kind = NativeAnimationRealizationFactKind::PlaybackObservation;
            out.object_id = *object_id;
            out.generation = *generation;
            out.has_object_id = true;
            out.has_generation = true;
            out.sequence = *sequence;
            out.status = animation_feedback_text(status);
            out.clip = animation_feedback_text(clip.as_deref().unwrap_or(""));
            out.has_sampled_millis = sampled_millis.is_some();
            out.sampled_millis = sampled_millis.unwrap_or(0);
        }
        AnimationRealizationFact::MeshInspection {
            object_id,
            generation,
            request,
            bounds_min,
            bounds_max,
            has_bounds,
            voxel_normal_meshes,
        } => {
            out.kind = NativeAnimationRealizationFactKind::MeshInspection;
            out.object_id = *object_id;
            out.generation = *generation;
            out.has_object_id = true;
            out.has_generation = true;
            out.bounds_request = *request;
            out.bounds_min = NativeVec3 {
                x: bounds_min[0],
                y: bounds_min[1],
                z: bounds_min[2],
            };
            out.bounds_max = NativeVec3 {
                x: bounds_max[0],
                y: bounds_max[1],
                z: bounds_max[2],
            };
            out.has_bounds = *has_bounds;
            out.voxel_normal_meshes = *voxel_normal_meshes;
        }
        AnimationRealizationFact::NaturalCompletion {
            object_id,
            generation,
            clip,
        } => {
            out.kind = NativeAnimationRealizationFactKind::NaturalCompletion;
            out.object_id = *object_id;
            out.generation = *generation;
            out.has_object_id = true;
            out.has_generation = true;
            out.clip = animation_feedback_text(clip);
        }
        AnimationRealizationFact::Diagnostic {
            object_id,
            generation,
            code,
            sequence,
        } => {
            out.kind = NativeAnimationRealizationFactKind::Diagnostic;
            out.object_id = object_id.unwrap_or(0);
            out.generation = generation.unwrap_or(0);
            out.has_object_id = object_id.is_some();
            out.has_generation = generation.is_some();
            out.sequence = *sequence;
            out.diagnostic_code = animation_feedback_text(code);
        }
        AnimationRealizationFact::Stopped {
            object_id,
            generation,
            sequence,
            reason,
        } => {
            out.kind = NativeAnimationRealizationFactKind::Stopped;
            out.object_id = *object_id;
            out.generation = *generation;
            out.has_object_id = true;
            out.has_generation = true;
            out.sequence = *sequence;
            out.reason = animation_feedback_text(reason);
        }
    };
    out
}

fn borrowed_request_utf8(
    value: NativeUtf8Slice,
    field: &'static str,
) -> Result<String, CsharpEngineServicesError> {
    unsafe { borrowed_utf8(value.bytes, value.len, field) }.map(str::to_owned)
}

fn native_vec2(value: NativeVec2) -> [f32; 2] {
    [value.x, value.y]
}

/// A material request's billboard shading, when it has one.
fn billboard_descriptor(
    value: NativeMaterialBillboard,
) -> Option<render_model::MaterialBillboardDescriptor> {
    use render_model::MaterialBillboardLighting as Lighting;
    let lighting = match value.lighting {
        NativeBillboardLighting::None => return None,
        NativeBillboardLighting::Flat => Lighting::Flat,
        NativeBillboardLighting::Dome => Lighting::Dome,
        NativeBillboardLighting::NormalMap => Lighting::NormalMap,
        NativeBillboardLighting::Height => Lighting::Height,
        NativeBillboardLighting::ColorHeight => Lighting::ColorHeight,
    };
    Some(render_model::MaterialBillboardDescriptor {
        lighting,
        normal_strength: value.normal_strength,
        normal_bias: value.normal_bias,
        size: [value.size.x, value.size.y],
        frame: [
            value.frame_min.x,
            value.frame_min.y,
            value.frame_max.x,
            value.frame_max.y,
        ],
        whole_texels: value.whole_texels,
        heading: value.heading,
        authored_facing: value.authored_facing,
    })
}

fn native_vec3_array(value: NativeVec3) -> [f32; 3] {
    [value.x, value.y, value.z]
}

fn native_color(value: NativeColor) -> [f32; 4] {
    [value.r, value.g, value.b, value.a]
}

/// A product colour for a primitive or a mesh's own materials
/// (`render_model::valid_color`). Admitted here; the projection retains it
/// as it is.
/// A product colour: a non-finite channel is refused, as it persists in
/// temporal history and auto exposure; a negative channel or an alpha over
/// 1 is drawn as given, returned with whether to warn of it.
fn product_color(
    value: NativeColor,
    code: &'static str,
) -> Result<([f32; 4], bool), CsharpEngineServicesError> {
    let color = native_color(value);
    if !color.iter().all(|channel| channel.is_finite()) {
        return Err(CsharpEngineServicesError::new(
            code,
            "colour channels must be finite",
        ));
    }
    Ok((color, !render_model::valid_color(color)))
}

impl RuntimeAppearanceBridge {
    /// Warns, once a request that took it is applied, of a product colour
    /// drawn as given.
    fn warn_product_color(&mut self, code: &'static str, color: [f32; 4], perceived: bool) {
        if perceived {
            self.request_warnings.warn(code, || {
                format!("colour {color:?} is drawn as given: channels are not negative and alpha is 0 to 1")
            });
        }
    }
}

/// The warning for a sprite frame its atlas does not define.
fn missing_atlas_frame(frame: u32) -> (&'static str, String) {
    (
        "CSHARP_SPRITE_ATLAS_FRAME",
        format!("sprite frame {frame} is not defined by the atlas: the whole texture is drawn"),
    )
}

/// The warning for what a sprite's check perceived: its material's under the
/// material's code, the rest under `code`.
fn sprite_perceived(code: &'static str, error: SpriteError) -> (&'static str, String) {
    match error {
        SpriteError::Material(error) => (
            "CSHARP_SPRITE_MATERIAL",
            format!("sprite material is drawn as given: {error:?}"),
        ),
        error => (code, format!("sprite is drawn as given: {error:?}")),
    }
}

fn atlas_perceived(error: SpriteAtlasError) -> String {
    format!("sprite atlas frame is drawn as given: {error:?}")
}

fn native_ghost_plate_placement(
    value: NativeGhostPlatePlacement,
) -> Result<GhostPlatePlacement, CsharpEngineServicesError> {
    Ok(GhostPlatePlacement {
        transform: product_transform(value.transform, "CSHARP_GHOST_PLATE_TRANSFORM")?,
        width: value.width,
        height: value.height,
    })
}

fn native_ghost_plate_capture(value: NativeGhostPlateCaptureSettings) -> GhostPlateCaptureSettings {
    GhostPlateCaptureSettings {
        resolution: value.resolution,
        azimuth_degrees: value.azimuth_degrees,
        elevation_degrees: value.elevation_degrees,
        near: value.near,
        far: value.far,
        field_of_view_degrees: value.field_of_view_degrees,
        lighting: GhostPlateCaptureLighting {
            mode: match value.lighting.mode {
                NativeGhostPlateCaptureLightingMode::Scene => GhostPlateCaptureLightingMode::Scene,
                NativeGhostPlateCaptureLightingMode::Isolated => {
                    GhostPlateCaptureLightingMode::Isolated
                }
            },
            ambient_color: native_vec3_array(value.lighting.ambient_color),
            ambient_intensity: value.lighting.ambient_intensity,
            key_direction: native_vec3_array(value.lighting.key_direction),
            key_color: native_vec3_array(value.lighting.key_color),
            key_intensity: value.lighting.key_intensity,
            fill_direction: native_vec3_array(value.lighting.fill_direction),
            fill_color: native_vec3_array(value.lighting.fill_color),
            fill_intensity: value.lighting.fill_intensity,
        },
    }
}

fn native_ghost_plate_config(value: NativeGhostPlateConfig) -> GhostPlateConfig {
    GhostPlateConfig {
        depth_retention: value.depth_retention,
        anchor_policy: match value.anchor_policy {
            NativeGhostPlateAnchorPolicy::BoundsCenter => GhostPlateAnchorPolicy::BoundsCenter,
            NativeGhostPlateAnchorPolicy::BoundsNormalized => {
                GhostPlateAnchorPolicy::BoundsNormalized
            }
        },
        anchor_value: value.anchor_value,
        plate_mapping: match value.plate_mapping {
            NativeGhostPlateMapping::PlateLocked => GhostPlateMapping::PlateLocked,
            NativeGhostPlateMapping::ProjectiveSurface => GhostPlateMapping::ProjectiveSurface,
        },
        shell_mode: match value.shell_mode {
            NativeGhostPlateShellMode::WholeMesh => GhostPlateShellMode::WholeMesh,
            NativeGhostPlateShellMode::StrictSource => GhostPlateShellMode::StrictSource,
            NativeGhostPlateShellMode::RepairedSource => GhostPlateShellMode::RepairedSource,
        },
        shell_depth_epsilon: value.shell_depth_epsilon,
        sector_count: value.sector_count,
        sector_hysteresis_degrees: value.sector_hysteresis_degrees,
    }
}

fn ghost_plate_descriptor(
    presentation: &RuntimeGhostPlatePresentation,
    source: RenderHandle,
) -> GhostPlateDescriptor {
    GhostPlateDescriptor {
        source,
        captured_scene: None,
        placement: presentation.placement.clone(),
        capture: presentation.capture.clone(),
        config: presentation.config.clone(),
    }
}

fn native_ghost_plate_capture_readout(
    value: &GhostPlateCaptureSettings,
) -> NativeGhostPlateCaptureSettings {
    NativeGhostPlateCaptureSettings {
        resolution: value.resolution,
        azimuth_degrees: value.azimuth_degrees,
        elevation_degrees: value.elevation_degrees,
        near: value.near,
        far: value.far,
        field_of_view_degrees: value.field_of_view_degrees,
        lighting: NativeGhostPlateCaptureLighting {
            mode: match value.lighting.mode {
                GhostPlateCaptureLightingMode::Scene => NativeGhostPlateCaptureLightingMode::Scene,
                GhostPlateCaptureLightingMode::Isolated => {
                    NativeGhostPlateCaptureLightingMode::Isolated
                }
            },
            ambient_color: NativeVec3 {
                x: value.lighting.ambient_color[0],
                y: value.lighting.ambient_color[1],
                z: value.lighting.ambient_color[2],
            },
            ambient_intensity: value.lighting.ambient_intensity,
            key_direction: NativeVec3 {
                x: value.lighting.key_direction[0],
                y: value.lighting.key_direction[1],
                z: value.lighting.key_direction[2],
            },
            key_color: NativeVec3 {
                x: value.lighting.key_color[0],
                y: value.lighting.key_color[1],
                z: value.lighting.key_color[2],
            },
            key_intensity: value.lighting.key_intensity,
            fill_direction: NativeVec3 {
                x: value.lighting.fill_direction[0],
                y: value.lighting.fill_direction[1],
                z: value.lighting.fill_direction[2],
            },
            fill_color: NativeVec3 {
                x: value.lighting.fill_color[0],
                y: value.lighting.fill_color[1],
                z: value.lighting.fill_color[2],
            },
            fill_intensity: value.lighting.fill_intensity,
        },
    }
}

fn native_ghost_plate_config_readout(value: &GhostPlateConfig) -> NativeGhostPlateConfig {
    NativeGhostPlateConfig {
        depth_retention: value.depth_retention,
        anchor_policy: match value.anchor_policy {
            GhostPlateAnchorPolicy::BoundsCenter => NativeGhostPlateAnchorPolicy::BoundsCenter,
            GhostPlateAnchorPolicy::BoundsNormalized => {
                NativeGhostPlateAnchorPolicy::BoundsNormalized
            }
        },
        anchor_value: value.anchor_value,
        plate_mapping: match value.plate_mapping {
            GhostPlateMapping::PlateLocked => NativeGhostPlateMapping::PlateLocked,
            GhostPlateMapping::ProjectiveSurface => NativeGhostPlateMapping::ProjectiveSurface,
        },
        shell_mode: match value.shell_mode {
            GhostPlateShellMode::WholeMesh => NativeGhostPlateShellMode::WholeMesh,
            GhostPlateShellMode::StrictSource => NativeGhostPlateShellMode::StrictSource,
            GhostPlateShellMode::RepairedSource => NativeGhostPlateShellMode::RepairedSource,
        },
        shell_depth_epsilon: value.shell_depth_epsilon,
        sector_count: value.sector_count,
        sector_hysteresis_degrees: value.sector_hysteresis_degrees,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the descriptor maps the fixed copied C ABI sprite fields directly into Engine facts"
)]
fn sprite_instance_descriptor(
    asset: String,
    frame: u32,
    pivot: NativeVec2,
    size: NativeVec2,
    billboard: NativeBillboardMode,
    size_mode: NativeSpriteSizeMode,
    render_order: i32,
    depth: NativeSpriteDepthPolicy,
    tint: NativeColor,
    material: SpriteMaterialDescriptor,
) -> SpriteInstanceDescriptor {
    SpriteInstanceDescriptor {
        asset,
        frame,
        pivot: native_vec2(pivot),
        size: native_vec2(size),
        size_mode: match size_mode {
            NativeSpriteSizeMode::World => SpriteSizeMode::World,
            NativeSpriteSizeMode::Pixel => SpriteSizeMode::Pixel,
        },
        billboard: match billboard {
            NativeBillboardMode::None => BillboardMode::None,
            NativeBillboardMode::Spherical => BillboardMode::Spherical,
            NativeBillboardMode::Cylindrical => BillboardMode::Cylindrical,
            NativeBillboardMode::CylindricalView => BillboardMode::CylindricalView,
        },
        tint: native_color(tint),
        render_order,
        depth: match depth {
            NativeSpriteDepthPolicy::Default => SpriteDepthPolicy::Default,
            NativeSpriteDepthPolicy::DepthTestOff => SpriteDepthPolicy::DepthTestOff,
            NativeSpriteDepthPolicy::DepthWriteOff => SpriteDepthPolicy::DepthWriteOff,
        },
        layer: render_model::RenderLayer::Scene,
        viewport_placement: None,
        shading: match material.lighting {
            SpriteLightingMode::Unlit => SpriteShading::Unlit,
            _ => SpriteShading::Lit,
        },
        material,
        visible: true,
        transform: Transform::IDENTITY,
        attachment: SpriteAttachment::default(),
        metadata: RenderMetadata::default(),
    }
}

fn sprite_texture_descriptor(
    resource: &CsharpRenderResource,
    texture_id: String,
) -> Result<TextureDescriptor, CsharpEngineServicesError> {
    let mut texture = resource.texture().cloned().ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_SPRITE_TEXTURE",
            "sprite texture resource did not retain an admitted texture descriptor",
        )
    })?;
    // Admitted with the resource; only the catalog identity changes.
    texture.id = texture_id;
    Ok(texture)
}

fn render_material(id: String, color: NativeColor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        texture_transform: None,
        stochastic_tiling: None,
        terrain_layers: None,
        shader: None,
        id,
        color: native_color(color),
        texture: None,
        roughness: 1.0,
        metalness: 0.0,
        texture_tint: [1.0; 4],
        emission_color: [0.0; 3],
        emission_intensity: 0.0,
        uv_strategy: MaterialUvStrategy::Flat,
        alpha_mode: MaterialAlphaModeDescriptor::Opaque,
        double_sided: false,
        voxel_surface: None,
        normal_map: None,
        triplanar: None,
        emission_map: Default::default(),
        occlusion_map: Default::default(),
        unlit: false,
        flat_shading: false,
        keep_dry: false,
        sinks_under_snow: false,
        billboard: Default::default(),
        wind: None,
        water: None,
        translucent_shadow: false,
        screen_reflection: 0.0,
    }
}

fn resource_set(handles: impl IntoIterator<Item = u64>) -> BTreeSet<u64> {
    handles.into_iter().filter(|handle| *handle != 0).collect()
}

/// The resources a material built from `request` names, as
/// [`material_descriptor`] resolves them: create, update and replace hold
/// exactly these.
fn material_request_resources(request: &NativeMaterialRequest) -> BTreeSet<u64> {
    resource_set(
        [
            request.texture.value,
            request.normal_map.value,
            request.emission_map.value,
            request.occlusion_map.value,
            request.orm_map.value,
        ]
        .into_iter()
        .chain(material_shader_resources(request.shader))
        .chain(material_water_resources(request.water)),
    )
}

/// A product shader and its textures; none without a shader.
fn material_shader_resources(
    shader: csharp_engine_abi::NativeMaterialShader,
) -> impl Iterator<Item = u64> {
    let named = if shader.shader.value == 0 {
        [0; 3]
    } else {
        [
            shader.shader.value,
            shader.texture_a.value,
            shader.texture_b.value,
        ]
    };
    named.into_iter()
}

/// A water surface's foam and ripple textures; none at depth scale 0.
fn material_water_resources(water: NativeMaterialWater) -> impl Iterator<Item = u64> {
    let named = if water.depth_scale == 0.0 {
        [0; 2]
    } else {
        [water.foam_texture.value, water.ripple_texture.value]
    };
    named.into_iter()
}

/// A kind of retained Engine object that holds renderer resources.
#[derive(Clone, Copy)]
enum Holder {
    Appearance,
    Material,
    SpriteAtlas,
    AnimationGraph,
    AnimationClipPack,
    Billboard,
    Emitter,
    PartsRig,
    CharacterBody,
}

/// The resources each holder of one kind holds.
#[derive(Clone, Default)]
struct HeldResources(BTreeMap<u64, BTreeSet<u64>>);

impl HeldResources {
    fn get(&self, holder: u64) -> Option<&BTreeSet<u64>> {
        self.0.get(&holder)
    }

    fn holds(&self, handle: u64) -> bool {
        self.0.values().any(|resources| resources.contains(&handle))
    }
}

/// One more (`add`) or one fewer user of `key`.
fn count_user(users: &mut BTreeMap<u64, u32>, key: u64, add: bool) {
    if add {
        *users.entry(key).or_default() += 1;
    } else if let Some(count) = users.get_mut(&key) {
        *count -= 1;
        if *count == 0 {
            users.remove(&key);
        }
    }
}

impl RuntimeAppearanceData {
    /// `appearance` now binds exactly `materials`.
    fn bind_appearance_materials(&mut self, appearance: u64, materials: BTreeSet<u64>) {
        for material in &materials {
            count_user(&mut self.material_appearances, *material, true);
        }
        let previous = if materials.is_empty() {
            self.appearance_materials.remove(&appearance)
        } else {
            self.appearance_materials.insert(appearance, materials)
        };
        for material in previous.into_iter().flatten() {
            count_user(&mut self.material_appearances, material, false);
        }
    }

    fn held_resources(
        &mut self,
        holder: Holder,
    ) -> (&mut HeldResources, &mut RenderResourceRegistry) {
        let held = match holder {
            Holder::Appearance => &mut self.appearance_resources,
            Holder::Material => &mut self.material_resources,
            Holder::SpriteAtlas => &mut self.sprite_atlas_resources,
            Holder::AnimationGraph => &mut self.animation_graph_resources,
            Holder::AnimationClipPack => &mut self.animation_clip_pack_resources,
            Holder::Billboard => &mut self.billboard_resources,
            Holder::Emitter => &mut self.emitter_resources,
            Holder::PartsRig => &mut self.parts_rig_resources,
            Holder::CharacterBody => &mut self.character_body_resources,
        };
        (held, &mut self.render_resources)
    }

    /// `owner` now holds exactly `resources`. Every hold is counted in the
    /// registry, so releasing an owner never scans the others.
    fn set_held(&mut self, holder: Holder, owner: u64, resources: BTreeSet<u64>) {
        let (held, registry) = self.held_resources(holder);
        registry.hold(&resources);
        if let Some(previous) = held.0.insert(owner, resources) {
            registry.unhold(&previous);
        }
    }

    fn add_held(&mut self, holder: Holder, owner: u64, resource: u64) {
        let (held, registry) = self.held_resources(holder);
        if held.0.entry(owner).or_default().insert(resource) {
            registry.hold(&BTreeSet::from([resource]));
        }
    }

    fn release_held(&mut self, holder: Holder, owner: u64) {
        let (held, registry) = self.held_resources(holder);
        if let Some(previous) = held.0.remove(&owner) {
            registry.unhold(&previous);
        }
    }
}

/// The kind of live holder keeping a resource, for a refusal's message.
/// Lets go of what a released appearance held: its resources, materials and
/// mesh, and the catalog entries it synthesized itself. Inline/content
/// static meshes and legacy sprites synthesize renderer catalog entries per
/// appearance; once the owner is gone those entries must not become
/// invisible resource retainers. Other appearances added none, so they
/// leave the catalog alone.
fn release_appearance_holds(
    state: &mut RuntimeAppearanceState,
    appearance: u64,
    removed: Option<Appearance>,
) {
    state.release_held(Holder::Appearance, appearance);
    state.bind_appearance_materials(appearance, BTreeSet::new());
    if let Some(resource) = state.mesh_appearances.remove(&appearance) {
        count_user(&mut state.mesh_resource_appearances, resource, false);
    }
    match removed {
        Some(Appearance::StaticMesh { .. }) => {
            // Its synthesized materials are its mesh's slot materials.
            let resources = state.projector.resources_mut();
            if let Some(mesh) = resources
                .static_meshes
                .remove(&format!("mesh/native-{appearance}"))
            {
                let materials = format!("material/native-{appearance}-");
                for slot in &mesh.material_slots {
                    if slot.material.starts_with(&materials) {
                        resources.materials.remove(&slot.material);
                    }
                }
            }
        }
        Some(Appearance::Sprite { sprite })
            if sprite.asset == format!("sprite/native-{appearance}") =>
        {
            let resources = state.projector.resources_mut();
            resources
                .textures
                .remove(&format!("texture/native-{appearance}"));
            resources.sprite_atlases.remove(&sprite.asset);
        }
        _ => {}
    }
}

/// Lets go of what each appearance released while shown held, once no
/// published object shows it; whether any went. Empty in normal running.
fn release_unshown_appearances(state: &mut RuntimeAppearanceState) -> bool {
    if state.shown_released.is_empty() {
        return false;
    }
    let unshown: Vec<u64> = state
        .shown_released
        .iter()
        .filter(|(_, (identity, _))| state.projector.appearance_users(identity) == 0)
        .map(|(appearance, _)| *appearance)
        .collect();
    for appearance in &unshown {
        if let Some((_, removed)) = state.shown_released.remove(appearance) {
            release_appearance_holds(state, *appearance, removed);
        }
    }
    !unshown.is_empty()
}

fn resource_live_owner(state: &RuntimeAppearanceState, handle: u64) -> Option<&'static str> {
    if !state.render_resources.held(handle) {
        return None;
    }
    [
        (&state.appearance_resources, "appearance"),
        (&state.material_resources, "material"),
        (&state.sprite_atlas_resources, "sprite atlas"),
        (&state.animation_graph_resources, "animation graph"),
        (
            &state.animation_clip_pack_resources,
            "animation clip-pack association",
        ),
        (&state.billboard_resources, "billboard"),
        (&state.emitter_resources, "particle emitter"),
        (&state.parts_rig_resources, "parts rig"),
        (&state.character_body_resources, "character body"),
    ]
    .into_iter()
    .find_map(|(holders, owner)| holders.holds(handle).then_some(owner))
}

fn remove_resource(
    state: &mut RuntimeAppearanceState,
    handle: u64,
) -> Result<CsharpRenderResource, CsharpEngineServicesError> {
    let resource = state.render_resources.remove(handle)?;
    if let Some(texture) = resource.texture() {
        state.projector.resources_mut().textures.remove(&texture.id);
    }
    if let Some(animated) = resource.animated_mesh() {
        state
            .projector
            .resources_mut()
            .animated_meshes
            .remove(&animated.asset);
        state.animated_default_materials.remove(&handle);
        state.character_bodies.remove(&handle);
        state.release_held(Holder::CharacterBody, handle);
    }
    if let Some(shader) = resource.shader() {
        state.projector.resources_mut().shaders.remove(&shader.id);
    }
    state.release_held(Holder::AnimationClipPack, handle);
    Ok(resource)
}

/// Destroys retired character bundle materials once neither any live
/// appearance nor any live character body's default materials still use them;
/// their internal textures are then freed by
/// [`release_unowned_internal_resources`].
fn reap_retired_character_materials(state: &mut RuntimeAppearanceState) -> bool {
    if state.retired_character_materials.is_empty() {
        return false;
    }
    let unused: Vec<u64> = state
        .retired_character_materials
        .iter()
        .copied()
        .filter(|material| {
            !state.material_appearances.contains_key(material)
                && !state
                    .animated_default_materials
                    .values()
                    .any(|defaults| defaults.iter().any(|(_, m)| m == material))
        })
        .collect();
    if unused.is_empty() {
        return false;
    }
    for material in unused {
        state.retired_character_materials.remove(&material);
        if let Some(id) = state.materials.remove(&material) {
            state.projector.resources_mut().materials.remove(&id);
            state.release_held(Holder::Material, material);
        }
    }
    true
}

fn release_unowned_internal_resources(state: &mut RuntimeAppearanceState) -> bool {
    let mut released = false;
    while let Some(handle) = state.render_resources.take_unowned() {
        // The handle came from a monotonic internal slot that neither the
        // caller nor any retained holder still names.
        remove_resource(state, handle).expect("live internal resource slot");
        released = true;
    }
    released
}

/// The projector's name for the appearance a handle makes.
fn appearance_identity(handle: u64) -> String {
    format!("appearance/native-{handle}")
}

/// A release that went ahead while something still used what it released.
pub(crate) fn warn_released_in_use(
    sink: Option<&RuntimeDiagnosticsSink>,
    source: &str,
    code: &str,
    message: String,
) {
    if let Some(sink) = sink {
        // A warning must not fail the call it describes.
        let _ = sink.publish(runtime_diagnostics::RuntimeDiagnosticEvent::new(
            runtime_diagnostics::RuntimeDiagnosticSeverity::Warning,
            runtime_diagnostics::RuntimeDiagnosticDisposition::Accepted,
            source,
            code,
            message,
        ));
    }
}

/// A product material, with what it asked for outside its range: drawn as
/// given, for the caller to warn of.
fn material_descriptor(
    id: String,
    request: NativeMaterialRequest,
    resources: &RenderResourceRegistry,
) -> Result<(RenderMaterialDescriptor, Option<String>), CsharpEngineServicesError> {
    let texture = if request.texture.value == 0 {
        None
    } else {
        let resource = resources.get(request.texture.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_MATERIAL_TEXTURE", "unknown texture handle")
        })?;
        if resource.kind() != CsharpRenderResourceKind::Texture {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_TEXTURE",
                "material texture must be an admitted texture resource",
            ));
        }
        Some(resource.asset_identity().to_owned())
    };
    let normal_map = normal_map_descriptor(resources, request.normal_map, request.normal_scale)?;
    let emission_map = map_texture(
        resources,
        request.emission_map,
        false,
        "CSHARP_MATERIAL_EMISSION_MAP",
        "a material's emission map must be an admitted texture resource",
    )?
    .map(|texture| render_model::MaterialEmissionMapDescriptor { texture });
    let both_occlusion_maps = request.occlusion_map.value != 0 && request.orm_map.value != 0;
    let occlusion_strength = if request.occlusion_strength == 0.0 {
        1.0
    } else {
        request.occlusion_strength
    };
    let occlusion_map = map_texture(
        resources,
        request.occlusion_map,
        true,
        "CSHARP_MATERIAL_OCCLUSION_MAP",
        "a material's occlusion map must be a texture opened with TextureColorSpace.Linear",
    )?
    .map(|texture| render_model::MaterialOcclusionMapDescriptor {
        texture,
        strength: occlusion_strength,
        roughness_metalness: false,
    })
    .or(map_texture(
        resources,
        request.orm_map,
        true,
        "CSHARP_MATERIAL_ORM_MAP",
        "a material's ORM map must be a texture opened with TextureColorSpace.Linear",
    )?
    .map(|texture| {
        render_model::MaterialOcclusionMapDescriptor::occlusion_roughness_metalness(
            texture,
            occlusion_strength,
        )
    }));
    let descriptor = RenderMaterialDescriptor {
        texture_transform: texture_transform_descriptor(
            request.texture_scale,
            request.texture_offset,
        ),
        stochastic_tiling: (request.stochastic_tiling != 0.0).then_some(
            render_model::MaterialStochasticTilingDescriptor {
                contrast: request.stochastic_tiling,
            },
        ),
        terrain_layers: None,
        id,
        color: native_color(request.color),
        texture,
        roughness: request.roughness,
        metalness: request.metalness,
        texture_tint: native_color(request.texture_tint),
        emission_color: native_vec3_array(request.emission_color),
        emission_intensity: request.emission_intensity,
        uv_strategy: MaterialUvStrategy::Flat,
        alpha_mode: match request.alpha_mode {
            NativeMaterialAlphaMode::Opaque => MaterialAlphaModeDescriptor::Opaque,
            NativeMaterialAlphaMode::Mask => MaterialAlphaModeDescriptor::Mask {
                cutoff: request.alpha_cutoff,
            },
            NativeMaterialAlphaMode::Blend => MaterialAlphaModeDescriptor::Blend,
        },
        double_sided: request.double_sided,
        voxel_surface: None,
        normal_map,
        unlit: request.unlit,
        billboard: billboard_descriptor(request.billboard),
        flat_shading: request.flat_shading,
        keep_dry: request.keep_dry,
        sinks_under_snow: request.sinks_under_snow,
        wind: (request.wind_bend != 0.0 || request.wind_flutter != 0.0).then_some(
            render_model::MaterialWindDescriptor {
                bend: request.wind_bend,
                flutter: request.wind_flutter,
            },
        ),
        water: water_descriptor(resources, request.water, request.normal_scale)?,
        translucent_shadow: request.translucent_shadow,
        screen_reflection: request.screen_reflection,
        emission_map,
        occlusion_map,
        triplanar: triplanar_descriptor(request.triplanar_sharpness),
        shader: material_shader(resources, request.shader)?.map(|(shader, _)| shader),
    };
    let perceived = descriptor.validate().map_err(|error| {
        CsharpEngineServicesError::new("CSHARP_MATERIAL", format!("material is invalid: {error:?}"))
    })?;
    let perceived = perceived
        .map(|error| format!("material is drawn as given: {error:?}"))
        .or_else(|| {
            both_occlusion_maps.then(|| {
                "a material takes an occlusion map or an ORM map; it draws with the occlusion map"
                    .to_owned()
            })
        });
    Ok((descriptor, perceived))
}

/// The water surface a request asks for: none at depth scale 0. Its foam
/// texture is any texture; its ripple texture a normal map opened with a
/// linear colour space.
fn water_descriptor(
    resources: &RenderResourceRegistry,
    water: NativeMaterialWater,
    ripple_scale: f32,
) -> Result<Option<render_model::MaterialWaterDescriptor>, CsharpEngineServicesError> {
    if water.depth_scale == 0.0 {
        return Ok(None);
    }
    let foam_texture = if water.foam_texture.value == 0 {
        None
    } else {
        Some(
            resources
                .get(water.foam_texture.value)
                .and_then(CsharpRenderResource::texture)
                .map(|texture| texture.id.clone())
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_WATER",
                        "a water material's foam texture must be a texture resource",
                    )
                })?,
        )
    };
    let ripple_texture = normal_map_descriptor(resources, water.ripple_texture, 1.0)
        .map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_WATER",
                "a water material's ripple texture must be a texture opened with TextureColorSpace.Linear",
            )
        })?
        .map(|map| map.texture);
    Ok(Some(render_model::MaterialWaterDescriptor {
        shallow_color: [
            water.shallow_color.r,
            water.shallow_color.g,
            water.shallow_color.b,
        ],
        deep_color: [water.deep_color.r, water.deep_color.g, water.deep_color.b],
        depth_scale: water.depth_scale,
        shoreline_width: water.shoreline_width,
        foam_threshold: water.foam_threshold,
        foam_scroll: [water.foam_scroll.x, water.foam_scroll.y],
        normal_scroll_a: [water.normal_scroll_a.x, water.normal_scroll_a.y],
        normal_scroll_b: [water.normal_scroll_b.x, water.normal_scroll_b.y],
        wave_scale: water.wave_scale,
        foam_texture,
        ripple_texture,
        ripple_scale,
        absorption_color: [
            water.absorption_color.r,
            water.absorption_color.g,
            water.absorption_color.b,
        ],
        absorption_distance: water.absorption_distance,
        refraction: water.refraction,
    }))
}

fn authored_voxel_texture_version(surface: &VoxelSurfaceDescriptor) -> u32 {
    match &surface.mapping {
        VoxelSurfaceMappingDescriptor::Repeat {
            texture_version, ..
        }
        | VoxelSurfaceMappingDescriptor::Atlas {
            texture_version, ..
        } => *texture_version,
    }
}

fn retarget_voxel_surface(surface: &mut VoxelSurfaceDescriptor, texture_id: &str) {
    match &mut surface.mapping {
        VoxelSurfaceMappingDescriptor::Repeat { texture, .. }
        | VoxelSurfaceMappingDescriptor::Atlas { texture, .. } => {
            *texture = texture_id.to_owned();
        }
    }
}

/// A material map's texture (its retained asset identity), or none for
/// reference 0. `linear` requires a texture opened with a linear colour
/// space, as data maps are.
fn map_texture(
    resources: &RenderResourceRegistry,
    reference: NativeRenderResourceReference,
    linear: bool,
    code: &'static str,
    message: &'static str,
) -> Result<Option<String>, CsharpEngineServicesError> {
    if reference.value == 0 {
        return Ok(None);
    }
    let resource = resources
        .get(reference.value)
        .filter(|resource| {
            resource.texture().is_some_and(|texture| {
                !linear
                    || texture.payload.as_ref().is_some_and(|payload| {
                        payload.color_space == render_model::TextureColorSpace::Linear
                    })
            })
        })
        .ok_or_else(|| CsharpEngineServicesError::new(code, message))?;
    Ok(Some(resource.asset_identity().to_owned()))
}

/// A material's normal map: a texture opened as linear data, or none for
/// reference 0.
fn normal_map_descriptor(
    resources: &RenderResourceRegistry,
    reference: NativeRenderResourceReference,
    scale: f32,
) -> Result<Option<render_model::MaterialNormalMapDescriptor>, CsharpEngineServicesError> {
    if reference.value == 0 {
        return Ok(None);
    }
    let resource = resources
        .get(reference.value)
        .filter(|resource| {
            resource
                .texture()
                .and_then(|texture| texture.payload.as_ref())
                .is_some_and(|payload| {
                    payload.color_space == render_model::TextureColorSpace::Linear
                })
        })
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_NORMAL_MAP",
                "a material's normal map must be a texture opened with TextureColorSpace.Linear",
            )
        })?;
    Ok(Some(render_model::MaterialNormalMapDescriptor {
        texture: resource.asset_identity().to_owned(),
        scale,
    }))
}

/// A shader resource request's keywords: space separated, as a sorted set,
/// so one set opens one resource whatever its order.
///
/// # Safety
/// The slice must be valid for this call.
unsafe fn shader_keywords(
    keywords: csharp_engine_abi::NativeUtf8Slice,
) -> Result<Vec<String>, CsharpEngineServicesError> {
    if keywords.len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: the caller keeps the slice valid for this call.
    let text = unsafe { borrowed_utf8(keywords.bytes, keywords.len, "shader keywords")? };
    let mut keywords: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    keywords.sort();
    keywords.dedup();
    Ok(keywords)
}

/// A material's product shader and its definition, or none for handle 0.
fn material_shader(
    resources: &RenderResourceRegistry,
    request: csharp_engine_abi::NativeMaterialShader,
) -> Result<
    Option<(
        render_model::MaterialShaderDescriptor,
        render_model::ShaderDescriptor,
    )>,
    CsharpEngineServicesError,
> {
    if request.shader.value == 0 {
        return Ok(None);
    }
    let shader = resources
        .get(request.shader.value)
        .and_then(|resource| resource.shader())
        .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_MATERIAL_SHADER",
                "a material's shader must be a resource opened from a .wgsl file",
            )
        })?;
    let row = |value: csharp_engine_abi::NativeVec4| [value.x, value.y, value.z, value.w];
    let texture = |texture: csharp_engine_abi::NativeRenderResourceReference| {
        if texture.value == 0 {
            return Ok(None);
        }
        resources
            .get(texture.value)
            .and_then(CsharpRenderResource::texture)
            .map(|texture| Some(texture.id.clone()))
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_MATERIAL_SHADER",
                    "a material shader's textures must be texture resources",
                )
            })
    };
    let textures = [texture(request.texture_a)?, texture(request.texture_b)?];
    Ok(Some((
        render_model::MaterialShaderDescriptor {
            shader: shader.id.clone(),
            parameters: [
                row(request.parameter_0),
                row(request.parameter_1),
                row(request.parameter_2),
                row(request.parameter_3),
                row(request.parameter_4),
                row(request.parameter_5),
                row(request.parameter_6),
                row(request.parameter_7),
            ],
            textures,
            displacement_bound: request.displacement_bound,
            skinned: request.skinned,
        },
        shader,
    )))
}

/// Keep `shader` among the definitions published with the materials.
fn retain_shader_descriptor(
    shaders: &mut render_projection::ResourceList<render_model::ShaderDescriptor>,
    shader: render_model::ShaderDescriptor,
) {
    if !shaders.contains(&shader.id) {
        shaders.push(shader);
    }
}

/// The texture repeat and offset, or none for one unshifted repeat; a zero
/// scale component repeats once.
fn texture_transform_descriptor(
    scale: NativeVec2,
    offset: NativeVec2,
) -> Option<render_model::MaterialTextureTransformDescriptor> {
    let once = |value: f32| if value == 0.0 { 1.0 } else { value };
    let transform = render_model::MaterialTextureTransformDescriptor {
        scale: [once(scale.x), once(scale.y)],
        offset: [offset.x, offset.y],
    };
    (transform.scale != [1.0, 1.0] || transform.offset != [0.0, 0.0]).then_some(transform)
}

/// Triplanar sampling at this sharpness, or none for 0.
fn triplanar_descriptor(sharpness: f32) -> Option<render_model::MaterialTriplanarDescriptor> {
    (sharpness != 0.0).then_some(render_model::MaterialTriplanarDescriptor { sharpness })
}

/// One slot's per-instance parameters from a product's factors: a base
/// colour, texture tint and emission each override the material's when asked.
fn mesh_material_parameters(
    factor: &NativeMeshMaterialFactors,
    code: &'static str,
    perceived: &mut bool,
) -> Result<MaterialInstanceParameters, CsharpEngineServicesError> {
    let base = factor.base_color;
    let tint = factor.texture_tint;
    let emissive = factor.emissive_factor;
    let value = MaterialInstanceParameters {
        base_color: factor
            .override_base_color
            .then_some([base.r, base.g, base.b, base.a]),
        texture_tint: if factor.override_texture_tint {
            [tint.r, tint.g, tint.b, tint.a]
        } else {
            [1.0; 4]
        },
        emission: factor
            .override_emission
            .then_some(MaterialInstanceEmission {
                color: [emissive.x, emissive.y, emissive.z],
                intensity: factor.emissive_strength,
            }),
    };
    *perceived |= value
        .validate()
        .map_err(|_| {
            CsharpEngineServicesError::new(
                code,
                "base colour, texture tint, emissive factor and emissive strength are finite",
            )
        })?
        .is_some();
    Ok(value)
}

/// What a product's mesh material factors outside their range are told.
const MESH_FACTORS_PERCEIVED: &str = "mesh material factors are drawn as given: channels and emissive strength are not negative, and alphas are 0 to 1";

fn texture_descriptors_for_material(
    material: &RenderMaterialDescriptor,
    resources: &RenderResourceRegistry,
) -> Result<Vec<TextureDescriptor>, CsharpEngineServicesError> {
    material
        .textures()
        .map(|identity| {
            resources
                .by_asset_identity(identity)
                .and_then(CsharpRenderResource::texture)
                .cloned()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_MATERIAL_TEXTURE",
                        "material texture descriptor is not retained",
                    )
                })
        })
        .collect()
}

/// A texture id names its content identity and sampling, so a retained
/// descriptor with the same id already carries the same facts.
fn retain_texture_descriptor(
    textures: &mut render_projection::ResourceList<TextureDescriptor>,
    texture: TextureDescriptor,
) {
    if !textures.contains(&texture.id) {
        textures.push(texture);
    }
}

pub(crate) unsafe extern "C" fn open_render_resource_from_content(
    context: *mut c_void,
    request: *const NativeRenderResourceContentRequest,
    result: *mut NativeRenderResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        let request = unsafe { *request };
        match bridge
            .content_reference(request.content)
            .and_then(|content| {
                // SAFETY: the borrowed keywords are copied before the call returns.
                let keywords = unsafe { shader_keywords(request.shader_keywords)? };
                bridge.admit_resource(
                    content,
                    request.filter,
                    request.wrap,
                    request.color_space,
                    &keywords,
                    request.deferred,
                )
            }) {
            Ok(value) => {
                unsafe { *result = value };
                ABI_OK
            }
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

pub(crate) unsafe extern "C" fn create_static_mesh_from_content_reference(
    context: *mut c_void,
    request: *const NativeStaticMeshContentReferenceRequest,
    result: *mut NativeAppearanceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        let request = unsafe { *request };
        appearance_result(context, result, |bridge| {
            let content = bridge.content_reference(request.content)?;
            bridge.admit_static_mesh(content, request.color, request.deferred)
        })
    })
}

pub(crate) unsafe extern "C" fn read_animated_mesh_info(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimatedMeshInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_result(context, result, |bridge| {
            let mesh = bridge
                .resource(resource.value)?
                .animated_mesh()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_RESOURCE",
                        "resource is not an animated mesh",
                    )
                })?;
            let vector = |v: [f32; 3]| NativeVec3 {
                x: v[0],
                y: v[1],
                z: v[2],
            };
            Ok(NativeAnimatedMeshInfo {
                bounds_min: vector(mesh.bounds.min),
                bounds_max: vector(mesh.bounds.max),
                clip_count: mesh_clips(mesh).count() as u32,
                material_count: mesh.embedded_material_slots.len() as u32,
                joint_count: mesh.rig.as_ref().map_or(0, |rig| rig.joints.len() as u32),
            })
        })
    })
}

pub(crate) unsafe extern "C" fn read_animation_clips(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeAnimationClipInfoResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        animation_result(context, result, |bridge| {
            let clips = bridge
                .resource(resource.value)?
                .animated_mesh()
                .ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_ANIMATION_RESOURCE",
                        "resource is not an animated mesh",
                    )
                })?
                .clone();
            let clips = mesh_clips(&clips)
                .map(|(pack, clip)| (pack, clip.clone()))
                .collect::<Vec<_>>();
            let utf8 = |value: &str| NativeUtf8Slice {
                bytes: value.as_ptr(),
                len: value.len(),
            };
            let readout = clips
                .iter()
                .map(|(pack, clip)| NativeAnimationClipInfo {
                    id: utf8(&clip.id),
                    name: utf8(clip.name.as_deref().unwrap_or(&clip.id)),
                    duration_seconds: clip.duration_seconds.unwrap_or_default(),
                    has_duration: clip.duration_seconds.is_some(),
                    clip_pack: *pack,
                })
                .collect::<Vec<_>>()
                .into_boxed_slice();
            let result = NativeAnimationClipInfoResult {
                clips: readout.as_ptr(),
                clips_len: readout.len(),
            };
            bridge.borrowed.hold((clips, readout));
            Ok(result)
        })
    })
}

// Content import is a recoverable editing operation. A rejected source has not
// staged a resource and must not poison the surrounding product callback.
fn animation_content_result(
    context: *mut c_void,
    request: *const NativeAnimationContentRequest,
    result: *mut NativeRenderResourceHandle,
    receipt: *mut NativeOperationErrorReceipt,
    clip_pack: bool,
) -> i32 {
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    let outcome = bridge
        .content_reference(unsafe { (*request).content })
        .and_then(|content| {
            if clip_pack {
                bridge.admit_animation_clip_pack(content)
            } else {
                bridge.admit_animated_mesh(content, unsafe { (*request).deferred })
            }
        });
    match outcome {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            bridge.operation_diagnostics.retain(&error, receipt);
            0
        }
    }
}

pub(crate) unsafe extern "C" fn open_animated_mesh_from_content(
    context: *mut c_void,
    request: *const NativeAnimationContentRequest,
    result: *mut NativeRenderResourceHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    animation_content_result(context, request, result, receipt, false)
}

pub(crate) unsafe extern "C" fn open_animation_clip_pack_from_content(
    context: *mut c_void,
    request: *const NativeAnimationContentRequest,
    result: *mut NativeRenderResourceHandle,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    animation_content_result(context, request, result, receipt, true)
}

pub(crate) unsafe extern "C" fn read_texture_info(
    context: *mut c_void,
    resource: NativeRenderResourceHandle,
    result: *mut NativeTextureResourceInfo,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || result.is_null() {
            return 0;
        }
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        let Some(texture) = bridge
            .resource(resource.value)
            .ok()
            .and_then(CsharpRenderResource::texture)
        else {
            return 0;
        };
        unsafe {
            *result = NativeTextureResourceInfo {
                width: texture.width,
                height: texture.height,
            };
        }
        ABI_OK
    })
}

pub(crate) unsafe extern "C" fn publish_appearance_changes(
    context: *mut c_void,
    request: *const NativeAppearanceChangesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        // SAFETY: context points at a box retained by `CsharpProductRuntime`.
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        // SAFETY: the request and its spans are borrowed for this synchronous call.
        let request = unsafe { &*request };
        let outcome = (|| {
            let facts = unsafe {
                borrowed_slice(request.upserts, request.upserts_len, "appearance facts")
            }?;
            let removals =
                unsafe { borrowed_slice(request.removals, request.removals_len, "removals") }?;
            let rows = unsafe {
                borrowed_slice(
                    request.attachments,
                    request.attachments_len,
                    "joint attachments",
                )
            }?;
            // A child attached twice takes its last joint; the projection
            // resolves each joint in its parent's rig.
            let mut attachments = BTreeMap::new();
            for row in rows {
                let joint = unsafe { borrowed_utf8(row.joint.bytes, row.joint.len, "joint name") }?;
                attachments.insert(row.child_object_id, joint);
            }
            bridge.stage_changes(facts, Some(removals), &attachments)
        })();
        match outcome {
            Ok(()) => ABI_OK,
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

/// One overlay set's landmark pairs as the renderer measured them, for
/// [`RuntimeAppearanceBridge::ingest_landmarks`].
#[derive(Debug, Clone, PartialEq)]
pub struct LandmarkSetReport {
    pub name: String,
    pub revision: u64,
    pub pairs: Vec<LandmarkPairReport>,
}

/// One pair's judging and, when both landmarks were drawn, its measures in
/// the world (see `NativeLandmarkMeasure`).
#[derive(Debug, Clone, PartialEq)]
pub struct LandmarkPairReport {
    pub name: String,
    pub tolerance: f32,
    pub aim: LandmarkAim,
    pub angle_tolerance: f32,
    pub drawn: Option<LandmarkPairDrawn>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LandmarkPairDrawn {
    pub distance: f32,
    pub angle: Option<f32>,
    pub within: bool,
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub offset: [f32; 3],
}

impl RuntimeAppearanceBridge {
    /// Replaces the landmark measures with the renderer's latest, measured
    /// on a scene showing simulation `step`.
    pub(crate) fn ingest_landmarks(&mut self, step: u64, sets: Vec<LandmarkSetReport>) {
        self.landmarks = (
            step,
            sets.into_iter()
                .map(|set| (set.name.clone(), set))
                .collect(),
        );
    }

    fn read_landmarks(
        &mut self,
        request: &NativeLandmarkReadRequest,
    ) -> Result<NativeLandmarkReadResult, CsharpEngineServicesError> {
        let name =
            unsafe { borrowed_utf8(request.set.bytes, request.set.len, "landmark set name") }?;
        let (step, sets) = &self.landmarks;
        let Some(set) = sets.get(name) else {
            return Ok(NativeLandmarkReadResult {
                pairs: std::ptr::null(),
                pairs_len: 0,
                step: 0,
                revision: 0,
                measured: false,
            });
        };
        let vec = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let names: Box<[Box<str>]> = set
            .pairs
            .iter()
            .map(|pair| pair.name.as_str().into())
            .collect();
        let pairs: Box<[NativeLandmarkMeasure]> = set
            .pairs
            .iter()
            .zip(&names)
            .map(|(pair, name)| {
                let drawn = pair.drawn;
                NativeLandmarkMeasure {
                    name: NativeUtf8Slice {
                        bytes: name.as_ptr(),
                        len: name.len(),
                    },
                    tolerance: pair.tolerance,
                    aim: match pair.aim {
                        LandmarkAim::None => NativeLandmarkAim::None,
                        LandmarkAim::Axis => NativeLandmarkAim::Axis,
                        LandmarkAim::Point => NativeLandmarkAim::Point,
                        LandmarkAim::Line => NativeLandmarkAim::Line,
                    },
                    angle_tolerance: pair.angle_tolerance,
                    drawn: drawn.is_some(),
                    within: drawn.is_some_and(|drawn| drawn.within),
                    distance: drawn.map_or(0.0, |drawn| drawn.distance),
                    has_angle: drawn.is_some_and(|drawn| drawn.angle.is_some()),
                    angle: drawn.and_then(|drawn| drawn.angle).unwrap_or(0.0),
                    from: vec(drawn.map_or([0.0; 3], |drawn| drawn.from)),
                    to: vec(drawn.map_or([0.0; 3], |drawn| drawn.to)),
                    offset: vec(drawn.map_or([0.0; 3], |drawn| drawn.offset)),
                }
            })
            .collect();
        let result = NativeLandmarkReadResult {
            pairs: pairs.as_ptr(),
            pairs_len: pairs.len(),
            step: *step,
            revision: set.revision,
            measured: true,
        };
        self.borrowed.hold((names, pairs));
        Ok(result)
    }
}

pub(crate) unsafe extern "C" fn read_landmarks(
    context: *mut c_void,
    request: *const NativeLandmarkReadRequest,
    result: *mut NativeLandmarkReadResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if request.is_null() {
            return 0;
        }
        // SAFETY: the request is borrowed for this synchronous call.
        let request = unsafe { &*request };
        animation_result(context, result, |bridge| bridge.read_landmarks(request))
    })
}

fn overlay_space(space: NativeOverlaySpace, entity: u64, joint: u32) -> OverlaySpace {
    match space {
        NativeOverlaySpace::World => OverlaySpace::World,
        NativeOverlaySpace::Model => OverlaySpace::Model { entity },
        NativeOverlaySpace::Joint => OverlaySpace::Joint { entity, joint },
        NativeOverlaySpace::Camera => OverlaySpace::Camera,
    }
}

fn landmark(row: &NativeLandmark) -> Landmark {
    let vec = |value: NativeVec3| [value.x, value.y, value.z];
    let entity = row.entity;
    match row.kind {
        NativeLandmarkKind::At => Landmark::At {
            space: overlay_space(row.space, entity, row.joint),
            point: vec(row.point),
            rotation: [
                row.rotation.x,
                row.rotation.y,
                row.rotation.z,
                row.rotation.w,
            ],
            axis: vec(row.axis),
        },
        NativeLandmarkKind::Between => Landmark::Between {
            entity,
            from: row.joint,
            to: row.joint_b,
            amount: row.amount,
        },
        NativeLandmarkKind::Beyond => Landmark::Beyond {
            entity,
            previous: row.joint,
            last: row.joint_b,
            amount: row.amount,
        },
        NativeLandmarkKind::Palm => Landmark::Palm {
            entity,
            wrist: row.joint,
            index: row.joint_b,
            middle: row.joint_c,
            pinky: row.joint_d,
            along: row.amount,
            depth: row.depth,
            left: row.left,
        },
    }
}

pub(crate) unsafe extern "C" fn publish_overlay_set(
    context: *mut c_void,
    request: *const NativeOverlaySetRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    appearance_operation(context, operation_error, || {
        if context.is_null() || request.is_null() {
            return 0;
        }
        // SAFETY: context points at a box retained by `CsharpProductRuntime`.
        let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
        // SAFETY: the request and its spans are borrowed for this synchronous call.
        let request = unsafe { &*request };
        let outcome = (|| {
            let name =
                unsafe { borrowed_utf8(request.name.bytes, request.name.len, "overlay set name") }?;
            let rows =
                unsafe { borrowed_slice(request.items, request.items_len, "overlay items") }?;
            let items = rows
                .iter()
                .map(|row| {
                    let vec = |value: NativeVec3| [value.x, value.y, value.z];
                    let rotation = [
                        row.rotation.x,
                        row.rotation.y,
                        row.rotation.z,
                        row.rotation.w,
                    ];
                    let shape = match row.shape {
                        NativeOverlayShape::Segment => OverlayShape::Segment {
                            from: vec(row.a),
                            to: vec(row.b),
                        },
                        NativeOverlayShape::Marker => OverlayShape::Marker {
                            at: vec(row.a),
                            size: row.size,
                        },
                        NativeOverlayShape::Axes => OverlayShape::Axes {
                            at: vec(row.a),
                            rotation,
                            length: row.size,
                        },
                        NativeOverlayShape::WireBox => OverlayShape::WireBox {
                            center: vec(row.a),
                            half_extents: vec(row.b),
                            rotation,
                        },
                        NativeOverlayShape::WireSphere => OverlayShape::WireSphere {
                            center: vec(row.a),
                            radius: row.size,
                        },
                        NativeOverlayShape::Frustum => OverlayShape::Frustum {
                            at: vec(row.a),
                            rotation,
                            fov_y_degrees: row.lens.x,
                            aspect: row.lens.y,
                            near: row.lens.z,
                            far: row.lens.w,
                        },
                        NativeOverlayShape::Label => OverlayShape::Label {
                            at: vec(row.a),
                            text: unsafe {
                                borrowed_utf8(row.text.bytes, row.text.len, "overlay label")
                            }?
                            .to_owned(),
                        },
                    };
                    Ok(OverlayItem {
                        shape,
                        space: overlay_space(row.space, row.entity, row.joint),
                        color: [row.color.r, row.color.g, row.color.b, row.color.a],
                        on_top: row.on_top,
                    })
                })
                .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
            let rows =
                unsafe { borrowed_slice(request.pairs, request.pairs_len, "landmark pairs") }?;
            let pairs = rows
                .iter()
                .map(|row| {
                    Ok(LandmarkPair {
                        name: unsafe {
                            borrowed_utf8(row.name.bytes, row.name.len, "landmark pair name")
                        }?
                        .to_owned(),
                        from: landmark(&row.from),
                        to: landmark(&row.to),
                        tolerance: row.tolerance,
                        aim: match row.aim {
                            NativeLandmarkAim::None => LandmarkAim::None,
                            NativeLandmarkAim::Axis => LandmarkAim::Axis,
                            NativeLandmarkAim::Point => LandmarkAim::Point,
                            NativeLandmarkAim::Line => LandmarkAim::Line,
                        },
                        angle_tolerance: row.angle_tolerance,
                    })
                })
                .collect::<Result<Vec<_>, CsharpEngineServicesError>>()?;
            let staged = bridge.staged_mut()?;
            push_extra_frame(
                staged,
                render_model::RenderFrameDiff::from_ops(vec![RenderDiff::SetOverlaySet {
                    name: name.to_owned(),
                    set: OverlaySetDescriptor { items, pairs },
                }]),
            );
            Ok::<(), CsharpEngineServicesError>(())
        })();
        match outcome {
            Ok(()) => ABI_OK,
            Err(error) => {
                bridge.operation_error = Some(error);
                0
            }
        }
    })
}

/// Runs one graphics operation and returns its refusal through the receipt.
/// A refusal is operation-local: the operation leaves staged state unchanged,
/// and the generated caller owns the resulting exception. Nothing latches.
pub(crate) fn appearance_operation(
    context: *mut c_void,
    receipt: *mut NativeOperationErrorReceipt,
    call: impl FnOnce() -> i32,
) -> i32 {
    if !receipt.is_null() {
        unsafe { *receipt = std::mem::zeroed() };
    }
    if context.is_null() {
        return 0;
    }
    unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() }.operation_error = None;
    let status = call();
    let bridge = unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() };
    let operation_error = bridge.operation_error.take();
    if status != ABI_OK && !receipt.is_null() {
        let error = operation_error
            .as_ref()
            .map(|error| CsharpEngineServicesError::new(error.code(), error.detail()))
            .unwrap_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GRAPHICS_OPERATION",
                    "graphics operation refused its supplied handle or request",
                )
            });
        bridge.operation_diagnostics.retain(&error, receipt);
    }
    status
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::render_resources::tests::external_image_glb;
    use sha2::Digest;

    fn inert_particle_collision() -> NativePresentationParticleCollision {
        NativePresentationParticleCollision {
            radius: 0.0,
            restitution: 0.0,
            friction: 0.0,
            maximum_impacts: 0,
            sleep_speed: 0.0,
            limit_behavior: NativePresentationParticleCollisionLimitBehavior::Sleep,
        }
    }

    pub(crate) const RGBA_PNG: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207, 0, 68,
        255, 25, 26, 0, 16, 121, 3, 126, 153, 113, 48, 89, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ];

    pub(crate) fn resource_request(path: &'static str) -> NativeRenderResourceRequest {
        NativeRenderResourceRequest {
            shader_keywords: csharp_engine_abi::NativeUtf8Slice {
                bytes: std::ptr::null(),
                len: 0,
            },
            path: NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            },
            filter: NativeTextureFilter::Nearest,
            wrap: NativeTextureWrap::Clamp,
            color_space: NativeTextureColorSpace::Srgb,
        }
    }

    pub(crate) fn primitive_request() -> NativePrimitiveAppearanceRequest {
        NativePrimitiveAppearanceRequest {
            geometry: NativePrimitiveGeometry::Cube,
            wireframe: false,
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        }
    }

    /// A one-triangle static mesh document.
    fn triangle_mesh_json() -> Vec<u8> {
        let attribute = |name, components| render_model::MeshAttribute {
            name,
            components,
            kind: render_model::MeshAttributeKind::F32,
        };
        serde_json::to_vec(&StaticMeshAsset {
            asset: "mesh/triangle".to_owned(),
            payload: render_model::MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: render_model::MeshBufferLayout {
                    vertex_count: 3,
                    index_count: 3,
                    index_width: render_model::MeshIndexWidth::U32,
                    attributes: vec![
                        attribute(render_model::MeshAttributeName::Position, 3),
                        attribute(render_model::MeshAttributeName::Normal, 3),
                    ],
                },
                groups: vec![render_model::MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: 3,
                }],
                bounds: render_model::MeshBoundsDescriptor {
                    min: [0.0; 3],
                    max: [1.0, 1.0, 0.0],
                },
                source: render_model::MeshPayloadSource::Inline {
                    positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                    normals: [0.0_f32, 0.0, 1.0].repeat(3).into(),
                    uvs: None,
                    colors: None,
                    indices: vec![0, 1, 2].into(),
                },
                provenance: render_model::MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/triangle".to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        })
        .expect("a mesh document")
    }

    /// An animated mesh opened deferred is imported in the call, so it can
    /// be shown and posed at once, and the renderer prepares it with the
    /// call's batch: it is defined when the call ends, marked deferred,
    /// whether or not anything shows it yet.
    #[test]
    fn a_deferred_animated_mesh_joins_the_calls_preparation_batch() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "body.glb".to_owned(),
            crate::ContentBytes::from(
                &include_bytes!("../../../../fixtures/csharp-joint-attachments/content/body.glb")[..],
            ),
        );
        let fresh = || {
            RuntimeAppearanceBridge::new(
                RuntimeAppearanceCatalog::default(),
                content_resources.clone(),
            )
        };
        let mut bridge = fresh();
        let path = b"body.glb";
        let open = |bridge: &mut RuntimeAppearanceBridge, deferred| {
            bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                    deferred,
                })
                .expect("an animated mesh")
        };
        let defined = |call: &RuntimeAppearanceCall| {
            call.render_ops()
                .into_iter()
                .filter_map(|op| match op {
                    RenderDiff::DefineAnimatedMesh { asset } => Some(asset.deferred),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        bridge.begin_call();
        open(&mut bridge, false);
        assert_eq!(bridge.resource_preparation().last_batch, 0);
        let call = bridge.take_staged_call();
        assert_eq!(
            defined(&call),
            Vec::<bool>::new(),
            "shown by nothing, not defined"
        );
        bridge.commit(call);

        // An identity already open is that resource, deferred or not.
        let mut bridge = fresh();
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch: 0,
            pending: 0,
            failed: 0,
        }));
        bridge.begin_call();
        let mesh = open(&mut bridge, true);
        let joints = bridge
            .read_animation_joints(mesh)
            .expect("its rig, at once");
        assert!(joints.joints_len > 0);
        assert_eq!(bridge.resource_preparation().last_batch, 1);
        let call = bridge.take_staged_call();
        assert_eq!(defined(&call), vec![true]);
        bridge.commit(call);
        assert_eq!(bridge.resource_preparation().completed_batch, 0);
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch: 1,
            pending: 0,
            failed: 0,
        }));
        assert_eq!(bridge.resource_preparation().completed_batch, 1);
    }

    #[test]
    fn deferred_textures_and_meshes_form_one_preparation_batch_per_call() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert("a.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content_resources.insert(
            "triangle.json".to_owned(),
            crate::ContentBytes::from(triangle_mesh_json()),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        // Each sampling is its own texture; the same one opened again is the
        // one already open, deferred or not.
        let open_texture = |bridge: &mut RuntimeAppearanceBridge, deferred, wrap| {
            let content = bridge.content_path("a.png").expect("content");
            bridge
                .admit_resource(
                    content,
                    NativeTextureFilter::Nearest,
                    wrap,
                    NativeTextureColorSpace::Srgb,
                    &[],
                    deferred,
                )
                .expect("a texture")
                .handle
        };
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };

        // A call opening nothing deferred numbers no batch.
        bridge.begin_call();
        open_texture(&mut bridge, false, NativeTextureWrap::Clamp);
        assert_eq!(bridge.resource_preparation().last_batch, 0);
        bridge.end_call();

        // Without a renderer nothing prepares them, so nothing waits.
        bridge.begin_call();
        let mesh = bridge.content_path("triangle.json").expect("content");
        bridge
            .admit_static_mesh(mesh, white, true)
            .expect("a static mesh");
        let mesh = bridge.content_path("triangle.json").expect("content");
        bridge
            .admit_static_mesh(mesh, white, true)
            .expect("a static mesh");
        assert_eq!(
            bridge.resource_preparation(),
            csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: 1,
                last_batch: 1,
                ..Default::default()
            }
        );
        let deferred_meshes = bridge
            .staged_ref()
            .expect("a call")
            .state
            .projector
            .resources()
            .static_meshes
            .iter()
            .filter(|asset| asset.deferred)
            .count();
        assert_eq!(deferred_meshes, 2);
        bridge.end_call();

        // A renderer reports how far it is; a call that defers joins the
        // next batch, once however much it opens.
        bridge.ingest_renderer_preparation(Some(crate::RendererPreparation {
            completed_batch: 0,
            pending: 2,
            failed: 0,
        }));
        bridge.begin_call();
        let texture = open_texture(&mut bridge, true, NativeTextureWrap::Repeat);
        assert!(
            bridge
                .resource(texture.value)
                .expect("the texture")
                .texture()
                .is_some_and(|texture| texture.deferred),
            "a texture opened deferred is prepared off the update"
        );
        let mesh = bridge.content_path("triangle.json").expect("content");
        bridge
            .admit_static_mesh(mesh, white, true)
            .expect("a static mesh");
        assert_eq!(
            bridge.resource_preparation(),
            csharp_engine_abi::NativeResourcePreparationReadout {
                completed_batch: 0,
                last_batch: 2,
                pending_resources: 2,
                failed_resources: 0,
            }
        );
        bridge.end_call();
        assert_eq!(bridge.preparation_batch(), 2);
    }

    #[test]
    fn refusal_returns_diagnostic_without_latching_the_call() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        let status = appearance_operation(context, &mut receipt, || {
            unsafe { &mut *context.cast::<RuntimeAppearanceBridge>() }.record_operation_error(
                CsharpEngineServicesError::new("REFUSED", "invalid particle"),
            );
            0
        });
        assert_eq!(status, 0);
        assert_eq!(receipt.diagnostics_len, 1);
        let diagnostic = unsafe { &*receipt.diagnostics };
        assert_eq!(
            unsafe { borrowed_utf8(diagnostic.code.bytes, diagnostic.code.len, "code") }.unwrap(),
            "REFUSED"
        );
        assert!(bridge.operation_error.is_none());
        bridge.end_call();
    }

    #[test]
    fn landmark_measures_read_back_as_the_renderer_reported_them() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let read = |bridge: &mut RuntimeAppearanceBridge, set: &'static str| {
            let request = NativeLandmarkReadRequest {
                set: NativeUtf8Slice {
                    bytes: set.as_ptr(),
                    len: set.len(),
                },
            };
            let context = (bridge as *mut RuntimeAppearanceBridge).cast();
            let mut result = unsafe { std::mem::zeroed::<NativeLandmarkReadResult>() };
            let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            assert_eq!(
                unsafe { read_landmarks(context, &request, &mut result, &mut receipt) },
                ABI_OK
            );
            result
        };
        assert!(!read(&mut bridge, "grip").measured, "nothing reported yet");
        bridge.ingest_landmarks(
            42,
            vec![LandmarkSetReport {
                name: "grip".to_owned(),
                revision: 3,
                pairs: vec![
                    LandmarkPairReport {
                        name: "trigger".to_owned(),
                        tolerance: 0.015,
                        aim: LandmarkAim::Line,
                        angle_tolerance: 65.0,
                        drawn: Some(LandmarkPairDrawn {
                            distance: 0.012,
                            angle: Some(30.0),
                            within: true,
                            from: [1.0, 2.0, 3.0],
                            to: [1.0, 2.0, 3.012],
                            offset: [0.0, -0.003, 0.012],
                        }),
                    },
                    LandmarkPairReport {
                        name: "butt".to_owned(),
                        tolerance: 0.03,
                        aim: LandmarkAim::None,
                        angle_tolerance: 0.0,
                        drawn: None,
                    },
                ],
            }],
        );
        let result = read(&mut bridge, "grip");
        assert!(result.measured);
        assert_eq!((result.step, result.revision, result.pairs_len), (42, 3, 2));
        // SAFETY: the result borrows bridge storage until the next call.
        let pairs: Vec<NativeLandmarkMeasure> =
            unsafe { std::slice::from_raw_parts(result.pairs, result.pairs_len) }.to_vec();
        let name = |pair: &NativeLandmarkMeasure| {
            String::from_utf8(
                unsafe { std::slice::from_raw_parts(pair.name.bytes, pair.name.len) }.to_vec(),
            )
            .unwrap()
        };
        assert_eq!(name(&pairs[0]), "trigger");
        assert_eq!(name(&pairs[1]), "butt");
        let trigger = pairs[0];
        assert!(trigger.drawn && trigger.within && trigger.has_angle);
        assert_eq!((trigger.distance, trigger.angle), (0.012, 30.0));
        assert_eq!(trigger.aim, NativeLandmarkAim::Line);
        assert_eq!(
            (trigger.offset.y, trigger.offset.z, trigger.to.z),
            (-0.003, 0.012, 3.012)
        );
        assert!(!pairs[1].drawn && !pairs[1].within && !pairs[1].has_angle);
        assert!(!read(&mut bridge, "other").measured);
    }

    #[test]
    fn an_overlay_set_reaches_the_call_as_one_set_overlay_op() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let text = |s: &'static str| NativeUtf8Slice {
            bytes: s.as_ptr(),
            len: s.len(),
        };
        let vec = |x, y, z| NativeVec3 { x, y, z };
        let item = |shape, space, text| NativeOverlayItem {
            shape,
            space,
            entity: 9,
            joint: 3,
            a: vec(1.0, 2.0, 3.0),
            b: vec(4.0, 5.0, 6.0),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            size: 0.5,
            lens: NativeVec4 {
                x: 60.0,
                y: 1.5,
                z: 0.1,
                w: 10.0,
            },
            color: NativeColor {
                r: 1.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            },
            on_top: true,
            text,
        };
        let items = [
            item(
                NativeOverlayShape::Segment,
                NativeOverlaySpace::World,
                text(""),
            ),
            item(
                NativeOverlayShape::Label,
                NativeOverlaySpace::Joint,
                text("grip"),
            ),
            item(
                NativeOverlayShape::Frustum,
                NativeOverlaySpace::Model,
                text(""),
            ),
        ];
        let landmark = |kind| NativeLandmark {
            kind,
            space: NativeOverlaySpace::Model,
            entity: 9,
            joint: 1,
            joint_b: 2,
            joint_c: 3,
            joint_d: 4,
            point: NativeVec3 {
                x: 0.0,
                y: 0.5,
                z: 0.0,
            },
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            axis: NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            amount: 0.5,
            depth: 0.01,
            left: true,
        };
        let pairs = [NativeLandmarkPair {
            name: text("palm"),
            from: landmark(NativeLandmarkKind::Palm),
            to: landmark(NativeLandmarkKind::At),
            tolerance: 0.02,
            aim: NativeLandmarkAim::Line,
            angle_tolerance: 15.0,
        }];
        let request = NativeOverlaySetRequest {
            name: text("guide"),
            items: items.as_ptr(),
            items_len: items.len(),
            pairs: pairs.as_ptr(),
            pairs_len: pairs.len(),
        };
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe { publish_overlay_set(context, &request, &mut receipt) },
            ABI_OK
        );
        let staged = bridge.staged_ref().unwrap();
        let Some(RuntimeAppearanceCallOutput::Frame(frame)) = staged.outputs.last() else {
            panic!("a frame output");
        };
        let [RenderDiff::SetOverlaySet { name, set }] = frame.ops.as_slice() else {
            panic!("one overlay op: {:?}", frame.ops);
        };
        assert_eq!(name, "guide");
        assert_eq!(
            set.items[0].shape,
            OverlayShape::Segment {
                from: [1.0, 2.0, 3.0],
                to: [4.0, 5.0, 6.0]
            }
        );
        assert_eq!(
            (&set.items[1].shape, set.items[1].space),
            (
                &OverlayShape::Label {
                    at: [1.0, 2.0, 3.0],
                    text: "grip".to_owned()
                },
                OverlaySpace::Joint {
                    entity: 9,
                    joint: 3
                }
            )
        );
        assert!(matches!(
            set.items[2].shape,
            OverlayShape::Frustum {
                fov_y_degrees: 60.0,
                far: 10.0,
                ..
            }
        ));
        assert!(set.items.iter().all(|item| item.on_top));
        assert_eq!(
            set.pairs,
            [LandmarkPair {
                name: "palm".to_owned(),
                from: Landmark::Palm {
                    entity: 9,
                    wrist: 1,
                    index: 2,
                    middle: 3,
                    pinky: 4,
                    along: 0.5,
                    depth: 0.01,
                    left: true,
                },
                to: Landmark::At {
                    space: OverlaySpace::Model { entity: 9 },
                    point: [0.0, 0.5, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    axis: [1.0, 0.0, 0.0],
                },
                tolerance: 0.02,
                aim: LandmarkAim::Line,
                angle_tolerance: 15.0,
            }]
        );
        bridge.end_call();
    }

    #[test]
    fn joint_change_rejects_missing_joint_without_poisoning_or_mutating_call() {
        const BODY: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut bridge = RuntimeAppearanceBridge::new(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY))]),
        );
        bridge.begin_call();
        let text = |s: &str| NativeUtf8Slice {
            bytes: s.as_ptr(),
            len: s.len(),
        };
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: text("body.glb"),
                deferred: false,
            })
            .unwrap();
        let body = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let child = bridge.create_primitive(primitive_request()).unwrap();
        let body_fact = appearance_fact(body);
        let mut child_fact = appearance_fact(child);
        child_fact.object_id = 8;
        child_fact.has_parent_object = true;
        child_fact.parent_object_id = body_fact.object_id;
        let facts = [body_fact, child_fact];
        let attachments = [NativeMeshJointAttachment {
            child_object_id: 8,
            joint: text("RightHand"),
        }];
        let mut request = NativeAppearanceChangesRequest {
            upserts: facts.as_ptr(),
            upserts_len: facts.len(),
            removals: std::ptr::null(),
            removals_len: 0,
            attachments: attachments.as_ptr(),
            attachments_len: 1,
        };
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
        assert_eq!(
            unsafe { publish_appearance_changes(context, &request, &mut receipt) },
            ABI_OK
        );
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        // A snapshot cannot name joints, so it keeps the attachment.
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
        let mut world = render_presentation::PresentationWorld::default();
        let mut settle = |bridge: &mut RuntimeAppearanceBridge| {
            let call = bridge.take_staged_call();
            for output in &call.outputs {
                if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                    world.apply(frame.clone()).unwrap();
                }
            }
            bridge.commit(call);
            world.snapshot().frame.ops.iter().find_map(|op| match op {
                RenderDiff::SetParentJoint {
                    joint: Some(joint), ..
                } => Some(joint.clone()),
                _ => None,
            })
        };
        assert_eq!(settle(&mut bridge).as_deref(), Some("RightHand"));
        assert!(sink.snapshot().events.is_empty());

        // A joint the body does not have is kept, with one warning: the child
        // hangs at the body's origin.
        bridge.begin_call();
        let missing = [NativeMeshJointAttachment {
            child_object_id: 8,
            joint: text("MissingHand"),
        }];
        request.attachments = missing.as_ptr();
        assert_eq!(
            unsafe { publish_appearance_changes(context, &request, &mut receipt) },
            ABI_OK
        );
        assert_eq!(settle(&mut bridge).as_deref(), Some("MissingHand"));
        let warned: Vec<String> = sink
            .snapshot()
            .events
            .iter()
            .map(|event| format!("{}: {}", event.code(), event.message()))
            .collect();
        assert!(
            warned.len() == 1
                && warned[0].starts_with("CSHARP_JOINT_ATTACHMENT")
                && warned[0].contains("MissingHand"),
            "{warned:?}"
        );
    }

    /// An animated body released while shown, with its GLB released after
    /// it, stays defined for the objects that still show it: an attached
    /// child keeps following its joint through moves and recreation, a
    /// fresh world realizes the snapshot, and the mesh goes with the call
    /// that stops showing it.
    #[test]
    fn a_released_body_keeps_its_mesh_for_attached_children_until_unshown() {
        const BODY: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut bridge = RuntimeAppearanceBridge::new(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::from([("body.glb".to_owned(), crate::ContentBytes::from(BODY))]),
        );
        let text = |s: &'static str| NativeUtf8Slice {
            bytes: s.as_ptr(),
            len: s.len(),
        };
        let mut world = render_presentation::PresentationWorld::default();
        fn finish(
            bridge: &mut RuntimeAppearanceBridge,
            world: &mut render_presentation::PresentationWorld,
        ) -> Vec<RenderDiff> {
            let call = bridge.take_staged_call();
            let mut ops = Vec::new();
            for output in &call.outputs {
                if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                    ops.extend(frame.ops.iter().cloned());
                    world.apply(frame.clone()).unwrap();
                }
            }
            bridge.commit(call);
            ops
        }
        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: text("body.glb"),
                deferred: false,
            })
            .unwrap();
        let body = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let cube = bridge.create_primitive(primitive_request()).unwrap();
        let mut root = appearance_fact(cube);
        root.object_id = 6;
        let mut body_fact = appearance_fact(body);
        body_fact.has_parent_object = true;
        body_fact.parent_object_id = 6;
        let mut child = appearance_fact(cube);
        child.object_id = 8;
        child.has_parent_object = true;
        child.parent_object_id = body_fact.object_id;
        let attachments = [NativeMeshJointAttachment {
            child_object_id: 8,
            joint: text("RightHand"),
        }];
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        let publish = |facts: &[NativeAppearanceFact]| {
            let request = NativeAppearanceChangesRequest {
                upserts: facts.as_ptr(),
                upserts_len: facts.len(),
                removals: std::ptr::null(),
                removals_len: 0,
                attachments: attachments.as_ptr(),
                attachments_len: 1,
            };
            let mut receipt = unsafe { std::mem::zeroed::<NativeOperationErrorReceipt>() };
            assert_eq!(
                unsafe { publish_appearance_changes(context, &request, &mut receipt) },
                ABI_OK
            );
        };
        publish(&[root, body_fact, child]);
        finish(&mut bridge, &mut world);

        // The body, then its GLB, released while it shows.
        bridge.begin_call();
        bridge.destroy_appearance(body).unwrap();
        bridge.destroy_resource(resource).unwrap();
        let ops = finish(&mut bridge, &mut world);
        assert!(!ops
            .iter()
            .any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })));

        // The child moves every update, and the root's layer changes, which
        // recreates the body and its child under it.
        for step in 1..=2 {
            bridge.begin_call();
            child.transform.translation.x = step as f32;
            publish(&[child]);
            finish(&mut bridge, &mut world);
        }
        bridge.begin_call();
        root.layer = NativeRenderLayer::Backdrop;
        unsafe { bridge.stage_snapshot([root, body_fact, child].as_ptr(), 3) }.unwrap();
        let ops = finish(&mut bridge, &mut world);
        assert!(ops.iter().any(|op| matches!(
            op,
            RenderDiff::SetParentJoint { joint: Some(joint), .. } if joint == "RightHand"
        )));
        let mut fresh = render_presentation::PresentationWorld::default();
        fresh
            .apply(world.snapshot().frame)
            .expect("a fresh world realizes the snapshot");

        // Shown no more, the body lets go and the GLB goes with this call.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&root, 1) }.unwrap();
        let ops = finish(&mut bridge, &mut world);
        assert!(ops
            .iter()
            .any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })));
        assert!(bridge.resource(resource.value).is_err());
    }

    #[test]
    fn large_object_ids_and_zero_rotations_publish_and_non_finite_transforms_are_refused() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let parent = bridge.create_primitive(primitive_request()).unwrap();
        let child = bridge.create_primitive(primitive_request()).unwrap();
        // Object ids are the product's u64s; render frames never reach
        // JavaScript, so ids above 2^53 pass as they are.
        let parent_id = 1_u64 << 60;
        let mut parent_fact = appearance_fact(parent);
        parent_fact.object_id = parent_id;
        // A zero rotation is admitted; the renderer draws it as the identity.
        parent_fact.transform.rotation = NativeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        };
        let mut child_fact = appearance_fact(child);
        child_fact.object_id = parent_id + 1;
        child_fact.has_parent_object = true;
        child_fact.parent_object_id = parent_id;
        // A non-finite component is refused where the fact enters, before
        // anything is staged: it would reach the renderer's shared bounds.
        for poison in [f32::NAN, f32::INFINITY] {
            let mut bad = child_fact;
            bad.transform.translation.x = poison;
            let facts = [parent_fact, bad];
            let error = unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap_err();
            assert_eq!(error.code(), "CSHARP_APPEARANCE_TRANSFORM");
        }
        let mut bad = child_fact;
        bad.transform.scale.y = f32::NAN;
        let error = unsafe { bridge.stage_snapshot(&bad, 1) }.unwrap_err();
        assert_eq!(error.code(), "CSHARP_APPEARANCE_TRANSFORM");
        assert!(bridge.staged_ref().unwrap().outputs.is_empty());

        let facts = [parent_fact, child_fact];
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
        let call = bridge.take_staged_call();
        let mut world = render_presentation::PresentationWorld::default();
        for output in call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        let sources = world
            .snapshot()
            .frame
            .ops
            .iter()
            .filter_map(|op| match op {
                RenderDiff::Create { node, .. } => {
                    Some((node.metadata.source_entity?, node.transform.rotation))
                }
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            sources,
            BTreeMap::from([(parent_id, [0.0; 4]), (parent_id + 1, [0.0, 0.0, 0.0, 1.0])])
        );
    }

    #[test]
    fn product_call_snapshot_shares_immutable_resource_bodies() {
        let bytes: Arc<[u8]> = Arc::from(vec![0x5a; 8 * 1024 * 1024]);
        let pointer = bytes.as_ptr();
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge
            .state
            .render_resources
            .stage(CsharpRenderResource::test_mesh(crate::ContentBytes::from(
                bytes,
            )))
            .unwrap();

        bridge.begin_call();
        let staged = bridge.staged_ref().expect("product call stage");
        let resource = staged.state.render_resources.get(1).unwrap();
        assert_eq!(resource.bytes().as_ptr(), pointer);
        assert_eq!(resource.bytes().len(), 8 * 1024 * 1024);
    }

    #[test]
    #[ignore = "run by scripts/run-performance-regression.sh"]
    fn performance_probe_appearance_call_stage() {
        const ITERATIONS: usize = 10_000;
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge
            .state
            .render_resources
            .stage(CsharpRenderResource::test_mesh(crate::ContentBytes::from(
                vec![0x5a; 8 * 1024 * 1024],
            )))
            .unwrap();
        for _ in 0..100 {
            bridge.begin_call();
            bridge.end_call();
        }
        let allocated_pointer = bridge
            .state
            .render_resources
            .get(1)
            .unwrap()
            .bytes()
            .as_ptr();
        let mut durations = Vec::with_capacity(ITERATIONS);
        for _ in 0..ITERATIONS {
            let started = std::time::Instant::now();
            bridge.begin_call();
            assert_eq!(
                bridge
                    .staged_ref()
                    .unwrap()
                    .state
                    .render_resources
                    .get(1)
                    .unwrap()
                    .bytes()
                    .as_ptr(),
                allocated_pointer,
            );
            bridge.end_call();
            durations.push(started.elapsed().as_nanos());
        }
        durations.sort_unstable();
        let median = durations[(durations.len() - 1) / 2] as f64 / 1_000_000.0;
        let p95 =
            durations[((durations.len() - 1) as f64 * 0.95).round() as usize] as f64 / 1_000_000.0;
        let mean = durations.iter().sum::<u128>() as f64 / durations.len() as f64 / 1_000_000.0;
        println!(
            "RUSTY_PERF {}",
            serde_json::json!({
                "schemaVersion": 1,
                "lane": "rust-appearance-call-stage",
                "iterations": ITERATIONS,
                "unit": "milliseconds",
                "resourceBytes": 8 * 1024 * 1024,
                "minimum": durations[0] as f64 / 1_000_000.0,
                "median": median,
                "p95": p95,
                "maximum": durations[durations.len() - 1] as f64 / 1_000_000.0,
                "mean": mean,
            })
        );
    }

    #[test]
    fn emission_and_occlusion_maps_and_unlit_reach_the_material_descriptor() {
        let mut content = BTreeMap::new();
        content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let colour = bridge.open_resource(&resource_request("glow.png")).unwrap();
        let mut data_request = resource_request("glow.png");
        data_request.color_space = NativeTextureColorSpace::Linear;
        let data = bridge.open_resource(&data_request).unwrap();
        let resources = &bridge.staged_ref().unwrap().state.render_resources;
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let request =
            |unlit: bool,
             emission_map: NativeRenderResourceHandle,
             occlusion_map: NativeRenderResourceHandle| NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color: white,
                texture: NativeRenderResourceReference::default(),
                roughness: 0.8,
                texture_tint: white,
                emission_color: NativeVec3 {
                    x: 1.0,
                    y: 0.5,
                    z: 0.0,
                },
                emission_intensity: 3.0,
                double_sided: false,
                alpha_mode: NativeMaterialAlphaMode::Opaque,
                alpha_cutoff: 0.5,
                metalness: 0.0,
                normal_map: NativeRenderResourceReference::default(),
                normal_scale: 1.0,
                unlit,
                emission_map: NativeRenderResourceReference {
                    value: emission_map.value,
                },
                occlusion_map: NativeRenderResourceReference {
                    value: occlusion_map.value,
                },
                orm_map: Default::default(),
                occlusion_strength: 0.0,
                flat_shading: false,
                keep_dry: false,
                sinks_under_snow: false,
                billboard: Default::default(),
                wind_bend: 0.0,
                wind_flutter: 0.0,
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            };
        let none = NativeRenderResourceHandle::default();
        let plain = material_descriptor(
            "material/plain".to_owned(),
            request(false, none, none),
            resources,
        )
        .unwrap()
        .0;
        assert!(!plain.unlit && plain.emission_map.is_none() && plain.occlusion_map.is_none());

        let mapped = material_descriptor(
            "material/mapped".to_owned(),
            request(true, colour.handle, data.handle),
            resources,
        )
        .unwrap()
        .0;
        assert!(mapped.unlit);
        let emission = mapped.emission_map.as_ref().expect("emission map");
        let occlusion = mapped.occlusion_map.as_ref().expect("occlusion map");
        assert!(
            occlusion.texture.ends_with("-linear"),
            "{}",
            occlusion.texture
        );
        assert_ne!(
            emission.texture, occlusion.texture,
            "one PNG, two colour spaces"
        );
        let textures = texture_descriptors_for_material(&mapped, resources).unwrap();
        assert_eq!(
            textures.len(),
            2,
            "both maps are retained with the material"
        );

        let refused = material_descriptor(
            "material/colour-occlusion".to_owned(),
            request(false, none, colour.handle),
            resources,
        )
        .unwrap_err();
        assert_eq!(
            refused.code(),
            "CSHARP_MATERIAL_OCCLUSION_MAP",
            "occlusion maps are data"
        );
        let refused = material_descriptor(
            "material/unknown-emission".to_owned(),
            request(false, NativeRenderResourceHandle { value: 999 }, none),
            resources,
        )
        .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_MATERIAL_EMISSION_MAP");

        // A packed occlusion, roughness, metalness map takes the occlusion
        // slot with the strength; 0 means full strength; it excludes a plain
        // occlusion map and must be data too.
        let orm =
            |occlusion_map: NativeRenderResourceHandle, strength: f32| NativeMaterialRequest {
                orm_map: NativeRenderResourceReference {
                    value: data.handle.value,
                },
                occlusion_strength: strength,
                flat_shading: false,
                wind_bend: 0.0,
                wind_flutter: 0.0,
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
                ..request(false, none, occlusion_map)
            };
        let packed = material_descriptor("material/orm".to_owned(), orm(none, 0.5), resources)
            .unwrap()
            .0;
        let map = packed.occlusion_map.as_ref().expect("orm map");
        assert!(map.roughness_metalness && map.strength == 0.5 && map.texture.ends_with("-linear"));
        let full = material_descriptor("material/orm-full".to_owned(), orm(none, 0.0), resources)
            .unwrap()
            .0;
        assert_eq!(full.occlusion_map.as_ref().unwrap().strength, 1.0);
        // Both maps draw with the occlusion map, with a warning.
        let (both, perceived) =
            material_descriptor("material/both".to_owned(), orm(data.handle, 1.0), resources)
                .unwrap();
        assert!(!both.occlusion_map.as_ref().unwrap().roughness_metalness);
        assert!(perceived.is_some());
        let refused = material_descriptor(
            "material/orm-colour".to_owned(),
            NativeMaterialRequest {
                orm_map: NativeRenderResourceReference {
                    value: colour.handle.value,
                },
                ..request(false, none, none)
            },
            resources,
        )
        .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_MATERIAL_ORM_MAP");
    }

    #[test]
    fn static_mesh_instances_take_per_slot_factors_over_one_material() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let positions = [
            NativeVec3::default(),
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }; 3];
        let indices = [0_u32, 1, 2];
        let groups = [NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: 3,
        }];
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let material_request = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference::default(),
            roughness: 0.7,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            unlit: false,
            emission_map: NativeRenderResourceReference::default(),
            occlusion_map: NativeRenderResourceReference::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let material = bridge.create_material(material_request).unwrap();
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource =
            unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }
                .unwrap();
        let tinted = bridge.create_mesh_appearance(resource).unwrap();
        let plain = bridge.create_mesh_appearance(resource).unwrap();

        // A repeated slot takes its last binding, and only that material is
        // held by the appearance.
        let first = bridge.create_material(material_request).unwrap();
        let last = bridge.create_material(material_request).unwrap();
        let repeated = [first, last].map(|material| NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        });
        unsafe {
            bridge.update_static_mesh_materials(&NativeStaticMeshMaterialUpdateRequest {
                appearance: plain,
                bindings: repeated.as_ptr(),
                bindings_len: repeated.len(),
            })
        }
        .expect("a repeated slot takes its last binding");
        let state = &bridge.staged_ref().unwrap().state;
        let last_id = state.materials[&last.value].clone();
        assert!(matches!(
            state.projector.appearance(&state.appearances[&plain.value]),
            Some(Appearance::StaticMesh { material_overrides, .. })
                if *material_overrides == [MeshMaterialSlot { slot: 0, material: last_id }]
        ));
        bridge
            .destroy_material(first)
            .expect("the replaced binding is not held");
        assert_eq!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .material_appearances
                .get(&last.value),
            Some(&1)
        );
        unsafe {
            bridge.update_static_mesh_materials(&NativeStaticMeshMaterialUpdateRequest {
                appearance: plain,
                bindings: std::ptr::null(),
                bindings_len: 0,
            })
        }
        .expect("clear the bindings");
        bridge.destroy_material(last).expect("released");

        let tint = |slot, r: f32| NativeMeshMaterialFactors {
            material_slot: slot,
            override_base_color: false,
            base_color: NativeColor::default(),
            override_emission: false,
            emissive_factor: NativeVec3::default(),
            emissive_strength: 0.0,
            override_texture_tint: true,
            texture_tint: NativeColor {
                r,
                g: 0.5,
                b: 0.5,
                a: 1.0,
            },
        };
        let update = |bridge: &mut RuntimeAppearanceBridge,
                      appearance,
                      factors: &[NativeMeshMaterialFactors]| unsafe {
            bridge.update_static_mesh_material_factors(&NativeStaticMeshMaterialFactorsRequest {
                appearance,
                factors: factors.as_ptr(),
                factors_len: factors.len(),
            })
        };
        // A repeated slot takes its last factors.
        update(&mut bridge, tinted, &[tint(0, 0.25), tint(0, 1.0)]).expect("slot 0 factors");
        for (factors, code) in [
            (vec![tint(0, f32::NAN)], "CSHARP_STATIC_MESH_FACTORS"),
            (vec![tint(70_000, 0.5)], "CSHARP_STATIC_MESH_SLOT"),
        ] {
            assert_eq!(
                update(&mut bridge, tinted, &factors)
                    .expect_err("refused")
                    .code(),
                code
            );
        }
        let state = &bridge.staged_ref().unwrap().state;
        let parameters = |handle: NativeAppearanceHandle| match state
            .projector
            .appearance(&state.appearances[&handle.value])
        {
            Some(Appearance::StaticMesh {
                material_parameters,
                ..
            }) => material_parameters.clone(),
            _ => panic!("static mesh appearance"),
        };
        assert_eq!(parameters(tinted)[&0].texture_tint, [1.0, 0.5, 0.5, 1.0]);
        assert_eq!(
            parameters(tinted)[&0].base_color,
            None,
            "the material's colour stays"
        );
        assert!(
            parameters(plain).is_empty(),
            "appearances of one mesh each carry their own factors"
        );

        let facts = [appearance_fact(tinted), {
            let mut fact = appearance_fact(plain);
            fact.object_id = 8;
            fact
        }];
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.unwrap();
        let call = bridge.take_staged_call();
        let ops = call.render_ops();
        let parameter_ops: Vec<_> = ops
            .iter()
            .filter(|op| {
                matches!(
                    op,
                    render_model::RenderDiff::SetMaterialInstanceParameters { .. }
                )
            })
            .collect();
        assert_eq!(
            parameter_ops.len(),
            1,
            "one instance carries factors: {ops:?}"
        );
        assert!(matches!(
            parameter_ops[0],
            render_model::RenderDiff::SetMaterialInstanceParameters {
                slot: 0,
                parameters: Some(parameters),
                ..
            } if parameters.texture_tint == [1.0, 0.5, 0.5, 1.0]
        ));
    }

    pub(crate) fn appearance_fact(appearance: NativeAppearanceHandle) -> NativeAppearanceFact {
        NativeAppearanceFact {
            object_id: 7,
            has_parent_object: false,
            parent_object_id: 0,
            transform: NativeTransform {
                translation: NativeVec3::default(),
                rotation: NativeQuat {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    w: 1.0,
                },
                scale: NativeVec3 {
                    x: 1.0,
                    y: 1.0,
                    z: 1.0,
                },
            },
            appearance,
            visible: true,
            layer: NativeRenderLayer::Scene,
            shadow_casting: Default::default(),
        }
    }

    fn point_light_request(logical_id: u64, parent_object_id: Option<u64>) -> NativeLightRequest {
        NativeLightRequest {
            logical_id,
            has_parent_object: parent_object_id.is_some(),
            parent_object_id: parent_object_id.unwrap_or_default(),
            descriptor: NativeLightDescriptor {
                kind: NativeLightKind::Point,
                color: NativeVec3 {
                    x: 0.4,
                    y: 0.5,
                    z: 0.6,
                },
                intensity: 2.0,
                enabled: true,
                position: NativeVec3 {
                    x: 2.0,
                    y: 3.0,
                    z: 4.0,
                },
                direction: NativeVec3::default(),
                has_range: true,
                range: 12.0,
                decay: 2.0,
                outer_angle_radians: 0.0,
                penumbra: 0.0,
                shadow_intent: NativeLightShadowIntent::Requested,
                shadow_resolution: 0,
                shadow_priority: 0,
                shadow_soft: false,
                ground_color: Default::default(),
            },
        }
    }

    #[test]
    fn mesh_partition_transfers_parts_and_retains_materials_independently() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let color = NativeColor {
            r: 1.0,
            g: 0.4,
            b: 0.1,
            a: 1.0,
        };
        let material = bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color,
                texture: NativeRenderResourceReference { value: 0 },
                roughness: 0.7,
                texture_tint: color,
                emission_color: NativeVec3::default(),
                emission_intensity: 0.0,
                double_sided: true,
                alpha_mode: NativeMaterialAlphaMode::Mask,
                alpha_cutoff: 0.4,
                metalness: 0.0,
                normal_map: NativeRenderResourceReference::default(),
                normal_scale: 1.0,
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
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            })
            .unwrap();
        let positions = [
            NativeVec3::default(),
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }; 3];
        let colors = [
            NativeColor {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 1.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            },
        ];
        let indices = [0, 1, 2];
        let groups = [NativeMeshGroup {
            material_slot: 3,
            start: 0,
            count: 3,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 3,
            material,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: colors.as_ptr(),
            colors_len: colors.len(),
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource =
            unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }
                .unwrap();
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        let mut partition = NativeMeshPartitionHandle::default();
        assert_eq!(
            unsafe {
                crate::render_resources::partition_mesh(
                    context,
                    NativeMeshPartitionRequest {
                        source: resource,
                        origin: NativeVec3::default(),
                        cell_size: NativeVec3 {
                            x: 1.0,
                            y: 1.0,
                            z: 1.0,
                        },
                        deferred: false,
                    },
                    &mut partition,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut readout = NativeMeshPartitionReadout::default();
        assert_eq!(
            unsafe {
                crate::render_resources::read_mesh_partition(
                    context,
                    partition,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(readout.part_count, 1);
        bridge.destroy_mesh_resource(resource).unwrap();
        assert!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .generated_meshes
                .uses_material(material.value),
            "prepared parts retain materials without the source"
        );
        let part_request = NativeMeshPartitionPartRequest {
            partition,
            index: 0,
        };
        let take_part = |part: &mut NativeMeshResourceHandle| unsafe {
            crate::render_resources::take_mesh_partition_part(
                context,
                part_request,
                part,
                std::ptr::null_mut(),
            )
        };
        let mut part = NativeMeshResourceHandle::default();
        assert_eq!(take_part(&mut part), ABI_OK);
        assert_eq!(
            take_part(&mut NativeMeshResourceHandle::default()),
            0,
            "ownership transfers exactly once"
        );
        assert_eq!(
            unsafe {
                crate::render_resources::destroy_mesh_partition(
                    context,
                    partition,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .generated_meshes
                .uses_material(material.value),
            "taken mesh retains its material independently"
        );
        let appearance = bridge.create_mesh_appearance(part).unwrap();
        // Shared by two appearances, the mesh stays until the last goes.
        let second = bridge.create_mesh_appearance(part).unwrap();
        let users = |bridge: &RuntimeAppearanceBridge| {
            bridge
                .staged
                .as_ref()
                .unwrap()
                .state
                .mesh_resource_appearances[&part.value]
        };
        assert_eq!(users(&bridge), 2);
        bridge.destroy_appearance(second).unwrap();
        assert_eq!(users(&bridge), 1);
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        let mut world = render_presentation::PresentationWorld::default();
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        bridge.commit(call);
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_mesh_resource(part).unwrap();
        bridge.destroy_material(material).unwrap();
        let state = &bridge.staged.as_ref().expect("staged state").state;
        assert!(state.mesh_resource_appearances.is_empty());
        assert!(!state.generated_meshes.uses_material(material.value));
        let mut readout = NativeMeshPartitionReadout::default();
        assert_eq!(
            unsafe {
                crate::render_resources::read_mesh_partition(
                    context,
                    partition,
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            0,
            "the destroyed partition is gone"
        );
    }

    /// A plain opaque material for generated mesh tests.
    pub(crate) fn plain_material(bridge: &mut RuntimeAppearanceBridge) -> NativeMaterialHandle {
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color: white,
                texture: NativeRenderResourceReference { value: 0 },
                roughness: 1.0,
                texture_tint: white,
                emission_color: NativeVec3::default(),
                emission_intensity: 0.0,
                double_sided: false,
                alpha_mode: NativeMaterialAlphaMode::Opaque,
                alpha_cutoff: 0.5,
                metalness: 0.0,
                normal_map: NativeRenderResourceReference::default(),
                normal_scale: 1.0,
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
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            })
            .unwrap()
    }

    /// Two triangles a cell apart along x, made `deferred` or not.
    fn two_cell_mesh(
        bridge: &mut RuntimeAppearanceBridge,
        material: NativeMaterialHandle,
        deferred: bool,
    ) -> NativeMeshResourceHandle {
        let vec3 = |x, y| NativeVec3 { x, y, z: 0.0 };
        let positions = [
            vec3(0.1, 0.1),
            vec3(0.9, 0.1),
            vec3(0.1, 0.9),
            vec3(1.1, 0.1),
            vec3(1.9, 0.1),
            vec3(1.1, 0.9),
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }; 6];
        let indices = [0, 1, 2, 3, 4, 5];
        let groups = [NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: 6,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: std::ptr::null(),
            colors_len: 0,
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        unsafe { crate::render_resources::create_generated_mesh(bridge, &request) }.unwrap()
    }

    fn partition_request(
        source: NativeMeshResourceHandle,
        cell: f32,
        deferred: bool,
    ) -> NativeMeshPartitionRequest {
        NativeMeshPartitionRequest {
            source,
            origin: NativeVec3::default(),
            cell_size: NativeVec3 {
                x: cell,
                y: cell,
                z: cell,
            },
            deferred,
        }
    }

    fn partition_of(
        bridge: &mut RuntimeAppearanceBridge,
        request: NativeMeshPartitionRequest,
    ) -> NativeMeshPartitionHandle {
        let context = (bridge as *mut RuntimeAppearanceBridge).cast();
        let mut partition = NativeMeshPartitionHandle::default();
        assert_eq!(
            unsafe {
                crate::render_resources::partition_mesh(
                    context,
                    request,
                    &mut partition,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        partition
    }

    fn read_partition(
        bridge: &mut RuntimeAppearanceBridge,
        partition: NativeMeshPartitionHandle,
    ) -> Result<NativeMeshPartitionReadout, CsharpEngineServicesError> {
        bridge
            .staged_ref()?
            .state
            .generated_meshes
            .read_partition(partition)
    }

    fn take_part(
        bridge: &mut RuntimeAppearanceBridge,
        partition: NativeMeshPartitionHandle,
        index: u32,
    ) -> i32 {
        let context = (bridge as *mut RuntimeAppearanceBridge).cast();
        let mut part = NativeMeshResourceHandle::default();
        unsafe {
            crate::render_resources::take_mesh_partition_part(
                context,
                NativeMeshPartitionPartRequest { partition, index },
                &mut part,
                std::ptr::null_mut(),
            )
        }
    }

    /// Waits for every deferred partition's cut worker to end.
    fn wait_for_cuts(bridge: &RuntimeAppearanceBridge) {
        let started = std::time::Instant::now();
        while !bridge.partition_cuts.iter().all(|cut| cut.is_finished()) {
            assert!(started.elapsed().as_secs() < 30, "a cut never finished");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn a_deferred_partition_is_cut_off_the_call_and_holds_its_batch_until_taken_in() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let material = plain_material(&mut bridge);
        // Create, cut and destroy the source in one call: the source is
        // never published, and the cut keeps its own copy.
        let source = two_cell_mesh(&mut bridge, material, true);
        let source_asset = bridge
            .staged_ref()
            .unwrap()
            .state
            .generated_meshes
            .asset(source.value)
            .unwrap()
            .to_owned();
        let partition = partition_of(&mut bridge, partition_request(source, 1.0, true));
        bridge.destroy_mesh_resource(source).unwrap();
        // A deferred mesh that is kept is published with the call.
        let kept = two_cell_mesh(&mut bridge, material, true);
        let kept_asset = bridge
            .staged_ref()
            .unwrap()
            .state
            .generated_meshes
            .asset(kept.value)
            .unwrap()
            .to_owned();
        let readout = bridge.resource_preparation();
        assert_eq!((readout.last_batch, readout.completed_batch), (1, 0));
        assert_eq!(readout.pending_resources, 1);
        assert_eq!(
            read_partition(&mut bridge, partition).unwrap(),
            NativeMeshPartitionReadout::default(),
            "not ready in its own call"
        );
        assert_eq!(
            take_part(&mut bridge, partition, 0),
            0,
            "nothing to take yet"
        );
        let call = bridge.take_staged_call();
        let published: String = call
            .outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(frame) => Some(format!("{:?}", frame.ops)),
                _ => None,
            })
            .collect();
        assert!(
            !published.contains(&format!("\"{source_asset}\"")),
            "the source never reaches the renderer"
        );
        assert!(
            published.contains(&format!("\"{kept_asset}\"")),
            "a kept deferred mesh is published: {published}"
        );
        bridge.commit(call);

        wait_for_cuts(&bridge);
        bridge.begin_call();
        let readout = bridge.resource_preparation();
        assert_eq!((readout.last_batch, readout.completed_batch), (1, 1));
        assert_eq!(
            (readout.pending_resources, readout.failed_resources),
            (0, 0)
        );
        assert_eq!(
            read_partition(&mut bridge, partition).unwrap(),
            NativeMeshPartitionReadout {
                part_count: 2,
                ready: true
            }
        );
        // Parts of a deferred partition are uploaded off the update, in the
        // batch of the call that takes them.
        assert_eq!(take_part(&mut bridge, partition, 0), ABI_OK);
        assert_eq!(take_part(&mut bridge, partition, 1), ABI_OK);
        assert_eq!(bridge.resource_preparation().last_batch, 2);
        let state = &bridge.staged_ref().unwrap().state;
        let parts = state
            .projector
            .resources()
            .static_meshes
            .iter()
            .filter(|mesh| mesh.deferred && mesh.asset != kept_asset)
            .count();
        assert_eq!(parts, 2);
        bridge.end_call();
    }

    #[test]
    fn a_partition_destroyed_while_cut_and_a_failed_cut_hold_nothing() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let material = plain_material(&mut bridge);
        let source = two_cell_mesh(&mut bridge, material, false);
        let dropped = partition_of(&mut bridge, partition_request(source, 1.0, true));
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        assert_eq!(
            unsafe {
                crate::render_resources::destroy_mesh_partition(
                    context,
                    dropped,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // A zero cell cannot be cut; the call does not check it.
        let failing = partition_of(&mut bridge, partition_request(source, 0.0, true));
        bridge.destroy_mesh_resource(source).unwrap();
        bridge.end_call();

        wait_for_cuts(&bridge);
        bridge.begin_call();
        assert!(bridge.partition_cuts.is_empty(), "both cuts were taken in");
        let readout = bridge.resource_preparation();
        assert_eq!(readout.completed_batch, readout.last_batch);
        assert_eq!(
            (readout.pending_resources, readout.failed_resources),
            (0, 1)
        );
        assert!(read_partition(&mut bridge, dropped).is_err(), "gone");
        let failure = read_partition(&mut bridge, failing).unwrap_err();
        assert!(
            failure.detail().contains("could not be cut"),
            "{}",
            failure.detail()
        );
        assert_eq!(take_part(&mut bridge, failing, 0), 0);
        // The failed partition still holds its material until destroyed.
        assert!(bridge
            .staged_ref()
            .unwrap()
            .state
            .generated_meshes
            .uses_material(material.value));
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        assert_eq!(
            unsafe {
                crate::render_resources::destroy_mesh_partition(
                    context,
                    failing,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        bridge.destroy_material(material).unwrap();
        bridge.end_call();
    }

    #[test]
    fn generated_mesh_appearance_projects_copied_streams_and_releases_exactly() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let color = NativeColor {
            r: 1.0,
            g: 0.4,
            b: 0.1,
            a: 1.0,
        };
        let material = bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color,
                texture: NativeRenderResourceReference { value: 0 },
                roughness: 0.7,
                texture_tint: color,
                emission_color: NativeVec3::default(),
                emission_intensity: 0.0,
                double_sided: true,
                alpha_mode: NativeMaterialAlphaMode::Mask,
                alpha_cutoff: 0.4,
                metalness: 0.0,
                normal_map: NativeRenderResourceReference::default(),
                normal_scale: 1.0,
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
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            })
            .unwrap();
        let mut positions = [
            NativeVec3::default(),
            NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
            NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
        ];
        let normals = [NativeVec3 {
            x: 0.0,
            y: 0.0,
            z: 1.0,
        }; 3];
        let mut colors = [
            NativeColor {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 1.0,
                b: 0.0,
                a: 1.0,
            },
            NativeColor {
                r: 0.0,
                g: 0.0,
                b: 1.0,
                a: 1.0,
            },
        ];
        let mut indices = [0, 1, 2];
        let groups = [NativeMeshGroup {
            material_slot: 3,
            start: 0,
            count: 3,
        }];
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 3,
            material,
        }];
        let request = NativeMeshResourceCreateRequest {
            positions: positions.as_ptr(),
            positions_len: positions.len(),
            normals: normals.as_ptr(),
            normals_len: normals.len(),
            uvs: std::ptr::null(),
            uvs_len: 0,
            colors: colors.as_ptr(),
            colors_len: colors.len(),
            indices: indices.as_ptr(),
            indices_len: indices.len(),
            groups: groups.as_ptr(),
            groups_len: groups.len(),
            bindings: bindings.as_ptr(),
            bindings_len: bindings.len(),
            layer_weights: std::ptr::null(),
            layer_weights_len: 0,
            layer_palette: std::ptr::null(),
            layer_palette_len: 0,
            billboard: false,
            deferred: false,
            product_data: std::ptr::null(),
            product_data_len: 0,
        };
        let resource =
            unsafe { crate::render_resources::create_generated_mesh(&mut bridge, &request) }
                .unwrap();
        positions[1].x = 99.0;
        colors[0].r = 0.25;
        indices[1] = 99;
        assert_eq!(positions[1].x, 99.0);
        assert_eq!(colors[0].r, 0.25);
        assert_eq!(indices[1], 99);
        let appearance = bridge.create_mesh_appearance(resource).unwrap();
        assert!(bridge
            .staged_ref()
            .unwrap()
            .state
            .generated_meshes
            .uses_material(material.value));
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        let mut world = render_presentation::PresentationWorld::default();
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        let baseline = world.snapshot();
        let encoded = serde_json::to_value(&baseline.frame).unwrap();
        assert!(encoded.to_string().contains("mesh/runtime-1"));
        assert!(encoded.to_string().contains("mask"));
        assert!(matches!(
            call.state.projector.clone().resources_mut().materials[0].alpha_mode,
            MaterialAlphaModeDescriptor::Mask { cutoff } if cutoff == 0.4
        ));
        let asset = &call.state.projector.clone().resources_mut().static_meshes[0].clone();
        match &asset.payload.source {
            MeshPayloadSource::Inline {
                positions,
                colors,
                indices,
                ..
            } => {
                assert_eq!(positions[3], 1.0);
                assert_eq!(
                    colors.as_deref(),
                    Some(&[1.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0][..])
                );
                assert_eq!(indices, &[0, 1, 2]);
            }
            _ => panic!("generated stream must be retained and reconstructible"),
        }
        bridge.commit(call);
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_mesh_resource(resource).unwrap();
        bridge.destroy_mesh_resource(resource).unwrap();
        bridge.destroy_material(material).unwrap();
        assert!(bridge.create_mesh_appearance(resource).is_err());
        let removal = bridge.take_staged_call();
        let mut releases = 0;
        for output in &removal.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                releases += frame
                    .ops
                    .iter()
                    .filter(|op| matches!(op, RenderDiff::ReleaseStaticMesh { .. }))
                    .count();
                world.apply(frame.clone()).unwrap();
            }
        }
        assert_eq!(releases, 1);
        assert_eq!(removal.state.generated_meshes.len(), 0);
        assert!(!serde_json::to_string(&world.snapshot().frame)
            .unwrap()
            .contains("mesh/runtime-1"));
    }

    #[test]
    fn a_shown_appearance_released_keeps_its_object_and_a_republished_fact_warns_once() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let codes = |code: &str| {
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == code)
                .count()
        };
        let mut world = render_presentation::PresentationWorld::default();
        let mut finish = |bridge: &mut RuntimeAppearanceBridge| {
            let call = bridge.take_staged_call();
            let mut ops = Vec::new();
            for output in &call.outputs {
                if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                    ops.extend(frame.ops.iter().cloned());
                    world.apply(frame.clone()).unwrap();
                }
            }
            bridge.commit(call);
            ops
        };
        bridge.begin_call();
        let appearance = bridge.create_primitive(primitive_request()).unwrap();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        finish(&mut bridge);

        // Released while shown: one warning, and the object stays.
        bridge.begin_call();
        bridge.destroy_appearance(appearance).unwrap();
        assert_eq!(codes("CSHARP_APPEARANCE_IN_USE"), 1);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let ops = finish(&mut bridge);
        assert!(
            !ops.iter()
                .any(|op| matches!(op, RenderDiff::Destroy { .. })),
            "{ops:?}"
        );
        assert_eq!(codes("CSHARP_APPEARANCE_MISSING_REFERENCE"), 1);
        // Republished every update, the dead handle is not told again; a new
        // object naming it is left out, and told once.
        let fresh = NativeAppearanceFact {
            object_id: 8,
            ..fact
        };
        for _ in 0..2 {
            bridge.begin_call();
            unsafe { bridge.stage_snapshot([fact, fresh].as_ptr(), 2) }.unwrap();
            let ops = finish(&mut bridge);
            assert!(
                !ops.iter().any(|op| matches!(op, RenderDiff::Create { .. })),
                "{ops:?}"
            );
        }
        assert_eq!(codes("CSHARP_APPEARANCE_MISSING_REFERENCE"), 2);
        // Leaving the snapshot removes it.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        let ops = finish(&mut bridge);
        assert!(
            ops.iter()
                .any(|op| matches!(op, RenderDiff::Destroy { .. })),
            "{ops:?}"
        );

        // Replacing a shown appearance goes ahead the same way.
        bridge.begin_call();
        let shown = bridge.create_primitive(primitive_request()).unwrap();
        let fact = appearance_fact(shown);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let replacement = bridge
            .replace_primitive(NativePrimitiveAppearanceReplaceRequest {
                appearance: shown,
                replacement: primitive_request(),
            })
            .unwrap();
        assert_ne!(replacement.value, shown.value);
        assert_eq!(codes("CSHARP_APPEARANCE_IN_USE"), 2);
        finish(&mut bridge);
    }

    #[test]
    fn line_primitive_uses_existing_retained_geometry_and_snapshot_lifecycle() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let line = bridge
            .create_primitive(NativePrimitiveAppearanceRequest {
                geometry: NativePrimitiveGeometry::Line,
                ..primitive_request()
            })
            .unwrap();
        let fact = appearance_fact(line);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let staged = bridge.take_staged_call();
        assert!(matches!(
            staged.render_ops().as_slice(),
            [render_model::RenderDiff::Create {
                node: render_model::RenderNode {
                    geometry: Geometry::Line {
                        a: [0.0, 0.0, 0.0],
                        b: [0.0, 1.0, 0.0]
                    },
                    ..
                },
                ..
            }]
        ));
    }

    /// The renderer makes a new object's pipelines on its workers, so the
    /// call publishing one is a preparation batch; a call moving it is not.
    #[test]
    fn a_call_that_publishes_a_new_object_joins_a_preparation_batch() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let cube = bridge.create_primitive(primitive_request()).unwrap();
        assert_eq!(bridge.preparation_batch(), 0, "an appearance draws nothing");
        let mut fact = appearance_fact(cube);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("a snapshot");
        assert_eq!(bridge.preparation_batch(), 1);
        bridge.end_call();

        bridge.begin_call();
        fact.transform.translation.x += 1.0;
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("a snapshot");
        assert_eq!(bridge.preparation_batch(), 1);
        bridge.end_call();

        // The batch is drawn once the renderer has made its pipelines, and
        // stays drawn: a renderer that reports less afterwards (one
        // rebuilt, making the world's pipelines again) takes nothing back.
        let report = |completed_batch, pending| {
            Some(crate::RendererPreparation {
                completed_batch,
                pending,
                failed: 0,
            })
        };
        bridge.ingest_renderer_preparation(report(0, 3));
        assert_eq!(bridge.resource_preparation().completed_batch, 0);
        bridge.ingest_renderer_preparation(report(1, 0));
        assert_eq!(bridge.resource_preparation().completed_batch, 1);
        bridge.ingest_renderer_preparation(report(0, 3));
        assert_eq!(bridge.resource_preparation().completed_batch, 1);
    }

    #[test]
    fn appearance_snapshot_copies_parent_identity_into_the_retained_graph() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let parent = bridge
            .create_primitive(NativePrimitiveAppearanceRequest {
                geometry: NativePrimitiveGeometry::Group,
                ..primitive_request()
            })
            .unwrap();
        let child = bridge.create_primitive(primitive_request()).unwrap();
        let parent_fact = appearance_fact(parent);
        let mut child_fact = appearance_fact(child);
        child_fact.object_id = 8;
        child_fact.has_parent_object = true;
        child_fact.parent_object_id = parent_fact.object_id;

        let facts = [child_fact, parent_fact];
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }
            .expect("hierarchical snapshot");

        // The managed entity projection forwards snapshots as given. A
        // repeated object takes its last fact; the Engine refuses a missing
        // parent and a cycle, and a refused snapshot adds nothing to the call.
        let repeated = [child_fact, parent_fact, parent_fact];
        unsafe { bridge.stage_snapshot(repeated.as_ptr(), repeated.len()) }
            .expect("a repeated object takes its last fact");
        let mut orphan = child_fact;
        orphan.parent_object_id = 99;
        let mut cyclic_parent = parent_fact;
        cyclic_parent.has_parent_object = true;
        cyclic_parent.parent_object_id = child_fact.object_id;
        for refused in [vec![orphan, parent_fact], vec![child_fact, cyclic_parent]] {
            let error = unsafe { bridge.stage_snapshot(refused.as_ptr(), refused.len()) }
                .expect_err("invalid hierarchy is refused");
            assert_eq!(error.code(), "CSHARP_VISUAL_SNAPSHOT");
        }
        assert_eq!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .projector
                .retained_objects(),
            2
        );
        let staged = bridge.take_staged_call();
        assert!(matches!(
            staged.render_ops().as_slice(),
            [
                render_model::RenderDiff::Create {
                    parent: None,
                    node: render_model::RenderNode {
                        geometry: Geometry::Group,
                        ..
                    },
                    ..
                },
                render_model::RenderDiff::Create {
                    parent: Some(_),
                    ..
                },
            ]
        ));
    }

    pub(crate) fn ghost_plate_request(
        source_object_id: u64,
    ) -> NativeCreateGhostPlatePresentationRequest {
        NativeCreateGhostPlatePresentationRequest {
            source_object_id,
            placement: NativeGhostPlatePlacement {
                transform: NativeTransform {
                    translation: NativeVec3 {
                        x: 0.0,
                        y: 1.0,
                        z: 0.0,
                    },
                    rotation: NativeQuat {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                        w: 1.0,
                    },
                    scale: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                },
                width: 1.0,
                height: 1.0,
            },
            capture: NativeGhostPlateCaptureSettings {
                resolution: 64,
                azimuth_degrees: 0.0,
                elevation_degrees: 10.0,
                near: 0.1,
                far: 20.0,
                field_of_view_degrees: 55.0,
                lighting: NativeGhostPlateCaptureLighting {
                    mode: NativeGhostPlateCaptureLightingMode::Isolated,
                    ambient_color: NativeVec3 {
                        x: 0.25,
                        y: 0.25,
                        z: 0.25,
                    },
                    ambient_intensity: 0.5,
                    key_direction: NativeVec3 {
                        x: 0.5,
                        y: 1.0,
                        z: 0.25,
                    },
                    key_color: NativeVec3 {
                        x: 1.0,
                        y: 1.0,
                        z: 1.0,
                    },
                    key_intensity: 1.0,
                    fill_direction: NativeVec3 {
                        x: -0.5,
                        y: 0.25,
                        z: -1.0,
                    },
                    fill_color: NativeVec3 {
                        x: 0.5,
                        y: 0.5,
                        z: 0.5,
                    },
                    fill_intensity: 0.25,
                },
            },
            config: NativeGhostPlateConfig {
                depth_retention: 0.5,
                anchor_policy: NativeGhostPlateAnchorPolicy::BoundsCenter,
                anchor_value: 0.5,
                plate_mapping: NativeGhostPlateMapping::PlateLocked,
                shell_mode: NativeGhostPlateShellMode::WholeMesh,
                shell_depth_epsilon: 0.01,
                sector_count: 4,
                sector_hysteresis_degrees: 5.0,
            },
        }
    }

    #[test]
    fn ghost_plate_is_product_id_owned_and_preserves_live_state_on_failed_update() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let appearance = bridge.create_primitive(primitive_request()).unwrap();
        let source = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&source, 1) }.expect("source snapshot");

        let request = ghost_plate_request(source.object_id);
        let plate = bridge
            .presentation_create_ghost_plate(request)
            .expect("create ghost plate from product object id");
        let initial = bridge
            .presentation_read_ghost_plate(plate)
            .expect("initial readout");
        assert_eq!(initial.source_object_id, source.object_id);
        assert!(initial.source_present);
        assert!(!initial.has_renderer_observation);
        assert_eq!(initial.config.sector_count, 4);

        let mut update = request.config;
        update.sector_count = 8;
        bridge
            .presentation_update_ghost_plate(NativeUpdateGhostPlatePresentationRequest {
                presentation: plate,
                placement: request.placement,
                config: update,
            })
            .expect("hard-snap ghost update");
        bridge
            .presentation_recapture_ghost_plate(NativeRecaptureGhostPlatePresentationRequest {
                presentation: plate,
                capture: NativeGhostPlateCaptureSettings {
                    azimuth_degrees: 45.0,
                    ..request.capture
                },
            })
            .expect("recapture ghost plate");
        assert_eq!(
            bridge
                .presentation_read_ghost_plate(plate)
                .unwrap()
                .config
                .sector_count,
            8
        );

        // A sector count of 0 is refused: the sector counts bound what a
        // plate allocates.
        update.sector_count = 0;
        assert!(bridge
            .presentation_update_ghost_plate(NativeUpdateGhostPlatePresentationRequest {
                presentation: plate,
                placement: request.placement,
                config: update,
            })
            .is_err());
        assert_eq!(
            bridge
                .presentation_read_ghost_plate(plate)
                .unwrap()
                .config
                .sector_count,
            8,
            "a rejected replacement leaves the live presentation intact"
        );
        // A capture with a near plane at 0 is refused and leaves the plate.
        let mut capture = request.capture;
        capture.near = 0.0;
        assert_eq!(
            bridge
                .presentation_recapture_ghost_plate(NativeRecaptureGhostPlatePresentationRequest {
                    presentation: plate,
                    capture,
                })
                .unwrap_err()
                .code(),
            "CSHARP_GHOST_PLATE"
        );
        assert_eq!(
            bridge
                .presentation_read_ghost_plate(plate)
                .unwrap()
                .capture
                .near,
            0.1,
            "a refused recapture leaves the live presentation intact"
        );

        let call = bridge.take_staged_call();
        bridge.commit(call);
        bridge.begin_call();
        let error = unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap_err();
        assert_eq!(error.code(), "CSHARP_GHOST_PLATE_SNAPSHOT_ORDER");
        bridge
            .presentation_destroy_ghost_plate(plate)
            .expect("destroy before source removal");
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }
            .expect("source removal is ordered after ghost disposal");
    }

    #[test]
    fn ghost_plate_realization_snapshot_replaces_active_observations_with_empty() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.ingest_ghost_plate_realization(
            false,
            [GhostPlateRealizationFact {
                handle: 9,
                source_matches: true,
                current_sector: 2,
                local_angular_offset_degrees: Some(12.0),
                limitation_mask: NativeGhostPlateLimitationMask::SingleCaptureViewProfile,
                preparation_cpu_milliseconds: Some(1.0),
                capture_cpu_submission_milliseconds: Some(2.0),
                retained_sector_count: 4,
                retained_mesh_count: 1,
                retained_material_count: 1,
                retained_borrowed_texture_count: 0,
            }],
        );
        assert!(bridge.ghost_plate_realization.contains_key(&9));
        bridge.ingest_ghost_plate_realization(false, []);
        assert!(bridge.ghost_plate_realization.is_empty());
    }

    #[test]
    fn lights_are_owned_readable_and_compose_with_the_retained_appearance_frame() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let appearance = bridge.create_primitive(primitive_request()).unwrap();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let light = bridge
            .create_light(point_light_request(91, Some(7)))
            .unwrap();
        let readout = bridge.read_light(light).unwrap();
        assert_eq!(readout.logical_id, 91);
        assert!(readout.has_parent_object);
        assert_eq!(readout.parent_object_id, 7);
        assert_eq!(readout.descriptor.kind, NativeLightKind::Point);
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_objects(), 1);
        assert_eq!(staged.state.projector.retained_lights(), 1);
        assert!(matches!(
            staged.render_ops().as_slice(),
            [
                render_model::RenderDiff::Create { .. },
                render_model::RenderDiff::CreateLight { .. }
            ]
        ));
        bridge.commit(staged);

        bridge.begin_call();
        let mut replacement = point_light_request(91, Some(7));
        replacement.descriptor.intensity = 3.0;
        bridge
            .update_light(NativeLightUpdateRequest { light, replacement })
            .unwrap();
        let staged = bridge.take_staged_call();
        assert!(matches!(
            staged.render_ops().as_slice(),
            [render_model::RenderDiff::UpdateLight { .. }]
        ));
        bridge.commit(staged);
    }

    #[test]
    fn a_parented_light_shows_while_its_parent_is_in_the_published_scene() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let appearance = bridge.create_primitive(primitive_request()).unwrap();
        // Created before the publish that first shows its parent: it waits.
        let light = bridge
            .create_light(point_light_request(91, Some(7)))
            .expect("a light may name a parent that is not published yet");
        assert_eq!(bridge.read_light(light).unwrap().parent_object_id, 7);
        let unparented = bridge
            .create_light(point_light_request(92, None))
            .expect("an unparented light shows at once");
        let mut invalid = point_light_request(93, Some(7));
        invalid.descriptor.intensity = f32::NAN;
        assert_eq!(
            bridge.create_light(invalid).unwrap_err().code(),
            "CSHARP_LIGHT_DESCRIPTOR",
            "a waiting light is still validated when created"
        );
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_lights(), 2);
        assert!(staged.state.pending_lights.is_empty());
        bridge.commit(staged);

        // A snapshot without the parent takes its light out of the scene; a
        // later one with it shows the light again.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }
            .expect("removing a parent does not need its lights disposed first");
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_lights(), 1);
        assert!(staged.state.pending_lights.contains(&light.value));
        bridge.commit(staged);
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_lights(), 2);
        bridge.commit(staged);

        // Disposing a waiting light needs no projection.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        bridge.destroy_light(light).unwrap();
        bridge.destroy_light(unparented).unwrap();
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_lights(), 0);
        assert!(staged.state.lights.is_empty() && staged.state.pending_lights.is_empty());
    }

    /// A new object left out for naming a released appearance takes its
    /// children and lights with it instead of refusing the snapshot; the
    /// light waits and shows once the parent names a live appearance.
    #[test]
    fn a_left_out_parent_keeps_its_children_and_lights_waiting() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let released = bridge.create_primitive(primitive_request()).unwrap();
        let live = bridge.create_primitive(primitive_request()).unwrap();
        bridge.destroy_appearance(released).unwrap();
        let light = bridge
            .create_light(point_light_request(91, Some(7)))
            .unwrap();
        let parent = appearance_fact(released);
        let mut child = appearance_fact(live);
        child.object_id = 8;
        child.has_parent_object = true;
        child.parent_object_id = 7;
        unsafe { bridge.stage_snapshot([parent, child].as_ptr(), 2) }
            .expect("a left-out parent does not refuse the snapshot");
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_objects(), 0);
        assert_eq!(staged.state.projector.retained_lights(), 0);
        assert!(staged.state.pending_lights.contains(&light.value));
        bridge.commit(staged);

        bridge.begin_call();
        let shown = NativeAppearanceFact {
            appearance: live,
            ..parent
        };
        unsafe { bridge.stage_snapshot([shown, child].as_ptr(), 2) }.unwrap();
        let staged = bridge.take_staged_call();
        assert_eq!(staged.state.projector.retained_objects(), 2);
        assert_eq!(staged.state.projector.retained_lights(), 1);
        assert!(staged.state.pending_lights.is_empty());
        bridge.commit(staged);
    }

    #[test]
    fn parented_lights_follow_the_parent_they_name_now() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let appearance = bridge.create_primitive(primitive_request()).unwrap();
        let fact = |object_id| NativeAppearanceFact {
            object_id,
            ..appearance_fact(appearance)
        };
        let none = BTreeMap::new();
        let shown = |bridge: &RuntimeAppearanceBridge| {
            let state = &bridge.staged_ref().unwrap().state;
            (
                state.projector.retained_lights(),
                state.pending_lights.iter().copied().collect::<Vec<_>>(),
            )
        };
        bridge
            .stage_changes(&[fact(7), fact(8)], Some(&[]), &none)
            .unwrap();
        let light = bridge
            .create_light(point_light_request(91, Some(7)))
            .unwrap();
        let disposed = bridge
            .create_light(point_light_request(92, Some(7)))
            .unwrap();
        bridge
            .update_light(NativeLightUpdateRequest {
                light,
                replacement: point_light_request(91, Some(8)),
            })
            .unwrap();
        bridge.destroy_light(disposed).unwrap();
        assert_eq!(shown(&bridge), (1, vec![]));
        // Its old parent goes, and with it no live light.
        bridge.stage_changes(&[], Some(&[7]), &none).unwrap();
        assert_eq!(shown(&bridge), (1, vec![]));
        bridge.stage_changes(&[], Some(&[8]), &none).unwrap();
        assert_eq!(shown(&bridge), (0, vec![light.value]));

        // Replaced under a new handle and parent, it waits for that parent.
        let replaced = bridge
            .replace_light(NativeLightUpdateRequest {
                light,
                replacement: point_light_request(91, Some(9)),
            })
            .unwrap();
        bridge.stage_changes(&[fact(8)], Some(&[]), &none).unwrap();
        assert_eq!(shown(&bridge), (0, vec![replaced.value]));
        bridge.stage_changes(&[fact(9)], Some(&[]), &none).unwrap();
        assert_eq!(shown(&bridge), (1, vec![]));
        // A whole snapshot without the parent takes it out again.
        bridge.stage_changes(&[fact(8)], None, &none).unwrap();
        assert_eq!(shown(&bridge), (0, vec![replaced.value]));
    }

    #[test]
    fn material_replacement_succeeds_and_an_invalid_one_keeps_the_prior_material() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let color = NativeColor {
            r: 0.2,
            g: 0.4,
            b: 0.6,
            a: 1.0,
        };
        let request = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color,
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.5,
            texture_tint: color,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let original = bridge.create_material(request).expect("material");
        let replacement = bridge
            .replace_material(NativeMaterialUpdateRequest {
                material: original,
                replacement: request,
            })
            .expect("an identical descriptor is a valid replacement");
        assert_ne!(replacement.value, original.value);
        let state = &bridge.staged_ref().unwrap().state;
        assert!(!state.materials.contains_key(&original.value));
        assert!(state.materials.contains_key(&replacement.value));

        let invalid = NativeMaterialRequest {
            texture: NativeRenderResourceReference { value: 99 },
            ..request
        };
        bridge
            .replace_material(NativeMaterialUpdateRequest {
                material: replacement,
                replacement: invalid,
            })
            .expect_err("an unknown texture is refused");
        let state = &bridge.staged_ref().unwrap().state;
        assert!(state.materials.contains_key(&replacement.value));
    }

    #[test]
    fn material_metalness_and_hdr_colours_reach_the_descriptor_and_nan_is_refused() {
        let color = NativeColor {
            r: 1.0,
            g: 0.75,
            b: 0.3,
            a: 1.0,
        };
        let metal = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color,
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.35,
            texture_tint: color,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 1.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let resources = RenderResourceRegistry::default();
        let descriptor = material_descriptor("material/metal".to_owned(), metal, &resources)
            .expect("metal material")
            .0;
        assert_eq!(descriptor.metalness, 1.0);
        assert!(
            !descriptor.keep_dry,
            "a material wets with the scene by default"
        );
        let dry = material_descriptor(
            "material/dry".to_owned(),
            NativeMaterialRequest {
                keep_dry: true,
                sinks_under_snow: true,
                ..metal
            },
            &resources,
        )
        .expect("dry material")
        .0;
        assert!(dry.keep_dry, "KeepDry reaches the descriptor");
        assert!(
            dry.sinks_under_snow && !descriptor.sinks_under_snow,
            "SinksUnderSnow reaches the descriptor"
        );
        let glossy = material_descriptor(
            "material/glossy".to_owned(),
            NativeMaterialRequest {
                screen_reflection: 0.3,
                ..metal
            },
            &resources,
        )
        .expect("glossy material")
        .0;
        assert!(
            glossy.screen_reflection == 0.3 && descriptor.screen_reflection == 0.0,
            "ScreenReflection reaches the descriptor"
        );
        // Above-1 metalness and an HDR tint are a look; the renderer takes
        // metalness at most 1 where it shades.
        let hdr = NativeColor {
            r: 1.5,
            g: 2.0,
            b: 0.5,
            a: 1.0,
        };
        let over = material_descriptor(
            "material/over".to_owned(),
            NativeMaterialRequest {
                metalness: 1.5,
                texture_tint: hdr,
                ..metal
            },
            &resources,
        )
        .expect("bright metal")
        .0;
        assert_eq!(over.metalness, 1.5);
        assert_eq!(over.texture_tint, [1.5, 2.0, 0.5, 1.0]);
        // An alpha over 1 is drawn as given, with a warning.
        let (_, perceived) = material_descriptor(
            "material/over-alpha".to_owned(),
            NativeMaterialRequest {
                texture_tint: NativeColor { a: 1.5, ..hdr },
                ..metal
            },
            &resources,
        )
        .expect("an alpha over 1");
        assert!(perceived.is_some());
        // A mask cutoff outside 0 to 1 is drawn as given, with a warning.
        let (wide, perceived) = material_descriptor(
            "material/wide-cutoff".to_owned(),
            NativeMaterialRequest {
                alpha_mode: NativeMaterialAlphaMode::Mask,
                alpha_cutoff: 1.5,
                ..metal
            },
            &resources,
        )
        .expect("a cutoff over 1");
        assert_eq!(
            wide.alpha_mode,
            render_model::MaterialAlphaModeDescriptor::Mask { cutoff: 1.5 }
        );
        assert!(perceived.is_some());
        for refused in [
            NativeMaterialRequest {
                metalness: f32::NAN,
                ..metal
            },
            // A non-finite cutoff would reach the frame diffs, which a scene
            // snapshot writes as null and cannot read back.
            NativeMaterialRequest {
                alpha_mode: NativeMaterialAlphaMode::Mask,
                alpha_cutoff: f32::NAN,
                ..metal
            },
            NativeMaterialRequest {
                alpha_mode: NativeMaterialAlphaMode::Mask,
                alpha_cutoff: f32::INFINITY,
                ..metal
            },
            NativeMaterialRequest {
                texture_tint: NativeColor {
                    a: f32::INFINITY,
                    ..hdr
                },
                ..metal
            },
        ] {
            let error =
                material_descriptor("material/bad".to_owned(), refused, &resources).unwrap_err();
            assert_eq!(error.code(), "CSHARP_MATERIAL");
        }
    }

    #[test]
    fn material_texture_repeat_and_stochastic_tiling_reach_the_descriptor() {
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let plain = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 4.0,
            color,
            texture: NativeRenderResourceReference { value: 0 },
            roughness: 0.9,
            texture_tint: color,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let resources = RenderResourceRegistry::default();
        let descriptor = material_descriptor("material/plain".to_owned(), plain, &resources)
            .expect("plain material")
            .0;
        assert_eq!(
            descriptor.texture_transform, None,
            "a zero scale repeats once"
        );
        assert_eq!(descriptor.stochastic_tiling, None);
        let floor = NativeMaterialRequest {
            texture_scale: NativeVec2 {
                x: 1.0 / 3.0,
                y: 0.0,
            },
            texture_offset: NativeVec2 { x: 0.5, y: 0.25 },
            stochastic_tiling: 6.0,
            ..plain
        };
        let descriptor = material_descriptor("material/floor".to_owned(), floor, &resources)
            .expect("floor material")
            .0;
        assert_eq!(
            descriptor.texture_transform,
            Some(render_model::MaterialTextureTransformDescriptor {
                scale: [1.0 / 3.0, 1.0],
                offset: [0.5, 0.25],
            })
        );
        assert_eq!(
            descriptor.stochastic_tiling,
            Some(render_model::MaterialStochasticTilingDescriptor { contrast: 6.0 })
        );
        // A contrast under 1 is drawn as given; a negative one would raise a
        // zero weight to a negative power.
        let (soft, perceived) = material_descriptor(
            "material/soft".to_owned(),
            NativeMaterialRequest {
                stochastic_tiling: 0.5,
                ..floor
            },
            &resources,
        )
        .expect("a soft contrast");
        assert_eq!(soft.stochastic_tiling.unwrap().contrast, 0.5);
        assert!(perceived.is_some());
        let error = material_descriptor(
            "material/negative".to_owned(),
            NativeMaterialRequest {
                stochastic_tiling: -1.0,
                ..floor
            },
            &resources,
        )
        .unwrap_err();
        assert_eq!(error.code(), "CSHARP_MATERIAL");
    }

    #[test]
    fn a_directional_light_range_is_its_shadow_distance_and_reads_back() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let mut sun = point_light_request(93, None);
        sun.descriptor.kind = NativeLightKind::Directional;
        sun.descriptor.direction = NativeVec3 {
            x: -1.0,
            y: -2.0,
            z: 0.5,
        };
        sun.descriptor.range = 150.0;
        let light = bridge.create_light(sun).unwrap();
        let readout = bridge.read_light(light).unwrap();
        assert_eq!(readout.descriptor.kind, NativeLightKind::Directional);
        assert!(readout.descriptor.has_range);
        assert_eq!(readout.descriptor.range, 150.0);
        let staged = bridge.take_staged_call();
        assert!(staged.render_ops().iter().any(|op| matches!(
            op,
            render_model::RenderDiff::CreateLight {
                light: LightDescriptor::Directional {
                    range: Some(150.0),
                    ..
                },
                ..
            }
        )));
    }

    #[test]
    fn invalid_light_replacement_preserves_the_committed_owner_and_requested_facts() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let light = bridge.create_light(point_light_request(91, None)).unwrap();
        let staged = bridge.take_staged_call();
        bridge.commit(staged);

        bridge.begin_call();
        let mut invalid = point_light_request(92, None);
        invalid.descriptor.kind = NativeLightKind::Directional;
        invalid.descriptor.direction = NativeVec3::default();
        let error = bridge
            .replace_light(NativeLightUpdateRequest {
                light,
                replacement: invalid,
            })
            .unwrap_err();
        assert_eq!(error.code(), "CSHARP_LIGHT_DESCRIPTOR");

        let retained = bridge.read_light(light).unwrap();
        assert_eq!(retained.logical_id, 91);
        assert_eq!(retained.descriptor.kind, NativeLightKind::Point);
        bridge.destroy_light(light).unwrap();
        let staged = bridge.take_staged_call();
        assert!(matches!(
            staged.render_ops().as_slice(),
            [render_model::RenderDiff::Destroy { .. }]
        ));
        bridge.commit(staged);

        bridge.begin_call();
        bridge.destroy_light(light).unwrap();
        assert!(bridge.take_staged_call().render_frames().is_empty());
    }

    #[test]
    fn normal_maps_are_linear_textures_retained_beside_the_base_texture() {
        let mut content = BTreeMap::new();
        content.insert("stone.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let colour = bridge
            .open_resource(&resource_request("stone.png"))
            .unwrap();
        let mut data_request = resource_request("stone.png");
        data_request.color_space = NativeTextureColorSpace::Linear;
        let data = bridge.open_resource(&data_request).unwrap();
        assert_ne!(colour.handle, data.handle, "one PNG, two colour spaces");
        let resources = &bridge.staged_ref().unwrap().state.render_resources;
        let linear = resources
            .get(data.handle.value)
            .and_then(CsharpRenderResource::texture)
            .and_then(|texture| texture.payload.as_ref())
            .map(|payload| payload.color_space);
        assert_eq!(linear, Some(render_model::TextureColorSpace::Linear));

        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let request = |normal_map: NativeRenderResourceHandle| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference {
                value: colour.handle.value,
            },
            roughness: 0.8,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference {
                value: normal_map.value,
            },
            normal_scale: 0.5,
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let refused =
            material_descriptor("material/a".to_owned(), request(colour.handle), resources)
                .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_MATERIAL_NORMAL_MAP");
        let descriptor =
            material_descriptor("material/b".to_owned(), request(data.handle), resources)
                .unwrap()
                .0;
        let map = descriptor.normal_map.as_ref().expect("normal map");
        assert_eq!(map.scale, 0.5);
        let textures = texture_descriptors_for_material(&descriptor, resources).unwrap();
        assert_eq!(textures.len(), 2);
        assert_eq!(textures[1].id, map.texture);
        assert!(map.texture.ends_with("-linear"));
    }

    #[test]
    fn product_shaders_open_without_composing_and_are_retained_with_their_materials() {
        const TINT: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
    return standard_shade(surface) * material.parameters[0];
}
";
        let mut content = BTreeMap::new();
        content.insert(
            "shaders/tint.wgsl".to_owned(),
            crate::ContentBytes::from(TINT.as_bytes()),
        );
        content.insert(
            "shaders/broken.wgsl".to_owned(),
            crate::ContentBytes::from(
                TINT.replace("standard_shade(surface)", "missing")
                    .as_bytes(),
            ),
        );
        content.insert(
            "shaders/binary.wgsl".to_owned(),
            crate::ContentBytes::from(&[0xff_u8, 0xfe, 0x00][..]),
        );
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        // Composed where it draws, by the renderer, which names the file and
        // line of an error; opening it only reads it.
        let broken = bridge
            .open_resource(&resource_request("shaders/broken.wgsl"))
            .unwrap();
        assert_eq!(broken.kind, NativeRenderResourceKind::Shader);
        let refused = bridge
            .open_resource(&resource_request("shaders/binary.wgsl"))
            .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_SHADER");
        let shader = bridge
            .open_resource(&resource_request("shaders/tint.wgsl"))
            .unwrap();
        assert_eq!(shader.kind, NativeRenderResourceKind::Shader);

        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let parameter = csharp_engine_abi::NativeVec4 {
            x: 1.0,
            y: 0.5,
            z: 0.25,
            w: 1.0,
        };
        let request = |displacement_bound: f32| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            color: white,
            texture: NativeRenderResourceReference::default(),
            roughness: 0.8,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            triplanar_sharpness: 0.0,
            shader: csharp_engine_abi::NativeMaterialShader {
                shader: NativeRenderResourceReference {
                    value: shader.handle.value,
                },
                parameter_0: parameter,
                displacement_bound,
                ..Default::default()
            },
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        // A non-finite bound grows no box; a negative one is drawn as 0.
        let negative = bridge
            .create_material(request(-1.0))
            .expect("a negative bound");
        for bound in [f32::NAN, f32::INFINITY] {
            assert_eq!(
                bridge.create_material(request(bound)).unwrap_err().code(),
                "CSHARP_MATERIAL"
            );
        }
        let material = bridge.create_material(request(2.5)).unwrap();
        // Its shader compiles with this call's batch once the call ends,
        // whether or not anything draws it yet.
        assert_eq!(bridge.preparation_batch(), 1);
        assert!(bridge.staged_ref().unwrap().reconcile_resources);
        let resources = bridge.staged_ref().unwrap().state.projector.resources();
        let descriptor = resources.materials.last().unwrap();
        let used = descriptor
            .shader
            .as_ref()
            .expect("the material names its shader");
        assert_eq!(used.parameters[0], [1.0, 0.5, 0.25, 1.0]);
        assert_eq!(used.displacement_bound, 2.5);
        assert_eq!(resources.shaders.len(), 1);
        assert_eq!(resources.shaders[0].id, used.shader);
        assert_eq!(resources.shaders[0].path, "shaders/tint.wgsl");
        // Released while its material holds it, the shader stays until the
        // material goes, so the renderer never loses a shader in use.
        bridge.destroy_resource(shader.handle).unwrap();
        assert_eq!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .projector
                .resources()
                .shaders
                .len(),
            1
        );
        bridge.destroy_material(material).unwrap();
        bridge.destroy_material(negative).unwrap();
        let call = bridge.take_staged_call();
        assert!(call.state.projector.resources().shaders.is_empty());
    }

    #[test]
    fn shader_keywords_open_variants_and_shader_textures_are_held_by_their_materials() {
        const GLOW: &str = "#import rusty::types::Surface
#import rusty::material::{product_map_a, product_sampler_a}
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
#ifdef GLOW
    return standard_shade(surface) + textureSample(product_map_a, product_sampler_a, surface.uv);
#else
    return standard_shade(surface);
#endif
}
";
        let mut content = BTreeMap::new();
        content.insert(
            "shaders/glow.wgsl".to_owned(),
            crate::ContentBytes::from(GLOW.as_bytes()),
        );
        content.insert("noise.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let open = |bridge: &mut RuntimeAppearanceBridge, keywords: &'static str| {
            let mut request = resource_request("shaders/glow.wgsl");
            request.shader_keywords = NativeUtf8Slice {
                bytes: keywords.as_ptr(),
                len: keywords.len(),
            };
            bridge.open_resource(&request)
        };
        let plain = open(&mut bridge, "").unwrap();
        let glow = open(&mut bridge, "GLOW  EXTRA").unwrap();
        assert_ne!(
            plain.handle, glow.handle,
            "a keyword set is its own resource"
        );
        assert_eq!(
            open(&mut bridge, "EXTRA GLOW").unwrap().handle,
            glow.handle,
            "in any order"
        );
        let refused = open(&mut bridge, "NORMAL_MAP").unwrap_err();
        assert_eq!(refused.code(), "CSHARP_SHADER");
        assert_eq!(
            open(&mut bridge, "glow").unwrap_err().code(),
            "CSHARP_SHADER"
        );
        let resources = &bridge.staged_ref().unwrap().state.render_resources;
        let variant = resources.get(glow.handle.value).unwrap().shader().unwrap();
        assert_eq!(variant.keywords, ["EXTRA", "GLOW"]);

        let noise = bridge
            .open_resource(&resource_request("noise.png"))
            .unwrap();
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let request = |texture_a: u64, texture_b: u64| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            color: white,
            texture: NativeRenderResourceReference::default(),
            roughness: 0.8,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            triplanar_sharpness: 0.0,
            shader: csharp_engine_abi::NativeMaterialShader {
                shader: NativeRenderResourceReference {
                    value: glow.handle.value,
                },
                texture_a: NativeRenderResourceReference { value: texture_a },
                texture_b: NativeRenderResourceReference { value: texture_b },
                ..Default::default()
            },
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        assert_eq!(
            bridge
                .create_material(request(plain.handle.value, 0))
                .unwrap_err()
                .code(),
            "CSHARP_MATERIAL_SHADER",
            "a shader texture must be a texture"
        );
        let material = bridge
            .create_material(request(noise.handle.value, 0))
            .unwrap();
        let resources = bridge.staged_ref().unwrap().state.projector.resources();
        let used = resources.materials.last().unwrap().shader.clone().unwrap();
        let [Some(noise_id), None] = used.textures else {
            panic!("slot A holds the texture: {:?}", used.textures);
        };
        assert!(resources
            .textures
            .iter()
            .any(|texture| texture.id == noise_id));
        // Each texture keeps its slot: B alone leaves A white.
        let only_b = bridge
            .create_material(request(0, noise.handle.value))
            .unwrap();
        let resources = bridge.staged_ref().unwrap().state.projector.resources();
        let used = resources.materials.last().unwrap().shader.clone().unwrap();
        assert_eq!(used.textures, [None, Some(noise_id)]);
        bridge.destroy_material(only_b).unwrap();
        // Still held by the first material, it outlives its release.
        bridge.destroy_resource(noise.handle).unwrap();
        assert!(bridge.resource(noise.handle.value).is_ok());
        bridge.destroy_material(material).unwrap();
        let call = bridge.take_staged_call();
        assert!(call
            .state
            .render_resources
            .get(noise.handle.value)
            .is_none());
    }

    #[test]
    fn packed_mesh_resource_index_outside_its_vertices_is_refused() {
        const MESH: &str = "meshes/triangle.rmesh";
        const BAD: &str = "meshes/outside.rmesh";
        let triangle = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../fixtures/csharp-static-mesh/triangle.static-mesh.json"),
        )
        .unwrap();
        let triangle = serde_json::from_slice::<StaticMeshAsset>(&triangle).unwrap();
        let packed = render_model::pack_mesh_resources(
            std::slice::from_ref(&triangle.payload),
            render_model::MAX_MESH_RESOURCE_BYTES,
        )
        .unwrap();
        let MeshPayloadSource::Resource {
            positions_byte_offset,
            normals_byte_offset,
            indices_byte_offset,
            ..
        } = packed.payloads[0].source
        else {
            panic!("packed payload names its resource");
        };
        let bytes = packed.resources[0].bytes.clone();
        // Index 2, the last stream value, becomes 3: one past the vertices.
        let mut outside = bytes.clone();
        let last = outside.len() - 4;
        outside[last..].copy_from_slice(&3_u32.to_le_bytes());
        let content = Box::new(crate::content::RuntimeContentBridge::new(BTreeMap::from([
            (MESH.to_owned(), crate::ContentBytes::from(bytes)),
            (BAD.to_owned(), crate::ContentBytes::from(outside)),
        ])));
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.bind_content(&content);
        bridge.begin_call();
        let group = NativeMeshGroup {
            material_slot: 0,
            start: 0,
            count: 3,
        };
        let request = |resource| NativeStaticMeshAppearanceRequest {
            resource,
            encoding: 1,
            vertex_count: 3,
            index_count: 3,
            positions_byte_offset,
            normals_byte_offset,
            uvs_byte_offset: 0,
            colors_byte_offset: 0,
            indices_byte_offset,
            bounds_min: NativeVec3::default(),
            bounds_max: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 0.0,
            },
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            groups: &group,
            groups_len: 1,
        };
        // The packed resource header holds, so the file opens as a mesh.
        let good = bridge.open_resource(&resource_request(MESH)).unwrap();
        let bad = bridge.open_resource(&resource_request(BAD)).unwrap();
        let meshes = |bridge: &RuntimeAppearanceBridge| {
            bridge
                .staged
                .as_ref()
                .unwrap()
                .state
                .projector
                .resources()
                .static_meshes
                .iter()
                .count()
        };
        let before = meshes(&bridge);
        let error = unsafe { bridge.create_static_mesh(&request(bad.handle)) }.unwrap_err();
        assert_eq!(error.code(), "CSHARP_STATIC_MESH_LAYOUT");
        assert!(error.detail().contains("index 3"), "{}", error.detail());
        assert_eq!(meshes(&bridge), before, "a refused mesh is not retained");
        unsafe { bridge.create_static_mesh(&request(good.handle)) }.unwrap();
        assert_eq!(meshes(&bridge), before + 1);
    }

    #[test]
    fn reopened_content_resources_realize_without_rehashing() {
        const TEXTURE: &str = "textures/ß #1 ткань.png";
        const MESH: &str = "meshes/треугольник.rstatmsh";
        let mesh = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../fixtures/csharp-static-mesh/triangle.rstatmsh"),
        )
        .unwrap();
        let content = crate::content::RuntimeContentBridge::new(BTreeMap::from([
            (TEXTURE.to_owned(), crate::ContentBytes::from(RGBA_PNG)),
            (MESH.to_owned(), crate::ContentBytes::from(mesh)),
        ]));
        let content = Box::new(content);
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.bind_content(&content);
        bridge.begin_call();
        let first = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
        let again = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
        let mut repeat = resource_request(TEXTURE);
        repeat.wrap = NativeTextureWrap::Repeat;
        let repeat = bridge.open_resource(&repeat).unwrap();
        assert_eq!(first.handle, again.handle);
        assert_ne!(first.handle, repeat.handle);
        assert_eq!(
            [first.byte_length, repeat.byte_length],
            [RGBA_PNG.len() as u32; 2]
        );
        // A reloaded body is new content with its own identity, read afresh.
        const TILES: &[u8] =
            include_bytes!("../../../../fixtures/csharp-voxel-atlases/content/tiles.png");
        let mut content = content;
        content.reload(BTreeMap::from([(
            TEXTURE.to_owned(),
            crate::ContentBytes::from(TILES),
        )]));
        let reloaded = bridge.open_resource(&resource_request(TEXTURE)).unwrap();
        assert_ne!(reloaded.handle, first.handle);
        let reloaded = bridge
            .resource(reloaded.handle.value)
            .unwrap()
            .texture()
            .unwrap();
        assert_eq!((reloaded.width, reloaded.height), (4, 2));
        let frame = NativeSpriteAtlasFrame {
            frame_id: 0,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 0.5, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        };
        unsafe {
            bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                texture: first.handle,
                frames: &frame,
                frames_len: 1,
            })
        }
        .unwrap();
        let material = |texture: NativeRenderResourceHandle| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            texture: NativeRenderResourceReference {
                value: texture.value,
            },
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        for texture in [first.handle, first.handle, repeat.handle] {
            bridge.create_material(material(texture)).unwrap();
        }
        let texture_ids = {
            let state = &bridge.staged.as_ref().unwrap().state;
            [first.handle, repeat.handle].map(|handle| {
                state
                    .render_resources
                    .get(handle.value)
                    .unwrap()
                    .asset_identity()
                    .to_owned()
            })
        };
        let resources = bridge.staged.as_ref().unwrap().state.projector.resources();
        for id in &texture_ids {
            let texture = resources.textures.get(id).expect("material texture");
            assert_eq!((texture.width, texture.height), (2, 1));
        }
        // A binary static mesh is admitted from its descriptor, named by the
        // file's content identity (hashed once), and draws from the same body.
        let mesh_request = NativeStaticMeshContentAppearanceRequest {
            path: NativeUtf8Slice {
                bytes: MESH.as_ptr(),
                len: MESH.len(),
            },
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        };
        for _ in 0..2 {
            bridge
                .create_static_mesh_from_content(&mesh_request)
                .unwrap();
        }
        let state = &bridge.staged.as_ref().unwrap().state;
        let meshes = state
            .render_resources
            .iter()
            .filter(|resource| resource.kind() == CsharpRenderResourceKind::Mesh)
            .collect::<Vec<_>>();
        assert_eq!(meshes.len(), 1);
        let asset = state
            .projector
            .resources()
            .static_meshes
            .iter()
            .last()
            .unwrap();
        let streams = render_model::decode_mesh_resource_payload(&asset.payload, meshes[0].bytes())
            .expect("the renderer reads the admitted streams");
        let MeshPayloadSource::Inline { indices, .. } = streams.source else {
            unreachable!("decoded streams are inline");
        };
        assert_eq!(indices, [0, 1, 2]);
    }

    #[test]
    fn texture_sampling_variants_share_pixels_but_retain_distinct_handles_and_materials() {
        let mut content = BTreeMap::new();
        content.insert("tiles.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content.insert("alias.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let clamp = bridge
            .open_resource(&resource_request("tiles.png"))
            .unwrap();
        let mut repeat_request = resource_request("tiles.png");
        repeat_request.wrap = NativeTextureWrap::Repeat;
        let repeat = bridge.open_resource(&repeat_request).unwrap();
        let mut linear_request = repeat_request;
        linear_request.filter = NativeTextureFilter::Linear;
        let linear = bridge.open_resource(&linear_request).unwrap();
        assert_ne!(clamp.handle, repeat.handle);
        assert_ne!(repeat.handle, linear.handle);
        for path in ["tiles.png", "alias.png"] {
            let mut alias = resource_request(path);
            alias.wrap = NativeTextureWrap::Repeat;
            assert_eq!(bridge.open_resource(&alias).unwrap().handle, repeat.handle);
            assert_eq!(
                bridge
                    .open_resource(&resource_request(path))
                    .unwrap()
                    .handle,
                clamp.handle
            );
        }
        let clamp_resource = bridge.resource(clamp.handle.value).unwrap();
        let repeat_resource = bridge.resource(repeat.handle.value).unwrap();
        assert_eq!(clamp_resource.resource(), repeat_resource.resource());
        assert_eq!(clamp_resource.identity(), repeat_resource.identity());
        assert_ne!(
            clamp_resource.asset_identity(),
            repeat_resource.asset_identity()
        );
        assert_eq!(clamp_resource.texture().unwrap().wrap, TextureWrap::Clamp);
        assert_eq!(repeat_resource.texture().unwrap().wrap, TextureWrap::Repeat);
        assert_eq!(
            bridge
                .resource(linear.handle.value)
                .unwrap()
                .texture()
                .unwrap()
                .filter,
            TextureFilter::Linear
        );
        for resource in [clamp, repeat, linear] {
            bridge
                .create_material(NativeMaterialRequest {
                    texture_scale: NativeVec2::default(),
                    texture_offset: NativeVec2::default(),
                    stochastic_tiling: 0.0,
                    shader: Default::default(),
                    triplanar_sharpness: 0.0,
                    color: NativeColor {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    texture: NativeRenderResourceReference {
                        value: resource.handle.value,
                    },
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
                    water: Default::default(),
                    translucent_shadow: false,
                    screen_reflection: 0.0,
                })
                .unwrap();
        }
        let resources = bridge
            .staged
            .as_mut()
            .unwrap()
            .state
            .projector
            .resources_mut();
        assert_eq!(resources.textures.len(), 3);
        assert_eq!(
            resources
                .textures
                .iter()
                .filter(|texture| texture.wrap == TextureWrap::Clamp)
                .count(),
            1
        );
        assert_eq!(
            resources
                .textures
                .iter()
                .filter(|texture| texture.wrap == TextureWrap::Repeat)
                .count(),
            2
        );
    }

    #[test]
    fn sprites_retain_selected_sampling_and_typed_material_facts() {
        let mut content = BTreeMap::new();
        content.insert("sprite.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content.insert("normal.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content.insert("mask.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let mut sprite_texture_request = resource_request("sprite.png");
        sprite_texture_request.filter = NativeTextureFilter::Linear;
        sprite_texture_request.wrap = NativeTextureWrap::Repeat;
        let sprite_texture = bridge
            .open_resource(&sprite_texture_request)
            .expect("selected sprite texture");
        let normal_texture = bridge
            .open_resource(&resource_request("normal.png"))
            .expect("selected normal texture");
        let tint_mask = bridge
            .open_resource(&resource_request("mask.png"))
            .expect("tint mask texture");
        let emission_map = bridge
            .open_resource(&resource_request("glow.png"))
            .expect("emission map texture");
        let frames = [NativeSpriteAtlasFrame {
            frame_id: 7,
            uv_min: NativeVec2::default(),
            uv_max: NativeVec2 { x: 1.0, y: 1.0 },
            has_size: false,
            size: NativeVec2::default(),
        }];
        let atlas = unsafe {
            bridge
                .create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                    texture: sprite_texture.handle,
                    frames: frames.as_ptr(),
                    frames_len: frames.len(),
                })
                .expect("atlas")
        };
        let mut request = atlas_sprite_request(atlas, 7);
        request.material = NativeSpriteMaterialDescriptor {
            lighting: NativeSpriteLightingMode::AuthoredNormal,
            normal_texture: NativeRenderResourceReference {
                value: normal_texture.handle.value,
            },
            depth_texture: NativeRenderResourceReference::default(),
            normal_strength: 1.5,
            normal_bias: 0.1,
            alpha_mode: NativeSpriteAlphaMode::Mask,
            alpha_cutoff: 0.4,
            shadow: NativeSpriteShadowPolicy::CastAndReceive,
            blend: NativeSpriteBlendMode::Alpha,
            softness_metres: 0.0,
            tint_mask: NativeRenderResourceReference {
                value: tint_mask.handle.value,
            },
            emission_color: NativeVec3 {
                x: 1.0,
                y: 0.5,
                z: 0.25,
            },
            emission_intensity: 3.0,
            emission_map: NativeRenderResourceReference {
                value: emission_map.handle.value,
            },
            wind_bend: 0.25,
            wind_whole_texels: true,
            authored_facing: 0.0,
        };
        let appearance = bridge
            .create_sprite_from_atlas(request)
            .expect("typed sprite material");
        let normal_identity = bridge
            .resource(normal_texture.handle.value)
            .unwrap()
            .asset_identity()
            .to_owned();
        let mask_identity = bridge
            .resource(tint_mask.handle.value)
            .unwrap()
            .asset_identity()
            .to_owned();
        let emission_identity = bridge
            .resource(emission_map.handle.value)
            .unwrap()
            .asset_identity()
            .to_owned();
        let resources = bridge
            .staged
            .as_mut()
            .unwrap()
            .state
            .projector
            .resources_mut();
        let atlas_texture = resources
            .textures
            .iter()
            .find(|texture| texture.id == "texture/atlas-1")
            .expect("atlas texture");
        assert_eq!(atlas_texture.filter, TextureFilter::Linear);
        assert_eq!(atlas_texture.wrap, TextureWrap::Repeat);
        assert!(
            resources
                .textures
                .iter()
                .any(|texture| texture.id == normal_identity),
            "normal map must be present in the retained resource baseline"
        );
        assert!(
            resources
                .textures
                .iter()
                .any(|texture| texture.id == mask_identity),
            "tint mask must be present in the retained resource baseline"
        );
        assert!(
            resources
                .textures
                .iter()
                .any(|texture| texture.id == emission_identity),
            "emission map must be present in the retained resource baseline"
        );
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        let mut world = render_presentation::PresentationWorld::default();
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        let encoded = serde_json::to_string(&world.snapshot().frame).unwrap();
        assert!(encoded.contains("sprite/atlas-1"));
        assert!(encoded.contains("authoredNormal"));
        assert!(encoded.contains("castAndReceive"));
        assert!(encoded.contains(&format!("\"tintMask\":\"{mask_identity}\"")));
        assert!(encoded.contains(&format!("\"emissionMap\":\"{emission_identity}\"")));
        assert!(encoded.contains("\"emissionIntensity\":3.0"));
        assert!(encoded.contains("\"windBend\":0.25"));
        assert!(encoded.contains("\"windWholeTexels\":true"));
        bridge.commit(call);
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_sprite_atlas(atlas).unwrap();
        bridge.destroy_resource(sprite_texture.handle).unwrap();
        bridge.destroy_resource(normal_texture.handle).unwrap();
        bridge.destroy_resource(tint_mask.handle).unwrap();
        bridge.destroy_resource(emission_map.handle).unwrap();
        let call = bridge.take_staged_call();
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        assert!(
            !world.snapshot().frame.ops.iter().any(|op| matches!(
                op,
                RenderDiff::DefineTexture { .. }
                    | RenderDiff::DefineSpriteAtlas { .. }
                    | RenderDiff::CreateSprite { .. }
            )),
            "fresh unloaded baseline cannot retain an atlas or either of its texture sources"
        );
    }

    #[test]
    fn selected_resources_are_deduplicated_and_create_time_only() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "selected.png".to_owned(),
            crate::ContentBytes::from(RGBA_PNG),
        );
        content_resources.insert(
            "unselected.png".to_owned(),
            crate::ContentBytes::from(&b"not an RGBA PNG"[..]),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);

        bridge.begin_call();
        let selected = bridge
            .open_resource(&resource_request("selected.png"))
            .expect("selected RGBA texture");
        assert_eq!(
            bridge
                .open_resource(&resource_request("selected.png"))
                .expect("reopened resource")
                .handle
                .value,
            selected.handle.value
        );
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.render_resources.len(),
            1
        );
        let staged = bridge.take_staged_call();
        bridge.commit(staged);

        // A `.png` body the PNG decoder cannot read a header from is trusted
        // content: it opens with an unknown size, and the renderer reports it
        // when it decodes the texture.
        bridge.begin_call();
        let unreadable = bridge
            .open_resource(&resource_request("unselected.png"))
            .expect("trusted content opens");
        let texture = bridge
            .resource(unreadable.handle.value)
            .unwrap()
            .texture()
            .unwrap();
        assert_eq!((texture.width, texture.height), (0, 0));
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.render_resources.len(),
            2
        );
    }

    #[test]
    fn render_resource_release_counts_owners_guards_live_materials_and_reopens_fresh_slot() {
        let mut content = BTreeMap::new();
        content.insert(
            "release.png".to_owned(),
            crate::ContentBytes::from(RGBA_PNG),
        );
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());

        bridge.begin_call();
        let first = bridge
            .open_resource(&resource_request("release.png"))
            .unwrap();
        let duplicate = bridge
            .open_resource(&resource_request("release.png"))
            .unwrap();
        assert_eq!(first.handle, duplicate.handle);
        bridge
            .destroy_resource(first.handle)
            .expect("one duplicate owner released");
        assert!(bridge.resource(first.handle.value).is_ok());
        bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color: NativeColor {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                texture: NativeRenderResourceReference {
                    value: first.handle.value,
                },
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
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            })
            .unwrap();
        // Released while its material holds it: the caller's ownership ends,
        // and the texture lives on until the material lets go.
        bridge.destroy_resource(first.handle).unwrap();
        assert!(bridge.resource(first.handle.value).is_ok());
        let warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .map(|event| event.message().to_owned())
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("held 1 time(s), first by a live material"));
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        let call = bridge.take_staged_call();
        let mut world = render_presentation::PresentationWorld::default();
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        assert!(world
            .snapshot()
            .frame
            .ops
            .iter()
            .any(|op| matches!(op, RenderDiff::DefineTexture { .. })));
        bridge.commit(call);
        bridge.begin_call();
        bridge
            .destroy_material(NativeMaterialHandle { value: 1 })
            .unwrap();
        // The call that lets go of the last holder frees it.
        let call = bridge.take_staged_call();
        assert!(call
            .state
            .render_resources
            .get(first.handle.value)
            .is_none());
        for output in &call.outputs {
            if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                world.apply(frame.clone()).unwrap();
            }
        }
        assert!(
            !world.snapshot().frame.ops.iter().any(|op| matches!(
                op,
                RenderDiff::DefineTexture { .. } | RenderDiff::DefineMaterial { .. }
            )),
            "fresh unloaded baseline has no stale texture or material definition"
        );
        bridge.commit(call);

        bridge.begin_call();
        let reopened = bridge
            .open_resource(&resource_request("release.png"))
            .unwrap();
        assert_ne!(
            reopened.handle, first.handle,
            "released handles stay tombstoned"
        );
    }

    #[test]
    fn material_updates_hold_exactly_the_textures_the_material_names() {
        let mut content = BTreeMap::new();
        content.insert("foam.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        content.insert("glow.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let foam = bridge.open_resource(&resource_request("foam.png")).unwrap();
        let glow = bridge
            .open_resource(&NativeRenderResourceRequest {
                // Sampled differently, so a resource apart from the foam.
                filter: NativeTextureFilter::Linear,
                ..resource_request("glow.png")
            })
            .unwrap();
        assert_ne!(foam.handle, glow.handle);
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let water = |foam_texture: u64, emission_map: u64| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: Default::default(),
            roughness: 0.1,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Blend,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: Default::default(),
            normal_scale: 1.0,
            emission_map: NativeRenderResourceReference {
                value: emission_map,
            },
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
            water: NativeMaterialWater {
                shallow_color: white,
                deep_color: white,
                depth_scale: 2.0,
                shoreline_width: 0.5,
                foam_threshold: 0.5,
                wave_scale: 4.0,
                foam_texture: NativeRenderResourceReference {
                    value: foam_texture,
                },
                ..Default::default()
            },
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let material = bridge.create_material(water(0, 0)).unwrap();
        // Updated to name a foam texture and an emission map, twice: each
        // is held once.
        for _ in 0..2 {
            bridge
                .update_material(NativeMaterialUpdateRequest {
                    material,
                    replacement: water(foam.handle.value, glow.handle.value),
                })
                .unwrap();
        }
        for texture in [foam.handle, glow.handle] {
            assert!(bridge
                .staged
                .as_ref()
                .unwrap()
                .state
                .render_resources
                .held(texture.value));
        }
        // Updated to name neither: both are let go.
        bridge
            .update_material(NativeMaterialUpdateRequest {
                material,
                replacement: water(0, 0),
            })
            .unwrap();
        // A replacement holds what it names, and releases what it replaced.
        let material = bridge
            .replace_material(NativeMaterialUpdateRequest {
                material,
                replacement: water(foam.handle.value, glow.handle.value),
            })
            .unwrap();
        for texture in [foam.handle, glow.handle] {
            assert!(bridge
                .staged
                .as_ref()
                .unwrap()
                .state
                .render_resources
                .held(texture.value));
        }
        bridge
            .replace_material(NativeMaterialUpdateRequest {
                material,
                replacement: water(0, 0),
            })
            .unwrap();
        bridge.destroy_resource(foam.handle).unwrap();
        bridge.destroy_resource(glow.handle).unwrap();
        assert!(bridge.resource(foam.handle.value).is_err());
        assert!(bridge.resource(glow.handle.value).is_err());
        bridge.end_call();
    }

    #[test]
    fn render_resource_release_under_the_retained_sky_warns_and_goes_ahead() {
        let mut content = BTreeMap::new();
        content.insert("sky.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let mut camera = crate::camera_view::RuntimeCameraViewBridge::new();
        bridge.bind_camera_view(&camera);

        bridge.begin_call();
        let sky = bridge.open_resource(&resource_request("sky.png")).unwrap();
        let call = bridge.take_staged_call();
        bridge.commit(call);

        camera.begin_call();
        assert_eq!(
            unsafe {
                crate::camera_view::set_sky_background(
                    (&mut camera as *mut crate::camera_view::RuntimeCameraViewBridge).cast(),
                    sky.handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let call = camera.take_staged_call().unwrap();
        camera.commit(call);

        bridge.begin_call();
        bridge.destroy_resource(sky.handle).unwrap();
        assert!(bridge.resource(sky.handle.value).is_err());
        let warnings = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_RENDER_RESOURCE_IN_USE")
            .count();
        assert_eq!(warnings, 1);
        bridge.end_call();
    }

    fn triangle_mesh_document() -> StaticMeshAsset {
        StaticMeshAsset {
            asset: "mesh/test".to_owned(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: 3,
                    index_count: 3,
                    index_width: MeshIndexWidth::U32,
                    attributes: vec![
                        MeshAttribute {
                            name: MeshAttributeName::Position,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                        MeshAttribute {
                            name: MeshAttributeName::Normal,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                    ],
                },
                groups: vec![MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: 3,
                }],
                bounds: MeshBoundsDescriptor {
                    min: [0.0, 0.0, 0.0],
                    max: [1.0, 1.0, 0.0],
                },
                source: MeshPayloadSource::Inline {
                    positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                    normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
                    uvs: None,
                    colors: None,
                    indices: vec![0, 1, 2].into(),
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/test".to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        }
    }

    fn mesh_content_request() -> NativeStaticMeshContentAppearanceRequest {
        NativeStaticMeshContentAppearanceRequest {
            path: NativeUtf8Slice {
                bytes: b"mesh.json".as_ptr(),
                len: b"mesh.json".len(),
            },
            color: NativeColor {
                r: 0.2,
                g: 0.3,
                b: 0.4,
                a: 1.0,
            },
        }
    }

    #[test]
    fn colours_and_content_slots_are_admitted_by_the_call_that_supplies_them() {
        // The projection retains admitted values as they are, so the call
        // that supplies a colour refuses it. A content group whose slot
        // names no material is admitted, and draws with the lit fallback.
        let mut unbound = triangle_mesh_document();
        unbound.payload.groups[0].material_slot = 1;
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "mesh.json".to_owned(),
            crate::ContentBytes::from(
                serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
            ),
        );
        content_resources.insert(
            "unbound.json".to_owned(),
            crate::ContentBytes::from(serde_json::to_vec(&unbound).expect("mesh JSON")),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        bridge.begin_call();
        let invalid = NativeColor {
            r: f32::NAN,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let primitive = bridge.create_primitive(NativePrimitiveAppearanceRequest {
            color: invalid,
            ..primitive_request()
        });
        assert_eq!(primitive.unwrap_err().code(), "CSHARP_PRIMITIVE_COLOR");
        let mesh =
            bridge.create_static_mesh_from_content(&NativeStaticMeshContentAppearanceRequest {
                color: NativeColor {
                    r: f32::INFINITY,
                    ..invalid
                },
                ..mesh_content_request()
            });
        assert_eq!(mesh.unwrap_err().code(), "CSHARP_STATIC_MESH_COLOR");
        // A refused content mesh retains nothing.
        let state = &bridge.staged_ref().unwrap().state;
        assert_eq!(state.render_resources.iter().count(), 0);
        assert!(state.projector.resources().static_meshes.is_empty());

        let primitive = bridge.create_primitive(primitive_request()).unwrap();
        let mesh = bridge
            .create_static_mesh_from_content(&mesh_content_request())
            .unwrap();
        let unbound = bridge
            .create_static_mesh_from_content(&NativeStaticMeshContentAppearanceRequest {
                path: NativeUtf8Slice {
                    bytes: b"unbound.json".as_ptr(),
                    len: b"unbound.json".len(),
                },
                ..mesh_content_request()
            })
            .expect("an unbound group slot is admitted");
        let mut facts = [
            appearance_fact(primitive),
            appearance_fact(mesh),
            appearance_fact(unbound),
        ];
        facts[1].object_id = 8;
        facts[2].object_id = 9;
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.expect("admitted values");
    }

    #[test]
    fn disposing_appearances_costs_what_they_hold_not_the_live_count() {
        // #9801: each disposal used to scan every live holder for every
        // internal resource, and the renderer catalog and paths for entries
        // it removed, so retiring N appearances took O(N²). Content meshes
        // are internal resources, and each content mesh and legacy sprite
        // adds catalog entries of its own.
        #[derive(Clone, Copy, Debug)]
        enum Kind {
            /// Atlas sprites with a content mesh every 100.
            AtlasSprites,
            ContentMeshes,
            LegacySprites,
        }
        // A disposal is timed in catalogs 32× apart: alike when it costs what
        // the appearance holds, 32× when it passes over the live count.
        // Windows of the same disposals alternate between the two catalogs
        // and the quickest of each is compared, so the tests running beside
        // this one slow both alike (#11617: timing a whole pass of each size
        // failed full-suite runs, as #11598's did). Under heavy load the
        // larger catalog still loses its cache to them and runs up to 6×
        // slower, so the sizes are far enough apart to clear that.
        const SMALL: usize = 500;
        const LARGE: usize = 16_000;
        const DISPOSALS: usize = 100;
        const ROUNDS: usize = 7;
        /// Linear is 1×, and up to 6× with the cache lost; a pass over the
        /// live count per disposal is 32×.
        const BOUND: u32 = 12;
        /// A content mesh among the atlas sprites every this many.
        const MESH_EVERY: usize = 100;
        struct Catalog {
            kind: Kind,
            bridge: RuntimeAppearanceBridge,
            texture: NativeRenderResourceHandle,
            atlas: NativeSpriteAtlasHandle,
            live: std::collections::VecDeque<NativeAppearanceHandle>,
            made: usize,
            size: usize,
        }
        impl Catalog {
            /// `size` live appearances of `kind`, in one call left open.
            fn new(kind: Kind, size: usize) -> Self {
                let mut content_resources = BTreeMap::new();
                content_resources
                    .insert("atlas.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
                content_resources.insert(
                    "mesh.json".to_owned(),
                    crate::ContentBytes::from(
                        serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
                    ),
                );
                let mut bridge = RuntimeAppearanceBridge::new(
                    RuntimeAppearanceCatalog::default(),
                    content_resources,
                );
                let frames = [NativeSpriteAtlasFrame {
                    frame_id: 7,
                    uv_min: NativeVec2::default(),
                    uv_max: NativeVec2 { x: 1.0, y: 1.0 },
                    has_size: false,
                    size: NativeVec2::default(),
                }];
                bridge.begin_call();
                let texture = bridge
                    .open_resource(&resource_request("atlas.png"))
                    .expect("atlas texture")
                    .handle;
                let atlas = unsafe {
                    bridge.create_sprite_atlas(&NativeSpriteAtlasCreateRequest {
                        texture,
                        frames: frames.as_ptr(),
                        frames_len: frames.len(),
                    })
                }
                .expect("atlas");
                let mut catalog = Self {
                    kind,
                    bridge,
                    texture,
                    atlas,
                    live: std::collections::VecDeque::with_capacity(size + size / MESH_EVERY + 1),
                    made: 0,
                    size,
                };
                catalog.refill();
                catalog
            }

            /// Create appearances until `size` are live.
            fn refill(&mut self) {
                while self.live.len() < self.size {
                    let created = match self.kind {
                        Kind::AtlasSprites => {
                            if self.made.is_multiple_of(MESH_EVERY) {
                                self.live.push_back(
                                    self.bridge
                                        .create_static_mesh_from_content(&mesh_content_request())
                                        .expect("mesh"),
                                );
                            }
                            self.bridge
                                .create_sprite_from_atlas(atlas_sprite_request(self.atlas, 7))
                        }
                        Kind::ContentMeshes => self
                            .bridge
                            .create_static_mesh_from_content(&mesh_content_request()),
                        Kind::LegacySprites => self
                            .bridge
                            .create_sprite(legacy_sprite_request(self.texture)),
                    };
                    self.live.push_back(created.expect("appearance"));
                    self.made += 1;
                }
            }

            /// `DISPOSALS` disposals of the oldest live appearances, then
            /// untimed creations back to `size`.
            fn window(&mut self) -> std::time::Duration {
                let started = std::time::Instant::now();
                for _ in 0..DISPOSALS {
                    let appearance = self.live.pop_front().expect("a live appearance");
                    self.bridge.destroy_appearance(appearance).expect("dispose");
                }
                let elapsed = started.elapsed();
                self.refill();
                elapsed
            }

            /// Dispose every appearance: only the atlas and its texture stay.
            fn finish(mut self) {
                let kind = self.kind;
                while let Some(appearance) = self.live.pop_front() {
                    self.bridge.destroy_appearance(appearance).expect("dispose");
                }
                let resources = self
                    .bridge
                    .staged_ref()
                    .unwrap()
                    .state
                    .projector
                    .resources();
                assert!(resources.static_meshes.is_empty() && resources.materials.is_empty());
                assert_eq!(resources.textures.len(), 1, "{kind:?}: the atlas's texture");
                assert_eq!(resources.sprite_atlases.len(), 1, "{kind:?}: the atlas");
                self.bridge.end_call();
                assert_eq!(
                    self.bridge.state.render_resources.len(),
                    1,
                    "{kind:?}: only the atlas texture stays"
                );
            }
        }

        for kind in [Kind::AtlasSprites, Kind::ContentMeshes, Kind::LegacySprites] {
            let (mut small, mut large) = (Catalog::new(kind, SMALL), Catalog::new(kind, LARGE));
            let (mut quickest_small, mut quickest_large) =
                (std::time::Duration::MAX, std::time::Duration::MAX);
            for _ in 0..ROUNDS {
                quickest_small = quickest_small.min(small.window());
                quickest_large = quickest_large.min(large.window());
            }
            assert!(
                quickest_large < quickest_small * BOUND,
                "{kind:?}: {DISPOSALS} disposals took {quickest_large:?} among {LARGE}, \
                 {quickest_small:?} among {SMALL}"
            );
            small.finish();
            large.finish();
        }
    }

    #[test]
    fn a_call_naming_an_undefined_material_draws_its_fallback_and_warns() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.begin_call();
        let projector = &mut bridge.staged_mut().unwrap().state.projector;
        let mut textured = render_material(
            "material/textured".to_owned(),
            NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
        );
        textured.texture = Some("texture/absent".to_owned());
        projector.resources_mut().materials.push(textured);
        projector.reconcile().expect("not refused");
        bridge.end_call();
        let warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_APPEARANCE_MISSING_REFERENCE")
            .map(|event| event.message().to_owned())
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("texture/absent") && warnings[0].contains("white"));
    }

    #[test]
    fn a_call_reconciles_the_resources_it_changed_not_the_whole_catalog() {
        // #9809: every call that changed resources used to validate and diff
        // the whole renderer catalog, so a content mesh created, or disposed,
        // per call took O(N) each. A call is timed on catalogs 8× apart: alike
        // when it touches what it changed, 8× when it passes over the catalog.
        // Windows of the same calls alternate between the two catalogs and
        // the quickest of each is compared, so the tests running beside this
        // one slow both alike (#11598: timing a whole pass of each size, one
        // after the other, failed one full-suite run in three to six).
        const SMALL: usize = 1_000;
        const LARGE: usize = 8_000;
        const CALLS: usize = 100;
        const ROUNDS: usize = 5;
        /// Linear is 1×; a pass over the catalog per call is 8×.
        const BOUND: u32 = 4;
        struct Catalog {
            bridge: RuntimeAppearanceBridge,
            published: Vec<(u64, NativeAppearanceHandle)>,
            next: u64,
        }
        impl Catalog {
            fn new(count: usize) -> Self {
                let mut content_resources = BTreeMap::new();
                content_resources.insert(
                    "mesh.json".to_owned(),
                    crate::ContentBytes::from(
                        serde_json::to_vec(&triangle_mesh_document()).expect("mesh JSON"),
                    ),
                );
                let mut catalog = Self {
                    bridge: RuntimeAppearanceBridge::new(
                        RuntimeAppearanceCatalog::default(),
                        content_resources,
                    ),
                    published: Vec::with_capacity(count + CALLS),
                    next: 1,
                };
                for _ in 0..count {
                    catalog.create();
                }
                catalog
            }

            /// One call creating a content mesh and publishing an object
            /// drawing it.
            fn create(&mut self) {
                self.bridge.begin_call();
                let mesh = self
                    .bridge
                    .create_static_mesh_from_content(&mesh_content_request())
                    .expect("mesh");
                let fact = NativeAppearanceFact {
                    object_id: self.next,
                    ..appearance_fact(mesh)
                };
                self.next += 1;
                self.bridge
                    .stage_changes(&[fact], Some(&[]), &BTreeMap::new())
                    .expect("publish the mesh");
                self.bridge.end_call();
                self.published.push((fact.object_id, mesh));
            }

            /// One call removing the newest object and disposing its mesh.
            fn dispose(&mut self) {
                let (object, mesh) = self.published.pop().expect("a published object");
                self.bridge.begin_call();
                self.bridge
                    .stage_changes(&[], Some(&[object]), &BTreeMap::new())
                    .expect("remove the object");
                self.bridge.destroy_appearance(mesh).expect("dispose");
                self.bridge.end_call();
            }

            /// `CALLS` creations and as many disposals, leaving the catalog
            /// its size.
            fn window(&mut self) -> std::time::Duration {
                let started = std::time::Instant::now();
                for _ in 0..CALLS {
                    self.create();
                }
                for _ in 0..CALLS {
                    self.dispose();
                }
                started.elapsed()
            }
        }

        let (mut small, mut large) = (Catalog::new(SMALL), Catalog::new(LARGE));
        let (mut quickest_small, mut quickest_large) =
            (std::time::Duration::MAX, std::time::Duration::MAX);
        for _ in 0..ROUNDS {
            quickest_small = quickest_small.min(small.window());
            quickest_large = quickest_large.min(large.window());
        }
        assert!(
            quickest_large < quickest_small * BOUND,
            "{CALLS} calls of each kind took {quickest_large:?} on {LARGE} objects, \
             {quickest_small:?} on {SMALL}"
        );
        while !small.published.is_empty() {
            small.dispose();
        }
        let resources = small.bridge.state.projector.resources();
        assert!(resources.static_meshes.is_empty() && resources.materials.is_empty());
        assert!(small.bridge.state.render_resources.is_empty());
    }

    #[test]
    fn inline_static_mesh_content_packs_one_selected_resource_for_retained_appearances() {
        let document = triangle_mesh_document();
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "mesh.json".to_owned(),
            crate::ContentBytes::from(serde_json::to_vec(&document).expect("mesh JSON")),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let request = mesh_content_request();

        bridge.begin_call();
        let first = bridge
            .create_static_mesh_from_content(&request)
            .expect("first retained appearance");
        let imported_bytes = bridge.imports.cached("mesh.json").unwrap().shared_bytes();
        let second = bridge
            .create_static_mesh_from_content(&request)
            .expect("second retained appearance");
        assert!(imported_bytes.same(&bridge.imports.cached("mesh.json").unwrap().shared_bytes()));
        let fact = appearance_fact(first);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("publish the first mesh");
        let staged = bridge.take_staged_call();
        bridge.commit(staged);

        assert_eq!(bridge.state.render_resources.len(), 1);
        let resources = bridge.state.projector.resources_mut();
        assert_eq!(resources.static_meshes.len(), 2);
        assert_eq!(resources.materials.len(), 2);

        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("remove visible mesh");
        bridge
            .destroy_appearance(first)
            .expect("first static appearance release");
        assert_eq!(
            bridge.staged.as_ref().unwrap().state.render_resources.len(),
            1
        );
        bridge
            .destroy_appearance(second)
            .expect("last static appearance release");
        // Releases are published with the call's other resource changes.
        let mut staged = bridge.take_staged_call();
        assert!(staged.state.render_resources.is_empty());
        assert!(staged.render_frames().iter().any(|frame| frame.ops.iter().any(|op| {
            matches!(op, render_model::RenderDiff::ReleaseStaticMesh { asset } if asset == &format!("mesh/native-{}", first.value))
        })), "disposing the published appearance releases its GPU mesh definition");
        let resources = staged.state.projector.resources_mut();
        assert!(resources.static_meshes.is_empty());
        assert!(resources.materials.is_empty());
    }

    /// A GLB of Gaussian splats (`docs/splat-characters.md`) opens as an
    /// animated mesh and publishes its definition and instance as one does.
    #[test]
    fn a_splat_glb_opens_as_an_animated_mesh() {
        let floats = |values: &[f32]| {
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>()
        };
        let mut bin = floats(&[0.0, 1.0, 0.0, 0.2, 1.1, 0.0]);
        bin.extend(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
        bin.extend(floats(&[0.05; 6]));
        bin.extend([200, 100, 50, 255, 50, 100, 200, 255]);
        let view = |offset: usize, length: usize| serde_json::json!({"buffer": 0, "byteOffset": offset, "byteLength": length});
        let document = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "body", "mesh": 0}],
            "meshes": [{"primitives": [{"mode": 0, "attributes":
                {"POSITION": 0, "_ROTATION": 1, "_SCALE": 2, "_COLOR": 3}}]}],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
                 "min": [0.0, 1.0, 0.0], "max": [0.2, 1.1, 0.0]},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
                {"bufferView": 2, "componentType": 5126, "count": 2, "type": "VEC3"},
                {"bufferView": 3, "componentType": 5121, "normalized": true, "count": 2, "type": "VEC4"},
            ],
            "bufferViews": [view(0, 24), view(24, 32), view(56, 24), view(80, 8)],
            "buffers": [{"byteLength": bin.len()}],
        });
        let mut json = serde_json::to_vec(&document).unwrap();
        json.resize(json.len().div_ceil(4) * 4, b' ');
        let mut glb = Vec::new();
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((28 + json.len() + bin.len()) as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        let mut content = BTreeMap::new();
        content.insert("splats.glb".to_owned(), crate::ContentBytes::from(glb));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.begin_call();
        let path = b"splats.glb";
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .expect("a splat GLB is admitted");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        let ops: Vec<_> = call
            .outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(frame) => Some(&frame.ops),
                _ => None,
            })
            .flatten()
            .collect();
        let bounds = ops
            .iter()
            .find_map(|op| match op {
                RenderDiff::DefineAnimatedMesh { asset } => Some(asset.bounds),
                _ => None,
            })
            .expect("the splats are defined");
        // The Gaussians' centres to three standard deviations.
        assert!((bounds.min[0] + 0.15).abs() < 1e-4 && (bounds.max[1] - 1.25).abs() < 1e-4);
        assert!(ops
            .iter()
            .any(|op| matches!(op, RenderDiff::CreateAnimatedMeshInstance { .. })));
    }

    /// A clip pack that lacks two of the primary's leaf joints binds by joint
    /// names with one warning naming them, and its clips leave those joints
    /// at rest. A pack whose rig differs binds by rig with one warning.
    #[test]
    fn a_clip_pack_missing_leaf_joints_binds_with_one_warning_and_leaves_them_at_rest() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        // The pack is the character with its two toe joints renamed (same
        // length, so the GLB's chunk sizes hold): it lacks `LeftToes` and
        // `RightToes`, which its `run` clip turns in the character's own.
        let mut pack_glb = CHARACTER_GLB.to_vec();
        for (from, to) in [
            (&b"\"LeftToes\""[..], &b"\"LeftToeZ\""[..]),
            (&b"\"RightToes\""[..], &b"\"RightToeZ\""[..]),
        ] {
            let at = pack_glb
                .windows(from.len())
                .position(|window| window == from)
                .expect("the joint is named once");
            pack_glb[at..at + to.len()].copy_from_slice(to);
        }
        let mut content = BTreeMap::new();
        content.insert(
            "primary.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        content.insert("pack.glb".to_owned(), crate::ContentBytes::from(pack_glb));
        let utf8 = |bytes: &'static [u8]| NativeUtf8Slice {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        let open = |bridge: &mut RuntimeAppearanceBridge| {
            bridge.begin_call();
            let primary = bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: utf8(b"primary.glb"),
                    deferred: false,
                })
                .expect("the primary is admitted");
            let pack = bridge
                .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                    path: utf8(b"pack.glb"),
                })
                .expect("the pack is admitted");
            NativeAnimationClipPackAssociationRequest {
                primary_mesh: primary,
                clip_pack: pack,
                producer: utf8(b"fixture"),
                license: utf8(b"CC0-1.0"),
            }
        };
        let warnings = |sink: &RuntimeDiagnosticsSink| {
            sink.snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_ANIMATION_CLIP_PACK_RIG")
                .map(|event| event.message().to_owned())
                .collect::<Vec<_>>()
        };

        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content.clone());
        bridge.bind_diagnostics_sink(sink.clone());
        let associate = open(&mut bridge);
        for _ in 0..2 {
            bridge
                .associate_clip_pack(&associate, AnimationClipPackBinding::JointNames)
                .expect("the pack binds");
        }
        let published = warnings(&sink);
        assert_eq!(published.len(), 1, "{published:?}");
        assert!(published[0].contains("2 of") && published[0].contains("`LeftToes`, `RightToes`"));

        let primary = bridge.resource(associate.primary_mesh.value).unwrap();
        let pack = bridge.resource(associate.clip_pack.value).unwrap();
        let mesh = primary.animated_mesh().unwrap();
        assert_eq!(mesh.clip_packs.len(), 1);
        let model = ::animation_pose::PoseModel::decode(mesh, primary.bytes(), |identity| {
            (identity == pack.resource()).then_some(pack.bytes())
        })
        .expect("the primary poses with its pack");
        let world = Transform::default();
        let rest = model.rest(&world);
        let sampled = model
            .sample(
                &[::animation_pose::ClipSample {
                    clip: "run",
                    time: 0.5,
                    normalized: true,
                    weight: 1.0,
                }],
                &AnimatedMeshPose::default(),
                &world,
            )
            .unwrap();
        let joints = &mesh.rig.as_ref().unwrap().joints;
        let index = |id: &str| joints.iter().position(|joint| joint.id == id).unwrap();
        // A joint's transform in its parent's frame (to float noise through
        // the chain above it).
        let local = |pose: &[render_model::PosedJoint], id: &str| {
            let parent = joints[index(id)].parent.as_deref().unwrap();
            ::animation_pose::transform_matrix(&pose[index(parent)].model).inverse()
                * ::animation_pose::transform_matrix(&pose[index(id)].model)
        };
        for toe in ["LeftToes", "RightToes"] {
            assert!(
                local(&sampled, toe).abs_diff_eq(local(&rest, toe), 1e-4),
                "{toe} stays at rest"
            );
        }
        assert!(
            !local(&sampled, "LeftFoot").abs_diff_eq(local(&rest, "LeftFoot"), 1e-2),
            "the pack's run turns the foot"
        );

        // By rig, the renamed joints make the signatures differ: it binds,
        // with one warning.
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        bridge.bind_diagnostics_sink(sink.clone());
        let associate = open(&mut bridge);
        bridge
            .associate_animation_clip_pack(&associate)
            .expect("the pack binds by rig");
        assert_eq!(warnings(&sink).len(), 1);
    }

    /// A clip pack on a skeleton of other bone lengths binds to a splat
    /// figure by joint names, and its clips can be fitted until an appearance
    /// holds the figure; the splat multiplier is validated and published.
    #[test]
    fn a_clip_pack_binds_by_joint_names_and_fits_a_clip() {
        const FIGURE: &[u8] =
            include_bytes!("../../../../fixtures/render/assets/splats/skinned-arm.glb");
        const PACK: &[u8] =
            include_bytes!("../../../../fixtures/render/assets/splats/arm-pack.glb");
        let mut content = BTreeMap::new();
        content.insert("figure.glb".to_owned(), crate::ContentBytes::from(FIGURE));
        content.insert("pack.glb".to_owned(), crate::ContentBytes::from(PACK));
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        let utf8 = |bytes: &'static [u8]| NativeUtf8Slice {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        bridge.begin_call();
        let figure = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: utf8(b"figure.glb"),
                deferred: false,
            })
            .expect("the figure is admitted");
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: utf8(b"pack.glb"),
            })
            .expect("the pack is admitted");
        let associate = NativeAnimationClipPackAssociationRequest {
            primary_mesh: figure,
            clip_pack: pack,
            producer: utf8(b"fixture"),
            license: utf8(b"CC0-1.0"),
        };
        bridge
            .associate_clip_pack(&associate, AnimationClipPackBinding::JointNames)
            .expect("the pack names every joint of the figure");
        let fit = |clip: &'static [u8], scale_y: f32| NativeAnimationClipTranslationFitRequest {
            primary_mesh: figure,
            clip_pack: pack,
            clip: utf8(clip),
            joint: utf8(b"root"),
            scale: NativeVec3 {
                x: 1.0,
                y: scale_y,
                z: 1.0,
            },
            offset: NativeVec3 {
                x: 0.0,
                y: 0.25,
                z: 0.0,
            },
        };
        let unknown = bridge
            .fit_animation_clip_translation(&fit(b"walk", 0.5))
            .expect_err("the pack has no clip `walk`");
        assert_eq!(unknown.code(), "CSHARP_ANIMATION_CLIP_FIT");
        bridge
            .fit_animation_clip_translation(&fit(b"raise", 0.25))
            .unwrap();
        // A later fit of the same clip and joint replaces the first.
        bridge
            .fit_animation_clip_translation(&fit(b"raise", 0.5))
            .unwrap();
        let carried = bridge
            .resource(figure.value)
            .unwrap()
            .animated_mesh()
            .unwrap()
            .clip_packs
            .clone();
        assert_eq!(carried.len(), 1);
        assert_eq!(carried[0].binding, AnimationClipPackBinding::JointNames);
        assert_eq!(
            carried[0].translation_fits,
            vec![AnimationClipTranslationFit {
                clip: "raise".to_owned(),
                joint: "root".to_owned(),
                scale: [1.0, 0.5, 1.0],
                offset: [0.0, 0.25, 0.0],
            }]
        );
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
                resource: figure,
            })
            .unwrap();
        let closed = bridge
            .fit_animation_clip_translation(&fit(b"raise", 0.5))
            .expect_err("an appearance holds the figure");
        assert_eq!(
            closed.code(),
            "CSHARP_ANIMATION_CLIP_PACK_ASSOCIATION_CLOSED"
        );
        let palette = [NativeColor {
            r: 0.25,
            g: 0.5,
            b: 0.75,
            a: 1.0,
        }];
        let splat = |multiplier: f32| NativeSplatAppearanceRequest {
            appearance,
            multiplier: NativeVec3 {
                x: multiplier,
                y: multiplier,
                z: multiplier,
            },
            pixel_grid: 5,
            pixel_coverage: 0.5,
            palette: palette.as_ptr(),
            palette_len: palette.len(),
            pose_rate: 8.0,
            lighting: NativeSplatLighting::Lit,
            light_floor: 0.25,
            shadow_caster: NativeSplatShadowCaster::Ellipsoids,
            fade_near: 0.0,
            fade_far: 0.0,
            surface_bias: 0.0,
            close_near: 0.0,
            close_far: 0.0,
            close_bias: 0.0,
            material: false,
            diffuse_wrap: 0.0,
            transparency: 0.5,
        };
        // A value that is not finite, a grid past 16 pixels and a palette
        // past 256 colours are refused; the rest draws as given, with one
        // warning.
        let many = vec![palette[0]; 257];
        for refused in [
            splat(f32::NAN),
            NativeSplatAppearanceRequest {
                pose_rate: f32::INFINITY,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                close_bias: f32::NAN,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                pixel_grid: 17,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                palette: many.as_ptr(),
                palette_len: many.len(),
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                transparency: f32::NAN,
                ..splat(1.0)
            },
        ] {
            assert_eq!(
                bridge.set_splat_appearance(&refused).unwrap_err().code(),
                "CSHARP_SPLAT_APPEARANCE"
            );
        }
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        for drawn in [
            splat(-1.0),
            NativeSplatAppearanceRequest {
                pixel_grid: 0,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                pixel_coverage: 0.0,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                pose_rate: -1.0,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                light_floor: 1.5,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                fade_near: 10.0,
                fade_far: 8.0,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                surface_bias: 0.6,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                close_near: 1.2,
                close_far: 1.0,
                ..splat(1.0)
            },
            NativeSplatAppearanceRequest {
                transparency: 1.5,
                ..splat(1.0)
            },
        ] {
            bridge.set_splat_appearance(&drawn).unwrap();
        }
        let codes: Vec<String> = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect();
        assert_eq!(codes, ["CSHARP_SPLAT_APPEARANCE"], "one warning");
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        bridge.commit(call);
        bridge.begin_call();
        bridge.set_splat_appearance(&splat(0.5)).unwrap();
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        let call = bridge.take_staged_call();
        assert!(call.outputs.iter().any(|output| matches!(
            output,
            RuntimeAppearanceCallOutput::Frame(frame) if frame.ops.iter().any(|op| matches!(
                op,
                RenderDiff::SetSplatAppearance { appearance, .. } if appearance.multiplier == [0.5; 3]
                    && appearance.pixel_grid == 5
                    && appearance.palette == [[0.25, 0.5, 0.75]]
                    && appearance.pose_rate == 8.0
                    && appearance.lighting == render_model::SplatLighting::Lit
                    && appearance.light_floor == 0.25
                    && appearance.shadow_caster == render_model::SplatShadowCaster::Ellipsoids
                    && appearance.transparency == 0.5
            ))
        )));
    }

    #[test]
    fn animated_resource_release_removes_baseline_and_reopen_redefines_before_instance() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content = BTreeMap::new();
        content.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge = RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
        let mut world = render_presentation::PresentationWorld::default();
        for _ in 0..2 {
            bridge.begin_call();
            let path = b"character.glb";
            let resource = bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: path.as_ptr(),
                        len: path.len(),
                    },
                    deferred: false,
                })
                .unwrap();
            let appearance = bridge
                .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
                .unwrap();
            let fact = appearance_fact(appearance);
            unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
            let call = bridge.take_staged_call();
            let ops: Vec<_> = call
                .outputs
                .iter()
                .filter_map(|output| match output {
                    RuntimeAppearanceCallOutput::Frame(frame) => Some(&frame.ops),
                    _ => None,
                })
                .flatten()
                .collect();
            let definition = ops
                .iter()
                .position(|op| matches!(op, RenderDiff::DefineAnimatedMesh { .. }))
                .unwrap();
            let instance = ops
                .iter()
                .position(|op| matches!(op, RenderDiff::CreateAnimatedMeshInstance { .. }))
                .unwrap();
            assert!(
                definition < instance,
                "reopening restores the logical definition before its first use"
            );
            for output in &call.outputs {
                if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                    world.apply(frame.clone()).unwrap();
                }
            }
            bridge.commit(call);
            bridge.begin_call();
            unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
            bridge.destroy_appearance(appearance).unwrap();
            bridge.destroy_resource(resource).unwrap();
            let call = bridge.take_staged_call();
            assert!(call.outputs.iter().any(|output| matches!(output, RuntimeAppearanceCallOutput::Frame(frame) if frame.ops.iter().any(|op| matches!(op, RenderDiff::ReleaseAnimatedMesh { .. })))));
            for output in &call.outputs {
                if let RuntimeAppearanceCallOutput::Frame(frame) = output {
                    world.apply(frame.clone()).unwrap();
                }
            }
            assert!(
                !world.snapshot().frame.ops.iter().any(|op| matches!(
                    op,
                    RenderDiff::DefineAnimatedMesh { .. }
                        | RenderDiff::CreateAnimatedMeshInstance { .. }
                )),
                "fresh unloaded baseline cannot require the retired GLB body"
            );
            assert!(call.state.render_resources.is_empty());
            bridge.commit(call);
        }
    }

    #[test]
    fn animated_direct_playback_is_emitted_once_per_command() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let resource_path = b"character.glb";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: resource_path.as_ptr(),
                    len: resource_path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 7,
            })
            .expect("retained animation instance");
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Stop,
                clip: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                loop_mode: NativeAnimationLoopMode::Once,
                speed: 0.0,
                weight: 0.0,
                restart: false,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .expect("one-shot stop command");
        let playback_ops = |bridge: &RuntimeAppearanceBridge| {
            bridge
                .staged
                .as_ref()
                .expect("staged call")
                .render_ops()
                .iter()
                .filter(|op| matches!(op, RenderDiff::SetAnimatedMeshPlayback { .. }))
                .count()
        };
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("appearance snapshot");
        assert_eq!(playback_ops(&bridge), 1);
        let first_call = bridge.take_staged_call();
        bridge.commit(first_call);

        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("unchanged appearance snapshot");
        assert_eq!(playback_ops(&bridge), 0);
        bridge
            .destroy_animation_instance(instance)
            .expect("teardown after an unchanged snapshot keeps output order");
        assert_eq!(playback_ops(&bridge), 1);
        let completed = bridge.take_staged_call();
        bridge.commit(completed);
        bridge.begin_call();
        let replacement = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: fact.object_id,
            })
            .unwrap();
        unsafe { bridge.stage_snapshot(&fact, 1) }.unwrap();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.unwrap();
        let frames_before = bridge.staged.as_ref().unwrap().render_frames().len();
        bridge
            .destroy_animation_instance(replacement)
            .expect("teardown after removal snapshot");
        assert_eq!(
            bridge.staged.as_ref().unwrap().render_frames().len(),
            frames_before,
            "do not send Stop to a renderer target already removed by the snapshot"
        );
    }

    /// Direct playback goes out again to every new renderer object of its
    /// instance, including one recreated because an ancestor was, and to
    /// nothing else.
    #[test]
    fn direct_playback_follows_a_recreated_descendant_only() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let resource_path = b"character.glb";
        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: resource_path.as_ptr(),
                    len: resource_path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let animated = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let primitive = bridge.create_primitive(primitive_request()).unwrap();
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance: animated,
                object_id: 7,
            })
            .expect("retained animation instance");
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Stop,
                clip: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                loop_mode: NativeAnimationLoopMode::Once,
                speed: 0.0,
                weight: 0.0,
                restart: false,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .expect("a command waiting for its object");
        let parent = NativeAppearanceFact {
            object_id: 3,
            ..appearance_fact(primitive)
        };
        let child = NativeAppearanceFact {
            has_parent_object: true,
            parent_object_id: 3,
            ..appearance_fact(animated)
        };
        let unrelated = NativeAppearanceFact {
            object_id: 9,
            ..appearance_fact(primitive)
        };
        let none = BTreeMap::new();
        let sent = |bridge: &mut RuntimeAppearanceBridge, facts: &[NativeAppearanceFact]| {
            bridge.stage_changes(facts, Some(&[]), &none).unwrap();
            let call = bridge.take_staged_call();
            let count = call
                .render_ops()
                .iter()
                .filter(|op| matches!(op, RenderDiff::SetAnimatedMeshPlayback { .. }))
                .count();
            bridge.commit(call);
            bridge.begin_call();
            count
        };
        assert_eq!(sent(&mut bridge, &[parent, child]), 1);
        assert_eq!(sent(&mut bridge, &[unrelated]), 0);
        // The parent stops casting shadows: it and its child are recreated.
        let recast = NativeAppearanceFact {
            shadow_casting: NativeShadowCasting::None,
            ..parent
        };
        assert_eq!(sent(&mut bridge, &[recast]), 1);
        assert_eq!(sent(&mut bridge, &[recast]), 0);
    }

    #[test]
    fn animated_filename_spelling_is_admitted_through_csharp_service() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let expected_asset = format!("mesh-animation/{:x}", sha2::Sha256::digest(CHARACTER_GLB));
        for relative_path in [
            "actors/UAL1_Standard.glb",
            "actors/UAL1 Standard.glb",
            "actors/ual1-standard.glb",
        ] {
            let mut content_resources = BTreeMap::new();
            content_resources.insert(
                relative_path.to_owned(),
                crate::ContentBytes::from(CHARACTER_GLB),
            );
            let mut bridge = RuntimeAppearanceBridge::new(
                RuntimeAppearanceCatalog::default(),
                content_resources,
            );

            bridge.begin_call();
            bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: relative_path.as_ptr(),
                        len: relative_path.len(),
                    },
                    deferred: false,
                })
                .expect("filename spelling is not an identity requirement");

            let resource = bridge
                .staged
                .as_ref()
                .expect("staged animated resource")
                .state
                .render_resources
                .first()
                .expect("one admitted animated resource");
            assert_eq!(resource.path(), format!("content/{relative_path}"));
            assert_eq!(
                resource.animated_mesh().expect("animated descriptor").asset,
                expected_asset
            );
        }
    }

    #[test]
    fn animated_external_image_closure_is_packed_before_direct_playback() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let external = external_image_glb(CHARACTER_GLB, "Textures/character.png");
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "actors/character.glb".to_owned(),
            crate::ContentBytes::from(external.as_slice()),
        );
        content_resources.insert(
            "actors/Textures/character.png".to_owned(),
            crate::ContentBytes::from(RGBA_PNG),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let resource_path = b"actors/character.glb";
        let clip = b"idle";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: resource_path.as_ptr(),
                    len: resource_path.len(),
                },
                deferred: false,
            })
            .expect("external image closure is admitted");
        let packed = bridge
            .staged
            .as_ref()
            .unwrap()
            .state
            .render_resources
            .first()
            .unwrap();
        assert!(asset_import::ParsedGlb::parse(packed.bytes())
            .unwrap()
            .relative_resource_uris(asset_import::ResourceUris::AsWritten)
            .unwrap()
            .is_empty());
        assert_ne!(packed.bytes(), external.as_slice());
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 77,
            })
            .expect("animation instance");
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Play,
                clip: NativeUtf8Slice {
                    bytes: clip.as_ptr(),
                    len: clip.len(),
                },
                loop_mode: NativeAnimationLoopMode::Repeat,
                speed: 1.0,
                weight: 1.0,
                restart: true,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .expect("embedded clip playback");
    }

    #[test]
    fn animation_realization_marks_present_object_and_generation() {
        let receipt = animation_realization_receipt(
            1,
            &AnimationRealizationFact::Playback {
                object_id: 42,
                generation: 3,
                sequence: 1,
                status: "playing".into(),
                clip: Some("walk".into()),
                sampled_millis: Some(500),
            },
        );
        assert!(receipt.has_object_id && receipt.has_generation);
        assert_eq!(receipt.object_id, 42);
        let completion = animation_realization_receipt(
            2,
            &AnimationRealizationFact::NaturalCompletion {
                object_id: 42,
                generation: 3,
                clip: "walk".into(),
            },
        );
        assert!(completion.has_object_id && completion.has_generation);
    }

    #[test]
    fn live_animated_admission_releases_resources_and_recovers_after_bad_source() {
        const CHARACTER: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content = crate::content::RuntimeContentBridge::new(BTreeMap::new());
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.bind_content(&content);
        bridge.begin_call();
        let admit = |content: &mut crate::content::RuntimeContentBridge, bytes: &[u8]| {
            let mut handle = NativeContentReferenceHandle::default();
            let request = NativeContentAdmissionRequest {
                path: NativeUtf8Slice {
                    bytes: b"live.glb".as_ptr(),
                    len: 8,
                },
                bytes: NativeByteSlice {
                    bytes: bytes.as_ptr(),
                    len: bytes.len(),
                },
                dependencies: std::ptr::null(),
                dependencies_len: 0,
            };
            assert_eq!(
                unsafe {
                    crate::content::admit_reference(
                        (content as *mut crate::content::RuntimeContentBridge).cast(),
                        &request,
                        &mut handle,
                    )
                },
                ABI_OK
            );
            handle
        };
        let reference = admit(&mut content, CHARACTER);
        let resource = bridge
            .admit_animated_mesh(content.retained_content(reference).unwrap(), false)
            .unwrap();
        assert!(bridge.imports.cached("live.glb").is_none());
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .unwrap();
        let bad = admit(&mut content, b"not a GLB");
        let mut result = NativeRenderResourceHandle::default();
        let mut receipt = std::mem::MaybeUninit::<NativeOperationErrorReceipt>::uninit();
        let context = (&mut bridge as *mut RuntimeAppearanceBridge).cast();
        assert_eq!(
            unsafe {
                open_animated_mesh_from_content(
                    context,
                    &NativeAnimationContentRequest {
                        content: bad,
                        deferred: false,
                    },
                    &mut result,
                    receipt.as_mut_ptr(),
                )
            },
            0
        );
        let receipt = unsafe { receipt.assume_init() };
        assert_eq!(receipt.diagnostics_len, 1);
        assert!(bridge.operation_error.is_none());
        assert!(bridge.resource(resource.value).is_ok());
        let external = external_image_glb(CHARACTER, "texture.png");
        let external_reference = admit(&mut content, &external);
        let mut external_content = content.retained_content(external_reference).unwrap();
        // The missing companion does not resolve from the previous model:
        // the image stays a URI, which draws the renderer's fallback.
        let fallback = bridge
            .admit_animated_mesh(external_content.clone(), false)
            .unwrap();
        assert_eq!(
            asset_import::ParsedGlb::parse(bridge.resource(fallback.value).unwrap().bytes())
                .unwrap()
                .relative_resource_uris(asset_import::ResourceUris::AsWritten)
                .unwrap(),
            ["texture.png"]
        );
        bridge.destroy_resource(fallback).unwrap();
        external_content.files = crate::content::ContentFiles::supplied(BTreeMap::from([(
            "texture.png".into(),
            crate::ContentBytes::from(RGBA_PNG),
        )]));
        let external_resource = bridge.admit_animated_mesh(external_content, false).unwrap();
        assert!(asset_import::ParsedGlb::parse(
            bridge.resource(external_resource.value).unwrap().bytes()
        )
        .unwrap()
        .relative_resource_uris(asset_import::ResourceUris::AsWritten)
        .unwrap()
        .is_empty());
        assert!(bridge.imports.cached("live.glb").is_none());
        bridge.destroy_resource(external_resource).unwrap();
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_resource(resource).unwrap();
        assert!(bridge.resource(resource.value).is_err());
        bridge.end_call();
    }

    #[test]
    fn loading_bay_button_external_texture_reaches_direct_playback() {
        const BUTTON_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-factory-kit/button-floor-square.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "loading-bay/button-floor-square.glb".to_owned(),
            crate::ContentBytes::from(BUTTON_GLB),
        );
        content_resources.insert(
            "loading-bay/Textures/colormap.png".to_owned(),
            crate::ContentBytes::from(RGBA_PNG),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let resource_path = b"loading-bay/button-floor-square.glb";
        let clip = b"toggle-on";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: resource_path.as_ptr(),
                    len: resource_path.len(),
                },
                deferred: false,
            })
            .expect("Loading Bay GLB closure is admitted");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("Loading Bay animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 91,
            })
            .expect("Loading Bay animation instance");
        bridge
            .set_animation_playback(&NativeAnimationPlaybackRequest {
                instance,
                kind: NativeAnimationPlaybackKind::Play,
                clip: NativeUtf8Slice {
                    bytes: clip.as_ptr(),
                    len: clip.len(),
                },
                loop_mode: NativeAnimationLoopMode::Repeat,
                speed: 1.0,
                weight: 1.0,
                restart: true,
                fade_seconds: 0.0,
                has_fade: false,
                normalized_time: 0.0,
            })
            .expect("Loading Bay embedded clip playback");
    }

    #[test]
    fn animated_external_image_closure_missing_image_draws_its_fallback_and_warns() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let external = external_image_glb(CHARACTER_GLB, "Textures/character.png");
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "actors/character.glb".to_owned(),
            crate::ContentBytes::from(external.as_slice()),
        );
        // Looked up as written, so the other case is not the same file.
        content_resources.insert(
            "actors/textures/character.png".to_owned(),
            crate::ContentBytes::from(RGBA_PNG),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
        bridge.bind_diagnostics_sink(sink.clone());
        let resource_path = b"actors/character.glb";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: resource_path.as_ptr(),
                    len: resource_path.len(),
                },
                deferred: false,
            })
            .expect("a missing image is admitted");
        // The image stays a URI, which the renderer decodes to its fallback.
        assert_eq!(
            asset_import::ParsedGlb::parse(bridge.resource(resource.value).unwrap().bytes())
                .unwrap()
                .relative_resource_uris(asset_import::ResourceUris::AsWritten)
                .unwrap(),
            ["Textures/character.png"]
        );
        let warnings: Vec<_> = sink
            .snapshot()
            .events
            .iter()
            .filter(|event| event.code() == "CSHARP_ANIMATION_GLB_MISSING_IMAGE")
            .map(|event| event.message().to_owned())
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("actors/Textures/character.png"));
    }

    #[test]
    fn animated_mesh_material_bindings_retain_selected_material_handles() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let path = b"character.glb";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let material = bridge
            .create_material(NativeMaterialRequest {
                texture_scale: NativeVec2::default(),
                texture_offset: NativeVec2::default(),
                stochastic_tiling: 0.0,
                shader: Default::default(),
                triplanar_sharpness: 0.0,
                color: NativeColor {
                    r: 0.8,
                    g: 0.2,
                    b: 0.1,
                    a: 1.0,
                },
                texture: NativeRenderResourceReference { value: 0 },
                roughness: 0.5,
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
                water: Default::default(),
                translucent_shadow: false,
                screen_reflection: 0.0,
            })
            .expect("material");
        let bindings = [NativeMeshMaterialBinding {
            material_slot: 0,
            material,
        }];
        unsafe {
            bridge
                .update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                    appearance,
                    bindings: bindings.as_ptr(),
                    bindings_len: bindings.len(),
                })
                .expect("animated material binding");
        }
        let invalid_bindings = [NativeMeshMaterialBinding {
            material_slot: 1,
            material,
        }];
        assert_eq!(
            unsafe {
                bridge.update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                    appearance,
                    bindings: invalid_bindings.as_ptr(),
                    bindings_len: invalid_bindings.len(),
                })
            }
            .expect_err("unbound embedded material slot is rejected")
            .code(),
            "CSHARP_ANIMATED_MESH_SLOT"
        );
        assert!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .material_appearances
                .contains_key(&material.value),
            "the bound material is counted"
        );

        unsafe {
            bridge
                .update_animated_mesh_materials(&NativeAnimatedMeshMaterialUpdateRequest {
                    appearance,
                    bindings: std::ptr::null(),
                    bindings_len: 0,
                })
                .expect("clear animated material bindings");
        }
        bridge
            .destroy_material(material)
            .expect("cleared material is releasable");

        let factor = |material_slot, base: f32| NativeMeshMaterialFactors {
            material_slot,
            override_base_color: true,
            base_color: NativeColor {
                r: base,
                g: 0.25,
                b: 0.0,
                a: 1.0,
            },
            override_emission: false,
            emissive_factor: NativeVec3::default(),
            emissive_strength: 0.0,
            override_texture_tint: false,
            texture_tint: Default::default(),
        };
        let update = |bridge: &mut RuntimeAppearanceBridge,
                      factors: &[NativeMeshMaterialFactors]| unsafe {
            bridge.update_animated_mesh_material_factors(
                &NativeAnimatedMeshMaterialFactorsRequest {
                    appearance,
                    factors: factors.as_ptr(),
                    factors_len: factors.len(),
                },
            )
        };
        // A repeated slot takes its last factors.
        update(&mut bridge, &[factor(0, 0.5), factor(0, 0.75)]).expect("slot 0 factors");
        let identity = bridge.staged_ref().unwrap().state.appearances[&appearance.value].clone();
        let parameters = match bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .appearance(&identity)
        {
            Some(Appearance::AnimatedMesh {
                material_parameters,
                ..
            }) => material_parameters.clone(),
            _ => panic!("animated appearance"),
        };
        assert_eq!(parameters[&0].base_color, Some([0.75, 0.25, 0.0, 1.0]));
        assert_eq!(
            parameters[&0].emission, None,
            "the GLB's own emission stays"
        );
        for (factors, code) in [
            (vec![factor(1, 0.5)], "CSHARP_ANIMATED_MESH_SLOT"),
            (vec![factor(0, f32::NAN)], "CSHARP_ANIMATED_MESH_FACTORS"),
        ] {
            assert_eq!(
                update(&mut bridge, &factors).expect_err("refused").code(),
                code
            );
        }
        update(&mut bridge, &[]).expect("clear factors");
    }

    #[test]
    fn admitted_clip_pack_is_retained_separately_and_augments_effective_graph_clips() {
        use sha2::{Digest, Sha256};

        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "primary.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        content_resources.insert(
            "pack.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let primary_path = b"primary.glb";
        let pack_path = b"pack.glb";
        let hash = format!("sha256:{:x}", Sha256::digest(CHARACTER_GLB));
        let producer = b"test-import";
        let license = b"CC0-1.0";

        bridge.begin_call();
        let primary = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: primary_path.as_ptr(),
                    len: primary_path.len(),
                },
                deferred: false,
            })
            .expect("primary animated mesh admission");
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: NativeUtf8Slice {
                    bytes: pack_path.as_ptr(),
                    len: pack_path.len(),
                },
            })
            .expect("clip-pack admission");
        assert_ne!(
            primary.value, pack.value,
            "same bytes retain distinct roles"
        );
        let associate = NativeAnimationClipPackAssociationRequest {
            primary_mesh: primary,
            clip_pack: pack,
            producer: NativeUtf8Slice {
                bytes: producer.as_ptr(),
                len: producer.len(),
            },
            license: NativeUtf8Slice {
                bytes: license.as_ptr(),
                len: license.len(),
            },
        };
        // A pack whose clip ids the primary already plays binds, with one
        // warning naming them; its clips play in their place.
        {
            let sink = RuntimeDiagnosticsSink::new(Default::default()).expect("diagnostics sink");
            let content = ["primary.glb", "pack.glb"]
                .map(|path| (path.to_owned(), crate::ContentBytes::from(CHARACTER_GLB)))
                .into_iter()
                .collect::<BTreeMap<_, _>>();
            let mut colliding =
                RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content);
            colliding.bind_diagnostics_sink(sink.clone());
            colliding.begin_call();
            let primary = colliding
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: primary_path.as_ptr(),
                        len: primary_path.len(),
                    },
                    deferred: false,
                })
                .unwrap();
            let pack = colliding
                .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                    path: NativeUtf8Slice {
                        bytes: pack_path.as_ptr(),
                        len: pack_path.len(),
                    },
                })
                .unwrap();
            for _ in 0..2 {
                colliding
                    .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                        primary_mesh: primary,
                        clip_pack: pack,
                        ..associate
                    })
                    .expect("a pack sharing clip ids binds");
            }
            let warnings = sink
                .snapshot()
                .events
                .iter()
                .filter(|event| event.code() == "CSHARP_ANIMATION_CLIP_PACK_CLIP_ID")
                .map(|event| event.message().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            assert!(
                warnings[0].ends_with("`idle`, `run`, `jump`"),
                "{warnings:?}"
            );
        }

        // The repository has no second compatible animated GLB fixture with
        // different clips: the pack's clips are renamed in memory so its
        // clips add to the primary's.
        bridge
            .staged
            .as_mut()
            .expect("staged state")
            .state
            .render_resources
            .animated_mesh_mut(pack.value)
            .expect("clip-pack descriptor")
            .clips
            .iter_mut()
            .enumerate()
            .for_each(|(index, clip)| clip.id = format!("pack-clip-{index}"));
        bridge
            .associate_animation_clip_pack(&associate)
            .expect("typed compatible in-memory clip-pack association");
        let primary_mesh = bridge
            .resource(primary.value)
            .expect("primary resource")
            .animated_mesh()
            .expect("primary descriptor");
        assert_eq!(primary_mesh.clip_packs.len(), 1);
        assert_eq!(
            primary_mesh.clip_packs[0].asset,
            format!("animation-clip-pack/{}", render_model::content_name(&hash))
        );
        assert_eq!(primary_mesh.clip_packs[0].provenance.source_identity, hash);
        assert_eq!(
            primary_mesh.clip_packs[0].provenance.target_identity,
            primary_mesh.identity.clone().expect("primary identity")
        );
        let expected_effective_clip_count =
            primary_mesh.clips.len() + primary_mesh.clip_packs[0].clips.len();
        assert_eq!(
            mesh_clip_ids(primary_mesh).count(),
            expected_effective_clip_count,
        );
        let graph_id = b"clip-pack-graph";
        let state_id = b"wave";
        let clip_id = b"pack-clip-0";
        let graph = bridge
            .create_animation_graph(&NativeAnimationGraphCreateRequest {
                resource: primary,
                graph_id: NativeUtf8Slice {
                    bytes: graph_id.as_ptr(),
                    len: graph_id.len(),
                },
                version: 1,
                initial_state_id: NativeUtf8Slice {
                    bytes: state_id.as_ptr(),
                    len: state_id.len(),
                },
            })
            .expect("graph retains the assembled primary mesh");
        bridge
            .define_animation_state(&NativeAnimationStateDefinitionRequest {
                graph,
                state_id: NativeUtf8Slice {
                    bytes: state_id.as_ptr(),
                    len: state_id.len(),
                },
                motion_kind: NativeAnimationMotionKind::Clip,
                clip_a: NativeUtf8Slice {
                    bytes: clip_id.as_ptr(),
                    len: clip_id.len(),
                },
                clip_b: NativeUtf8Slice::default(),
                parameter_id: NativeUtf8Slice::default(),
                minimum_milli: 0,
                maximum_milli: 0,
                speed_milli: 1000,
            })
            .expect("graph state can name an effective clip-pack clip");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
                resource: primary,
            })
            .expect("primary animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 17,
            })
            .expect("animation instance");
        bridge
            .create_animation_controller(NativeAnimationControllerCreateRequest {
                graph,
                instance,
                tick_duration_millis: 16,
            })
            .expect("controller validates the effective clip list");
        let readout = bridge.read_animation().expect("animation readout");
        assert_eq!(readout.admitted_meshes, 1);
        assert_eq!(readout.admitted_clip_packs, 1);
        assert_eq!(readout.retained_clip_pack_associations, 1);
    }

    /// Opens a call and creates an animated appearance with a live animation
    /// controller for object 7. Returns the appearance and the controller.
    fn animated_controller_setup() -> (
        RuntimeAppearanceBridge,
        NativeAppearanceHandle,
        NativeAnimationControllerHandle,
    ) {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let path = b"character.glb";
        let graph_id = b"controller";
        let idle = b"idle";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 7,
            })
            .expect("retained animation instance");
        let graph = bridge
            .create_animation_graph(&NativeAnimationGraphCreateRequest {
                resource,
                graph_id: NativeUtf8Slice {
                    bytes: graph_id.as_ptr(),
                    len: graph_id.len(),
                },
                version: 1,
                initial_state_id: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
            })
            .expect("animation graph");
        bridge
            .define_animation_state(&NativeAnimationStateDefinitionRequest {
                graph,
                state_id: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
                motion_kind: NativeAnimationMotionKind::Clip,
                clip_a: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
                clip_b: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                parameter_id: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                minimum_milli: 0,
                maximum_milli: 0,
                speed_milli: 1000,
            })
            .expect("idle graph state");
        let controller = bridge
            .create_animation_controller(NativeAnimationControllerCreateRequest {
                graph,
                instance,
                tick_duration_millis: 16,
            })
            .expect("animation controller");
        (bridge, appearance, controller)
    }

    #[test]
    fn animation_disposal_follows_the_users_each_handle_has() {
        let (mut bridge, appearance, controller) = animated_controller_setup();
        let (graph, instance, resource) = {
            let state = &bridge.staged.as_ref().expect("staged state").state;
            let driving = &state.animation_controllers[&controller.value];
            (
                NativeAnimationGraphHandle {
                    value: driving.graph,
                },
                NativeAnimationInstanceHandle {
                    value: driving.instance,
                },
                state.animated_appearances[&appearance.value],
            )
        };
        let (transition_id, idle) = (b"settle", b"idle");
        let slice = |bytes: &[u8]| NativeUtf8Slice {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        let transition = bridge
            .define_animation_transition(&NativeAnimationTransitionDefinitionRequest {
                graph,
                transition_id: slice(transition_id),
                from_state_id: slice(idle),
                to_state_id: slice(idle),
                priority: 0,
                duration_ticks: 1,
            })
            .expect("transition");
        let code = |error: CsharpEngineServicesError| error.code().to_owned();

        // The graph drives a controller; the appearance has an instance; both
        // hold the animated mesh, so clip packs no longer associate.
        assert!(bridge
            .staged
            .as_ref()
            .unwrap()
            .state
            .render_resources
            .held(resource));
        // Each is released under its user, which keeps running on what it
        // holds: the controller on its own catalog copy, the instance until
        // its pose and playback calls next name the appearance.
        bridge.destroy_animation_graph(graph).unwrap();
        let state = &bridge.staged.as_ref().unwrap().state;
        assert!(
            !state.animation_transitions.contains_key(&transition.value),
            "the graph's transitions go with it"
        );
        bridge.destroy_appearance(appearance).unwrap();
        bridge.destroy_animation_controller(controller).unwrap();
        bridge.destroy_animation_instance(instance).unwrap();
        let _ = code;
        let state = &bridge.staged.as_ref().unwrap().state;
        assert!(state.appearance_animation_instances.is_empty());
        assert!(!state.render_resources.held(resource));
    }

    #[test]
    fn presentation_material_and_animation_calls_read_only_the_resources_they_name() {
        let (mut bridge, appearance, controller) = animated_controller_setup();
        // Many unrelated resources beside the ones the calls name.
        bridge
            .content_resources
            .add("sky.png".to_owned(), crate::ContentBytes::from(RGBA_PNG));
        let fonts: Vec<String> = (0..200_u32).map(|n| format!("fonts/{n}.woff2")).collect();
        for (n, path) in fonts.iter().enumerate() {
            let mut bytes = b"wOF2".to_vec();
            bytes.extend_from_slice(&(n as u32).to_le_bytes());
            bridge
                .content_resources
                .add(path.clone(), crate::ContentBytes::from(bytes));
        }
        let open = |bridge: &mut RuntimeAppearanceBridge, path: &str| {
            let mut request = resource_request("");
            request.path = NativeUtf8Slice {
                bytes: path.as_ptr(),
                len: path.len(),
            };
            bridge.open_resource(&request).expect("admitted").handle
        };
        let font_handles: Vec<_> = fonts.iter().map(|path| open(&mut bridge, path)).collect();
        let sky = open(&mut bridge, "sky.png");
        let slice = |value: &'static [u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let reads = || RESOURCE_INVENTORY_READS.with(std::cell::Cell::get);
        RESOURCE_INVENTORY_READS.with(|count| count.set(0));

        // A billboard naming a texture and a font, then updated.
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let mut billboard = NativePresentationBillboardDescriptor {
            logical_id: 9,
            anchor: NativePresentationAnchor {
                kind: NativePresentationAnchorKind::World,
                position: NativeVec3::default(),
                entity: 0,
                offset: NativeVec3::default(),
            },
            content_kind: NativeBillboardContentKind::Icon,
            localization_key: slice(b"marker"),
            fallback_text: slice(b"Marker"),
            value: slice(b""),
            unit_key: slice(b""),
            fallback_unit: slice(b""),
            texture: NativeRenderResourceReference { value: sky.value },
            font_kind: NativePresentationFontKind::Asset,
            font_asset: NativeRenderResourceReference {
                value: font_handles[150].value,
            },
            font_family: slice(b"ui"),
            height_pixels: 16.0,
            color: white,
            background: NativeColor::default(),
            max_distance: 100.0,
            layer: NativePresentationBillboardLayer::AlwaysOnTop,
            visible: true,
        };
        let owner = bridge
            .presentation_create_billboard(&billboard)
            .expect("icon billboard");
        billboard.height_pixels = 24.0;
        bridge
            .presentation_update_billboard(owner, &billboard)
            .expect("billboard update");

        // An emitter and an emission drawing the texture as a sprite.
        let size_curve = [
            NativePresentationParticleScalarKey {
                age: 0.0,
                value: 1.0,
            },
            NativePresentationParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ];
        let color_curve = [
            NativePresentationParticleColorKey {
                age: 0.0,
                color: white,
            },
            NativePresentationParticleColorKey {
                age: 1.0,
                color: white,
            },
        ];
        let particles = NativePresentationParticleDescriptor {
            logical_id: 31,
            signal_id: slice(b"sparks"),
            anchor: billboard.anchor,
            visual: NativePresentationParticleVisual::Billboard,
            size_mode: Default::default(),
            blend: Default::default(),
            softness_metres: 0.0,
            backdrop: false,
            sprite: NativeRenderResourceReference { value: sky.value },
            sprite_frame_count: 1,
            rate_per_second: 1.0,
            burst_count: 2,
            lifetime_min_seconds: 0.1,
            lifetime_max_seconds: 1.0,
            velocity_min: NativeVec3::default(),
            velocity_max: NativeVec3::default(),
            acceleration: NativeVec3::default(),
            size_curve: size_curve.as_ptr(),
            size_curve_len: size_curve.len(),
            color_curve: color_curve.as_ptr(),
            color_curve_len: color_curve.len(),
            flipbook_frames_per_second: 0.0,
            seed: 7,
            max_particles: 8,
            visible: true,
            has_collision: false,
            collision: inert_particle_collision(),
            collision_volumes: std::ptr::null(),
            collision_volumes_len: 0,
        };
        bridge
            .presentation_create_emitter(&particles)
            .expect("sprite emitter");
        bridge
            .presentation_emit_particles(slice(b"burst"), &particles)
            .expect("sprite emission");

        // A textured material, updated and replaced.
        let material_request = |roughness: f32| NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: white,
            texture: NativeRenderResourceReference { value: sky.value },
            roughness,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            metalness: 0.0,
            normal_map: Default::default(),
            normal_scale: 1.0,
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
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        let material = bridge.create_material(material_request(0.5)).unwrap();
        bridge
            .update_material(NativeMaterialUpdateRequest {
                material,
                replacement: material_request(0.6),
            })
            .unwrap();
        bridge
            .replace_material(NativeMaterialUpdateRequest {
                material,
                replacement: material_request(0.7),
            })
            .unwrap();

        // The controller projects once, then stays unchanged across snapshots.
        let fact = appearance_fact(appearance);
        for _ in 0..3 {
            unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
        }
        let creates = bridge
            .staged
            .as_ref()
            .unwrap()
            .outputs
            .iter()
            .flat_map(animation_ops)
            .count();
        assert_eq!(creates, 1, "an unchanged controller projects nothing more");
        bridge.read_animation_controller(controller).unwrap();
        bridge.read_animation().unwrap();

        // Direct playback names one of the instance mesh's clips.
        let direct = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 8,
            })
            .unwrap();
        let play = |clip: &'static [u8]| NativeAnimationPlaybackRequest {
            instance: direct,
            kind: NativeAnimationPlaybackKind::Play,
            clip: slice(clip),
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: false,
            fade_seconds: 0.0,
            has_fade: false,
            normalized_time: 0.0,
        };
        bridge.set_animation_playback(&play(b"idle")).unwrap();
        assert_eq!(
            bridge
                .set_animation_playback(&play(b"no-such-clip"))
                .unwrap_err()
                .code(),
            "CSHARP_ANIMATION_CLIP"
        );

        // Renderer byte requests resolve by identity.
        let resources = &bridge.staged_ref().unwrap().state.render_resources;
        let texture = resources.get(sky.value).unwrap();
        assert_eq!(
            resources
                .by_identity(texture.resource())
                .map(CsharpRenderResource::resource),
            Some(texture.resource())
        );
        assert_eq!(reads(), 0, "no call read the whole resource inventory");
    }

    #[test]
    fn a_released_logical_light_id_is_free_for_another_light() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.begin_call();
        let code = |error: CsharpEngineServicesError| error.code().to_owned();
        let first = bridge.create_light(point_light_request(5, None)).unwrap();
        assert_eq!(
            code(
                bridge
                    .create_light(point_light_request(5, None))
                    .unwrap_err()
            ),
            "CSHARP_LIGHT_LOGICAL_ID"
        );
        // Replacing under a new id frees the old one.
        let replaced = bridge
            .replace_light(NativeLightUpdateRequest {
                light: first,
                replacement: point_light_request(6, None),
            })
            .unwrap();
        let other = bridge.create_light(point_light_request(5, None)).unwrap();
        // An update keeps its own id and may move to a free one.
        bridge
            .update_light(NativeLightUpdateRequest {
                light: replaced,
                replacement: point_light_request(6, None),
            })
            .unwrap();
        assert_eq!(
            code(
                bridge
                    .update_light(NativeLightUpdateRequest {
                        light: replaced,
                        replacement: point_light_request(5, None),
                    })
                    .unwrap_err()
            ),
            "CSHARP_LIGHT_LOGICAL_ID"
        );
        bridge
            .update_light(NativeLightUpdateRequest {
                light: replaced,
                replacement: point_light_request(7, None),
            })
            .unwrap();
        bridge.create_light(point_light_request(6, None)).unwrap();
        // Destroying frees its id.
        bridge.destroy_light(other).unwrap();
        bridge.create_light(point_light_request(5, None)).unwrap();
    }

    fn animation_ops(output: &RuntimeAppearanceCallOutput) -> Vec<&'static str> {
        let RuntimeAppearanceCallOutput::Presentation(frame) = output else {
            return Vec::new();
        };
        frame
            .ops
            .iter()
            .filter_map(|op| match op {
                PresentationOp::Animation { op, .. } => Some(match op {
                    render_presentation::AnimationProjectionOp::Create { .. } => "create",
                    render_presentation::AnimationProjectionOp::Update { .. } => "update",
                    render_presentation::AnimationProjectionOp::Destroy { .. } => "destroy",
                }),
                _ => None,
            })
            .collect()
    }

    /// The controller's projected target after the open call.
    fn controller_target(bridge: &RuntimeAppearanceBridge) -> Option<RenderHandle> {
        bridge.staged.as_ref().and_then(|call| {
            call.outputs.iter().rev().find_map(|output| match output {
                RuntimeAppearanceCallOutput::Presentation(frame) => {
                    frame.ops.iter().rev().find_map(|op| match op {
                        PresentationOp::Animation {
                            op:
                                render_presentation::AnimationProjectionOp::Create {
                                    descriptor, ..
                                },
                            ..
                        } => Some(descriptor.target),
                        _ => None,
                    })
                }
                _ => None,
            })
        })
    }

    #[test]
    fn animation_controller_follows_its_target_when_the_target_is_recreated() {
        // #8737 review: a layer change recreates the object with a new
        // renderer handle, and the controller must follow it.
        let (mut bridge, appearance, _controller) = animated_controller_setup();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
        bridge.end_call();

        bridge.begin_call();
        let old = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        let viewmodel = NativeAppearanceFact {
            layer: NativeRenderLayer::Viewmodel,
            ..fact
        };
        bridge
            .stage_changes(&[viewmodel], Some(&[]), &BTreeMap::new())
            .expect("a layer change keeps the controller");
        let new = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        assert_ne!(new, old);
        // The old projection goes before the frame that removes its target;
        // the new one follows the frame that creates the new target.
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"], vec!["create"]]
        );
        assert_eq!(controller_target(&bridge), new);
        bridge.end_call();

        // Recreating the parent recreates the animated child too.
        bridge.begin_call();
        let parent_appearance = bridge.create_primitive(primitive_request()).unwrap();
        let parent = NativeAppearanceFact {
            object_id: 3,
            appearance: parent_appearance,
            ..appearance_fact(parent_appearance)
        };
        let child = NativeAppearanceFact {
            has_parent_object: true,
            parent_object_id: 3,
            ..viewmodel
        };
        bridge
            .stage_changes(&[parent, child], Some(&[]), &BTreeMap::new())
            .expect("reparent under a new parent");
        bridge.end_call();
        bridge.begin_call();
        let before = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        let hidden_layer_parent = NativeAppearanceFact {
            layer: NativeRenderLayer::Viewmodel,
            ..parent
        };
        bridge
            .stage_changes(&[hidden_layer_parent], Some(&[]), &BTreeMap::new())
            .expect("recreating the parent keeps the child's controller");
        let after = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        assert_ne!(after, before);
        assert_eq!(controller_target(&bridge), after);
        bridge.end_call();
    }

    /// The open call's outputs in order: "frame" for a graphics frame, the
    /// animation ops of each presentation frame.
    fn animation_order(bridge: &RuntimeAppearanceBridge) -> Vec<Vec<&'static str>> {
        bridge
            .staged_ref()
            .unwrap()
            .outputs
            .iter()
            .map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(_) => vec!["frame"],
                other => animation_ops(other),
            })
            .filter(|ops| !ops.is_empty())
            .collect()
    }

    /// The clip phases of the controller's live projection, if it has one.
    fn projected_phases(
        bridge: &RuntimeAppearanceBridge,
        controller: NativeAnimationControllerHandle,
    ) -> Option<Vec<render_presentation::AnimationControllerClipPhase>> {
        let state = &bridge.staged_ref().unwrap().state;
        let object = state.animation_instances
            [&state.animation_controllers[&controller.value].instance]
            .object_id;
        let handle = state.animation_projector.handle(object)?;
        state
            .animation_projector
            .descriptor(handle)
            .map(|descriptor| descriptor.controller.clip_phases.clone())
    }

    #[test]
    fn a_controller_detaches_while_its_target_is_away_and_resumes_its_clip_phases() {
        let (mut bridge, appearance, controller) = animated_controller_setup();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
        for tick in 1..=3 {
            bridge
                .tick_animation(NativeAnimationTickRequest { controller, tick })
                .expect("tick");
        }
        let before = projected_phases(&bridge, controller).expect("projected");
        assert!(before[0].time_seconds > 0.0);
        bridge.end_call();

        // A snapshot without the target detaches the controller: its Destroy
        // goes before the frame that removes the target, and it keeps its
        // descriptor.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("the target may leave");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        assert_eq!(projected_phases(&bridge, controller), None);
        let state = &bridge.staged_ref().unwrap().state;
        let kept = state.animation_controllers[&controller.value]
            .detached
            .as_ref()
            .expect("the detached controller keeps its descriptor");
        assert_eq!(kept.controller.clip_phases, before);
        // It still ticks while its target is away, and projects nothing.
        bridge
            .tick_animation(NativeAnimationTickRequest {
                controller,
                tick: 4,
            })
            .expect("a detached controller ticks");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        bridge.end_call();

        // Publishing the target again creates the kept projection on the new
        // node, then the tick it missed moves its clip phases on.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("the target returns");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["frame"], vec!["create"], vec!["update"]]
        );
        let target = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        assert_eq!(controller_target(&bridge), target);
        let created = bridge
            .staged_ref()
            .unwrap()
            .presentation()
            .into_iter()
            .flat_map(|frame| &frame.ops)
            .find_map(|op| match op {
                PresentationOp::Animation {
                    op: render_presentation::AnimationProjectionOp::Create { descriptor, .. },
                    ..
                } => Some(descriptor.controller.clip_phases.clone()),
                _ => None,
            })
            .expect("create");
        assert_eq!(created, before, "the clip phases continue");
        let after = projected_phases(&bridge, controller).expect("projected again");
        assert!(after[0].time_seconds > before[0].time_seconds);
        bridge.end_call();
    }

    #[test]
    fn a_controller_leaves_a_target_that_shows_another_appearance() {
        let (mut bridge, appearance, controller) = animated_controller_setup();
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
        bridge.end_call();

        // The object is recreated as a cube: the controller does not drive it.
        bridge.begin_call();
        let cube = bridge.create_primitive(primitive_request()).unwrap();
        let cube_fact = NativeAppearanceFact {
            appearance: cube,
            ..fact
        };
        unsafe { bridge.stage_snapshot(&cube_fact, 1) }.expect("the target may change");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        bridge
            .tick_animation(NativeAnimationTickRequest {
                controller,
                tick: 1,
            })
            .expect("tick");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        bridge.end_call();

        // Back to the instance's appearance, the controller drives it again.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("the target returns");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["frame"], vec!["create"], vec!["update"]]
        );
        bridge.end_call();

        // Another appearance of the same mesh keeps the node, but it is not
        // the instance's appearance, so the controller leaves it too.
        bridge.begin_call();
        let resource = bridge.staged_ref().unwrap().state.animated_appearances[&appearance.value];
        let other = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest {
                resource: NativeRenderResourceHandle { value: resource },
            })
            .unwrap();
        let node = bridge
            .staged_ref()
            .unwrap()
            .state
            .projector
            .object_handle(7);
        let other_fact = NativeAppearanceFact {
            appearance: other,
            ..fact
        };
        unsafe { bridge.stage_snapshot(&other_fact, 1) }.expect("another appearance");
        assert_eq!(
            bridge
                .staged_ref()
                .unwrap()
                .state
                .projector
                .object_handle(7),
            node
        );
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        bridge.end_call();
    }

    #[test]
    fn a_controller_may_be_destroyed_after_a_snapshot_in_the_same_call() {
        let projected = || {
            let (mut bridge, appearance, controller) = animated_controller_setup();
            let fact = appearance_fact(appearance);
            unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target");
            bridge.end_call();
            (bridge, fact, controller)
        };

        // The snapshot keeps the target: destroying releases the projection.
        let (mut bridge, fact, controller) = projected();
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("snapshot");
        bridge
            .destroy_animation_controller(controller)
            .expect("destroy after a snapshot");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["frame"], vec!["destroy"]]
        );
        bridge.end_call();

        let (mut bridge, _, controller) = projected();

        // The snapshot removes the target: the controller already released
        // its projection, so destroying it releases nothing more.
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }.expect("removal");
        bridge
            .destroy_animation_controller(controller)
            .expect("destroy after the removal snapshot");
        assert_eq!(
            animation_order(&bridge),
            vec![vec!["destroy"], vec!["frame"]]
        );
        assert!(bridge
            .staged_ref()
            .unwrap()
            .state
            .animation_controllers
            .is_empty());
        bridge.end_call();
    }

    /// Folds the open call's presentation frames into `world` the way the
    /// presentation world and the renderer retain controller projections: by
    /// projection handle.
    fn retain_controllers(
        bridge: &RuntimeAppearanceBridge,
        world: &mut BTreeMap<
            render_presentation::AnimationProjectionHandle,
            AnimationProjectionDescriptor,
        >,
    ) {
        for op in bridge
            .staged_ref()
            .unwrap()
            .presentation()
            .into_iter()
            .flat_map(|frame| &frame.ops)
        {
            let PresentationOp::Animation { op, .. } = op else {
                continue;
            };
            match op {
                render_presentation::AnimationProjectionOp::Create { handle, descriptor } => {
                    world.insert(*handle, descriptor.clone());
                }
                render_presentation::AnimationProjectionOp::Update { handle, controller } => {
                    if let Some(descriptor) = world.get_mut(handle) {
                        descriptor.controller = controller.clone();
                    }
                }
                render_presentation::AnimationProjectionOp::Destroy { handle } => {
                    world.remove(handle);
                }
            }
        }
    }

    #[test]
    fn two_controllers_each_drive_only_their_own_target() {
        let (mut bridge, appearance, first) = animated_controller_setup();
        let graph = NativeAnimationGraphHandle {
            value: bridge.staged_ref().unwrap().state.animation_controllers[&first.value].graph,
        };
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 8,
            })
            .expect("second instance");
        let second = bridge
            .create_animation_controller(NativeAnimationControllerCreateRequest {
                graph,
                instance,
                tick_duration_millis: 16,
            })
            .expect("second controller");
        let facts = [
            appearance_fact(appearance),
            NativeAppearanceFact {
                object_id: 8,
                ..appearance_fact(appearance)
            },
        ];
        let mut world = BTreeMap::new();
        unsafe { bridge.stage_snapshot(facts.as_ptr(), 2) }.expect("both targets");
        retain_controllers(&bridge, &mut world);
        let target = |bridge: &RuntimeAppearanceBridge, object| {
            bridge
                .staged_ref()
                .unwrap()
                .state
                .projector
                .object_handle(object)
                .expect("target")
        };
        let (first_target, second_target) = (target(&bridge, 7), target(&bridge, 8));
        bridge.end_call();
        // The projections of the target's controller, in the world.
        let driving = |world: &BTreeMap<_, AnimationProjectionDescriptor>, target| {
            world
                .values()
                .filter(|descriptor| descriptor.target == target)
                .map(|descriptor| descriptor.controller.clip_phases[0].time_seconds)
                .collect::<Vec<_>>()
        };
        assert_eq!(world.len(), 2, "each controller has its own projection");
        assert_eq!(driving(&world, first_target), vec![0.0]);
        assert_eq!(driving(&world, second_target), vec![0.0]);

        // The first controller's updates reach only its target.
        bridge.begin_call();
        for tick in 1..=3 {
            bridge
                .tick_animation(NativeAnimationTickRequest {
                    controller: first,
                    tick,
                })
                .expect("tick");
        }
        retain_controllers(&bridge, &mut world);
        bridge.end_call();
        let moved = driving(&world, first_target);
        assert!(moved.len() == 1 && moved[0] > 0.0);
        assert_eq!(driving(&world, second_target), vec![0.0]);

        // The first target leaves and returns: its controller detaches and is
        // recreated beside the second, which keeps its projection.
        let second_handle = |bridge: &RuntimeAppearanceBridge| {
            bridge
                .staged_ref()
                .unwrap()
                .state
                .animation_projector
                .handle(8)
        };
        bridge.begin_call();
        let kept = second_handle(&bridge);
        unsafe { bridge.stage_snapshot(&facts[1], 1) }.expect("first target leaves");
        retain_controllers(&bridge, &mut world);
        assert_eq!(world.len(), 1);
        bridge.end_call();
        bridge.begin_call();
        unsafe { bridge.stage_snapshot(facts.as_ptr(), 2) }.expect("first target returns");
        retain_controllers(&bridge, &mut world);
        let first_target = target(&bridge, 7);
        assert_eq!(second_handle(&bridge), kept);
        bridge.end_call();
        assert_eq!(world.len(), 2);
        assert_eq!(driving(&world, first_target), moved);
        assert_eq!(driving(&world, second_target), vec![0.0]);

        // Destroying the first leaves the second playing.
        bridge.begin_call();
        bridge.destroy_animation_controller(first).expect("destroy");
        bridge
            .tick_animation(NativeAnimationTickRequest {
                controller: second,
                tick: 1,
            })
            .expect("the second still ticks");
        retain_controllers(&bridge, &mut world);
        bridge.end_call();
        assert_eq!(world.len(), 1);
        assert!(driving(&world, first_target).is_empty());
        let playing = driving(&world, second_target);
        assert!(playing.len() == 1 && playing[0] > 0.0);
    }

    /// One clip pack serves two primary meshes on its rig, each posed by its
    /// own controller; a snapshot's presentation baseline, replayed into a
    /// fresh world as `rusty-scene-render` does, still poses both.
    #[test]
    fn one_clip_pack_poses_two_meshes_and_a_snapshot_keeps_both() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        // Byte-distinct copies of one rigged GLB: two primaries and a pack.
        let variant = |generator: &[u8]| -> Arc<[u8]> {
            let from = b"FBX2glTF";
            assert_eq!(generator.len(), from.len());
            let mut bytes = CHARACTER_GLB.to_vec();
            let at = bytes
                .windows(from.len())
                .position(|window| window == from)
                .expect("the fixture names its generator");
            bytes[at..at + from.len()].copy_from_slice(generator);
            Arc::from(bytes)
        };
        let mut content_resources = BTreeMap::new();
        content_resources.insert("a.glb".to_owned(), crate::ContentBytes::from(CHARACTER_GLB));
        content_resources.insert(
            "b.glb".to_owned(),
            crate::ContentBytes::from(variant(b"FBX2GLTF")),
        );
        content_resources.insert(
            "pack.glb".to_owned(),
            crate::ContentBytes::from(variant(b"fbx2gltf")),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let slice = |bytes: &[u8]| NativeUtf8Slice {
            bytes: bytes.as_ptr(),
            len: bytes.len(),
        };
        let none = NativeUtf8Slice {
            bytes: std::ptr::null(),
            len: 0,
        };

        bridge.begin_call();
        let pack = bridge
            .open_animation_clip_pack(&NativeAnimationClipPackResourceRequest {
                path: slice(b"pack.glb"),
            })
            .expect("clip pack");
        // The fixture's clips share the primaries' ids; the pack's are
        // renamed in memory, as the clip-pack admission test does.
        bridge
            .staged
            .as_mut()
            .unwrap()
            .state
            .render_resources
            .animated_mesh_mut(pack.value)
            .unwrap()
            .clips
            .iter_mut()
            .enumerate()
            .for_each(|(index, clip)| clip.id = format!("pack-clip-{index}"));
        let clip = b"pack-clip-1";
        let mut characters = Vec::new();
        for (path, object_id) in [(&b"a.glb"[..], 7), (&b"b.glb"[..], 8)] {
            let resource = bridge
                .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                    path: slice(path),
                    deferred: false,
                })
                .expect("primary");
            bridge
                .associate_animation_clip_pack(&NativeAnimationClipPackAssociationRequest {
                    primary_mesh: resource,
                    clip_pack: pack,
                    producer: slice(b"test"),
                    license: slice(b"CC0-1.0"),
                })
                .expect("the one pack associates with each primary");
            let appearance = bridge
                .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
                .expect("appearance");
            let instance = bridge
                .create_animation_instance(NativeAnimationInstanceRequest {
                    appearance,
                    object_id,
                })
                .expect("instance");
            let graph = bridge
                .create_animation_graph(&NativeAnimationGraphCreateRequest {
                    resource,
                    graph_id: slice(path),
                    version: 1,
                    initial_state_id: slice(b"move"),
                })
                .expect("graph");
            bridge
                .define_animation_state(&NativeAnimationStateDefinitionRequest {
                    graph,
                    state_id: slice(b"move"),
                    motion_kind: NativeAnimationMotionKind::Clip,
                    clip_a: slice(clip),
                    clip_b: none,
                    parameter_id: none,
                    minimum_milli: 0,
                    maximum_milli: 0,
                    speed_milli: 1000,
                })
                .expect("a state on the pack's clip");
            let controller = bridge
                .create_animation_controller(NativeAnimationControllerCreateRequest {
                    graph,
                    instance,
                    tick_duration_millis: 16,
                })
                .expect("controller");
            characters.push((
                NativeAppearanceFact {
                    object_id,
                    ..appearance_fact(appearance)
                },
                controller,
            ));
        }
        let facts = characters.iter().map(|(fact, _)| *fact).collect::<Vec<_>>();
        unsafe { bridge.stage_snapshot(facts.as_ptr(), facts.len()) }.expect("both placed");
        // Each controller plays its own length.
        for (ticks, (_, controller)) in [3, 6].into_iter().zip(&characters) {
            for tick in 1..=ticks {
                bridge
                    .tick_animation(NativeAnimationTickRequest {
                        controller: *controller,
                        tick,
                    })
                    .expect("tick");
            }
        }
        let targets = [7, 8].map(|object| {
            bridge
                .staged_ref()
                .unwrap()
                .state
                .projector
                .object_handle(object)
                .expect("target")
        });
        let call = bridge.take_staged_call();
        let frames = call
            .outputs
            .iter()
            .filter_map(|output| match output {
                RuntimeAppearanceCallOutput::Frame(frame) => Some(frame.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        bridge.commit(call);

        // The snapshot's scene: the render frames, then the presentation
        // baseline in place of the live animation updates.
        let mut world = render_presentation::PresentationWorld::default();
        for frame in frames {
            world.apply(frame).expect("render frame");
        }
        for frame in RuntimeAppearanceBridge::snapshot_presentation_state(&bridge.state) {
            world
                .apply_presentation(frame)
                .expect("presentation baseline");
        }
        let poses = targets.map(|target| {
            let captured = world.capture_output_scene(target, false).expect("capture");
            let poses = captured
                .ops
                .iter()
                .filter_map(|op| match op {
                    RenderDiff::SetAnimatedMeshPlayback {
                        handle,
                        playback: AnimatedMeshPlaybackCommand::SamplePose { clips },
                    } if *handle == target => Some(clips.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(poses.len(), 1, "{target:?} is posed by one controller");
            let [pose] = poses[0].as_slice() else {
                panic!("one clip poses {target:?}: {poses:?}");
            };
            assert_eq!(pose.clip, "pack-clip-1");
            pose.time_seconds
        });
        assert!(poses[0] > 0.0, "{poses:?}");
        assert!(
            poses[1] > poses[0],
            "each controller keeps its own time: {poses:?}"
        );
    }

    #[test]
    fn animated_controller_disposal_emits_owner_destroy_before_target_removal() {
        const CHARACTER_GLB: &[u8] = include_bytes!(
            "../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
        );
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "character.glb".to_owned(),
            crate::ContentBytes::from(CHARACTER_GLB),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let path = b"character.glb";
        let graph_id = b"controller";
        let idle = b"idle";

        bridge.begin_call();
        let resource = bridge
            .open_animated_mesh(&NativeAnimatedMeshResourceRequest {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                deferred: false,
            })
            .expect("admitted animated GLB");
        let appearance = bridge
            .create_animated_mesh_appearance(NativeAnimatedMeshAppearanceRequest { resource })
            .expect("animated appearance");
        let instance = bridge
            .create_animation_instance(NativeAnimationInstanceRequest {
                appearance,
                object_id: 7,
            })
            .expect("retained animation instance");
        let graph = bridge
            .create_animation_graph(&NativeAnimationGraphCreateRequest {
                resource,
                graph_id: NativeUtf8Slice {
                    bytes: graph_id.as_ptr(),
                    len: graph_id.len(),
                },
                version: 1,
                initial_state_id: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
            })
            .expect("animation graph");
        bridge
            .define_animation_state(&NativeAnimationStateDefinitionRequest {
                graph,
                state_id: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
                motion_kind: NativeAnimationMotionKind::Clip,
                clip_a: NativeUtf8Slice {
                    bytes: idle.as_ptr(),
                    len: idle.len(),
                },
                clip_b: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                parameter_id: NativeUtf8Slice {
                    bytes: std::ptr::null(),
                    len: 0,
                },
                minimum_milli: 0,
                maximum_milli: 0,
                speed_milli: 1000,
            })
            .expect("idle graph state");
        let controller = bridge
            .create_animation_controller(NativeAnimationControllerCreateRequest {
                graph,
                instance,
                tick_duration_millis: 16,
            })
            .expect("animation controller");
        let fact = appearance_fact(appearance);
        unsafe { bridge.stage_snapshot(&fact, 1) }.expect("controller target snapshot");
        assert_eq!(
            bridge
                .staged
                .as_ref()
                .expect("controller setup")
                .presentation()
                .len(),
            1
        );
        let setup = bridge.take_staged_call();
        bridge.commit(setup);

        bridge.begin_call();
        bridge
            .destroy_animation_controller(controller)
            .expect("controller teardown");
        bridge
            .destroy_animation_instance(instance)
            .expect("instance teardown after its controller");
        unsafe { bridge.stage_snapshot(std::ptr::null(), 0) }
            .expect("teardown before target-removal snapshot is ordered");
        assert_eq!(
            bridge
                .staged
                .as_ref()
                .expect("controller teardown call")
                .presentation()
                .len(),
            1
        );
        let outputs = &bridge
            .staged
            .as_ref()
            .expect("ordered teardown call")
            .outputs;
        assert!(matches!(
            outputs.first(),
            Some(RuntimeAppearanceCallOutput::Presentation(_))
        ));
        assert!(matches!(
            outputs.last(),
            Some(RuntimeAppearanceCallOutput::Frame(_))
        ));
    }

    #[test]
    fn presentation_facts_stage_projected_billboard_and_particle_frames() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let key = b"status";
        let text = b"Ready";
        let font = b"sans-serif";
        let empty = NativeUtf8Slice {
            bytes: std::ptr::null(),
            len: 0,
        };
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let anchor = NativePresentationAnchor {
            kind: NativePresentationAnchorKind::World,
            position: NativeVec3::default(),
            entity: 0,
            offset: NativeVec3::default(),
        };
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        bridge.begin_call();
        let billboard = bridge
            .presentation_create_billboard(&NativePresentationBillboardDescriptor {
                logical_id: 7,
                anchor,
                content_kind: NativeBillboardContentKind::Text,
                localization_key: slice(key),
                fallback_text: slice(text),
                value: empty,
                unit_key: empty,
                fallback_unit: empty,
                texture: NativeRenderResourceReference::default(),
                font_kind: NativePresentationFontKind::System,
                font_asset: NativeRenderResourceReference::default(),
                font_family: slice(font),
                height_pixels: 16.0,
                color,
                background: NativeColor::default(),
                max_distance: 100.0,
                layer: NativePresentationBillboardLayer::AlwaysOnTop,
                visible: true,
            })
            .expect("text billboard");
        let size_curve = [
            NativePresentationParticleScalarKey {
                age: 0.0,
                value: 1.0,
            },
            NativePresentationParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ];
        let color_curve = [
            NativePresentationParticleColorKey { age: 0.0, color },
            NativePresentationParticleColorKey { age: 1.0, color },
        ];
        let emitter = bridge
            .presentation_create_emitter(&NativePresentationParticleDescriptor {
                logical_id: 8,
                signal_id: empty,
                anchor,
                visual: NativePresentationParticleVisual::Cube,
                size_mode: Default::default(),
                blend: Default::default(),
                softness_metres: 0.0,
                backdrop: false,
                sprite: NativeRenderResourceReference::default(),
                sprite_frame_count: 0,
                rate_per_second: 1.0,
                burst_count: 1,
                lifetime_min_seconds: 0.1,
                lifetime_max_seconds: 1.0,
                velocity_min: NativeVec3::default(),
                velocity_max: NativeVec3::default(),
                acceleration: NativeVec3::default(),
                size_curve: size_curve.as_ptr(),
                size_curve_len: size_curve.len(),
                color_curve: color_curve.as_ptr(),
                color_curve_len: color_curve.len(),
                flipbook_frames_per_second: 0.0,
                seed: 3,
                max_particles: 4,
                visible: true,
                has_collision: false,
                collision: inert_particle_collision(),
                collision_volumes: std::ptr::null(),
                collision_volumes_len: 0,
            })
            .expect("cube emitter");
        bridge
            .presentation_update_billboard(
                billboard,
                &NativePresentationBillboardDescriptor {
                    logical_id: 7,
                    anchor,
                    content_kind: NativeBillboardContentKind::Text,
                    localization_key: slice(key),
                    fallback_text: slice(text),
                    value: empty,
                    unit_key: empty,
                    fallback_unit: empty,
                    texture: NativeRenderResourceReference::default(),
                    font_kind: NativePresentationFontKind::System,
                    font_asset: NativeRenderResourceReference::default(),
                    font_family: slice(font),
                    height_pixels: 18.0,
                    color,
                    background: NativeColor::default(),
                    max_distance: 100.0,
                    layer: NativePresentationBillboardLayer::AlwaysOnTop,
                    visible: true,
                },
            )
            .expect("full billboard update");
        bridge
            .presentation_emit_particles(
                slice(b"burst-1"),
                &NativePresentationParticleDescriptor {
                    logical_id: 9,
                    signal_id: slice(b"burst-1"),
                    anchor,
                    visual: NativePresentationParticleVisual::Cube,
                    size_mode: Default::default(),
                    blend: Default::default(),
                    softness_metres: 0.0,
                    sprite: NativeRenderResourceReference::default(),
                    sprite_frame_count: 0,
                    rate_per_second: 0.0,
                    burst_count: 1,
                    lifetime_min_seconds: 0.1,
                    lifetime_max_seconds: 1.0,
                    velocity_min: NativeVec3::default(),
                    velocity_max: NativeVec3::default(),
                    acceleration: NativeVec3::default(),
                    size_curve: size_curve.as_ptr(),
                    size_curve_len: size_curve.len(),
                    color_curve: color_curve.as_ptr(),
                    color_curve_len: color_curve.len(),
                    flipbook_frames_per_second: 0.0,
                    seed: 4,
                    max_particles: 4,
                    visible: true,
                    has_collision: false,
                    collision: inert_particle_collision(),
                    backdrop: false,
                    collision_volumes: std::ptr::null(),
                    collision_volumes_len: 0,
                },
            )
            .expect("direct burst");
        assert_eq!(bridge.presentation_readout().active_billboards, 1);
        assert_eq!(bridge.presentation_readout().active_emitters, 1);
        assert_eq!(bridge.presentation_readout().emitted_bursts, 1);
        let call = bridge.take_staged_call();
        assert_eq!(call.presentation().len(), 4);
        bridge.commit(call);

        let before = bridge.presentation_readout();
        let baseline = RuntimeAppearanceBridge::snapshot_presentation_state(&bridge.state);
        assert_eq!(baseline.len(), 1);
        assert!(baseline[0].ops.iter().all(|op| !matches!(
            op,
            PresentationOp::Particle {
                op: ParticleProjectionOp::Emit { .. },
                ..
            }
        )));
        assert_eq!(
            baseline[0].ops.len(),
            2,
            "retained billboard and emitter only"
        );
        assert!(matches!(
            baseline[0].ops[0],
            PresentationOp::Billboard {
                op: BillboardProjectionOp::Create { .. },
                ..
            }
        ));
        assert!(matches!(
            baseline[0].ops[1],
            PresentationOp::Particle {
                op: ParticleProjectionOp::Create { .. },
                ..
            }
        ));
        let after = bridge.presentation_readout();
        assert_eq!(after.active_billboards, before.active_billboards);
        assert_eq!(after.active_emitters, before.active_emitters);
        assert_eq!(after.reserved_particles, before.reserved_particles);
        assert_eq!(after.emitted_bursts, before.emitted_bursts);
        assert_eq!(
            after.billboard_diagnostics_len,
            before.billboard_diagnostics_len
        );
        assert_eq!(
            after.particle_diagnostics_len,
            before.particle_diagnostics_len
        );
        let _ = emitter;
    }

    #[test]
    fn rejected_presentation_fact_keeps_bounded_diagnostic_after_call_commit() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let key = b"status";
        let text = b"Ready";
        let font = b"sans-serif";
        let empty = NativeUtf8Slice {
            bytes: std::ptr::null(),
            len: 0,
        };
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let descriptor = NativePresentationBillboardDescriptor {
            logical_id: 7,
            anchor: NativePresentationAnchor {
                kind: NativePresentationAnchorKind::World,
                position: NativeVec3::default(),
                entity: 0,
                offset: NativeVec3::default(),
            },
            content_kind: NativeBillboardContentKind::Text,
            localization_key: slice(key),
            fallback_text: slice(text),
            value: empty,
            unit_key: empty,
            fallback_unit: empty,
            texture: NativeRenderResourceReference::default(),
            font_kind: NativePresentationFontKind::System,
            font_asset: NativeRenderResourceReference::default(),
            font_family: slice(font),
            height_pixels: 16.0,
            color: NativeColor {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            background: NativeColor::default(),
            max_distance: 100.0,
            layer: NativePresentationBillboardLayer::AlwaysOnTop,
            visible: true,
        };
        bridge.begin_call();
        bridge
            .presentation_create_billboard(&descriptor)
            .expect("initial billboard");
        let initial_call = bridge.take_staged_call();
        bridge.commit(initial_call);
        bridge.begin_call();
        let error = bridge
            .presentation_create_billboard(&NativePresentationBillboardDescriptor {
                height_pixels: f32::NAN,
                ..descriptor
            })
            .expect_err("invalid replacement billboard");
        bridge.record_operation_error(error);
        let facts = bridge.presentation_readout();
        assert_eq!(facts.billboard_diagnostics_len, 1);
        // Copy the borrowed diagnostic before the next call, as generated C# does.
        assert_eq!(unsafe { *facts.billboard_diagnostics }.logical_id, 7);
        let call = bridge.take_staged_call();
        bridge.commit(call);
        assert_eq!(bridge.presentation_readout().billboard_diagnostics_len, 1);
    }

    #[test]
    fn particle_recoverable_admission_diagnostics_use_the_product_sink_once_per_code() {
        let sink =
            RuntimeDiagnosticsSink::new(Default::default()).expect("bounded diagnostics sink");
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        bridge.bind_diagnostics_sink(sink.clone());
        bridge.report_particle_recoverable(
            "CSHARP_PARTICLE_EMISSION_DROPPED",
            "optional particle emission was dropped because the retained particle budget is exhausted",
        );
        bridge.report_particle_recoverable(
            "CSHARP_PARTICLE_EMISSION_DROPPED",
            "optional particle emission was dropped because the retained particle budget is exhausted",
        );
        let snapshot = sink.snapshot();
        assert_eq!(snapshot.events.len(), 1);
        assert_eq!(
            snapshot.events[0].code(),
            "CSHARP_PARTICLE_EMISSION_DROPPED"
        );
    }

    #[test]
    fn admitted_woff2_font_is_resolved_by_asset_billboard_without_raw_asset_strings() {
        let mut content_resources = BTreeMap::new();
        content_resources.insert(
            "ui.woff2".to_owned(),
            crate::ContentBytes::from(&b"wOF2font-body"[..]),
        );
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), content_resources);
        let key = b"status";
        let text = b"Ready";
        let family = b"Ui Font";
        let empty = NativeUtf8Slice {
            bytes: std::ptr::null(),
            len: 0,
        };
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        bridge.begin_call();
        let font = bridge
            .open_resource(&resource_request("ui.woff2"))
            .expect("admitted font");
        assert_eq!(font.kind, NativeRenderResourceKind::Font);
        bridge
            .presentation_create_billboard(&NativePresentationBillboardDescriptor {
                logical_id: 11,
                anchor: NativePresentationAnchor {
                    kind: NativePresentationAnchorKind::World,
                    position: NativeVec3::default(),
                    entity: 0,
                    offset: NativeVec3::default(),
                },
                content_kind: NativeBillboardContentKind::Text,
                localization_key: slice(key),
                fallback_text: slice(text),
                value: empty,
                unit_key: empty,
                fallback_unit: empty,
                texture: NativeRenderResourceReference::default(),
                font_kind: NativePresentationFontKind::Asset,
                font_asset: NativeRenderResourceReference {
                    value: font.handle.value,
                },
                font_family: slice(family),
                height_pixels: 16.0,
                color: NativeColor {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                background: NativeColor::default(),
                max_distance: 100.0,
                layer: NativePresentationBillboardLayer::AlwaysOnTop,
                visible: true,
            })
            .expect("asset-font billboard");
        let call = bridge.take_staged_call();
        assert!(matches!(
            &call.presentation()[0].ops[0],
            render_presentation::PresentationOp::Billboard { op: BillboardProjectionOp::Create { descriptor: BillboardDescriptor { font: BillboardFontRef::Asset { family: resolved_family, .. }, .. }, .. }, .. }
                if resolved_family == "Ui Font"
        ));
    }

    #[test]
    fn structured_billboard_updates_atomically_and_keeps_projector_diagnostic() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let key = b"shield";
        let fallback = b"Shield";
        let meter_id = b"armor";
        let cue_id = b"blessed";
        let cue_label = b"Blessed";
        let font = b"sans-serif";
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let meters = [NativePresentationBillboardMeter {
            id: slice(meter_id),
            accessible_label_key: slice(key),
            accessible_fallback_text: slice(fallback),
            current: 4.0,
            minimum: 0.0,
            maximum: 6.0,
            has_preview: true,
            preview: 5.0,
            fill_direction: NativePresentationBillboardMeterFillDirection::LeftToRight,
            segments: 2,
            fill: color,
            preview_fill: color,
            back: NativeColor::default(),
            border: color,
        }];
        let cues = [NativePresentationBillboardStatusCue {
            id: slice(cue_id),
            label_key: slice(cue_id),
            label_fallback_text: slice(cue_label),
            has_icon: false,
            icon: NativeRenderResourceReference::default(),
        }];
        let descriptor = || NativePresentationStructuredBillboardDescriptor {
            logical_id: 99,
            anchor: NativePresentationAnchor {
                kind: NativePresentationAnchorKind::World,
                position: NativeVec3::default(),
                entity: 0,
                offset: NativeVec3::default(),
            },
            has_label: true,
            label_key: slice(key),
            label_fallback_text: slice(fallback),
            has_icon: false,
            icon: NativeRenderResourceReference::default(),
            accessible_label_key: slice(key),
            accessible_fallback_text: slice(fallback),
            meters: meters.as_ptr(),
            meters_len: meters.len(),
            status_cues: cues.as_ptr(),
            status_cues_len: cues.len(),
            width_pixels: 120.0,
            spacing_pixels: 4.0,
            alignment: NativePresentationBillboardAlignment::Center,
            style: NativePresentationBillboardStyle {
                opacity: 1.0,
                backing: NativeColor::default(),
                border: color,
                radius_pixels: 3.0,
            },
            layout: NativePresentationBillboardLayout {
                priority: 2,
                sizing: NativePresentationBillboardLayoutSizing::DistanceScaled,
                reference_distance: 8.0,
                minimum_scale: 0.5,
                maximum_scale: 2.0,
                safe_area: NativePresentationBillboardSafeArea {
                    top_pixels: 2.0,
                    right_pixels: 2.0,
                    bottom_pixels: 2.0,
                    left_pixels: 2.0,
                },
                edge_behavior: NativePresentationBillboardEdgeBehavior::Clamp,
                overlap_behavior: NativePresentationBillboardOverlapBehavior::Stack,
            },
            font_kind: NativePresentationFontKind::System,
            font_asset: NativeRenderResourceReference::default(),
            font_family: slice(font),
            height_pixels: 16.0,
            color,
            background: NativeColor::default(),
            max_distance: 100.0,
            layer: NativePresentationBillboardLayer::AlwaysOnTop,
            visible: true,
        };
        bridge.begin_call();
        let owner = bridge
            .presentation_create_structured_billboard(&descriptor())
            .expect("structured create");
        let create = bridge.take_staged_call();
        bridge.commit(create);
        assert_eq!(
            bridge
                .state
                .billboard_projector
                .descriptor(BillboardHandle::new(99))
                .expect("retained indicator")
                .layout
                .as_ref()
                .expect("structured layout")
                .priority,
            2
        );

        bridge.begin_call();
        let mut invalid = descriptor();
        let invalid_meters = [NativePresentationBillboardMeter {
            segments: 0,
            ..meters[0]
        }];
        invalid.meters = invalid_meters.as_ptr();
        // A NaN width reaches the layout: the update is refused whole.
        invalid.width_pixels = f32::NAN;
        let error = bridge
            .presentation_update_structured_billboard(owner, &invalid)
            .expect_err("invalid meter update");
        bridge.record_operation_error(error);
        assert_eq!(bridge.presentation_readout().billboard_diagnostics_len, 1);
        let call = bridge.take_staged_call();
        bridge.commit(call);
        let retained = bridge
            .state
            .billboard_projector
            .descriptor(BillboardHandle::new(99))
            .expect("unchanged retained indicator");
        let BillboardContent::Structured { indicator } = &retained.content else {
            panic!("retained content remains structured");
        };
        assert_eq!(indicator.meters[0].segments, 2);
    }

    #[test]
    fn particle_descriptor_enums_left_at_default_take_their_zero_meaning() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let size_curve = [
            NativePresentationParticleScalarKey {
                age: 0.0,
                value: 1.0,
            },
            NativePresentationParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ];
        let color_curve = [
            NativePresentationParticleColorKey { age: 0.0, color },
            NativePresentationParticleColorKey { age: 1.0, color },
        ];
        // SAFETY: a C# descriptor left at `default` is all zeros, and every
        // field of this one, its enums included, declares zero.
        let mut descriptor: NativePresentationParticleDescriptor = unsafe { std::mem::zeroed() };
        assert_eq!(descriptor.anchor.kind, NativePresentationAnchorKind::World);
        assert_eq!(
            descriptor.visual,
            NativePresentationParticleVisual::Billboard
        );
        assert_eq!(
            descriptor.collision.limit_behavior,
            NativePresentationParticleCollisionLimitBehavior::Sleep
        );
        descriptor.logical_id = 41;
        // A billboard also needs a sprite; the anchor stays at its default.
        descriptor.visual = NativePresentationParticleVisual::Cube;
        descriptor.burst_count = 2;
        descriptor.max_particles = 8;
        descriptor.lifetime_min_seconds = 0.1;
        descriptor.lifetime_max_seconds = 1.0;
        descriptor.size_curve = size_curve.as_ptr();
        descriptor.size_curve_len = size_curve.len();
        descriptor.color_curve = color_curve.as_ptr();
        descriptor.color_curve_len = color_curve.len();
        descriptor.visible = true;

        bridge.begin_call();
        bridge
            .presentation_create_emitter(&descriptor)
            .expect("default-anchored emitter create");
        let create = bridge.take_staged_call();
        bridge.commit(create);
        let retained = bridge
            .state
            .particle_projector
            .descriptor(ParticleEmitterHandle::new(41))
            .expect("retained emitter");
        assert!(matches!(
            retained.anchor,
            ParticleAnchor::World { position } if position == [0.0; 3]
        ));
    }

    #[test]
    fn particle_collision_create_update_and_emit_preserve_projected_facts() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let signal = b"collision-burst";
        let slice = |value: &[u8]| NativeUtf8Slice {
            bytes: value.as_ptr(),
            len: value.len(),
        };
        let color = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let size_curve = [
            NativePresentationParticleScalarKey {
                age: 0.0,
                value: 1.0,
            },
            NativePresentationParticleScalarKey {
                age: 1.0,
                value: 0.0,
            },
        ];
        let color_curve = [
            NativePresentationParticleColorKey { age: 0.0, color },
            NativePresentationParticleColorKey { age: 1.0, color },
        ];
        let plane = [NativePresentationParticleCollisionVolume {
            kind: NativePresentationParticleCollisionVolumeKind::Plane,
            normal: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            offset: 0.0,
            minimum: NativeVec3::default(),
            maximum: NativeVec3::default(),
        }];
        let descriptor = |volumes: &[NativePresentationParticleCollisionVolume]| {
            NativePresentationParticleDescriptor {
                logical_id: 31,
                signal_id: slice(signal),
                anchor: NativePresentationAnchor {
                    kind: NativePresentationAnchorKind::World,
                    position: NativeVec3::default(),
                    entity: 0,
                    offset: NativeVec3::default(),
                },
                visual: NativePresentationParticleVisual::Cube,
                size_mode: Default::default(),
                blend: Default::default(),
                softness_metres: 0.0,
                backdrop: false,
                sprite: NativeRenderResourceReference::default(),
                sprite_frame_count: 0,
                rate_per_second: 1.0,
                burst_count: 2,
                lifetime_min_seconds: 0.1,
                lifetime_max_seconds: 1.0,
                velocity_min: NativeVec3::default(),
                velocity_max: NativeVec3::default(),
                acceleration: NativeVec3::default(),
                size_curve: size_curve.as_ptr(),
                size_curve_len: size_curve.len(),
                color_curve: color_curve.as_ptr(),
                color_curve_len: color_curve.len(),
                flipbook_frames_per_second: 0.0,
                seed: 7,
                max_particles: 8,
                visible: true,
                has_collision: true,
                collision: NativePresentationParticleCollision {
                    radius: 0.1,
                    restitution: 0.5,
                    friction: 0.25,
                    maximum_impacts: 3,
                    sleep_speed: 0.5,
                    limit_behavior: NativePresentationParticleCollisionLimitBehavior::Sleep,
                },
                collision_volumes: volumes.as_ptr(),
                collision_volumes_len: volumes.len(),
            }
        };

        bridge.begin_call();
        let owner = bridge
            .presentation_create_emitter(&descriptor(&plane))
            .expect("collision emitter create");
        let create = bridge.take_staged_call();
        bridge.commit(create);
        let retained = bridge
            .state
            .particle_projector
            .descriptor(ParticleEmitterHandle::new(31))
            .expect("retained collision emitter");
        assert!(matches!(
            retained
                .collision
                .as_ref()
                .expect("collision")
                .volumes
                .as_slice(),
            [ParticleCollisionVolume::Plane { .. }]
        ));

        let aabb = [NativePresentationParticleCollisionVolume {
            kind: NativePresentationParticleCollisionVolumeKind::Aabb,
            normal: NativeVec3::default(),
            offset: 0.0,
            minimum: NativeVec3 {
                x: -1.0,
                y: -1.0,
                z: -1.0,
            },
            maximum: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        }];
        let mut update = descriptor(&aabb);
        update.collision.limit_behavior = NativePresentationParticleCollisionLimitBehavior::Kill;
        bridge.begin_call();
        bridge
            .presentation_update_emitter(owner, &update)
            .expect("collision emitter update");
        let update_call = bridge.take_staged_call();
        bridge.commit(update_call);
        let retained = bridge
            .state
            .particle_projector
            .descriptor(ParticleEmitterHandle::new(31))
            .expect("updated collision emitter");
        assert!(matches!(
            retained
                .collision
                .as_ref()
                .expect("collision")
                .volumes
                .as_slice(),
            [ParticleCollisionVolume::Aabb { .. }]
        ));
        assert_eq!(
            retained
                .collision
                .as_ref()
                .expect("collision")
                .limit_behavior,
            ParticleCollisionLimitBehavior::Kill
        );

        bridge.begin_call();
        bridge
            .presentation_emit_particles(slice(signal), &update)
            .expect("collision particle emit");
        let emit = bridge.take_staged_call();
        assert!(matches!(
            &emit.presentation()[0].ops[0],
            render_presentation::PresentationOp::Particle {
                op: ParticleProjectionOp::Emit { descriptor, .. },
                ..
            } if matches!(descriptor.collision.as_ref().map(|collision| collision.volumes.as_slice()), Some([ParticleCollisionVolume::Aabb { .. }]))
        ));
        bridge.commit(emit);

        // A plane with no normal never collides: it is kept as given.
        let unnormal = [NativePresentationParticleCollisionVolume {
            normal: NativeVec3::default(),
            ..plane[0]
        }];
        bridge.begin_call();
        bridge
            .presentation_update_emitter(owner, &descriptor(&unnormal))
            .expect("a plane without a normal is drawn as given");
        let call = bridge.take_staged_call();
        bridge.commit(call);
        assert_eq!(bridge.presentation_readout().particle_diagnostics_len, 0);
        let retained = bridge
            .state
            .particle_projector
            .descriptor(ParticleEmitterHandle::new(31))
            .expect("updated collision emitter");
        assert!(matches!(
            retained
                .collision
                .as_ref()
                .expect("collision")
                .volumes
                .as_slice(),
            [ParticleCollisionVolume::Plane { .. }]
        ));
    }
}

#[cfg(test)]
mod graphics_call_tests {
    use super::*;
    #[test]
    fn a_call_owns_the_graphics_state_so_writes_never_copy_it() {
        let mut bridge =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        // The first call detaches the state from the idle placeholder once.
        bridge.begin_call();
        bridge.staged.as_mut().unwrap().state.next_appearance += 1;
        bridge.end_call();
        let state = Arc::as_ptr(&bridge.state.0);
        for _ in 0..3 {
            bridge.begin_call();
            bridge.staged.as_mut().unwrap().state.next_appearance += 1;
            assert_eq!(Arc::as_ptr(&bridge.staged.as_ref().unwrap().state.0), state);
            bridge.end_call();
        }
        assert_eq!(Arc::as_ptr(&bridge.state.0), state);
        assert_eq!(bridge.state.next_appearance, 5);
    }
}

#[cfg(test)]
mod light_and_shadow_facts {
    use super::*;

    fn native(kind: NativeLightKind) -> NativeLightDescriptor {
        NativeLightDescriptor {
            kind,
            color: NativeVec3 {
                x: 0.3,
                y: 0.5,
                z: 0.9,
            },
            intensity: 1.5,
            enabled: true,
            position: NativeVec3::default(),
            direction: NativeVec3 {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            has_range: true,
            range: 80.0,
            decay: 0.0,
            outer_angle_radians: 0.0,
            penumbra: 0.0,
            shadow_intent: NativeLightShadowIntent::Requested,
            shadow_resolution: 0,
            shadow_priority: 0,
            shadow_soft: false,
            ground_color: NativeVec3 {
                x: 0.4,
                y: 0.3,
                z: 0.2,
            },
        }
    }

    #[test]
    fn a_hemisphere_light_round_trips_its_sky_and_ground_colours() {
        let light = native_light_descriptor(native(NativeLightKind::Hemisphere))
            .unwrap()
            .0;
        assert_eq!(
            light,
            LightDescriptor::Hemisphere {
                color: [0.3, 0.5, 0.9],
                ground_color: [0.4, 0.3, 0.2],
                intensity: 1.5,
                enabled: true,
            }
        );
        let readout = native_light_readout(&RuntimeLightFact {
            light_id: 7,
            parent_object_id: None,
            light,
        });
        assert_eq!(readout.descriptor.kind, NativeLightKind::Hemisphere);
        assert_eq!(readout.descriptor.ground_color.x, 0.4);
        assert_eq!(readout.descriptor.color.z, 0.9);
        assert!(
            !readout.descriptor.has_range,
            "a hemisphere light has no range"
        );
        assert_eq!(
            readout.descriptor.shadow_intent,
            NativeLightShadowIntent::Disabled,
            "it casts no shadow"
        );

        let mut bright_ground = native(NativeLightKind::Hemisphere);
        bright_ground.ground_color.x = 1.5;
        assert_eq!(
            native_light_descriptor(bright_ground).unwrap().1,
            None,
            "an HDR ground colour is a look"
        );
        let mut negative_ground = native(NativeLightKind::Hemisphere);
        negative_ground.ground_color.x = -0.5;
        assert!(
            native_light_descriptor(negative_ground)
                .unwrap()
                .1
                .is_some(),
            "a negative ground colour is drawn as given, with a warning"
        );
        let mut nan_ground = native(NativeLightKind::Hemisphere);
        nan_ground.ground_color.x = f32::NAN;
        assert!(
            native_light_descriptor(nan_ground).is_err(),
            "the ground colour is finite like the sky's"
        );
    }

    #[test]
    fn an_ambient_light_range_is_its_sky_square_and_reads_back() {
        let light = native_light_descriptor(native(NativeLightKind::Ambient))
            .unwrap()
            .0;
        assert!(matches!(
            light,
            LightDescriptor::Ambient {
                range: Some(range),
                shadow_intent: LightShadowIntent::Requested,
                ..
            } if range == 80.0
        ));
        let readout = native_light_readout(&RuntimeLightFact {
            light_id: 8,
            parent_object_id: None,
            light,
        });
        assert!(readout.descriptor.has_range);
        assert_eq!(readout.descriptor.range, 80.0);

        let mut unranged = native(NativeLightKind::Ambient);
        unranged.has_range = false;
        let light = native_light_descriptor(unranged).unwrap().0;
        assert!(matches!(
            light,
            LightDescriptor::Ambient { range: None, .. }
        ));
    }
}

#[cfg(test)]
#[path = "tween_tests.rs"]
mod tween_tests;
