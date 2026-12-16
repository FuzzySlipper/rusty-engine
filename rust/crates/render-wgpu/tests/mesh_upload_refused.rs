//! A mesh or texture the device has no room for is refused, on a device
//! that is still alive (#10272, R10272-1; #11549): its upload's
//! out-of-memory or validation error is the apply issue for that mesh or
//! texture, and nothing panics. Before, the error
//! reached the uncaptured-error handler, which panics, and unwound the
//! realtime scheduler. A device whose buffers hold 1 MiB stands in for one
//! out of memory: wgpu raises a validation error there, not out of memory,
//! and both are caught the same way.

mod common;

use common::*;
use render_model::*;
use render_wgpu::{Gpu, RendererOptions};

const BUFFER_LIMIT: u64 = 1 << 20;

/// One device for the binary, its buffers limited.
fn limited() -> Gpu {
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    GPU.get_or_init(|| {
        Gpu::headless_with_binding_limit(BUFFER_LIMIT).expect("upload tests need a wgpu adapter")
    })
    .clone()
}

/// A metre-wide strip of `quads` quads along x: over 1 MiB of vertices at
/// 30,000.
fn strip(quads: usize) -> MeshPayloadDescriptor {
    let width = 1.0 / quads as f32;
    let mut positions = Vec::with_capacity(quads * 12);
    let mut indices = Vec::with_capacity(quads * 6);
    for quad in 0..quads {
        let x = quad as f32 * width;
        positions.extend_from_slice(&[x, 0.0, 0.0, x + width, 0.0, 0.0]);
        positions.extend_from_slice(&[x + width, 1.0, 0.0, x, 1.0, 0.0]);
        let base = quad as u32 * 4;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let normals = [0.0, 0.0, 1.0].repeat(positions.len() / 3);
    payload(positions, normals, indices)
}

#[test]
fn a_mesh_too_large_for_the_device_is_refused_and_the_frame_draws() {
    let mut harness = Harness::on(
        limited(),
        RendererOptions {
            default_world_lights: true,
            ..RendererOptions::default()
        },
    );
    let mut ops = coloured_mesh("cube", cube(), [0.9, 0.9, 0.9, 1.0]);
    ops.push(instance(
        1,
        None,
        "cube",
        transform([0.0, 0.0, -3.0], 0.0, 1.0),
    ));
    harness.apply(ops);
    let eye = camera("eye", [0.0, 0.0, 0.0], 0.0, 0.0);
    let alone = harness.single(&eye);

    let mut ops = coloured_mesh("strip", strip(30_000), [0.9, 0.9, 0.9, 1.0]);
    ops.push(instance(
        2,
        None,
        "strip",
        transform([-1.5, -0.5, -4.0], 0.0, 1.0),
    ));
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops,
        })
        .expect("retained model admits the strip");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let [issue] = issues.as_slice() else {
        panic!("the strip alone is refused: {issues:?}");
    };
    assert!(
        issue.detail.contains("mesh/strip could not be uploaded"),
        "{issue:?}"
    );

    assert_eq!(harness.single(&eye), alone, "the refused strip drew");
    assert_eq!(harness.gpu.lost(), None);
    // The device goes on taking meshes that fit.
    let mut ops = coloured_mesh("small", strip(100), [0.9, 0.9, 0.9, 1.0]);
    ops.push(instance(
        3,
        None,
        "small",
        transform([-1.5, -0.5, -4.0], 0.0, 1.0),
    ));
    harness.apply(ops);
    assert_ne!(harness.single(&eye), alone, "the strip that fits draws");
}

/// A raw RGBA8 texture of `width` by `height` (opaque white) with no
/// identity checks: what the host takes in as written.
fn raw_texture(id: &str, width: u32, height: u32) -> RenderDiff {
    let bytes = vec![255u8; width as usize * height as usize * 4];
    RenderDiff::DefineTexture {
        texture: TextureDescriptor {
            id: id.to_owned(),
            width,
            height,
            filter: TextureFilter::Linear,
            wrap: TextureWrap::Clamp,
            identity: None,
            version: 1,
            payload: Some(TexturePayloadDescriptor {
                encoding: TextureEncoding::RawRgba8,
                color_space: TextureColorSpace::Srgb,
                identity: id.to_owned(),
                byte_length: bytes.len() as u32,
                source: TexturePayloadSource::Inline {
                    encoded_bytes: bytes,
                },
            }),
            deferred: false,
        },
    }
}

