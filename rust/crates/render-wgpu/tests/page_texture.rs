//! Heightfield pages and faces of cubes are runs of texels in textures they
//! share, and marks in soft ground in one of their own (`texel_runs.rs`). Once
//! much of what filled them is gone there is less of them, and what is left
//! moves within it, unseen.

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

/// With a ridge that shades what is before it.
fn ridged(x: f64, z: f64) -> f32 {
    rolling(x, z) + 3.0 * (-(x - 5.0).powi(2)).exp() as f32
}

/// A mark on the ground, `wide` and `deep` to each side of a place.
fn track(marks: &mut GroundMarks, [x, z]: [f64; 2], [wide, deep]: [f32; 2]) -> Vec<RenderDiff> {
    marks.press(&Press {
        ground: 1,
        shape: Shape::Box,
        at: [x, f64::from(rolling(x, z)), z],
        from: None,
        turn: [0.0, 0.0, 0.0, 1.0],
        half: [wide, 0.5, deep],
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

fn no_marks() -> GroundMarks {
    let mut marks = GroundMarks::new(Grid {
        cell_size: 0.025,
        ..Default::default()
    });
    marks.set_ground(1, Ground::default());
    marks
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
        Self {
            harness,
            projector: VoxelRenderProjector::new(),
            ground: Terrain::rings(rolling, 8, &[(0.4, 10.0), (1.6, 60.0)]),
            marks: no_marks(),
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

    /// The ground is soft from here on.
    fn soften(&mut self) {
        let mut layers = [0; SOFT_LAYERS];
        layers[0] = 1;
        let marks = Some(GroundMarksDescriptor {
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
        });
        let soft = EnvironmentOp::SetGroundMarks { marks };
        self.harness.apply(vec![RenderDiff::Environment(soft)]);
    }

    fn press(&mut self, z: f64) {
        let marks = track(&mut self.marks, [0.0, z], [3.0, 0.3]);
        self.harness.apply(marks);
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

    /// Wait as long as the texture does before it is made smaller, which is
    /// from the first frame on in which it might be. A slow machine draws a
    /// few frames in that time.
    fn wait(&self) {
        std::thread::sleep(std::time::Duration::from_millis(5100));
    }

    /// Draw until there is less of a texture, `before` in every frame.
    fn shrink(&mut self, before: &[u8]) -> TerrainPageReadout {
        self.wait();
        // A few frames for what moves, and a thread's time.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while self.pages().shrunk == 0 && std::time::Instant::now() < until {
            assert!(self.frame() == before, "{}: seen as it moves", self.name);
        }
        let smaller = self.picture("smaller");
        assert!(smaller == before, "{}: what moved is as it was", self.name);
        let pages = self.pages();
        assert_eq!(pages.shrunk, 1, "{pages:?}");
        assert!(pages.moved_bytes > 0, "{pages:?}");
        pages
    }
}

fn a_place_that_goes_leaves_no_trace(
    gpu: &Gpu,
    name: &'static str,
    settings: RendererSettingsDescriptor,
) {
    let mut scene = Scene::new(gpu, name, settings);
    // What goes is behind the eye.
    let (large, near) = (sparse([128, 24, 128]), sparse([9, 7, 5]));
    let left = ("left".to_owned(), &large, [-64.0, 0.0, 300.0]);
    let entered = ("entered".to_owned(), &near, [-4.0, 0.0, -18.0]);
    scene.show(&[&left]);
    scene.lay_ground();
    scene.show(&[&left, &entered]);
    scene.soften();
    scene.press(-4.0);

    let before = scene.picture("before");
    let full = scene.harness.renderer.gpu_readout();
    assert!(full.ground_marks.patches > 0 && full.terrain_pages.pages > 4);
    assert!(full.terrain_pages.taken_bytes > 6 << 20, "{full:?}");

    scene.show(&[&entered]);
    assert!(scene.picture("alone") == before, "{name}");
    let after = scene.shrink(&before);
    let pages = full.terrain_pages;
    assert!(after.taken_bytes < 2 << 20, "{after:?}");
    assert!(after.moved_bytes <= after.taken_bytes);
    assert!(after.texture_bytes * 2 <= pages.texture_bytes, "{after:?}");
    assert_eq!(after.derived, pages.derived, "no page is made again");

    // It goes on from there: marks land where the ground is now, and the
    // place that went comes back.
    scene.press(-6.0);
    let marked = scene.picture("marked");
    assert!(marked != before, "{name}: the new marks show");
    scene.show(&[&left, &entered]);
    assert!(scene.picture("back") == marked, "{name}");
    assert!(scene.pages().grown > after.grown);
}

/// What moves goes into gaps that a place of `stays` does not fit into: one
/// that is entered meanwhile takes the texels something was in.
fn what_takes_a_place_that_was_left_does_not_show(
    gpu: &Gpu,
    name: &'static str,
    settings: RendererSettingsDescriptor,
) {
    const PAIRS: usize = 137;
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
    scene.press(-4.0);
    let before = scene.picture("before");

    let stay = |place: &&Place| !place.0.ends_with("goes") && place.0 != "left";
    let mut shown: Vec<&Place> = shown.into_iter().filter(stay).collect();
    scene.show(&shown);
    assert!(scene.frame() == before, "{name}");
    assert_eq!(scene.pages().moved_bytes, 0);
    scene.wait();
    let new: [Place; 6] = std::array::from_fn(|at| (format!("new-{at}"), &stays, far(at, 80.0)));
    for place in &new {
        shown.push(place);
        scene.show(&shown);
        let picture = scene.frame();
        let pages = scene.pages();
        assert!(pages.moved_bytes > 0, "{pages:?}");
        if picture != before {
            keep(&format!("pages-{name}-wrong"), &picture);
        }
        assert!(picture == before, "{name}: seen as it moves, {pages:?}");
    }
}

/// Tiles and cubes in the second texture, on both sides of its border with the
/// first, and one across it, draw as they do in the first.
fn what_lies_in_two_textures_draws_as_in_one(
    gpu: &Gpu,
    name: &'static str,
    settings: RendererSettingsDescriptor,
) {
    const A_TEXTURE: u32 = 4096 * 1024;
    /// The texels of a tile, and of the cubes before them, about.
    const TILE: u32 = 65 * 65 + 2;
    const CUBES: u32 = 480;
    let near = sparse([9, 7, 5]);
    let entered = ("entered".to_owned(), &near, [-4.0, 0.0, -18.0]);
    // From the first texel, then all in the second texture, with the border
    // among the faces of the cubes, and in the middle of each tile about the
    // eye.
    let tiles = (0..4).map(|tile| CUBES + tile * TILE + TILE / 2);
    let mut first = None;
    let places = [None, Some(0), Some(CUBES / 2)].into_iter();
    for before in places.chain(tiles.map(Some)) {
        let mut scene = Scene::new(gpu, name, settings);
        scene.ground = Terrain::rings(ridged, 64, &[(0.4, 10.0)]);
        if let Some(before) = before {
            scene.harness.renderer.hold_page_texels(A_TEXTURE - before);
        }
        scene.show(&[&entered]);
        scene.lay_ground();
        scene.soften();
        scene.press(-4.0);
        let picture = scene.picture(&format!("border-{before:?}"));
        let pages = scene.pages();
        assert_eq!(
            pages.texture_bytes > 64 << 20 && pages.taken_bytes > 64 << 20,
            before.is_some(),
            "{pages:?}"
        );
        let first = first.get_or_insert_with(|| picture.clone());
        assert!(picture == *first, "{name}: across the border at {before:?}");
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
    a_place_that_goes_leaves_no_trace(&gpu(), "shadow-maps", shadow_maps());
}

#[test]
fn marks_that_move_to_the_front_stay() {
    let mut scene = Scene::new(&gpu(), "marks-first", shadow_maps());
    scene.lay_ground();
    scene.soften();
    // Far more than the ones before the eye, and the first there are.
    let laid = track(&mut no_marks(), [1000.0; 2], [20.0; 2]);
    let gone = (laid.iter())
        .map(|laid| match laid {
            RenderDiff::Environment(EnvironmentOp::SetMarkTile { id, .. }) => {
                RenderDiff::Environment(EnvironmentOp::RemoveMarkTile { id: *id })
            }
            _ => unreachable!("only marks were laid"),
        })
        .collect();
    scene.harness.apply(laid);
    scene.frame();
    scene.press(-4.0);
    scene.frame();
    scene.harness.apply(gone);
    let before = scene.picture("before");
    assert!(scene.harness.renderer.gpu_readout().ground_marks.patches > 0);
    scene.shrink(&before);
    scene.press(-6.0);
    assert!(scene.picture("marked") != before, "the new marks show");
}

#[test]
fn what_is_pressed_as_the_ground_moves_shows_at_once() {
    let mut scene = Scene::new(&gpu(), "pressed", shadow_maps());
    // Few enough tiles to move in one frame; lay a large far terrain patch
    // ahead of them so evicting it opens space in `TerrainPages`.
    scene.ground = Terrain::rings(rolling, 16, &[(0.4, 10.0)]);
    let mut filler = Terrain::rings(rolling, 64, &[(0.4, 120.0)]);
    let filled = filler.settle_with(&mut scene.ground, 2, [500.0, 500.0]);
    scene.harness.apply(filled);
    // Commit `filler` before `scene.ground` so `scene.ground` sits past it in `TerrainPages`.
    scene.frame();
    scene.lay_ground();
    scene.soften();
    scene.press(-4.0);
    let before = scene.picture("before");
    let gone = scene.ground.remove_id(2);
    scene.harness.apply(gone);
    // First frame releases `filler`'s pages; second frame sees the free room and arms `ROOMY`.
    assert!(scene.frame() == before);
    assert!(scene.frame() == before);
    scene.wait();
    // The frame in which the tiles move, and one in which nothing does.
    scene.press(-6.0);
    let pressed = scene.frame();
    let pages = scene.pages();
    let moved = pages.moved_bytes;
    assert!(moved > 0, "{pages:?}");
    assert!(scene.frame() == pressed, "seen a frame late");
    assert_eq!(scene.pages().moved_bytes, moved);
    assert!(pressed != before, "the new marks show");
}

#[test]
fn two_textures_draw_as_one() {
    what_lies_in_two_textures_draws_as_in_one(&gpu(), "border", shadow_maps());
}

#[test]
fn a_place_takes_what_another_just_left() {
    what_takes_a_place_that_was_left_does_not_show(&gpu(), "reused", shadow_maps());
}

#[test]
fn rays_meet_what_moved_in_the_texture() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return; // Rays run on GPUs only.
    }
    a_place_that_goes_leaves_no_trace(&gpu, "rays", rays());
    what_takes_a_place_that_was_left_does_not_show(&gpu, "rays-reused", rays());
    what_lies_in_two_textures_draws_as_in_one(&gpu, "rays-border", rays());
}
