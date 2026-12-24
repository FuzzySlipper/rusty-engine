//! Meshes that share buffers (#12318, `arena.rs`): a wall of voxel chunks,
//! each a node with a payload of its own, draws in as many calls as it takes
//! buffers, and goes on drawing right while edits replace, remove and add
//! chunks of other sizes in the ranges the ones before gave back.
//!
//! The cost bench is ignored; run it with
//! `cargo test --release -p render-wgpu --test shared_meshes -- --ignored --nocapture`.

mod support;

use std::time::Instant;

use render_host_contracts::RendererCompositionCamera;
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

/// Metres a side of a chunk, and the cubes along it.
const SIDE: f32 = 1.0;
const CUBES: usize = 8;

/// A chunk of a wall: an eight by eight field of cubes, each as deep as
/// `deep` says, the ones it gives nothing for shot away.
fn chunk(deep: impl Fn(usize, usize) -> f32) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs) = (vec![], vec![], vec![]);
    let mut indices: Vec<u32> = vec![];
    let cell = SIDE / CUBES as f32;
    for x in 0..CUBES {
        for y in 0..CUBES {
            let depth = deep(x, y);
            if depth <= 0.0 {
                continue;
            }
            let (left, foot) = (x as f32 * cell, y as f32 * cell);
            let cube = box_mesh(
                [left, foot, 0.0],
                [left + cell * 0.9, foot + cell * 0.9, depth],
                |_| 0,
            );
            let MeshPayloadSource::Inline {
                positions: at,
                normals: facing,
                uvs: Some(across),
                indices: corners,
                ..
            } = cube.source
            else {
                unreachable!("a box is inline")
            };
            let base = (positions.len() / 3) as u32;
            positions.extend_from_slice(&at);
            normals.extend_from_slice(&facing);
            uvs.extend_from_slice(&across);
            indices.extend(corners.iter().map(|corner| base + corner));
        }
    }
    let count = indices.len() as u32;
    let mut chunk = payload(positions, normals, uvs, indices, &[(0, count)]);
    chunk.provenance = MeshProvenance::VoxelChunk;
    chunk
}

/// Chunk `index` as edit `edit` leaves it: another count of cubes, of other
/// depths, each time.
fn edited(index: usize, edit: usize) -> MeshPayloadDescriptor {
    let kept = 3 + (index * 7 + edit * 5) % 6;
    chunk(|x, y| {
        let shot = (x * 3 + y * 5 + index + edit) % 8 >= kept;
        if shot {
            0.0
        } else {
            0.1 + ((x + 2 * y + index + 3 * edit) % 7) as f32 * 0.05
        }
    })
}

fn handle(index: usize) -> RenderHandle {
    RenderHandle::new(100 + index as u64)
}

/// The operations placing chunk `index` of a wall `across` chunks wide.
fn placed(index: usize, across: usize, up: usize) -> [RenderDiff; 2] {
    let (x, y) = (index % across, index / across);
    let at = [
        (x as f32 - across as f32 * 0.5) * SIDE,
        (y as f32 - up as f32 * 0.5) * SIDE,
        0.0,
    ];
    [
        RenderDiff::Create {
            handle: handle(index),
            parent: None,
            node: RenderNode {
                transform: transform(at, 0.0, [1.0; 3]),
                ..RenderNode::new(Geometry::Cube)
            },
        },
        RenderDiff::ReplaceMeshPayload {
            handle: handle(index),
            payload: edited(index, 0),
        },
    ]
}

fn wall(options: RendererOptions, across: usize, up: usize) -> Harness {
    let mut harness = Harness::new(options);
    let mut ops = vec![
        directional([0.4, -0.5, -0.7], false),
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                roughness: 0.8,
                ..material("voxel-material/0", [0.8, 0.6, 0.4, 1.0], None)
            },
        },
    ];
    ops.extend((0..across * up).flat_map(|index| placed(index, across, up)));
    harness.apply(ops);
    harness
}

/// A view of a whole wall `up` chunks high, or turned a little from it.
fn view(up: usize, turned: f64) -> RendererCompositionCamera {
    let away = f64::from(SIDE) * up as f64 * 0.95 + 1.0;
    named_camera("eye", [0.0, 0.0, away], turned, 0.0)
}

fn plain(settings: RendererSettingsDescriptor) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings,
        ..RendererOptions::default()
    }
}

