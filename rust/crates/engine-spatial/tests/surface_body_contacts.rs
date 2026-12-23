//! Bodies broken out of a reconstructed surface lie on one where both are
//! drawn, before and after a hit.

use core_space::{LocalVoxelCoord, WorldPos};
use engine_spatial::*;

const VOXEL: f64 = 0.125;
const BODY: DynamicsBodyId = DynamicsBodyId(1);

/// Ground `deep` voxels thick with its top at y = 0, and a round rock high
/// above it, `radius` voxels large.
fn scene(mode: SurfaceMode, deep: i64, radius: f32) -> VoxelCollisionScene {
    let mut scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        VOXEL,
        32,
        [],
        SurfaceMeshOptions::with_mode(mode),
    )
    .unwrap();
    let ground = (-40..40).flat_map(|x| {
        (-40..40).flat_map(move |z| {
            (-deep..0).map(move |y| VoxelEdit::SetState {
                address: [x, y, z],
                material_slot: 1,
                state: 0,
            })
        })
    });
    VoxelEditService::apply(&mut scene, &ground.collect::<Vec<_>>()).unwrap();
    let edge = 2 * radius as i64 + 6;
    let min = [-edge / 2, 100, -edge / 2];
    let cells = (0..edge * edge * edge).map(|at| [at % edge, at / edge % edge, at / (edge * edge)]);
    let far = |at: [i64; 3]| at.map(|at| at as f32 + 0.5 - edge as f32 / 2.0);
    let densities = cells.map(|at| {
        let [x, y, z] = far(at);
        (x * x + 1.7 * y * y + z * z).sqrt() - radius
    });
    let rock = VoxelDensityEdit::Region {
        min,
        size: [edge as u32; 3],
        densities: densities.collect(),
        materials: vec![1; (edge * edge * edge) as usize],
    };
    VoxelDensityEditService::apply(&mut scene, &[rock]).unwrap();
    scene
}

/// Take the rock out.
fn take(scene: &mut VoxelCollisionScene) -> VoxelBody {
    let voxels = scene.solid_voxels().into_iter().filter(|at| at[1] > 50);
    let detached = scene.detach_voxels(voxels.collect::<Vec<_>>()).unwrap();
    VoxelDensityEditService::apply(scene, &[detached.broken.unwrap()]).unwrap();
    detached.body
}

fn lowest(body: &VoxelBody, options: &SurfaceMeshOptions, pose: VoxelBodyPose) -> f64 {
    let [x, y, z] = body.dims().to_array();
    let whole = core_space::LocalVoxelRegion::new(
        LocalVoxelCoord::new(0, 0, 0),
        LocalVoxelCoord::new(x, y, z),
    );
    let mesh = svc_mesh::mesh_surface_region(body.cells(), whole, VOXEL, options)
        .unwrap()
        .unwrap();
    let heights = mesh
        .positions
        .chunks(3)
        .map(|at| pose.to_world([at[0].into(), at[1].into(), at[2].into()]).y);
    heights.fold(f64::MAX, f64::min)
}

fn rest(solver: &mut DynamicsSolver, seconds: u32) {
    for _ in 0..60 * seconds {
        solver.step(1.0 / 60.0, 1, &[]).unwrap();
    }
}

#[test]
fn a_smooth_piece_rests_where_it_is_drawn_and_so_does_what_a_hit_leaves() {
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        for deep in [1, 6] {
            let mut scene = scene(mode, deep, 6.0);
            let options = SurfaceMeshOptions::with_mode(mode);
            let turned = VoxelBodyPose {
                translation: WorldPos::new(-0.7, 1.5, -0.7),
                rotation: [0.3, 0.1, 0.2, (1.0_f64 - 0.14).sqrt()],
            };
            let body = take(&mut scene).with_pose(turned);
            let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
            scene.bind_dynamics_environment(&mut solver);
            let mut bodies = VoxelBodies::default();
            let input = DynamicsVoxelBodyInput::new(BODY, 2000.0);
            solver.insert_voxel_body(input, &body).unwrap();
            let surface = voxel_body_surface(&body, &options).unwrap();
            solver.set_voxel_body_surface(BODY, surface).unwrap();
            let id = bodies.insert(body);
            rest(&mut solver, 4);
            let pose = solver.voxel_body_pose(BODY).unwrap();
            let gap = lowest(bodies.get(id).unwrap(), &options, pose);
            assert!(gap.abs() < 0.01, "{mode:?} {deep}: {gap} m over the ground");

            // From above: a ray meets the drawn surface, over a solid cell.
            let hit = (solver.cast_ray(
                [pose.translation.x + 0.7, 5.0, pose.translation.z + 0.9],
                [0.0, -1.0, 0.0],
                10.0,
                DynamicsRayFilter::default(),
            ))
            .unwrap();
            let cell = hit.voxel.unwrap().cell;
            assert!(bodies.get(id).unwrap().solid().contains(cell));
            assert!(hit.normal[1] > 0.3);

            // Shot through there, it lies down again on what is left.
            bodies.get_mut(id).unwrap().set_pose(pose);
            let brush = VoxelBrush {
                center: hit.point,
                shape: VoxelBrushShape::Sphere { radius: 0.4 },
                power: Some(1.0),
                scorch: None,
            };
            let batch = VoxelBodyBatch {
                brushes: &[brush.into_body(pose)],
                pieces: VoxelPieces::Split { rubble_below: 8 },
                ..VoxelBodyBatch::default()
            };
            let edit = bodies.edit(id, &batch).unwrap();
            assert!(edit.children.is_empty());
            solver.edit_voxel_body(BODY, &edit, &[]).unwrap();
            let left = bodies.get(id).unwrap();
            let changed = edited_voxel_body_surface(left, &edit, &options).unwrap();
            solver.set_voxel_body_surface(BODY, changed).unwrap();
            solver
                .apply_impulse_at_point(BODY, hit.point, [0.0, 400.0, 300.0])
                .unwrap();
            rest(&mut solver, 5);
            let gap = lowest(left, &options, solver.voxel_body_pose(BODY).unwrap());
            assert!(gap.abs() < 0.012, "{mode:?} {deep}: hit, {gap} m");
        }
    }
}
