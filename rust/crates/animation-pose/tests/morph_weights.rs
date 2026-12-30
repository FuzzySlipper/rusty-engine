//! Morph target weights over a pose: each node's targets are weighed apart by
//! what clips, fades, controllers, clip layers and the product give them,
//! over the weights they were authored at.

use std::collections::BTreeMap;
use std::sync::Arc;

use animation_pose::{AnimatedScene, ControllerPlayback, PoseModel};
use asset_import::{import_trusted_glb, ParsedGlb};
use render_model::*;
use render_presentation::{AnimationControllerState, PresentationWorld, ResolvedAnimationMotion};
use serde_json::{json, Value};

const FACES: u64 = 1;

/// A GLB being written: its binary chunk and the accessors into it.
#[derive(Default)]
struct Glb {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Glb {
    fn accessor(&mut self, values: &[f32], shape: &str, width: usize) -> usize {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        self.views
            .push(json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": bytes.len()}));
        self.bin.extend(bytes);
        let ends = |pick: fn(f32, f32) -> f32| -> Vec<f32> {
            (0..width)
                .map(|at| {
                    let column = values.iter().skip(at).step_by(width).copied();
                    column.reduce(pick).unwrap()
                })
                .collect()
        };
        self.accessors.push(json!({
            "bufferView": self.views.len() - 1, "componentType": 5126,
            "count": values.len() / width, "type": shape,
            "min": ends(f32::min), "max": ends(f32::max),
        }));
        self.accessors.len() - 1
    }

    /// A triangle with a target for each of `names` (empty for an unnamed
    /// one) that rest at `weights`.
    fn mesh(&mut self, names: &[&str], weights: Option<&[f32]>) -> Value {
        let position = self.accessor(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0], "VEC3", 3);
        let delta = self.accessor(&[0.0, 0.0, 1.0].repeat(3), "VEC3", 3);
        let indices = self.accessor(&[0, 1, 2].map(f32::from_bits), "SCALAR", 1);
        self.accessors[indices] = json!({
            "bufferView": self.accessors[indices]["bufferView"], "componentType": 5125,
            "count": 3, "type": "SCALAR",
        });
        let mut mesh = json!({
            "primitives": [{
                "attributes": {"POSITION": position},
                "indices": indices,
                "targets": vec![json!({"POSITION": delta}); names.len()],
            }],
            "extras": {"targetNames": names},
        });
        if let Some(weights) = weights {
            mesh["weights"] = json!(weights);
        }
        mesh
    }

    /// A clip of weight channels: each a node, interpolation, key times and
    /// values.
    fn clip(&mut self, name: &str, channels: &[(usize, &str, &[f32], &[f32])]) -> Value {
        let mut samplers = Vec::new();
        let mut targets = Vec::new();
        for (node, interpolation, times, values) in channels {
            let (input, output) = (
                self.accessor(times, "SCALAR", 1),
                self.accessor(values, "SCALAR", 1),
            );
            targets.push(
                json!({"sampler": samplers.len(), "target": {"node": node, "path": "weights"}}),
            );
            samplers
                .push(json!({"input": input, "output": output, "interpolation": interpolation}));
        }
        json!({"name": name, "samplers": samplers, "channels": targets})
    }

    fn finish(self, nodes: Value, meshes: Vec<Value>, animations: Vec<Value>) -> Vec<u8> {
        let roots: Vec<usize> = (0..nodes.as_array().unwrap().len()).collect();
        let mut document = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": roots}],
            "nodes": nodes,
            "animations": animations,
            "accessors": self.accessors,
            "bufferViews": self.views,
            "buffers": [{"byteLength": self.bin.len()}],
        });
        if !meshes.is_empty() {
            document["meshes"] = json!(meshes);
        }
        let mut json = serde_json::to_vec(&document).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = Vec::new();
        for word in [
            0x4654_6c67_u32,
            2,
            (28 + json.len() + self.bin.len()) as u32,
            json.len() as u32,
            0x4e4f_534a,
        ] {
            glb.extend_from_slice(&word.to_le_bytes());
        }
        glb.extend(json);
        glb.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend(self.bin);
        glb
    }
}

