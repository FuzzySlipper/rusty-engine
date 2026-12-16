//! Morph targets on a skinned mesh: a pose's morph weights move its vertices
//! before they are skinned, alike on the GPU (`skin.rs`) and on the CPU
//! (`RendererOptions::cpu_skinning`), and a vertex moved past the mesh's
//! rest bounds still draws, so the bounds the renderer culls by reach as
//! far as the targets do.

mod support;

use asset_import::{import_animated_glb_asset, ImportContext, SourceUri};
use render_model::*;
use render_wgpu::RendererOptions;
use serde_json::json;
use support::*;

const CARD: u64 = 1;

/// How far the `lift` target raises the card's top edge.
const LIFT: f32 = 2.5;

fn floats(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A metre-square card facing +z on a root joint, with two morph targets:
/// `lift` raises its top edge by `LIFT`, `slide` moves it all 0.4 m along
/// +x. The second mesh's single target is unnamed.
fn card() -> Vec<u8> {
    let positions = [
        -0.5, 0.0, 0.0, 0.5, 0.0, 0.0, 0.5, 1.0, 0.0, -0.5, 1.0, 0.0f32,
    ];
    let normals = [0.0, 0.0, 1.0].repeat(4);
    let weights = [1.0, 0.0, 0.0, 0.0].repeat(4);
    let lift = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, LIFT, 0.0, 0.0, LIFT, 0.0];
    let slide = [0.4, 0.0, 0.0].repeat(4);
    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let mut bin = Vec::new();
    let mut views = Vec::new();
    let mut view = |bytes: Vec<u8>| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend(bytes);
        bin.resize(bin.len().next_multiple_of(4), 0);
        views.len() - 1
    };
    let position = view(floats(&positions));
    let normal = view(floats(&normals));
    let joint = view(vec![0_u8; 16]);
    let weight = view(floats(&weights));
    let index = view(
        [0u32, 1, 2, 0, 2, 3]
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect(),
    );
    let inverse = view(floats(&identity));
    let time = view(floats(&[0.0, 1.0]));
    let rotation = view(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
    let lift = view(floats(&lift));
    let slide = view(floats(&slide));
    let vec3 = |view: usize| json!({"bufferView": view, "componentType": 5126, "count": 4, "type": "VEC3"});
    let document = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1, 2]}],
        "nodes": [{"mesh": 0, "skin": 0}, {"name": "root"}, {"mesh": 1, "skin": 0}],
        "skins": [{"joints": [1], "inverseBindMatrices": 5}],
        "animations": [{
            "name": "rest",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
        }],
        "meshes": [
            {
                "primitives": [{
                    "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3},
                    "indices": 4,
                    "targets": [{"POSITION": 8}, {"POSITION": 9}],
                }],
                "extras": {"targetNames": ["lift", "slide"]},
            },
            {
                "primitives": [{
                    "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3},
                    "indices": 4,
                    "targets": [{"POSITION": 9}],
                }],
            },
        ],
        "accessors": [
            {"bufferView": position, "componentType": 5126, "count": 4, "type": "VEC3",
             "min": [-0.5, 0.0, 0.0], "max": [0.5, 1.0, 0.0]},
            vec3(normal),
            {"bufferView": joint, "componentType": 5121, "count": 4, "type": "VEC4"},
            {"bufferView": weight, "componentType": 5126, "count": 4, "type": "VEC4"},
            {"bufferView": index, "componentType": 5125, "count": 6, "type": "SCALAR"},
            {"bufferView": inverse, "componentType": 5126, "count": 1, "type": "MAT4"},
            {"bufferView": time, "componentType": 5126, "count": 2, "type": "SCALAR",
             "min": [0.0], "max": [1.0]},
            {"bufferView": rotation, "componentType": 5126, "count": 2, "type": "VEC4"},
            {"bufferView": lift, "componentType": 5126, "count": 4, "type": "VEC3",
             "min": [0.0, 0.0, 0.0], "max": [0.0, LIFT, 0.0]},
            {"bufferView": slide, "componentType": 5126, "count": 4, "type": "VEC3",
             "min": [0.4, 0.0, 0.0], "max": [0.4, 0.0, 0.0]},
        ],
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut json = serde_json::to_vec(&document).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut glb = Vec::new();
    for word in [0x4654_6c67_u32, 2, (28 + json.len() + bin.len()) as u32] {
        glb.extend_from_slice(&word.to_le_bytes());
    }
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend(json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend(bin);
    glb
}

