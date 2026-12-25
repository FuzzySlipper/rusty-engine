//! A product shader on a skinned mesh (#11329): a material that asks for
//! its skinned variants (`MaterialShaderDescriptor::skinned`) has them made
//! with its own, in its preparation batch, so a skinned instance drawing it
//! draws in its very first frame; without the flag the instance waits for
//! them. The shader reads all eight `material.parameters`, its second
//! texture and each instance's own `Surface.instance_parameter`, which
//! changes from frame to frame for two instances sharing the material and
//! reaches a renderer built from the retained world. The mesh is skinned to
//! 32 joints, its top quad to the last.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use serde_json::json;
use support::*;

const JOINTS: usize = 32;
/// Each joint sits this far above its parent; each quad is this tall.
const STEP: f32 = 0.05;
/// How far the clip moves the last joint across: its quad's offset.
const SHIFT: f32 = 0.3;
const LEFT: u64 = 1;
const RIGHT: u64 = 2;

/// Blue only when every vector from 4 to 7 and the second texture are
/// read; red and green from the instance's own value.
const SHADER: &str = "#import rusty::types::Surface
#import rusty::material::{material, product_map_b, product_sampler_b}
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    let b = textureSample(product_map_b, product_sampler_b, vec2<f32>(0.5, 0.5));
    let p = material.parameters;
    let blue = p[4].x * p[5].y * p[6].z * p[7].w * b.b;
    let colour = vec3<f32>(surface.instance_parameter.x, surface.instance_parameter.y, blue);
    return finish(vec4<f32>(colour, 1.0), surface.world_position);
}
";