/// `left` and `right` draw one mesh of targets `open` and `wink`, authored at
/// [0.5, 0] and, by the node's own weights, [0.25, 0]; `cup` draws another
/// whose targets are `open` too and one without a name. A pose's weights are
/// left's, right's, then cup's.
///
/// `talk` (2 s) weighs left's targets linearly and right's by a cubic spline;
/// `shut` (1 s) holds left's at one key, then the next. Neither moves a node.
fn faces() -> Vec<u8> {
    let mut glb = Glb::default();
    let face = glb.mesh(&["open", "wink"], Some(&[0.5, 0.0]));
    let cup = glb.mesh(&["open", ""], None);
    let clips = vec![
        glb.clip(
            "talk",
            &[
                (0, "LINEAR", &[0.0, 2.0], &[0.0, 0.0, 1.0, 0.5]),
                (
                    1,
                    "CUBICSPLINE",
                    &[0.0, 2.0],
                    // Each key's in-tangents, values and out-tangents: `open`
                    // leaves 0 at 1 a second for 1, `wink` goes from 1 to 0.
                    &[0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
                ),
            ],
        ),
        glb.clip("shut", &[(0, "STEP", &[0.0, 1.0], &[0.2, 0.4, 0.8, 0.6])]),
    ];
    glb.finish(
        json!([
            {"name": "left", "mesh": 0},
            {"name": "right", "mesh": 0, "weights": [0.25, 0.0]},
            {"name": "cup", "mesh": 1},
        ]),
        vec![face, cup],
        clips,
    )
}

const REST: [f32; 6] = [0.5, 0.0, 0.25, 0.0, 0.0, 0.0];

fn open(bytes: &[u8], identity: &str) -> AnimatedMeshAsset {
    let opened = import_trusted_glb(&ParsedGlb::decode(bytes).expect("a GLB"), identity);
    assert!(opened.diagnostics.is_empty(), "{:?}", opened.diagnostics);
    opened.mesh.expect("the GLB opens")
}

struct Scene {
    world: PresentationWorld,
    poses: AnimatedScene,
    model: Arc<PoseModel>,
    /// The poses sent.
    sent: Vec<EvaluatedPose>,
    completed: usize,
}

impl Scene {
    fn new(asset: AnimatedMeshAsset, bytes: &[u8], pack: &[u8]) -> Self {
        let model = PoseModel::decode(&asset, bytes, |_| Some(pack)).unwrap();
        let mut scene = Self {
            world: PresentationWorld::default(),
            poses: AnimatedScene::default(),
            model: Arc::new(model),
            sent: Vec::new(),
            completed: 0,
        };
        let frame = RenderFrameDiff::from_ops(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            RenderDiff::CreateAnimatedMeshInstance {
                handle: RenderHandle::new(FACES),
                parent: None,
                instance: AnimatedMeshInstanceDescriptor {
                    splat: Default::default(),
                    splat_groups: Vec::new(),
                    splat_color_set: 0,
                    instance_parameter: [0.0; 4],
                    inspection: AnimatedMeshInspection::default(),
                    asset: asset.asset,
                    transform: Transform::IDENTITY,
                    visible: true,
                    material_overrides: Vec::new(),
                    metadata: RenderMetadata {
                        source_entity: Some(FACES),
                        ..RenderMetadata::default()
                    },
                    layer: RenderLayer::Scene,
                    shadow_casting: Default::default(),
                },
            },
        ]);
        scene.poses.observe_frame(&frame);
        scene.world.apply(frame).unwrap();
        scene.settle(0.0);
        scene
    }

    fn faces() -> Self {
        let bytes = faces();
        Self::new(open(&bytes, "faces"), &bytes, &[])
    }

    fn settle(&mut self, advance: f64) {
        self.world.advance_elapsed(advance);
        let model = &self.model;
        let settled = self.poses.settle(
            self.world.elapsed_seconds(),
            &self.world,
            &|_| Some(model.clone()),
            0,
        );
        self.completed += settled.completions.len();
        for op in settled.poses.ops {
            if let RenderDiff::SetEvaluatedPose { pose, .. } = op {
                self.sent.push(pose);
            }
        }
    }

    fn play(&mut self, command: AnimatedMeshPlaybackCommand) {
        let now = self.world.elapsed_seconds();
        self.poses.play(RenderHandle::new(FACES), &command, now);
    }

    fn sample(&mut self, clip: &str, normalized_time: f32) {
        self.play(AnimatedMeshPlaybackCommand::Sample {
            clip: clip.to_owned(),
            normalized_time,
        });
    }

    fn controls(&mut self, controls: AnimatedMeshPose) {
        self.poses.set_controls(RenderHandle::new(FACES), controls);
    }

    #[track_caller]
    fn check(&self, expected: [f32; 6]) {
        let weights = &self.sent.last().expect("a pose").morph_weights;
        assert_eq!(weights.len(), expected.len());
        let near = |(a, b): (&f32, f32)| (a - b).abs() < 1e-5;
        assert!(
            weights.iter().zip(expected).all(near),
            "{weights:?} for {expected:?}"
        );
    }
}

