//! Heightfield pages, faces of cubes and the marks in soft ground share a
//! texture (`terrain_pages.rs`). Once a place that filled it is gone, it is
//! made smaller and what is left moves within it, unseen.

mod support;
mod terrain;

use engine_spatial::{MaterialVoxel, VoxelCollisionScene};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::*;
use svc_ground_marks::{Grid, Ground, GroundMarks, Press, Shape};
use terrain::Terrain;

const DEPTH: f32 = 0.4;
const FRAMES: usize = 6;

/// Cubes that touch at their edges alone: all six faces of each are drawn.
fn sparse(size: [i64; 3]) -> VoxelCollisionScene {
    let [across, high, deep] = size;
    let voxels = (0..across)
        .flat_map(|x| (0..deep).flat_map(move |z| (0..high).map(move |y| [x, y, z])))
        .filter(|[x, y, z]| (x + y + z) % 2 == 0)
        .map(|address| MaterialVoxel {
            address,
            material_slot: 1,
            state: 0,
        });
    VoxelCollisionScene::from_material_voxels(1.0, 16, voxels).expect("voxel scene")
}

fn rolling(x: f64, z: f64) -> f32 {
    ((x * 0.4).sin() * 0.3 + (z * 0.3).cos() * 0.4) as f32
}

/// Marks across the ground before the eye.
fn track(marks: &mut GroundMarks, z: f64) -> Vec<RenderDiff> {
    marks.press(&Press {
        ground: 1,
        shape: Shape::Box,
        at: [0.0, f64::from(rolling(0.0, z)), z],
        from: None,
        turn: [0.0, 0.0, 0.0, 1.0],
        half: [3.0, 0.5, 0.3],
        normal: [0.0, 1.0, 0.0],
        sink: DEPTH,
    });
    let change = |(id, tile)| {
        RenderDiff::Environment(match tile {
            Some(tile) => EnvironmentOp::SetMarkTile { id, tile },
            None => EnvironmentOp::RemoveMarkTile { id },
        })
    };
    marks.changes().into_iter().map(change).collect()
}

fn a_place_that_goes_leaves_no_trace(gpu: &Gpu, name: &str, settings: RendererSettingsDescriptor) {
    let mut harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            settings,
            ..RendererOptions::default()
        },
    );
    harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
    let grey = voxel_material_id(1);
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.5, 0.6, 0.4, 1.0], None),
        },
        directional([-0.8, -0.35, -0.2], true),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(78),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.5,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);

    // The place that goes is behind the eye, and first in the texture.
    let (left, entered) = (sparse([128, 16, 128]), sparse([9, 7, 5]));
    let materials = [(1, material(&grey, [0.8, 0.5, 0.4, 1.0], None))].into();
    let mut projector = VoxelRenderProjector::new();
    let mut show = |harness: &mut Harness, places: &[(&str, &VoxelCollisionScene, [f32; 3])]| {
        let instances: Vec<_> = (places.iter())
            .map(|(name, scene, at)| VoxelProjectionInstance {
                instance_id: (*name).to_owned(),
                asset_id: (*name).to_owned(),
                transform: transform(*at, 0.0, [1.0; 3]),
                scene,
            })
            .collect();
        harness.apply(projector.project(&instances, &materials).frame.ops);
    };
    let left = ("left", &left, [-64.0, 0.0, 300.0]);
    let entered = ("entered", &entered, [-4.0, 0.0, -18.0]);
    show(&mut harness, &[left]);
    let mut ground = Terrain::rings(rolling, 8, &[(0.4, 10.0), (1.6, 60.0)]);
    harness.apply(ground.settle([0.0, 0.0]));
    show(&mut harness, &[left, entered]);
    let mut layers = [0; SOFT_LAYERS];
    layers[0] = 1;
    let mut marks = GroundMarks::new(Grid {
        cell_size: 0.025,
        ..Default::default()
    });
    marks.set_ground(1, Ground::default());
    let mut soft = track(&mut marks, -4.0);
    soft.push(RenderDiff::Environment(EnvironmentOp::SetGroundMarks {
        marks: Some(GroundMarksDescriptor {
            cell_size: 0.025,
            grounds: vec![SoftGroundDescriptor {
                depth: DEPTH,
                firm: 0.0,
                pressed_color: [0.6; 3],
                pressed_roughness: 0.9,
                water: 0.0,
            }],
            surfaces: [("material/ground".to_owned(), layers)].into(),
            ..Default::default()
        }),
    }));
    harness.apply(soft);

    let view = camera([0.0, 2.6, 2.0], 0.0, -14.0);
    let picture = |harness: &mut Harness, when: &str| {
        // Rays gather over a few frames.
        for _ in 0..FRAMES {
            harness.render(&view);
        }
        let picture = harness.render(&view).1;
        keep(&format!("pages-{name}-{when}"), &picture);
        picture
    };
    let before = picture(&mut harness, "before");
    let full = harness.renderer.gpu_readout();
    assert!(full.ground_marks.patches > 0 && full.terrain_pages.pages > 4);
    assert!(full.terrain_pages.taken_bytes > 6 << 20, "{full:?}");
    assert_eq!(full.terrain_pages.shrunk, 0);

    show(&mut harness, &[entered]);
    assert!(picture(&mut harness, "alone") == before, "{name}");
    let alone = harness.renderer.gpu_readout().terrain_pages;
    assert_eq!((alone.shrunk, alone.moved_bytes), (0, 0));
    assert!(alone.taken_bytes < 2 << 20, "{alone:?}");

    // For a while, a few frames for what moves, and a thread's time.
    std::thread::sleep(std::time::Duration::from_millis(5100));
    let shrunk = |harness: &Harness| harness.renderer.gpu_readout().terrain_pages.shrunk;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while shrunk(&harness) == 0 && std::time::Instant::now() < until {
        let moving = harness.render(&view).1;
        assert!(moving == before, "{name}: seen while it moves");
    }
    let smaller = picture(&mut harness, "smaller");
    let after = harness.renderer.gpu_readout().terrain_pages;
    assert_eq!(after.shrunk, 1, "{after:?}");
    assert!(after.moved_bytes > 0 && after.moved_bytes <= after.taken_bytes);
    assert!(after.texture_bytes * 2 <= alone.texture_bytes, "{after:?}");
    assert_eq!(after.derived, alone.derived, "no page is made again");
    assert!(smaller == before, "{name}: what moved is drawn as it was");

    // It goes on from there: marks land where the ground is now, and the
    // place that went comes back.
    let more = track(&mut marks, -6.0);
    harness.apply(more);
    let marked = picture(&mut harness, "marked");
    assert!(marked != before, "{name}: the new marks show");
    show(&mut harness, &[left, entered]);
    assert!(picture(&mut harness, "back") == marked, "{name}");
    assert!(harness.renderer.gpu_readout().terrain_pages.grown > after.grown);
}

#[test]
fn the_texture_shrinks_once_a_place_is_gone_and_nothing_shows() {
    let settings = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    a_place_that_goes_leaves_no_trace(&gpu(), "shadow-maps", settings);
}

#[test]
fn rays_meet_what_moved_in_the_texture() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    let settings = RendererSettingsDescriptor {
        shadows: true,
        ray_traced_shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    a_place_that_goes_leaves_no_trace(&gpu, "rays", settings);
}
