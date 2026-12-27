//! The ray scene (`ray_scene.rs`): acceleration structures built from the
//! parts the world pass draws, traced by test rays. A static mesh, a
//! replaced payload (as a voxel chunk's) and a skinned character are in it;
//! a new payload and a new pose build new geometry. A device made without
//! ray queries, or a software one, refuses it with the reason.

mod support;

use render_model::*;
use render_wgpu::{ProbeHit, ProbeRay, Renderer, RendererOptions, SettingRefusal};
use support::*;

const BOX: u64 = 10;
const CHUNK: u64 = 20;
const BODY: u64 = 30;

/// Every instance mask bit.
const ALL: u8 = 0xff;

fn character(asset: &AnimatedMeshAsset) -> RenderDiff {
    RenderDiff::CreateAnimatedMeshInstance {
        handle: RenderHandle::new(BODY),
        parent: None,
        instance: AnimatedMeshInstanceDescriptor {
            splat: Default::default(),
            splat_groups: Vec::new(),
            splat_color_set: 0,
            instance_parameter: [0.0; 4],
            inspection: AnimatedMeshInspection::default(),
            asset: asset.asset.clone(),
            transform: transform([-3.0, 0.0, -5.0], 0.0, [1.0; 3]),
            visible: true,
            material_overrides: Vec::new(),
            metadata: RenderMetadata {
                source_entity: Some(BODY),
                ..RenderMetadata::default()
            },
            layer: RenderLayer::Scene,
            shadow_casting: Default::default(),
        },
    }
}

fn pose(normalized_time: f32) -> AnimatedMeshPlaybackCommand {
    AnimatedMeshPlaybackCommand::Sample {
        clip: "run".to_owned(),
        normalized_time,
    }
}

/// A voxel chunk's payload: a box from the ground up to `height`, at x 3.
fn chunk(height: f32) -> RenderDiff {
    let mut payload = box_mesh([2.5, 0.0, -5.5], [3.5, height, -4.5], |_| 0);
    payload.provenance = MeshProvenance::VoxelChunk;
    RenderDiff::ReplaceMeshPayload {
        handle: RenderHandle::new(CHUNK),
        payload,
    }
}

/// A box, a payload chunk and a skinned character in a row 5 m ahead.
fn scene(harness: &mut Harness) {
    let body = admit(harness, "csharp-joint-attachments/content/body.glb");
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/grey", [0.6, 0.6, 0.6, 1.0], None),
        },
        static_mesh(
            "mesh/box",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/grey",
        ),
        instance(
            BOX,
            None,
            "mesh/box",
            transform([0.0, 0.0, -5.0], 0.0, [1.0; 3]),
        ),
        RenderDiff::Create {
            handle: RenderHandle::new(CHUNK),
            parent: None,
            node: RenderNode::new(Geometry::Cube),
        },
        chunk(1.0),
        RenderDiff::DefineAnimatedMesh {
            asset: body.clone(),
        },
        character(&body),
    ]);
    harness.play(BODY, pose(0.0));
}

fn frame(harness: &mut Harness) {
    harness.render(&camera([0.0, 1.5, 2.0], 0.0, -10.0));
}

fn down(x: f32, z: f32) -> ProbeRay {
    ProbeRay {
        origin: [x, 5.0, z],
        direction: [0.0, -1.0, 0.0],
        reach: 10.0,
        mask: ALL,
    }
}

/// Horizontal rays across the character from its side, on a grid over its
/// height and depth: what they hit of it.
fn across_character(renderer: &mut Renderer) -> Vec<Option<u32>> {
    let rays: Vec<ProbeRay> = (0..40)
        .flat_map(|row| {
            (0..24).map(move |column| ProbeRay {
                origin: [-6.0, 0.05 + row as f32 * 0.05, -5.6 + column as f32 * 0.05],
                direction: [1.0, 0.0, 0.0],
                reach: 3.5,
                mask: ALL,
            })
        })
        .collect();
    renderer
        .trace_rays(&rays)
        .into_iter()
        .map(|hit| {
            hit.map(|hit| {
                assert_eq!(hit.node, Some(RenderHandle::new(BODY)));
                // Millimetres, so poses compare exactly.
                (hit.distance * 1000.0) as u32
            })
        })
        .collect()
}

fn assert_hit(hit: Option<ProbeHit>, node: u64, distance: f32, what: &str) {
    let hit = hit.unwrap_or_else(|| panic!("{what}: no hit"));
    assert_eq!(hit.node, Some(RenderHandle::new(node)), "{what}");
    assert!(
        (hit.distance - distance).abs() < 1e-3,
        "{what}: hit at {}, expected {distance}",
        hit.distance
    );
    assert!(hit.front_face, "{what}: the outside of the mesh");
}