fn play(clip: &str, r#loop: AnimationLoopMode, fade: Option<f32>) -> AnimatedMeshPlaybackCommand {
    AnimatedMeshPlaybackCommand::Play {
        clip: clip.to_owned(),
        r#loop,
        speed: 1.0,
        weight: 1.0,
        restart: true,
        fade_seconds: fade,
        start_offset_seconds: None,
        start_normalized_time: 0.0,
        start_paused: false,
    }
}

/// Weights are sampled on the clip's clock, by its interpolation, on their
/// own nodes alone; a clip of nothing else lasts to its last key and is posed
/// and sent as it plays.
#[test]
fn a_clip_weighs_each_nodes_targets_and_the_others_rest() {
    let mut scene = Scene::faces();
    scene.check(REST);
    assert_eq!(scene.model.morph_targets(), ["open", "wink", "1"]);
    scene.sample("talk", 0.25);
    scene.settle(0.0);
    // The spline at a quarter of its 2 s: 0.84375 of the first value, 0.15625
    // of the second and 0.140625 of the tangent over the 2 s.
    scene.check([0.25, 0.125, 0.140625 * 2.0 + 0.15625, 0.84375, 0.0, 0.0]);
    scene.sample("shut", 0.99);
    scene.settle(0.0);
    scene.check([0.2, 0.4, 0.25, 0.0, 0.0, 0.0]);

    let sent = scene.sent.len();
    scene.play(play("talk", AnimationLoopMode::Once, None));
    for _ in 0..3 {
        scene.settle(0.5);
    }
    assert_eq!((scene.sent.len(), scene.completed), (sent + 3, 0));
    assert_eq!(scene.sent[sent].nodes, scene.sent[sent + 2].nodes);
    scene.settle(0.75);
    scene.check([1.0, 0.5, 1.0, 0.0, 0.0, 0.0]);
    assert_eq!(scene.completed, 1, "it lasts to its last weight key");
    scene.settle(1.0);
    assert_eq!(scene.sent.len(), sent + 4, "and then holds");
}

/// A cross-fade and a controller's blend mix weights by their clips' shares,
/// and a clip fades from the authored weights where the other has none.
#[test]
fn fades_and_controllers_blend_weights_as_transforms() {
    let mut scene = Scene::faces();
    scene.sample("shut", 0.0);
    scene.settle(0.0);
    scene.play(play("talk", AnimationLoopMode::Repeat, Some(1.0)));
    scene.settle(0.5);
    // Halfway through the fade `talk` is at a quarter; right was at rest.
    let right = [0.4375, 0.84375];
    scene.check([
        (0.2 + 0.25) / 2.0,
        (0.4 + 0.125) / 2.0,
        (0.25 + right[0]) / 2.0,
        right[1] / 2.0,
        0.0,
        0.0,
    ]);

    let state = AnimationControllerState {
        entity: FACES,
        graph_id: "face".to_owned(),
        graph_version: 1,
        asset_id: "animated-mesh/faces".to_owned(),
        current_state_id: "state".to_owned(),
        revision: 0,
        controller_tick: 0,
        parameters: BTreeMap::new(),
        motion: ResolvedAnimationMotion {
            clip_a: "shut".to_owned(),
            clip_b: Some("talk".to_owned()),
            blend_weight_milli: 750,
            speed_milli: 1_000,
        },
        transition: None,
        transition_fact: None,
    };
    let mut scene = Scene::faces();
    let controller = ControllerPlayback::of(&state, 16, None, 0.0);
    scene
        .poses
        .drive(RenderHandle::new(FACES), Some(controller));
    scene.settle(0.5);
    scene.check([
        0.2 * 0.25 + 0.25 * 0.75,
        0.4 * 0.25 + 0.125 * 0.75,
        0.25 * 0.25 + right[0] * 0.75,
        right[1] * 0.75,
        0.0,
        0.0,
    ]);
}

