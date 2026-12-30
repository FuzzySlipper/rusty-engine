//! A mesh's streams and a scatter patch's copies cross as little-endian
//! byte strings (render-model `packed`), every bit kept.

use render_model::{
    MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor, MeshBufferLayout,
    MeshCollisionPolicy, MeshDistanceField, MeshGroupDescriptor, MeshIndexWidth, MeshMaterialSlot,
    MeshMorph, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance, RenderDiff,
    RenderFrameDiff, RenderHandle, ScatterInstance, ScatterPatchDescriptor, StaticMeshAsset,
};

/// Floats a text form could lose: signed zero, the smallest subnormal, the
/// largest finite value, a NaN with a payload, and ordinary ones.
fn floats(count: usize, salt: u32) -> Vec<f32> {
    let odd = [
        -0.0,
        f32::from_bits(1),
        f32::MAX,
        f32::from_bits(0x7fc0_1234),
        1.0 / 3.0,
    ];
    (0..count)
        .map(|at| match at % 7 {
            0..=4 => odd[at % 7],
            _ => (at as f32 + salt as f32) * 0.125,
        })
        .collect()
}

fn mesh() -> RenderDiff {
    let vertices = 6;
    let attribute = |name, components| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    };
    RenderDiff::DefineStaticMesh {
        asset: StaticMeshAsset {
            asset: "mesh/packed".to_owned(),
            payload: MeshPayloadDescriptor {
                layout: MeshBufferLayout {
                    vertex_count: vertices,
                    index_count: 6,
                    index_width: MeshIndexWidth::U32,
                    attributes: vec![
                        attribute(MeshAttributeName::Position, 3),
                        attribute(MeshAttributeName::Normal, 3),
                        attribute(MeshAttributeName::Uv, 2),
                        attribute(MeshAttributeName::Color, 4),
                    ],
                },
                groups: vec![MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: 6,
                }],
                bounds: MeshBoundsDescriptor {
                    min: [-1.0; 3],
                    max: [1.0; 3],
                },
                source: MeshPayloadSource::Inline {
                    positions: floats(18, 1).into(),
                    normals: floats(18, 2).into(),
                    uvs: Some(floats(12, 3).into()),
                    colors: Some(floats(24, 4).into()),
                    indices: vec![0, 1, 2, 3, 4, u32::MAX].into(),
                },
                provenance: MeshProvenance::Generated,
                layer_weights: Some(
                    (0..96_u32)
                        .map(|at| (at * 3 % 256) as u8)
                        .collect::<Vec<_>>()
                        .into(),
                ),
                layer_palette: vec![0, 4, 9],
                billboard: false,
                vertex_occlusion: false,
                texture_space: None,
                distance_field: Some(MeshDistanceField {
                    cells: 2,
                    origin: [0.0; 3],
                    extent: [1.0; 3],
                    data: (0..8).map(|at| 255 - at).collect(),
                }),
                morph: Some(MeshMorph {
                    targets: floats(18, 5),
                    start: 4.0,
                    end: 8.0,
                }),
                product_data: Some(floats(24, 6).into()),
                water_bed: Some(floats(12, 7).into()),
                closed_solid: Some(vec![0]),
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/packed".to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        },
    }
}

fn patch() -> RenderDiff {
    let values = floats(12 * 5, 8);
    RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(7),
        parent: None,
        patch: ScatterPatchDescriptor {
            asset: "mesh/packed".to_owned(),
            material_overrides: Vec::new(),
            instances: (values.as_chunks::<12>().0.iter())
                .map(|v| ScatterInstance {
                    translation: [v[0], v[1], v[2]],
                    rotation: [v[3], v[4], v[5], v[6]],
                    scale: v[7],
                    tint: [v[8], v[9], v[10]],
                    rank: v[11],
                })
                .collect(),
            fade: Default::default(),
            shadow_casting: Default::default(),
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    }
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

/// Each stream's own little-endian bytes, as they must appear in the message.
fn le<T: Copy>(values: &[T], bytes: impl Fn(T) -> Vec<u8>) -> Vec<u8> {
    values.iter().flat_map(|value| bytes(*value)).collect()
}

fn contains(message: &[u8], run: &[u8]) -> bool {
    message.windows(run.len()).any(|window| window == run)
}

#[test]
fn a_mesh_definition_and_a_scatter_patch_cross_as_their_bytes() {
    let frame = RenderFrameDiff {
        ops: vec![mesh(), patch()],
    };
    let message = rusty_web_wire::encode(&frame);
    let read: RenderFrameDiff = rusty_web_wire::decode(&message).unwrap();
    // Byte for byte: the message read and written again is the same message.
    assert_eq!(rusty_web_wire::encode(&read), message);

    let (RenderDiff::DefineStaticMesh { asset }, RenderDiff::CreateScatterPatch { patch, .. }) =
        (&read.ops[0], &read.ops[1])
    else {
        panic!("the ops come back as they went");
    };
    let MeshPayloadSource::Inline {
        positions,
        normals,
        uvs,
        colors,
        indices,
    } = &asset.payload.source
    else {
        panic!("an inline payload");
    };
    let f32_le = |value: f32| value.to_le_bytes().to_vec();
    assert_eq!(bits(positions), bits(&floats(18, 1)));
    assert_eq!(bits(normals), bits(&floats(18, 2)));
    assert_eq!(bits(uvs.as_deref().unwrap()), bits(&floats(12, 3)));
    assert_eq!(bits(colors.as_deref().unwrap()), bits(&floats(24, 4)));
    assert_eq!(&**indices, &[0, 1, 2, 3, 4, u32::MAX]);
    assert_eq!(
        bits(&asset.payload.morph.as_ref().unwrap().targets),
        bits(&floats(18, 5))
    );
    assert_eq!(
        bits(asset.payload.product_data.as_deref().unwrap()),
        bits(&floats(24, 6))
    );
    assert_eq!(
        bits(asset.payload.water_bed.as_deref().unwrap()),
        bits(&floats(12, 7))
    );
    let RenderDiff::CreateScatterPatch { patch: sent, .. } = self::patch() else {
        unreachable!()
    };
    for (read, sent) in patch.instances.iter().zip(&sent.instances) {
        let all = |i: &ScatterInstance| {
            let mut values = i.translation.to_vec();
            values.extend(i.rotation);
            values.extend([i.scale]);
            values.extend(i.tint);
            values.extend([i.rank]);
            bits(&values)
        };
        assert_eq!(all(read), all(sent));
    }
    assert_eq!(patch.instances.len(), 5);

    // Each run is in the message as its contiguous little-endian bytes.
    assert!(contains(&message, &le(&floats(18, 1), f32_le)));
    assert!(contains(&message, &le(&floats(18, 5), f32_le)));
    assert!(contains(&message, &le(&floats(60, 8), f32_le)));
    assert!(contains(
        &message,
        &le(&[0, 1, 2, 3, 4, u32::MAX], |v: u32| v
            .to_le_bytes()
            .to_vec())
    ));
}
