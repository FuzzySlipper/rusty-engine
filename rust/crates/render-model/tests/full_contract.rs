use render_model::*;

fn material() -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        texture_transform: None,
        stochastic_tiling: None,
        terrain_layers: None,
        shader: None,
        id: "material/plain".to_string(),
        color: [0.5, 0.6, 0.7, 1.0],
        texture: Some("texture/checker".to_string()),
        roughness: 0.8,
        metalness: 0.0,
        texture_tint: [1.0; 4],
        emission_color: [0.0; 3],
        emission_intensity: 0.0,
        uv_strategy: MaterialUvStrategy::Planar,
        alpha_mode: Default::default(),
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

fn payload(provenance: MeshProvenance) -> MeshPayloadDescriptor {
    MeshPayloadDescriptor {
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
            min: [0.0; 3],
            max: [1.0, 1.0, 0.0],
        },
        source: MeshPayloadSource::Inline {
            positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
            normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
            uvs: None,
            colors: None,
            indices: vec![0, 1, 2].into(),
        },
        provenance,
        layer_weights: None,
        layer_palette: Vec::new(),
        billboard: false,
        vertex_occlusion: false,
        morph: None,
        product_data: None,
        water_bed: None,
    }
}

fn metadata(source: u64, label: &str) -> RenderMetadata {
    RenderMetadata {
        source_entity: Some(source),
        source_scene_node: None,
        tags: vec!["fixture".to_string()],
        label: Some(label.to_string()),
    }
}