/// A strip of `JOINTS` quads stacked up a chain of as many joints, each
/// quad skinned wholly to its own joint, with a still clip that moves the
/// last joint `SHIFT` to the right.
fn chain_glb() -> Vec<u8> {
    let mut positions = Vec::new();
    let mut joints = Vec::new();
    let mut indices = Vec::new();
    for quad in 0..JOINTS {
        let (bottom, top) = (quad as f32 * STEP, (quad + 1) as f32 * STEP);
        positions.extend_from_slice(&[-0.2, bottom, 0.0, 0.2, bottom, 0.0]);
        positions.extend_from_slice(&[0.2, top, 0.0, -0.2, top, 0.0]);
        joints.extend([quad as u8, 0, 0, 0].repeat(4));
        let base = quad as u32 * 4;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let vertices = JOINTS * 4;
    let normals = [0.0, 0.0, 1.0].repeat(vertices);
    let weights = [1.0, 0.0, 0.0, 0.0].repeat(vertices);
    let inverse_binds: Vec<f32> = (0..JOINTS)
        .flat_map(|joint| {
            let mut matrix = [0.0; 16];
            for diagonal in [0, 5, 10, 15] {
                matrix[diagonal] = 1.0;
            }
            matrix[13] = -(joint as f32) * STEP;
            matrix
        })
        .collect();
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
    let joint = view(joints);
    let weight = view(floats(&weights));
    let index = view(
        indices
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect(),
    );
    let inverse = view(floats(&inverse_binds));
    let time = view(floats(&[0.0, 1.0]));
    let moved = view(floats(&[SHIFT, STEP, 0.0, SHIFT, STEP, 0.0]));
    // Node 0 is the mesh; joint k is node k + 1, the child of joint k - 1.
    let mut nodes = vec![json!({"mesh": 0, "skin": 0})];
    for joint in 0..JOINTS {
        let mut node = json!({"name": format!("joint{joint}")});
        if joint > 0 {
            node["translation"] = json!([0.0, STEP, 0.0]);
        }
        if joint + 1 < JOINTS {
            node["children"] = json!([joint + 2]);
        }
        nodes.push(node);
    }
    let document = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": nodes,
        "skins": [{"joints": (1..=JOINTS).collect::<Vec<_>>(), "inverseBindMatrices": 5}],
        "materials": [{"name": "skin"}],
        "animations": [{
            "name": "reach",
            "samplers": [{"input": 6, "output": 7, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": JOINTS, "path": "translation"}}],
        }],
        "meshes": [{"primitives": [{
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3},
            "indices": 4,
            "material": 0,
        }]}],
        "accessors": [
            {"bufferView": position, "componentType": 5126, "count": vertices, "type": "VEC3",
             "min": [-0.2, 0.0, 0.0], "max": [0.2, JOINTS as f32 * STEP, 0.0]},
            {"bufferView": normal, "componentType": 5126, "count": vertices, "type": "VEC3"},
            {"bufferView": joint, "componentType": 5121, "count": vertices, "type": "VEC4"},
            {"bufferView": weight, "componentType": 5126, "count": vertices, "type": "VEC4"},
            {"bufferView": index, "componentType": 5125, "count": indices.len(), "type": "SCALAR"},
            {"bufferView": inverse, "componentType": 5126, "count": JOINTS, "type": "MAT4"},
            {"bufferView": time, "componentType": 5126, "count": 2, "type": "SCALAR",
             "min": [0.0], "max": [1.0]},
            {"bufferView": moved, "componentType": 5126, "count": 2, "type": "VEC3"},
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

fn admit(harness: &mut Harness) -> AnimatedMeshAsset {
    let bytes = chain_glb();
    let asset = open_glb(&bytes);
    let hash = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    asset
}

fn shaded(id: &str, texture: &str, skinned: bool) -> RenderMaterialDescriptor {
    let mut descriptor = material(id, [1.0; 4], None);
    let mut parameters = [[0.0; 4]; MATERIAL_SHADER_PARAMETERS];
    parameters[4][0] = 1.0;
    parameters[5][1] = 1.0;
    parameters[6][2] = 1.0;
    parameters[7][3] = 1.0;
    descriptor.shader = Some(MaterialShaderDescriptor {
        shader: "shader/chain".to_owned(),
        parameters,
        textures: [None, Some(texture.to_owned())],
        displacement_bound: 0.0,
        skinned,
    });
    descriptor
}

fn chain(handle: u64, asset: &AnimatedMeshAsset, x: f32, material: &str) -> RenderDiff {
    RenderDiff::CreateAnimatedMeshInstance {
        handle: RenderHandle::new(handle),
        parent: None,
        instance: AnimatedMeshInstanceDescriptor {
            splat: Default::default(),
            splat_groups: Vec::new(),
            splat_color_set: 0,
            instance_parameter: [0.0; 4],
            inspection: AnimatedMeshInspection::default(),
            asset: asset.asset.clone(),
            transform: transform([x, 0.0, 0.0], 0.0, [1.0; 3]),
            visible: true,
            material_overrides: vec![MeshMaterialSlot {
                slot: 0,
                material: material.to_owned(),
            }],
            metadata: RenderMetadata::default(),
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

fn reach() -> AnimatedMeshPlaybackCommand {
    AnimatedMeshPlaybackCommand::Sample {
        clip: "reach".to_owned(),
        normalized_time: 0.0,
    }
}

fn parameter(handle: u64, x: f32, y: f32) -> RenderDiff {
    RenderDiff::SetAnimatedMeshInstanceParameter {
        handle: RenderHandle::new(handle),
        parameter: [x, y, 0.0, 0.0],
    }
}

fn view() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 0.8, 3.0], 0.0, 0.0)
}

/// Where `colour` is drawn: each pixel's (x, y).
fn drawn(rgba: &[u8], colour: [u8; 3]) -> Vec<(u32, u32)> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, pixel)| {
            pixel[..3]
                .iter()
                .zip(colour)
                .all(|(have, want)| have.abs_diff(want) <= 2)
        })
        .map(|(at, _)| (at as u32 % WIDTH, at as u32 / WIDTH))
        .collect()
}

/// The scene with the shader, its texture and the chain defined, the
/// material defined in batch 1 and its preparation settled: what the
/// workers made for it is taken in before any instance draws it.
fn prepared(skinned: bool) -> (Harness, AnimatedMeshAsset) {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.settle = false;
    let blue =
        harness
            .resources
            .texture("texture/blue", 1, 1, &[0, 0, 255, 255], TextureWrap::Repeat);
    let asset = admit(&mut harness);
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: blue },
        RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "shader/chain".to_owned(),
                path: "shaders/chain.wgsl".to_owned(),
                source: SHADER.to_owned(),
                keywords: Vec::new(),
            },
        },
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
    ]);
    assert!(harness.renderer.settle_prepared().is_empty());
    // A target to draw into, in the world and in the hands: what a variant is
    // made for.
    harness.apply(vec![RenderDiff::Create {
        handle: RenderHandle::new(9),
        parent: None,
        node: RenderNode {
            layer: RenderLayer::Viewmodel,
            transform: transform([0.0, 0.5, -1.0], 0.0, [0.01; 3]),
            ..RenderNode::new(Geometry::Cube)
        },
    }]);
    assert!(harness.renderer.settle_prepared().is_empty());
    harness.render(&view());
    harness.renderer.set_preparation_batch(1);
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: shaded("material/chain", "texture/blue", skinned),
    }]);
    assert!(harness.renderer.settle_prepared().is_empty());
    let readout = harness.renderer.preparation_readout();
    assert_eq!((readout.pending, readout.completed_batch), (0, 1));
    (harness, asset)
}