/// A harness drawing the card, skinning on the CPU or the GPU.
fn harness(cpu_skinning: bool) -> Harness {
    let mut harness = Harness::on(
        gpu(),
        RendererOptions {
            cpu_skinning,
            ..RendererOptions::default()
        },
    );
    let bytes = card();
    let imported = import_animated_glb_asset(
        &SourceUri::RelativePath("card.glb".to_owned()),
        &bytes,
        &ImportContext::default(),
    );
    let asset = imported
        .assets
        .unwrap_or_else(|| panic!("the card is admitted: {:?}", imported.diagnostics))
        .animated_mesh;
    let hash = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(CARD),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                splat: Default::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                playback_fade: None,
                inspection: AnimatedMeshInspection::default(),
                asset: asset.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
                playback: None,
                metadata: RenderMetadata {
                    source_entity: Some(CARD),
                    ..RenderMetadata::default()
                },
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
            },
        },
    ]);
    harness
}

/// The card's controls: its root turned `degrees` about +z, and `weights`.
fn controls(harness: &mut Harness, degrees: f32, weights: &[f32]) {
    let half = degrees.to_radians() / 2.0;
    harness.apply(vec![RenderDiff::SetAnimatedMeshPose {
        handle: RenderHandle::new(CARD),
        pose: AnimatedMeshPose {
            overrides: vec![JointOverride {
                joint: 0,
                space: PoseSpace::Local,
                additive: false,
                rotation: Some([0.0, 0.0, half.sin(), half.cos()]),
                translation: None,
                scale: None,
                weight: 1.0,
            }],
            morph_weights: weights.to_vec(),
            ..AnimatedMeshPose::default()
        },
    }]);
}

/// Pixels that differ between two pictures.
fn differing(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 8))
        .count()
}

#[test]
fn morph_weights_move_skinned_vertices_alike_on_the_gpu_and_the_cpu() {
    let mut on = [harness(false), harness(true)];
    let view = camera([0.0, 1.5, 5.0], 0.0, 0.0);
    let mut rest = None;
    for (degrees, weights) in [
        (0.0, vec![0.0, 0.0]),
        (0.0, vec![1.0]),
        (30.0, vec![0.5, 1.0]),
        (-20.0, vec![1.0, 0.25, 0.0]),
    ] {
        let [gpu, cpu] = on.each_mut().map(|harness| {
            controls(harness, degrees, &weights);
            harness.render(&view).1
        });
        let rest = rest.get_or_insert_with(|| gpu.clone());
        assert!(
            differing(&gpu, &cpu) <= 4,
            "{degrees}° {weights:?}: the GPU and the CPU differ in {} pixels",
            differing(&gpu, &cpu)
        );
        if weights.iter().any(|weight| *weight != 0.0) {
            assert!(
                differing(&gpu, rest) > 100,
                "{degrees}° {weights:?} moves the card"
            );
        }
    }
}

#[test]
fn a_vertex_lifted_past_the_rest_bounds_still_draws() {
    for cpu_skinning in [false, true] {
        let mut harness = harness(cpu_skinning);
        // Looking level at heights only the lifted edge reaches.
        let view = camera([0.0, 2.9, 1.2], 0.0, 0.0);
        controls(&mut harness, 0.0, &[0.0]);
        let (_, rest) = harness.render(&view);
        controls(&mut harness, 0.0, &[1.0]);
        let (_, lifted) = harness.render(&view);
        assert!(
            differing(&rest, &lifted) > 1_000,
            "the lifted card draws (cpu skinning {cpu_skinning}): {} pixels",
            differing(&rest, &lifted)
        );
    }
}

/// A weight past 1 moves a vertex past its target's whole delta, as glTF
/// allows, and the culling bounds grow with the weight to hold it.
#[test]
fn a_weight_past_one_lifts_past_the_whole_delta_and_still_draws() {
    for cpu_skinning in [false, true] {
        let mut harness = harness(cpu_skinning);
        // Looking level at heights only a weight of 2 reaches.
        let view = camera([0.0, 5.0, 1.2], 0.0, 0.0);
        controls(&mut harness, 0.0, &[1.0]);
        let (_, whole) = harness.render(&view);
        controls(&mut harness, 0.0, &[2.0]);
        let (_, past) = harness.render(&view);
        assert!(
            differing(&whole, &past) > 1_000,
            "the doubly lifted card draws (cpu skinning {cpu_skinning}): {} pixels",
            differing(&whole, &past)
        );
    }
}
