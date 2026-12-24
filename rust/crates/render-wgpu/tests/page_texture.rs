//! Heightfield pages, faces of cubes and the marks in soft ground share a
//! texture (`terrain_pages.rs`). Once a place that filled it is gone, it is
//! made smaller and what is left moves within it, unseen.

mod support;
mod terrain;

use engine_spatial::{MaterialVoxel, VoxelCollisionScene};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions, TerrainPageReadout};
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

/// Marks on the ground, `wide` to each side of `x`.
fn track(marks: &mut GroundMarks, [x, z]: [f64; 2], wide: f32) -> Vec<RenderDiff> {
    marks.press(&Press {
        ground: 1,
        shape: Shape::Box,
        at: [x, f64::from(rolling(x, z)), z],
        from: None,
        turn: [0.0, 0.0, 0.0, 1.0],
        half: [wide, 0.5, 0.3],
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

/// Places of cubes, a ground with marks in it, and what the eye sees of them.
struct Scene {
    harness: Harness,
    projector: VoxelRenderProjector,
    ground: Terrain,
    marks: GroundMarks,
    view: render_host_contracts::RendererCompositionCamera,
    /// The name its pictures are kept by.
    name: &'static str,
}

type Place<'a> = (String, &'a VoxelCollisionScene, [f32; 3]);

impl Scene {
    fn new(gpu: &Gpu, name: &'static str, settings: RendererSettingsDescriptor) -> Self {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                default_world_lights: false,
                settings,
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, harness.renderer.samples());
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
        let mut marks = GroundMarks::new(Grid {
            cell_size: 0.025,
            ..Default::default()
        });
        marks.set_ground(1, Ground::default());
        Self {
            harness,
            projector: VoxelRenderProjector::new(),
            ground: Terrain::rings(rolling, 8, &[(0.4, 10.0), (1.6, 60.0)]),
            marks,
            view: camera([0.0, 2.6, 2.0], 0.0, -14.0),
            name,
        }
    }

    fn show(&mut self, places: &[&Place]) {
        let grey = voxel_material_id(1);
        let materials = [(1, material(&grey, [0.8, 0.5, 0.4, 1.0], None))].into();
        let instances: Vec<_> = (places.iter())
            .map(|(name, scene, at)| VoxelProjectionInstance {
                instance_id: name.clone(),
                asset_id: name.clone(),
                transform: transform(*at, 0.0, [1.0; 3]),
                scene,
            })
            .collect();
        let frame = self.projector.project(&instances, &materials).frame;
        self.harness.apply(frame.ops);
    }

    fn lay_ground(&mut self) {
        self.harness.apply(self.ground.settle([0.0, 0.0]));
    }

    fn soften(&mut self) {
        let mut soft = track(&mut self.marks, [0.0, -4.0], 3.0);
        let mut layers = [0; SOFT_LAYERS];
        layers[0] = 1;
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
        self.harness.apply(soft);
    }

    fn frame(&mut self) -> Vec<u8> {
        self.harness.render(&self.view).1
    }

    fn picture(&mut self, when: &str) -> Vec<u8> {
        // Rays gather over a few frames.
        for _ in 0..FRAMES {
            self.frame();
        }
        let picture = self.frame();
        keep(&format!("pages-{}-{when}", self.name), &picture);
        picture
    }

    fn pages(&self) -> TerrainPageReadout {
        self.harness.renderer.gpu_readout().terrain_pages
    }

    /// Wait as long as the texture does before it is made smaller.
    fn wait(&self) {
        std::thread::sleep(std::time::Duration::from_millis(5100));
    }
}

/// `first` is a place of its own before all the rest, so that the marks are
/// what moves there first.
fn a_place_that_goes_leaves_no_trace(
    gpu: &Gpu,
    name: &'static str,
    settings: RendererSettingsDescriptor,
    first: bool,
) {
    let mut scene = Scene::new(gpu, name, settings);
    // What goes is behind the eye.
    let (small, large, near) = (
        sparse([16, 16, 16]),
        sparse([128, 16, 128]),
        sparse([9, 7, 5]),
    );
    let small = ("small".to_owned(), &small, [0.0, 0.0, 200.0]);
    let left = ("left".to_owned(), &large, [-64.0, 0.0, 300.0]);
    let entered = ("entered".to_owned(), &near, [-4.0, 0.0, -18.0]);
    if first {
        scene.show(&[&small]);
        scene.lay_ground();
        scene.show(&[&small, &entered]);
        scene.show(&[&small, &entered, &left]);
    } else {
        scene.show(&[&left]);
        scene.lay_ground();
        scene.show(&[&left, &entered]);
    }
    scene.soften();

    let before = scene.picture("before");
    let full = scene.harness.renderer.gpu_readout();
    assert!(full.ground_marks.patches > 0 && full.terrain_pages.pages > 4);
    assert!(full.terrain_pages.taken_bytes > 6 << 20, "{full:?}");
    assert_eq!(full.terrain_pages.shrunk, 0);

    scene.show(&[&entered]);
    assert!(scene.picture("alone") == before, "{name}");
    let alone = scene.pages();
    assert_eq!((alone.shrunk, alone.moved_bytes), (0, 0));
    assert!(alone.taken_bytes < 2 << 20, "{alone:?}");

    // For a while, a few frames for what moves, and a thread's time.
    scene.wait();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while scene.pages().shrunk == 0 && std::time::Instant::now() < until {
        assert!(scene.frame() == before, "{name}: seen while it moves");
    }
    let smaller = scene.picture("smaller");
    let after = scene.pages();
    assert_eq!(after.shrunk, 1, "{after:?}");
    assert!(after.moved_bytes > 0 && after.moved_bytes <= after.taken_bytes);
    assert!(after.texture_bytes * 2 <= alone.texture_bytes, "{after:?}");
    assert_eq!(after.derived, alone.derived, "no page is made again");
    assert!(smaller == before, "{name}: what moved is drawn as it was");

    // It goes on from there: marks land where the ground is now, and the
    // place that went comes back.
    let more = track(&mut scene.marks, [0.0, -6.0], 3.0);
    scene.harness.apply(more);
    let marked = scene.picture("marked");
    assert!(marked != before, "{name}: the new marks show");
    scene.show(&[&left, &entered]);
    assert!(scene.picture("back") == marked, "{name}");
    assert!(scene.pages().grown > after.grown);
}

/// What moves goes into gaps that are too small for a tile of marks, 784
/// texels, and take up all that the smaller texture has: a mark that is
/// pressed in the same frame takes the texels that something was in.
fn what_takes_a_place_that_was_left_does_not_show(
    gpu: &Gpu,
    name: &'static str,
    settings: RendererSettingsDescriptor,
) {
    const PAIRS: usize = 137;
    /// A tile of marks, metres.
    const TILE: f64 = 1.6;
    let mut scene = Scene::new(gpu, name, settings);
    let (stays, goes) = (sparse([12, 8, 8]), sparse([8, 8, 8]));
    let (large, near) = (sparse([128, 16, 128]), sparse([9, 7, 5]));
    let far = |at: usize, side: f32| [at as f32 * 16.0 - 1000.0, 0.0, 400.0 + side];
    let pieces: Vec<Place> = (0..PAIRS)
        .flat_map(|at| {
            [
                (format!("piece-{at:03}-a-stays"), &stays, far(at, 0.0)),
                (format!("piece-{at:03}-b-goes"), &goes, far(at, 40.0)),
            ]
        })
        .collect();
    let left = ("left".to_owned(), &large, [-64.0, 0.0, 300.0]);
    let entered = ("entered".to_owned(), &near, [-4.0, 0.0, -18.0]);
    let mut shown: Vec<&Place> = pieces.iter().collect();
    scene.show(&shown);
    shown.push(&entered);
    scene.show(&shown);
    scene.lay_ground();
    shown.push(&left);
    scene.show(&shown);
    scene.soften();
    let before = scene.picture("before");

    let stay = |place: &&Place| !place.0.ends_with("goes") && place.0 != "left";
    let stayed: Vec<&Place> = shown.into_iter().filter(stay).collect();
    scene.show(&stayed);
    assert!(scene.picture("alone") == before, "{name}");
    let alone = scene.pages();
    assert_eq!(alone.moved_bytes, 0);

    scene.wait();
    // Behind the eye, another tile of marks each frame.
    for tile in 4..10 {
        let at = [0.5, f64::from(tile) + 0.5].map(|tiles| tiles * TILE);
        let new = track(&mut scene.marks, at, 0.3);
        scene.harness.apply(new);
        let picture = scene.frame();
        let pages = scene.pages();
        assert!(pages.moved_bytes > 0, "{pages:?}");
        if picture != before {
            keep(&format!("pages-{name}-wrong"), &picture);
        }
        assert!(picture == before, "{name}: seen as it moves, {pages:?}");
    }
}

fn shadow_maps() -> RendererSettingsDescriptor {
    RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    }
}

fn rays() -> RendererSettingsDescriptor {
    RendererSettingsDescriptor {
        ray_traced_shadows: true,
        ..shadow_maps()
    }
}

#[test]
fn the_texture_shrinks_once_a_place_is_gone_and_nothing_shows() {
    a_place_that_goes_leaves_no_trace(&gpu(), "shadow-maps", shadow_maps(), false);
}

#[test]
fn marks_that_move_to_the_front_stay() {
    a_place_that_goes_leaves_no_trace(&gpu(), "marks-first", shadow_maps(), true);
}

#[test]
fn a_mark_takes_what_something_else_just_left() {
    what_takes_a_place_that_was_left_does_not_show(&gpu(), "reused", shadow_maps());
}

#[test]
fn rays_meet_what_moved_in_the_texture() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    a_place_that_goes_leaves_no_trace(&gpu, "rays", rays(), false);
    what_takes_a_place_that_was_left_does_not_show(&gpu, "rays-reused", rays());
}
