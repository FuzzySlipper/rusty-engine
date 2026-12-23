//! Voxel bodies drawn as cube mesh blocks (`render_projection::VoxelBodyDrawing::Meshes`):
//! what a cut or a move shows in the next frame, with the sun's shadows traced
//! as rays, and that a cut is not taken for motion.

mod support;

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use render_model::*;
use render_projection::{VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyLook};
use render_wgpu::{OverlayShown, RendererOptions};
use support::*;
use svc_mesh::SurfaceMeshOptions;
use svc_volume::{VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyPlan, VoxelBodyPose};

const EDGE: u32 = 8;
const CELL: f64 = 0.125;

/// One slab of cells, 32 × `height` × 32, drawn in blocks.
struct Slab {
    bodies: VoxelBodies,
    id: VoxelBodyId,
    meshes: VoxelBodyDrawings,
    ops: Vec<RenderDiff>,
}

impl Slab {
    fn new(height: u32, at: [f64; 3]) -> Self {
        let dims = ChunkDims::new(32, height, 32).unwrap();
        let values = vec![VoxelValue::solid_raw(1); dims.volume() as usize];
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(
            VoxelBody::new(dims, CELL, &values)
                .unwrap()
                .with_pose(pose(at)),
        );
        let look = VoxelBodyLook {
            materials: [(1, "material/slab".to_owned())].into(),
            ..VoxelBodyLook::default()
        };
        let mut meshes = VoxelBodyDrawings::new("slab", EDGE, SurfaceMeshOptions::default());
        Self {
            ops: meshes.show(
                id,
                bodies.get(id).unwrap(),
                look,
                VoxelBodyDrawing::Meshes,
                None,
                |_| None,
            ),
            bodies,
            id,
            meshes,
        }
    }

    fn publish(&mut self, harness: &mut Harness) {
        self.ops
            .extend(self.meshes.draw(&self.bodies, |_| None).unwrap().0);
        harness.apply(std::mem::take(&mut self.ops));
    }

    fn cut(&mut self, inside: impl Fn(LocalVoxelCoord) -> bool) {
        let body = self.bodies.get(self.id).unwrap();
        let plan = VoxelBodyPlan {
            destroyed: body.solid().iter().filter(|cell| inside(*cell)).collect(),
            ..VoxelBodyPlan::default()
        };
        let edit = self.bodies.commit(self.id, &plan).unwrap();
        self.ops.extend(self.meshes.edit(&edit, &self.bodies));
    }
}

fn pose([x, y, z]: [f64; 3]) -> VoxelBodyPose {
    VoxelBodyPose::at(WorldPos::new(x, y, z))
}

fn slab_material() -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: material("material/slab", [0.7, 0.7, 0.7, 1.0], None),
    }
}

#[test]
fn a_hole_and_a_moved_body_are_in_the_next_frames_traced_shadows() {
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ray_traced_shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    // The slab hangs above the view, over the ground it shades.
    let mut slab = Slab::new(4, [-2.0, 5.0, -8.0]);
    harness.apply(vec![
        slab_material(),
        static_mesh(
            "mesh/ground",
            box_mesh([-20.0, -0.2, -30.0], [20.0, 0.0, 10.0], |_| 0),
            "material/slab",
        ),
        instance(1, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        directional([0.0, -1.0, 0.0], true),
    ]);
    slab.publish(&mut harness);
    let view = camera([0.0, 3.0, 0.0], 0.0, -30.0);
    let dark = |rgba: &[u8]| {
        let pixels = rgba.as_chunks::<4>().0;
        let lit = pixels.iter().map(|pixel| pixel[1]).max().unwrap();
        pixels.iter().filter(|pixel| pixel[1] < lit / 2).count()
    };
    let whole = harness.render(&view).1;
    let shaded = dark(&whole);
    assert!(shaded > 500, "{shaded} pixels in the slab's shadow");

    slab.cut(|cell| (12..20).contains(&cell.x) && (12..20).contains(&cell.z));
    slab.publish(&mut harness);
    let cut = harness.render(&view).1;
    assert!(dark(&cut) < shaded * 98 / 100, "the hole lets the sun in");
    let fresh = harness.render_fresh(&view).1;
    assert_eq!(differing_pixels(&cut, &fresh), 0, "the frame after a cut");
    assert_eq!(ray_scene_readout(&harness.renderer).waiting, 0);
    let built = ray_scene_readout(&harness.renderer).blas_builds;

    slab.ops
        .extend(slab.meshes.place(slab.id, pose([-1.0, 5.0, -8.0])));
    slab.publish(&mut harness);
    let moved = harness.render(&view).1;
    assert!(differing_pixels(&moved, &cut) > 100);
    let fresh = harness.render_fresh(&view).1;
    assert_eq!(
        differing_pixels(&moved, &fresh),
        0,
        "the frame after a move"
    );
    // A move builds no mesh's structure again.
    assert_eq!(ray_scene_readout(&harness.renderer).blas_builds, built);
}

#[test]
fn a_cut_that_keeps_the_vertex_count_has_no_motion() {
    let mut harness = Harness::new(RendererOptions::default());
    harness.renderer.set_overlay_shown(OverlayShown {
        motion: true,
        ..OverlayShown::default()
    });
    harness.apply(vec![slab_material()]);
    // Its front face fills the view.
    let mut slab = Slab::new(32, [-2.0, -2.0, -7.0]);
    slab.publish(&mut harness);
    let view = camera([0.0; 3], 0.0, 0.0);
    let draw = |harness: &mut Harness| {
        harness.renderer.render_offscreen(&view, &harness.target);
        harness.target.read_rgba(&harness.gpu)
    };
    draw(&mut harness);
    // Cells off the front of the near blocks: every such block keeps its
    // corners, one layer farther back.
    slab.cut(|cell| cell.z == 31);
    slab.publish(&mut harness);
    let after = draw(&mut harness);
    let moving = after
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|[red, green, blue, _]| {
            [*red, *green, *blue] != [0, 0, 255]
                && (red.abs_diff(128) > 1 || green.abs_diff(128) > 1)
        })
        .count();
    assert_eq!(moving, 0, "pixels of a still body with motion");
}