/// Layers move weights toward, or by the change of, their clip; one limited
/// to joints leaves the targets of nodes it does not list.
#[test]
fn clip_layers_override_and_add_weights() {
    let layer = |clip: &str, time, weight, blend, joints: &[u32]| ClipLayer {
        clip: clip.to_owned(),
        time,
        normalized: true,
        weight,
        blend,
        reference_time: 0.0,
        joint_weights: (joints.iter())
            .map(|&joint| JointWeight { joint, weight: 1.0 })
            .collect(),
    };
    let mut scene = Scene::faces();
    let mut lay = |layers: Vec<ClipLayer>, expected| {
        scene.controls(AnimatedMeshPose {
            clip_layers: layers,
            ..AnimatedMeshPose::default()
        });
        scene.settle(0.0);
        scene.check(expected);
    };
    use ClipLayerBlend::{Additive, Override};
    lay(
        vec![layer("shut", 0.0, 0.5, Override, &[])],
        [0.35, 0.2, 0.25, 0.0, 0.0, 0.0],
    );
    lay(
        vec![layer("shut", 1.0, 0.5, Additive, &[])],
        [0.5 + 0.3, 0.1, 0.25, 0.0, 0.0, 0.0],
    );
    lay(
        vec![
            layer("shut", 0.0, 1.0, Override, &[]),
            layer("talk", 0.5, 1.0, Additive, &[]),
        ],
        [0.2 + 0.5, 0.4 + 0.25, 0.25 + 0.75, -0.5, 0.0, 0.0],
    );
    lay(vec![layer("shut", 0.0, 1.0, Override, &[0])], REST);
}

/// The product's weights go to every node's target of a name, whole or by
/// their share, over what clips and layers give; a target past the end of
/// the list is left to those.
#[test]
fn the_products_weights_lie_over_the_clips_by_their_shares() {
    let mut scene = Scene::faces();
    scene.sample("shut", 0.0);
    let mut weigh = |weights: &[f32], shares: &[f32], expected| {
        scene.controls(AnimatedMeshPose {
            morph_weights: weights.to_vec(),
            morph_shares: shares.to_vec(),
            ..AnimatedMeshPose::default()
        });
        scene.settle(0.0);
        scene.check(expected);
    };
    weigh(&[0.9], &[], [0.9, 0.4, 0.9, 0.0, 0.9, 0.0]);
    weigh(
        &[1.0, 1.0, -2.0],
        &[0.5, 0.0],
        [0.6, 0.4, 0.625, 0.0, 0.5, -2.0],
    );
    weigh(&[], &[0.5], [0.2, 0.4, 0.25, 0.0, 0.0, 0.0]);
}

/// A clip pack's weight channel plays on the primary's node of its name: on
/// the targets both name alike, or by their place from a pack without the
/// mesh. What the primary lacks is left out.
#[test]
fn a_clip_packs_weights_bind_by_node_and_target_name() {
    let mut glb = Glb::default();
    let mesh = glb.mesh(&["other", "wink", "open"], None);
    let clip = glb.clip(
        "pack",
        &[
            (0, "LINEAR", &[0.0, 1.0], &[0.1, 0.2, 0.3, 0.3, 0.4, 0.5]),
            (1, "LINEAR", &[0.0, 1.0], &[0.0, 0.0, 0.6, 0.8]),
            (2, "LINEAR", &[0.0, 1.0], &[9.0, 9.0, 9.0, 9.0]),
        ],
    );
    let pack_bytes = glb.finish(
        json!([
            {"name": "right", "mesh": 0},
            {"name": "cup"},
            {"name": "nobody"},
        ]),
        vec![mesh],
        vec![clip],
    );
    let bytes = faces();
    let mut asset = open(&bytes, "faces");
    asset.clip_packs.push(AnimationClipPack {
        asset: "animation-clip-pack/pack".to_owned(),
        runtime_format: Default::default(),
        identity: "sha256:pack".to_owned(),
        rig: AnimationRigSignature {
            joints: Vec::new(),
            bind_rest: Vec::new(),
        },
        clips: vec![AnimationClipDescriptor {
            id: "pack".to_owned(),
            name: Some("pack".to_owned()),
            duration_seconds: None,
        }],
        provenance: AnimationClipPackProvenance {
            producer: "fixture".to_owned(),
            source_identity: "sha256:pack".to_owned(),
            target_identity: "sha256:faces".to_owned(),
            license: "CC0".to_owned(),
        },
        binding: Default::default(),
        translation_fits: Vec::new(),
    });
    let mut scene = Scene::new(asset, &bytes, &pack_bytes);
    scene.sample("pack", 0.5);
    scene.settle(0.0);
    scene.check([0.5, 0.0, 0.4, 0.3, 0.3, 0.4]);
}
