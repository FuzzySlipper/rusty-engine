//! Morph targets: a pose's morph weights move a mesh's vertices before its
//! skin does, alike on the GPU (`skin.rs`) and on the CPU
//! (`RendererOptions::cpu_skinning`), and a vertex moved past the mesh's
//! rest bounds still draws, so the bounds the renderer culls by reach as
//! far as the targets do. A mesh without a skin moves the same way in its
//! node's place, each node that draws it by weights of its own.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use serde_json::json;
use support::*;

const CARD: u64 = 1;

/// How far the `lift` target raises the card's top edge.
const LIFT: f32 = 2.5;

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
    packed(&document, bin)
}

/// A GLB of `document` and its binary chunk.
fn packed(document: &serde_json::Value, bin: Vec<u8>) -> Vec<u8> {
    let mut json = serde_json::to_vec(document).unwrap();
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

/// The loose cards' weights at rest, by node: the mesh's own, and the second
/// node's in place of those.
const LOOSE_REST: [[f32; 2]; 2] = [[0.25, 0.0], [0.0, 0.5]];

/// And where the clip `wave` takes them in its one second.
const LOOSE_WAVE: [[f32; 2]; 2] = [[1.0, 0.0], [0.5, 1.0]];

/// Two nodes without a skin, one turned and one mirrored, that draw the
/// card's mesh and targets, the clip `wave` weighing them apart. With `moved`
/// the same picture without targets: each node draws a mesh of its own, its
/// vertices where those weights take them.
fn loose_cards(moved: Option<[[f32; 2]; 2]>) -> Vec<u8> {
    let rest = [
        -0.5, 0.0, 0.0, 0.5, 0.0, 0.0, 0.5, 1.0, 0.0, -0.5, 1.0, 0.0f32,
    ];
    let lift = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, LIFT, 0.0, 0.0, LIFT, 0.0];
    let slide = [0.4, 0.0, 0.0].repeat(4);
    let (mut bin, mut views, mut accessors) = (Vec::new(), Vec::new(), Vec::new());
    let mut accessor = |bytes: Vec<u8>, component: u32, count: usize, shape: &str| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend(bytes);
        accessors.push(json!({
            "bufferView": views.len() - 1, "componentType": component,
            "count": count, "type": shape,
        }));
        accessors.len() - 1
    };
    let index = [0u32, 1, 2, 0, 2, 3].map(u32::to_le_bytes).concat();
    let index = accessor(index, 5125, 6, "SCALAR");
    let normal = accessor(floats(&[0.0, 0.0, 1.0].repeat(4)), 5126, 4, "VEC3");
    let time = accessor(floats(&[0.0, 1.0]), 5126, 2, "SCALAR");
    let mut mesh = |weights: Option<[f32; 2]>| {
        let [up, along] = weights.unwrap_or_default();
        let positions: Vec<f32> = (0..rest.len())
            .map(|at| rest[at] + lift[at] * up + slide[at] * along)
            .collect();
        let position = accessor(floats(&positions), 5126, 4, "VEC3");
        let mut primitive = json!({
            "attributes": {"POSITION": position, "NORMAL": normal}, "indices": index,
        });
        if weights.is_some() {
            return json!({"primitives": [primitive]});
        }
        let deltas = [&lift[..], &slide].map(|delta| accessor(floats(delta), 5126, 4, "VEC3"));
        primitive["targets"] = json!(deltas.map(|delta| json!({"POSITION": delta})));
        json!({
            "primitives": [primitive],
            "weights": LOOSE_REST[0],
            "extras": {"targetNames": ["lift", "slide"]},
        })
    };
    let meshes = match moved {
        Some(moved) => moved.map(|weights| mesh(Some(weights))).to_vec(),
        None => vec![mesh(None)],
    };
    let mut nodes = json!([
        {"name": "left", "mesh": 0, "translation": [-1.0, 0.0, 0.0],
         "rotation": [0.0, 0.0, 0.17364818, 0.9848077]},
        {"name": "right", "mesh": meshes.len() - 1, "translation": [1.0, 0.0, 0.0],
         "scale": [-1.0, 1.0, 1.0]},
    ]);
    let mut animations = Vec::new();
    if moved.is_none() {
        nodes[1]["weights"] = json!(LOOSE_REST[1]);
        let outputs = [0, 1].map(|node| {
            let keys = [LOOSE_REST[node], LOOSE_WAVE[node]].concat();
            accessor(floats(&keys), 5126, 4, "SCALAR")
        });
        let channels = [0, 1]
            .map(|node| json!({"sampler": node, "target": {"node": node, "path": "weights"}}));
        animations.push(json!({
            "name": "wave",
            "samplers": outputs.map(|output| json!({"input": time, "output": output})),
            "channels": channels,
        }));
    }
    accessors[time]["min"] = json!([0.0]);
    accessors[time]["max"] = json!([1.0]);
    let mut document = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": nodes,
        "meshes": meshes,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    if !animations.is_empty() {
        document["animations"] = json!(animations);
    }
    packed(&document, bin)
}

/// A harness drawing the card, skinning on the CPU or the GPU.
fn harness(cpu_skinning: bool) -> Harness {
    drawing(card(), cpu_skinning)
}