#[test]
fn the_ray_scene_holds_the_drawn_parts_and_follows_new_payloads_and_poses() {
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(gpu, RendererOptions::default());
    scene(&mut harness);
    frame(&mut harness);
    assert_eq!(
        harness.renderer.gpu_readout().ray_scene,
        None,
        "nothing is built unless asked for"
    );
    harness.renderer.set_ray_scene(true);
    if let Some((refusal, detail)) = ray_scene_readout(&harness.renderer).refused {
        // llvmpipe advertises ray queries; the software adapter refuses.
        assert!(harness.gpu.is_software(), "refused: {detail}");
        assert_eq!(refusal, SettingRefusal::SoftwareAdapter);
        return;
    }
    frame(&mut harness);
    let built = ray_scene_readout(&harness.renderer);
    assert_eq!(built.waiting, 0);
    assert!(built.blases >= 3, "{built:?}");
    assert!(built.part_instances >= 3, "{built:?}");
    assert!(built.triangles > 24 && built.blas_bytes > 0, "{built:?}");

    let probe = |renderer: &mut Renderer| {
        renderer.trace_rays(&[
            // At the box's front face, 4.5 m ahead.
            ProbeRay {
                origin: [0.0, 0.5, 0.0],
                direction: [0.0, 0.0, -1.0],
                reach: 20.0,
                mask: ALL,
            },
            down(3.0, -5.0),
            // Between them: nothing.
            down(1.5, -5.0),
        ])
    };
    let hits = probe(&mut harness.renderer);
    assert_hit(hits[0], BOX, 4.5, "the box");
    assert_hit(hits[1], CHUNK, 4.0, "the chunk");
    assert_eq!(hits[2], None, "between them");
    let posed = across_character(&mut harness.renderer);
    assert!(
        posed.iter().filter(|hit| hit.is_some()).count() > 20,
        "the character is in the ray scene"
    );

    // Built BLAS compact once their builds complete; the TLAS takes the
    // compacted ones and the rays still find the same surfaces.
    for _ in 0..3 {
        frame(&mut harness);
    }
    let compacted = ray_scene_readout(&harness.renderer);
    assert!(compacted.compacted >= 2, "{compacted:?}");
    let hits = probe(&mut harness.renderer);
    assert_hit(hits[0], BOX, 4.5, "the compacted box");
    assert_hit(hits[1], CHUNK, 4.0, "the compacted chunk");

    // A new payload is new geometry: a new BLAS, and the chunk is taller.
    harness.apply(vec![chunk(2.0)]);
    frame(&mut harness);
    let rebuilt = ray_scene_readout(&harness.renderer);
    assert!(rebuilt.blas_builds > compacted.blas_builds, "{rebuilt:?}");
    assert_eq!(rebuilt.blases, compacted.blases, "the old BLAS is dropped");
    assert_hit(
        probe(&mut harness.renderer)[1],
        CHUNK,
        3.0,
        "the taller chunk",
    );

    // A new pose rebuilds the character's BLAS, and the rays see it.
    harness.play(BODY, pose(0.5));
    frame(&mut harness);
    let reposed = across_character(&mut harness.renderer);
    assert!(
        ray_scene_readout(&harness.renderer).blas_builds > rebuilt.blas_builds,
        "the pose builds again"
    );
    assert_ne!(posed, reposed, "the rays follow the new pose");

    // Hidden, a part leaves the ray scene.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(BOX),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    frame(&mut harness);
    assert_eq!(probe(&mut harness.renderer)[0], None, "the hidden box");

    // Not asked for, it is dropped.
    harness.renderer.set_ray_scene(false);
    assert_eq!(harness.renderer.gpu_readout().ray_scene, None);
    assert!(harness.renderer.trace_rays(&[down(3.0, -5.0)]).is_empty());
    drop(harness);
    refused_without_ray_queries();
}

/// A device made without ray queries refuses the ray scene.
fn refused_without_ray_queries() {
    let gpu = support::gpu();
    let mut renderer = Renderer::new(&gpu, RendererOptions::default());
    renderer.set_ray_scene(true);
    let (refusal, detail) = renderer
        .gpu_readout()
        .ray_scene
        .and_then(|readout| readout.refused)
        .expect("refused");
    if gpu.is_software() {
        assert_eq!(refusal, SettingRefusal::SoftwareAdapter, "{detail}");
    } else {
        assert_eq!(refusal, SettingRefusal::NoRayQueries, "{detail}");
        assert!(detail.contains("ray queries"), "{detail}");
    }
}