#[test]
fn a_skinned_product_shader_draws_in_its_first_frame_with_each_instance_value() {
    let (mut harness, asset) = prepared(true);
    harness.apply(vec![
        chain(LEFT, &asset, -0.6, "material/chain"),
        chain(RIGHT, &asset, 0.6, "material/chain"),
        parameter(LEFT, 1.0, 0.0),
        parameter(RIGHT, 0.0, 1.0),
    ]);
    harness.play(LEFT, reach());
    harness.play(RIGHT, reach());
    // Nothing more was asked for: the skinned parts draw at once.
    assert_eq!(harness.renderer.preparation_readout().pending, 0);
    let (_, first) = harness.render(&view());
    let magenta = drawn(&first, [255, 0, 255]);
    let cyan = drawn(&first, [0, 255, 255]);
    assert!(
        magenta.len() > 100,
        "the left chain draws: {}",
        magenta.len()
    );
    assert!(cyan.len() > 100, "the right chain draws: {}", cyan.len());
    assert!(magenta.iter().all(|(x, _)| *x < WIDTH / 2));
    assert!(cyan.iter().all(|(x, _)| *x >= WIDTH / 2));

    // The last joint carries its quad: the top rows lie right of the rest.
    let top = magenta.iter().map(|(_, y)| *y).min().unwrap();
    let centre = |rows: &dyn Fn(u32) -> bool| {
        let xs: Vec<u32> = magenta
            .iter()
            .filter(|(_, y)| rows(*y))
            .map(|(x, _)| *x)
            .collect();
        xs.iter().sum::<u32>() as f32 / xs.len() as f32
    };
    let topmost = centre(&|y| y <= top + 1);
    let below = centre(&|y| y > top + 8);
    assert!(
        topmost > below + 5.0,
        "joint {} moves its quad: {topmost} vs {below}",
        JOINTS - 1
    );

    // Each instance's value changes from frame to frame, the material
    // unchanged; a renderer built from the retained world draws the same.
    harness.apply(vec![parameter(LEFT, 0.0, 1.0), parameter(RIGHT, 1.0, 0.0)]);
    let (_, second) = harness.render(&view());
    let cyan = drawn(&second, [0, 255, 255]);
    let magenta = drawn(&second, [255, 0, 255]);
    assert!(cyan.iter().all(|(x, _)| *x < WIDTH / 2) && cyan.len() > 100);
    assert!(magenta.iter().all(|(x, _)| *x >= WIDTH / 2) && magenta.len() > 100);
    assert_eq!(harness.render_fresh(&view()).1, second);
}

/// Held, too, it draws in its first frame: what is held draws with variants
/// of its own, which its material asks for with the others.
#[test]
fn a_skinned_product_shader_draws_in_the_hands_in_its_first_frame() {
    let (mut harness, asset) = prepared(true);
    let mut held = chain(LEFT, &asset, 0.0, "material/chain");
    if let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut held {
        instance.layer = RenderLayer::Viewmodel;
        instance.transform = transform([0.0, -0.8, -3.0], 0.0, [1.0; 3]);
    }
    harness.apply(vec![held, parameter(LEFT, 1.0, 0.0)]);
    harness.play(LEFT, reach());
    assert_eq!(harness.renderer.preparation_readout().pending, 0);
    let (stats, first) = harness.render(&view());
    assert_eq!(stats.pipelines_created, 0);
    assert!(drawn(&first, [255, 0, 255]).len() > 100);
}

#[test]
fn without_the_flag_a_skinned_instance_waits_for_its_variant() {
    let (mut harness, asset) = prepared(false);
    harness.apply(vec![
        chain(LEFT, &asset, -0.6, "material/chain"),
        parameter(LEFT, 1.0, 0.0),
    ]);
    harness.play(LEFT, reach());
    assert!(harness.renderer.preparation_readout().pending > 0);
    let (_, first) = harness.render(&view());
    assert!(drawn(&first, [255, 0, 255]).is_empty(), "it waits");
    assert!(harness.renderer.settle_prepared().is_empty());
    let (_, later) = harness.render(&view());
    assert!(drawn(&later, [255, 0, 255]).len() > 100);
}