fn every_retained_operation_frame() -> RenderFrameDiff {
    let texture_bytes = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 244, 34, 127, 138, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207, 0, 68,
        255, 25, 26, 0, 16, 121, 3, 126, 153, 113, 48, 89, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
        130,
    ];
    let texture_hash = "sha256:a58d5395a03945e56638dba7ae6158b2fdaf013610a798c059a6d88231a052ae";
    let texture = TextureDescriptor {
        id: "texture/checker".to_string(),
        width: 2,
        height: 1,
        filter: TextureFilter::Nearest,
        wrap: TextureWrap::Clamp,
        identity: Some(texture_hash.to_string()),
        version: 1,
        payload: Some(TexturePayloadDescriptor {
            encoding: TextureEncoding::PngRgba8,
            color_space: TextureColorSpace::Srgb,
            identity: texture_hash.to_string(),
            byte_length: texture_bytes.len() as u32,
            source: TexturePayloadSource::Inline {
                encoded_bytes: texture_bytes,
            },
        }),
        deferred: false,
    };
    let atlas = SpriteAtlasDescriptor {
        id: "sprite/sparks".to_string(),
        texture: texture.id.clone(),
        frames: vec![SpriteFrameRect {
            frame: 0,
            uv_min: [0.0, 0.0],
            uv_max: [1.0, 1.0],
            size: None,
        }],
    };
    let static_mesh = StaticMeshAsset {
        asset: "mesh/triangle".to_string(),
        payload: payload(MeshProvenance::StaticAsset),
        material_slots: vec![MeshMaterialSlot {
            slot: 0,
            material: "material/plain".to_string(),
        }],
        collision: MeshCollisionPolicy::AabbFallback,
        deferred: false,
    };
    let animated_mesh = AnimatedMeshAsset {
        asset: "mesh-animation/character".to_string(),
        runtime_format: AnimatedMeshRuntimeFormat::Glb,
        identity: Some("f00d".to_string()),
        clips: vec![AnimationClipDescriptor {
            id: "idle".to_string(),
            name: Some("idle".to_string()),
            duration_seconds: Some(1.0),
        }],
        rig: None,
        clip_packs: vec![],
        default_clip: Some("idle".to_string()),
        embedded_material_slots: vec![],
        material_slots: vec![MeshMaterialSlot {
            slot: 0,
            material: "material/plain".to_string(),
        }],
        bounds: MeshBoundsDescriptor {
            min: [-0.5, 0.0, -0.5],
            max: [0.5, 2.0, 0.5],
        },
        deferred: false,
        splat_color_sets: 0,
    };
    let playback = AnimatedMeshPlaybackCommand::Sample {
        clip: "idle".to_string(),
        normalized_time: 0.5,
    };
    let sprite = SpriteInstanceDescriptor {
        asset: atlas.id.clone(),
        frame: 0,
        pivot: [0.5, 0.5],
        size: [1.0, 1.0],
        size_mode: SpriteSizeMode::World,
        billboard: BillboardMode::Spherical,
        tint: [1.0; 4],
        render_order: 3,
        depth: SpriteDepthPolicy::Default,
        layer: RenderLayer::Scene,
        viewport_placement: None,
        shading: SpriteShading::Unlit,
        material: SpriteMaterialDescriptor::default(),
        visible: true,
        transform: Transform::IDENTITY,
        attachment: SpriteAttachment {
            source_entity: Some(7),
            source_scene_node: None,
            attachment_point: Some("head".to_string()),
        },
        metadata: metadata(7, "spark"),
    };

    RenderFrameDiff::from_ops(vec![
        RenderDiff::DefineTexture {
            texture: texture.clone(),
        },
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                blend: None,
                texture: texture.id.clone(),
            }),
        }),
        RenderDiff::DefineMaterial {
            material: material(),
        },
        RenderDiff::DefineSpriteAtlas {
            atlas: atlas.clone(),
        },
        RenderDiff::DefineStaticMesh {
            asset: static_mesh.clone(),
        },
        RenderDiff::DefineAnimatedMesh {
            asset: animated_mesh.clone(),
        },
        RenderDiff::Create {
            handle: RenderHandle::new(1),
            parent: None,
            node: RenderNode {
                metadata: metadata(1, "primitive"),
                ..RenderNode::new(Geometry::Cube)
            },
        },
        RenderDiff::Update {
            handle: RenderHandle::new(1),
            transform: Some(Transform {
                translation: [1.0, 2.0, 3.0],
                ..Transform::IDENTITY
            }),
            material: Some(Material {
                color: [0.2, 0.3, 0.4, 1.0],
                wireframe: true,
            }),
            visible: Some(false),
            metadata: Some(metadata(1, "updated")),
        },
        RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(1),
            payload: payload(MeshProvenance::Generated),
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(2),
            parent: Some(RenderHandle::new(1)),
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 2.0,
                enabled: true,
                direction: [0.0, -1.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::UpdateLight {
            handle: RenderHandle::new(2),
            light: LightDescriptor::Directional {
                color: [0.2; 3],
                intensity: 0.4,
                enabled: true,
                direction: [1.0, -1.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(3),
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset: static_mesh.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                metadata: metadata(3, "static"),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::SetMaterialInstanceParameters {
            handle: RenderHandle::new(3),
            slot: 0,
            parameters: Some(MaterialInstanceParameters {
                base_color: None,
                texture_tint: [1.0, 0.5, 0.5, 1.0],
                emission: Some(MaterialInstanceEmission {
                    color: [1.0, 0.0, 0.0],
                    intensity: 0.5,
                }),
            }),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(4),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: Default::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                playback_fade: None,
                inspection: Default::default(),
                asset: animated_mesh.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                playback: Some(playback.clone()),
                metadata: metadata(4, "animated"),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
        RenderDiff::SetAnimatedMeshPlayback {
            handle: RenderHandle::new(4),
            playback,
        },
        RenderDiff::SetEvaluatedPose {
            handle: RenderHandle::new(4),
            pose: EvaluatedPose {
                seconds: 1.5,
                nodes: vec![[0.5; 16], [1.0; 16]].into(),
                pieces: vec![EvaluatedPiece {
                    joint: 1,
                    nodes: vec![[2.0; 16], [3.0; 16]].into(),
                }],
                ik: vec![EvaluatedIkChain {
                    target: [1.0, 2.0, 3.0],
                    end: Some(1),
                    straightened: true,
                }],
                morph_weights: Default::default(),
            },
        },
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(5),
            parent: Some(RenderHandle::new(1)),
            sprite,
        },
        RenderDiff::UpdateSprite {
            handle: RenderHandle::new(5),
            frame: Some(0),
            tint: Some([0.5, 1.0, 1.0, 1.0]),
            render_order: Some(4),
            visible: Some(true),
            emission_intensity: Some(0.5),
        },
        RenderDiff::Destroy {
            handle: RenderHandle::new(5),
        },
    ])
}

#[test]
fn every_retained_operation_round_trips_in_one_frame() {
    let frame = every_retained_operation_frame();
    assert_eq!(frame.len(), 19);
    let json = serde_json::to_string(&frame).unwrap();
    assert_eq!(
        serde_json::from_str::<RenderFrameDiff>(&json).unwrap(),
        frame
    );
}