fn drawing(bytes: Vec<u8>, cpu_skinning: bool) -> Harness {
    let mut harness = Harness::on(
        gpu(),
        RendererOptions {
            cpu_skinning,
            ..RendererOptions::default()
        },
    );
    let asset = open_glb(&bytes);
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
                inspection: AnimatedMeshInspection::default(),
                asset: asset.asset.clone(),
                transform: Transform::IDENTITY,
                visible: true,
                material_overrides: Vec::new(),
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
    harness.controls(
        CARD,
        AnimatedMeshPose {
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
    );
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

fn wave(harness: &mut Harness, normalized_time: f32) {
    harness.play(
        CARD,
        AnimatedMeshPlaybackCommand::Sample {
            clip: "wave".to_owned(),
            normalized_time,
        },
    );
}

/// The two loose cards' weights at `time` through `wave`.
fn waved(time: f32) -> [[f32; 2]; 2] {
    [0, 1].map(|node| {
        [0, 1].map(|target| {
            let (from, to) = (LOOSE_REST[node][target], LOOSE_WAVE[node][target]);
            from + (to - from) * time
        })
    })
}

/// Nodes without a skin that share a mesh rest at the weights each was
/// authored at, follow the clip's for each, and take the product's: drawn as
/// the same cards with their vertices moved in the file.
#[test]
fn cards_without_a_skin_move_by_their_own_weights_in_their_nodes_place() {
    let view = camera([0.0, 1.5, 5.0], 0.0, 0.0);
    let mut pictures = Vec::new();
    for cpu_skinning in [false, true] {
        let mut harness = drawing(loose_cards(None), cpu_skinning);
        for (case, time, weights) in [
            ("at rest", None, LOOSE_REST),
            ("half waved", Some(0.5), waved(0.5)),
            ("waved", Some(1.0), waved(1.0)),
        ] {
            if let Some(time) = time {
                wave(&mut harness, time);
            }
            let (_, drawn) = harness.render(&view);
            let (_, moved) = drawing(loose_cards(Some(weights)), cpu_skinning).render(&view);
            let differ = differing(&drawn, &moved);
            assert!(
                differ <= 4,
                "{case} (cpu skinning {cpu_skinning}): {differ} pixels differ from the moved cards"
            );
            pictures.push(drawn);
        }
        harness.controls(
            CARD,
            AnimatedMeshPose {
                morph_weights: vec![0.0, 0.8],
                morph_shares: vec![1.0, 0.5],
                ..AnimatedMeshPose::default()
            },
        );
        let (_, drawn) = harness.render(&view);
        let (_, moved) =
            drawing(loose_cards(Some([[0.0, 0.4], [0.0, 0.9]])), cpu_skinning).render(&view);
        assert!(differing(&drawn, &moved) <= 4, "the product's share");
    }
    assert!(differing(&pictures[0], &pictures[1]) > 100, "it waves");
    assert!(differing(&pictures[1], &pictures[2]) > 100, "on");
}

/// Looking level where only the waved card's lifted edge reaches: the bounds
/// that cull it are those of its moved vertices in its node's place.
#[test]
fn a_card_without_a_skin_lifted_past_its_rest_bounds_still_draws() {
    for cpu_skinning in [false, true] {
        let mut harness = drawing(loose_cards(None), cpu_skinning);
        let view = camera([-2.0, 3.0, 1.2], 0.0, 0.0);
        let (_, rest) = harness.render(&view);
        wave(&mut harness, 1.0);
        let (_, waved) = harness.render(&view);
        let differ = differing(&rest, &waved);
        assert!(
            differ > 1_000,
            "cpu skinning {cpu_skinning}: {differ} pixels"
        );
    }
}

/// Weights alone moving give their vertices motion, as a new pose does, and
/// none once they hold.
#[test]
fn weights_that_change_draw_motion_and_held_ones_none() {
    let view = camera([0.0, 1.5, 5.0], 0.0, 0.0);
    let mut frames = [false, true].map(|cpu_skinning| {
        let mut harness = drawing(loose_cards(None), cpu_skinning);
        harness
            .renderer
            .set_overlay_shown(render_wgpu::OverlayShown {
                motion: true,
                ..Default::default()
            });
        [0.0, 0.0, 0.05, 0.05, 0.05].map(|time| {
            wave(&mut harness, time);
            harness.render(&view).1
        })
    });
    for (gpu, cpu) in frames[0].iter().zip(&frames[1]) {
        assert!(differing(gpu, cpu) <= 4, "{} pixels", differing(gpu, cpu));
    }
    let [_, still, moving, _, held] = &mut frames[0];
    assert!(differing(still, moving) > 100, "the weights' motion draws");
    let moves = |frame: &[u8]| {
        let pixels = frame.as_chunks::<4>().0.iter();
        pixels
            .filter(|[red, green, ..]| red.abs_diff(128) > 4 || green.abs_diff(128) > 4)
            .filter(|pixel| pixel[..3] != [0, 0, 255])
            .count()
    };
    assert_eq!((moves(still), moves(held)), (0, 0));
    assert!(moves(moving) > 100);
}
