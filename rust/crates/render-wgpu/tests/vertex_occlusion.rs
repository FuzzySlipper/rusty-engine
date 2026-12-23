//! Baked vertex occlusion (#9506) composes with an occlusion or ORM map: a
//! neutral map keeps the vertex darkening, a darker map darkens further. A
//! payload's vertex tint draws with it and without it.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

/// A card facing the camera whose vertex colours are `tint`, with
/// `occlusion` in their alpha, flagged as vertex occlusion, when given.
fn card(tint: [f32; 3], occlusion: Option<f32>) -> MeshPayloadDescriptor {
    let positions = vec![
        -1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0,
    ];
    let normals = [0.0, 0.0, 1.0].repeat(4);
    let mut payload = plain_payload(positions, normals, vec![0, 1, 2, 0, 2, 3]);
    let MeshPayloadSource::Inline { colors, uvs, .. } = &mut payload.source else {
        unreachable!()
    };
    let alpha = occlusion.unwrap_or(1.0);
    *colors = Some([tint[0], tint[1], tint[2], alpha].repeat(4).into());
    *uvs = Some(vec![0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0].into());
    payload.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Uv,
        components: 2,
        kind: MeshAttributeKind::F32,
    });
    payload.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Color,
        components: 4,
        kind: MeshAttributeKind::F32,
    });
    payload.vertex_occlusion = occlusion.is_some();
    payload
}

/// The card's mean brightness with `occlusion` baked and an optional map:
/// (red, green, blue) texel and whether it is packed ORM.
fn brightness(occlusion: f32, map: Option<([u8; 3], bool)>) -> f64 {
    // The card is a voxel chunk's payload: vertex occlusion rides chunk meshes.
    let mut chunk = card([1.0; 3], Some(occlusion));
    chunk.provenance = MeshProvenance::VoxelChunk;
    drawn(chunk, map)[1]
}

/// The mean colour of `payload` drawn on a chunk node with an optional map.
fn drawn(payload: MeshPayloadDescriptor, map: Option<([u8; 3], bool)>) -> [f64; 3] {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        // Ambient light alone: what occlusion scales.
        RenderDiff::CreateLight {
            handle: RenderHandle::new(77),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 1.0,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];
    if let Some((texel, _)) = map {
        let (define, _) = harness.resources.define_texture(
            "texture/occlusion",
            2,
            2,
            &[texel[0], texel[1], texel[2], 255].repeat(4),
            TextureFilter::Linear,
        );
        ops.push(define);
    }
    let mut descriptor = RenderMaterialDescriptor {
        roughness: 0.8,
        ..material("voxel-material/0", [0.8, 0.8, 0.8, 1.0], None)
    };
    if let Some((_, packed)) = map {
        descriptor.occlusion_map = Some(MaterialOcclusionMapDescriptor {
            texture: "texture/occlusion".into(),
            strength: 1.0,
            roughness_metalness: packed,
        });
    }
    ops.push(RenderDiff::DefineMaterial {
        material: descriptor,
    });
    ops.push(RenderDiff::Create {
        handle: RenderHandle::new(1),
        parent: None,
        node: RenderNode {
            transform: transform([0.0, 0.0, -3.0], 0.0, [1.0; 3]),
            ..RenderNode::new(Geometry::Cube)
        },
    });
    ops.push(RenderDiff::ReplaceMeshPayload {
        handle: RenderHandle::new(1),
        payload,
    });
    harness.apply(ops);
    let frame = harness
        .render(&named_camera("eye", [0.0, 0.0, 0.0], 0.0, 0.0))
        .1;
    let (x0, x1, y0, y1) = (WIDTH * 2 / 5, WIDTH * 3 / 5, HEIGHT * 2 / 5, HEIGHT * 3 / 5);
    let mut sum = [0.0; 3];
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = pixel(&frame, WIDTH, x, y);
            for channel in 0..3 {
                sum[channel] += f64::from(pixel[channel]);
            }
        }
    }
    sum.map(|sum| sum / f64::from((x1 - x0) * (y1 - y0)))
}

#[test]
fn a_neutral_occlusion_or_orm_map_keeps_the_baked_vertex_occlusion() {
    let open = brightness(1.0, None);
    let baked = brightness(0.35, None);
    assert!(
        baked + 20.0 < open,
        "the baked occlusion darkens: {baked} against {open}"
    );
    for (name, map) in [
        ("white occlusion map", ([255, 255, 255], false)),
        ("ORM map with red 1", ([255, 255, 0], true)),
    ] {
        let kept = brightness(0.35, Some(map));
        assert!((kept - baked).abs() < 3.0, "{name}: {kept} against {baked}");
    }
    for (name, map) in [
        ("grey occlusion map", ([128, 128, 128], false)),
        ("ORM map with red 0.5", ([128, 255, 0], true)),
    ] {
        let darker = brightness(0.35, Some(map));
        assert!(darker + 5.0 < baked, "{name}: {darker} against {baked}");
        // And the map alone, without baked occlusion, is lighter.
        let map_only = brightness(1.0, Some(map));
        assert!(
            darker + 5.0 < map_only,
            "{name}: {darker} against {map_only}"
        );
    }
}

/// A replaced payload's tint and its occlusion are independent: each draws
/// alone and with the other, whatever made the mesh.
#[test]
fn a_payload_tint_draws_with_and_without_vertex_occlusion() {
    const TINT: [f32; 3] = [1.0, 0.5, 0.25];
    const CLOSED: f32 = 0.35;
    for provenance in [MeshProvenance::VoxelChunk, MeshProvenance::Generated] {
        let look = |tint, occlusion| {
            let mut payload = card(tint, occlusion);
            payload.provenance = provenance;
            drawn(payload, None)
        };
        let plain = look([1.0; 3], None);
        let tinted = look(TINT, None);
        let occluded = look([1.0; 3], Some(CLOSED));
        let both = look(TINT, Some(CLOSED));
        for (name, tinted, untinted) in [
            ("occlusion off", tinted, plain),
            ("occlusion on", both, occluded),
        ] {
            assert!(
                (tinted[0] - untinted[0]).abs() < 3.0
                    && tinted[1] < untinted[1] * 0.9
                    && tinted[2] < tinted[1] * 0.9,
                "{provenance:?}, {name}: {tinted:?} against {untinted:?}"
            );
        }
        for (name, dark, open) in [("white", occluded, plain), ("tinted", both, tinted)] {
            assert!(
                dark[0] + 20.0 < open[0],
                "{provenance:?}, {name}: {dark:?} against {open:?}"
            );
        }
    }
}