/// Two payloads replaced every frame, together past the triangles a frame
/// builds: each keeps the structure of a mesh before the one it draws until
/// its turn, so rays meet both in every frame, and both get their turn.
#[test]
fn meshes_replaced_every_frame_past_the_build_budget_are_all_met_and_all_follow() {
    const TRIANGLES: usize = 600_000;
    const NODES: [u64; 2] = [1, 2];
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let mut harness = Harness::on(gpu, RendererOptions::default());
    // A one-metre sheet at `height`; its other triangles have no area.
    let replaced = |height: f32| {
        NODES.map(|node| {
            let x = node as f32 * 3.0;
            let corners = [[x, 0.0], [x + 1.0, 0.0], [x + 1.0, -1.0], [x, -1.0]];
            let mut indices = vec![0, 1, 2, 0, 2, 3];
            indices.resize(TRIANGLES * 3, 0);
            RenderDiff::ReplaceMeshPayload {
                handle: RenderHandle::new(node),
                payload: plain_payload(
                    corners.iter().flat_map(|[x, z]| [*x, height, *z]).collect(),
                    [0.0, 1.0, 0.0].repeat(4),
                    indices,
                ),
            }
        })
    };
    harness.apply(
        NODES
            .map(|node| RenderDiff::Create {
                handle: RenderHandle::new(node),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            })
            .to_vec(),
    );
    harness.renderer.set_ray_scene(true);
    let rays = NODES.map(|node| down(node as f32 * 3.0 + 0.4, -0.3));
    let mut met = [Vec::new(), Vec::new()];
    for step in 0..8 {
        harness.apply(replaced(1.0 + step as f32 * 0.1).to_vec());
        frame(&mut harness);
        let hits = harness.renderer.trace_rays(&rays);
        // Two frames build both for the first time.
        if step > 0 {
            for (met, hit) in met.iter_mut().zip(hits) {
                met.push(hit.map(|hit| ((5.0 - hit.distance) * 10.0).round() as u32));
            }
        }
    }
    for (node, met) in NODES.iter().zip(&met) {
        assert!(met.iter().all(Option::is_some), "node {node}: {met:?}");
        let mut heights = met.clone();
        heights.dedup();
        assert!(heights.len() >= 3, "node {node} follows: {met:?}");
    }
}

/// A place come to at once brings many meshes: their structures are made over
/// a few frames, the nearest first, whether what was there stays or all of it
/// goes, while one built again is not held back.
#[test]
fn many_new_meshes_are_built_over_a_few_frames_the_nearest_first() {
    const MANY: u64 = 150;
    const A_FRAME: usize = 64;
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let made = |node: u64, height: f32| {
        let x = node as f32 * 3.0;
        [
            RenderDiff::Create {
                handle: RenderHandle::new(node),
                parent: None,
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::ReplaceMeshPayload {
                handle: RenderHandle::new(node),
                payload: box_mesh([x, 0.0, -1.0], [x + 1.0, height, 0.0], |_| 0),
            },
        ]
    };
    for all_go in [false, true] {
        let mut harness = Harness::on(gpu.clone(), RendererOptions::default());
        harness.renderer.set_ray_scene(true);
        // A scene's first structures are all made for its first frame.
        harness.apply((1..=MANY).flat_map(|node| made(node, 1.0)).collect());
        frame(&mut harness);
        assert_eq!(ray_scene_readout(&harness.renderer).waiting, 0);

        // The farthest is the first to arrive.
        let arrived = MANY + 1..=2 * MANY;
        let mut ops: Vec<_> = (arrived.clone().rev())
            .flat_map(|node| made(node, 1.0))
            .collect();
        if all_go {
            ops.extend((1..=MANY).map(|node| RenderDiff::Destroy {
                handle: RenderHandle::new(node),
            }));
        } else {
            let [_, taller] = made(1, 2.0);
            ops.push(taller);
        }
        harness.apply(ops);
        let rays: Vec<_> = (std::iter::once(1).chain(arrived))
            .map(|node| down(node as f32 * 3.0 + 0.5, -0.5))
            .collect();
        let stays = (!all_go).then_some(2.0);
        let mut met = vec![0];
        while met.last() != Some(&(MANY as usize)) {
            assert!(met.len() < 5, "all go {all_go}: over {met:?}");
            frame(&mut harness);
            let hits = harness.renderer.trace_rays(&rays);
            assert_eq!(hits[0].map(|hit| (5.0 - hit.distance).round()), stays);
            let first = hits[1..].iter().take_while(|hit| hit.is_some()).count();
            assert_eq!(hits[1..].iter().flatten().count(), first, "the nearest");
            assert!(
                first - met[met.len() - 1] <= A_FRAME,
                "all go {all_go}: {met:?}, then {first}"
            );
            met.push(first);
        }
    }
}