#[test]
fn chunks_draw_a_call_a_buffer_and_right_through_edits() {
    const ACROSS: usize = 14;
    const UP: usize = 8;
    for (what, settings) in [
        ("listed on the CPU", RendererSettingsDescriptor::DEFAULT),
        (
            "culled on the GPU",
            RendererSettingsDescriptor {
                gpu_culling: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
        ),
    ] {
        let mut harness = wall(plain(settings), ACROSS, UP);
        let view = view(UP, 0.0);
        let (stats, whole) = harness.render(&view);
        assert_eq!(
            differing_pixels(&whole, &harness.render_fresh(&view).1),
            0,
            "{what}: the wall draws as a fresh renderer draws it"
        );
        assert!(stats.draws >= (ACROSS * UP) as u32, "{what}: {stats:?}");
        // Four and a half MiB of chunks are in a buffer or two, or among
        // another test's in a few.
        assert!(
            stats.draw_calls <= 6,
            "{what}: a call a buffer, not a chunk: {stats:?}"
        );
        let mut before = whole;
        for edit in 1..5 {
            // A third of the chunks change, some go, and those that went the
            // last time come back.
            let mut ops: Vec<RenderDiff> = (0..ACROSS * UP)
                .filter(|index| index % 3 == edit % 3 && index % 11 != 0)
                .map(|index| RenderDiff::ReplaceMeshPayload {
                    handle: handle(index),
                    payload: edited(index, edit),
                })
                .collect();
            let gone = (0..ACROSS * UP).filter(|index| index % 11 == 0);
            if edit % 2 == 1 {
                ops.extend(gone.map(|index| RenderDiff::Destroy {
                    handle: handle(index),
                }));
            } else {
                ops.extend(gone.flat_map(|index| placed(index, ACROSS, UP)));
            }
            harness.apply(ops);
            let (stats, after) = harness.render(&view);
            assert_eq!(
                differing_pixels(&after, &harness.render_fresh(&view).1),
                0,
                "{what}: edit {edit} draws as a fresh renderer draws it"
            );
            assert!(stats.draw_calls <= 6, "{what}: edit {edit}: {stats:?}");
            assert!(
                differing_pixels(&after, &before) > 500,
                "{what}: edit {edit} shows"
            );
            before = after;
        }
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// What a wall of many chunks costs the processor: still, turning, and with
/// chunks replaced every frame.
#[test]
#[ignore = "a timing bench: run explicitly with --release"]
fn chunk_draw_and_edit_cost() {
    const FRAMES: usize = 90;
    println!("adapter: {}", gpu().adapter_summary().name);
    // `SHARED_MESHES=5000` times that wall alone.
    let only: Option<usize> =
        (std::env::var("SHARED_MESHES").ok()).and_then(|count| count.parse().ok());
    let default = RendererSettingsDescriptor::DEFAULT;
    let culled = [
        ("cpu lists", default),
        (
            "occlusion",
            RendererSettingsDescriptor {
                occlusion_culling: true,
                ..default
            },
        ),
        (
            "gpu culling",
            RendererSettingsDescriptor {
                gpu_culling: true,
                ..default
            },
        ),
    ];
    for (across, up) in [(32, 16), (50, 25), (72, 36), (100, 50)] {
        if only.is_some_and(|only| only != across * up) {
            continue;
        }
        for (name, settings) in culled {
            let mut harness = wall(plain(settings), across, up);
            harness.target = OffscreenTarget::new(&harness.gpu, 1920, 1080, 4);
            for frame in 0..10 {
                harness.render(&view(up, f64::from(frame) * 0.1));
            }
            let mut row = format!("{:5} chunks, {name:11}:", across * up);
            let held = |harness: &Harness| {
                let memory = harness.renderer.mesh_memory();
                [memory.gpu_bytes, memory.shared_buffer_bytes].map(|bytes| bytes as f64 / 1e6)
            };
            let before = held(&harness);
            // (chunks replaced a frame, degrees turned a frame)
            for (replaced, turned) in [(0, 0.0), (0, 0.1), (1, 0.0), (8, 0.0), (64, 0.0)] {
                let (mut applied, mut drawn) = (Vec::new(), Vec::new());
                let mut stats = None;
                for frame in 0..FRAMES {
                    let ops: Vec<RenderDiff> = (0..replaced)
                        .map(|at| {
                            let index = (frame * 131 + at * 17) % (across * up);
                            RenderDiff::ReplaceMeshPayload {
                                handle: handle(index),
                                payload: edited(index, frame + 1),
                            }
                        })
                        .collect();
                    if !ops.is_empty() {
                        let delta = harness
                            .world
                            .apply(RenderFrameDiff { ops })
                            .expect("the edit is admitted");
                        let started = Instant::now();
                        let issues = harness.renderer.apply(&delta, &harness.resources);
                        applied.push(started.elapsed().as_secs_f64() * 1000.0);
                        assert!(issues.is_empty(), "{issues:?}");
                    }
                    let view = view(up, turned * frame as f64);
                    let started = Instant::now();
                    stats = Some(harness.renderer.render_offscreen(&view, &harness.target));
                    drawn.push(started.elapsed().as_secs_f64() * 1000.0);
                    // Wait for the GPU outside the timing.
                    harness.target.read_rgba(&harness.gpu);
                }
                let stats = stats.expect("frames drawn");
                let case = match (replaced, turned > 0.0) {
                    (0, false) => format!("still ({} calls)", stats.draw_calls),
                    (0, true) => "turning".to_owned(),
                    (count, _) => format!("{count} replaced: apply {:.3} +", median(&mut applied)),
                };
                row += &format!(" {case} {:.2} ms;", median(&mut drawn));
            }
            println!("{row}");
            // Its meshes' bytes, and those of the buffers they are in, which
            // other tests' meshes share.
            let after = held(&harness);
            println!(
                "      MB of meshes in shared buffers: {before:.1?}, after the edits {after:.1?}"
            );
        }
    }
}