/// #11549: a raw RGBA8 texture with no pixels, and one wider than any
/// device's textures, are refused, that texture alone, instead of reaching
/// the uncaptured-error handler, which panics.
#[test]
fn a_texture_the_device_cannot_hold_is_refused_alone() {
    let mut harness = Harness::on(limited(), RendererOptions::default());
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops: vec![
                raw_texture("texture/empty", 0, 4),
                raw_texture("texture/wide", 65_536, 1),
                raw_texture("texture/fits", 4, 4),
            ],
        })
        .expect("retained model admits the textures");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let details: Vec<&str> = issues.iter().map(|issue| issue.detail.as_str()).collect();
    assert_eq!(details.len(), 2, "{details:?}");
    assert!(details[0].contains("0x4 has no pixels"), "{details:?}");
    assert!(
        details[1].contains("texture/wide (65536x1) could not be uploaded"),
        "{details:?}"
    );
    assert_eq!(harness.gpu.lost(), None);
}

/// A GLB of `json` and `bin`.
fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
    let mut json = json.as_bytes().to_vec();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut bin = bin.to_vec();
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let mut bytes = Vec::new();
    for word in [
        0x4654_6c67,
        2,
        (28 + json.len() + bin.len()) as u32,
        json.len() as u32,
        0x4e4f_534a,
    ] {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes.extend(json);
    bytes.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0x004e_4942u32.to_le_bytes());
    bytes.extend(bin);
    bytes
}

/// An animated mesh `name` drawing `body`, held as its resource.
fn animated(harness: &mut Harness, name: &str, body: Vec<u8>) -> RenderDiff {
    harness
        .resources
        .0
        .insert(format!("animated-mesh-resource/{name}"), body);
    RenderDiff::DefineAnimatedMesh {
        asset: AnimatedMeshAsset {
            asset: format!("animated/{name}"),
            runtime_format: AnimatedMeshRuntimeFormat::Glb,
            identity: Some(name.to_owned()),
            clips: Vec::new(),
            rig: None,
            clip_packs: Vec::new(),
            default_clip: None,
            embedded_material_slots: Vec::new(),
            material_slots: Vec::new(),
            bounds: MeshBoundsDescriptor {
                min: [0.0; 3],
                max: [1.0; 3],
            },
            deferred: false,
            splat_color_sets: 0,
        },
    }
}

/// #11549: a GLB whose node tree is cyclic, and one whose embedded image (a
/// normal map) is wider than any device's textures, are defined (the cycle
/// cut, the image drawn white and its linear copy left out) and each repair
/// is reported for its own asset, while a texture defined beside them is
/// not.
#[test]
fn a_repaired_animated_mesh_is_reported_for_its_asset() {
    let mut harness = Harness::on(limited(), RendererOptions::default());
    let cyclic = glb(
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"children":[1]},{"children":[2]},{"children":[1]}]}"#,
        &[],
    );
    let png = render_wgpu::encode_png(65_536, 1, &vec![255; 65_536 * 4]).expect("a wide PNG");
    let wide = glb(
        &format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[]}}],"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteLength":{}}}],"images":[{{"bufferView":0,"mimeType":"image/png"}}],"textures":[{{"source":0}}],"materials":[{{"normalTexture":{{"index":0}}}}]}}"#,
            png.len().next_multiple_of(4),
            png.len()
        ),
        &png,
    );
    let ops = vec![
        animated(&mut harness, "cyclic", cyclic),
        animated(&mut harness, "wide", wide),
        raw_texture("texture/fits", 4, 4),
    ];
    let delta = harness
        .world
        .apply(RenderFrameDiff {
            publication: None,
            ops,
        })
        .expect("retained model admits the meshes");
    let issues = harness.renderer.apply(&delta, &harness.resources);
    let details: Vec<(&str, &str)> = issues
        .iter()
        .map(|issue| (issue.op, issue.detail.as_str()))
        .collect();
    assert_eq!(details.len(), 2, "{details:?}");
    assert_eq!(details[0].0, "defineAnimatedMesh");
    assert_eq!(
        details[0].1,
        "animated/cyclic: node 2's parent link closed a cycle and was cut"
    );
    assert_eq!(details[1].0, "defineAnimatedMesh");
    assert!(
        details[1]
            .1
            .starts_with("animated/wide: texture 0 drawn white: animated/wide#texture/0 (65536x1)"),
        "{details:?}"
    );
    // Its linear copy, for the normal map, is left out.
    assert!(
        details[1].1.ends_with(
            "animated/wide: texture 0's linear copy could not be uploaded and is left out"
        ),
        "{details:?}"
    );
    assert_eq!(harness.gpu.lost(), None);
}
