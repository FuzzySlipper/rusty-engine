mod animated_meshes;
mod animation_controllers;
mod animation_instances;
mod billboards;
mod ghost_plates;
mod holds;
mod lights;
mod materials;
mod overlays;
mod particles;
mod presentation_diagnostics;
mod resources;
mod snapshots;
mod sprite_playback;
mod sprites;
mod static_meshes;

use super::*;
use crate::composition::ABI_OK;
use crate::render_resources::tests::external_image_glb;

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

fn sprite_request(texture: NativeRenderResourceHandle) -> NativeSpriteAppearanceRequest {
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

/// How many warnings `sink` holds under `code`.
fn warned(sink: &RuntimeDiagnosticsSink, code: &str) -> usize {
    sink.snapshot()
        .events
        .iter()
        .filter(|event| event.code() == code)
        .count()
}

pub(super) fn realtime_sprite_update(step: u64, delta: f64) -> NativeProductUpdateFacts {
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
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 244, 34, 127, 138, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207, 0, 68, 255, 25,
    26, 0, 16, 121, 3, 126, 153, 113, 48, 89, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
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

/// A plain opaque material for generated mesh tests.
pub(crate) fn plain_material(bridge: &mut RuntimeAppearanceBridge) -> NativeMaterialHandle {
    material_of(bridge, Default::default())
}

/// A plain material with the product shader at `path`.
pub(crate) fn shaded_material(
    bridge: &mut RuntimeAppearanceBridge,
    path: &'static str,
) -> NativeMaterialHandle {
    let shader = bridge
        .open_resource(&resource_request(path))
        .expect("a shader");
    let shader = NativeRenderResourceReference {
        value: shader.handle.value,
    };
    let used = csharp_engine_abi::NativeMaterialShader {
        shader,
        ..Default::default()
    };
    material_of(bridge, used)
}

fn material_of(
    bridge: &mut RuntimeAppearanceBridge,
    shader: csharp_engine_abi::NativeMaterialShader,
) -> NativeMaterialHandle {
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
            shader,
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
            wind_bow: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
            foliage: Default::default(),
        })
        .unwrap()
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

/// When the direct playback of `object`'s node started, if it plays.
fn started(bridge: &RuntimeAppearanceBridge, object: u64) -> Option<f64> {
    let state = &bridge.call.state;
    match state
        .poses
        .playback(state.projector.object_handle(object)?)?
    {
        AnimatedMeshPlaybackTimeline::Playing { anchor_seconds, .. } => Some(*anchor_seconds),
        _ => None,
    }
}

/// Opens a call and creates an animated appearance with a live animation
/// controller for object 7. Returns the appearance and the controller.
fn animated_controller_setup() -> (
    RuntimeAppearanceBridge,
    NativeAppearanceHandle,
    NativeAnimationControllerHandle,
) {
    const CHARACTER_GLB: &[u8] = include_bytes!(
        "../../../../../fixtures/render/assets/kenney-retro-character/character-medium.glb"
    );
    let mut content_resources = BTreeMap::new();
    content_resources.insert(
        "character.glb".to_owned(),
        crate::ContentBytes::from(CHARACTER_GLB),
    );
    let mut bridge = RuntimeAppearanceBridge::over_content(
        RuntimeAppearanceCatalog::default(),
        content_resources,
    );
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
