//! Bodies broken out of a reconstructed surface lie on one where both are
//! drawn, before and after a hit.

use core_space::{LocalVoxelCoord, WorldPos};
use engine_spatial::*;

const VOXEL: f64 = 0.125;
const BODY: DynamicsBodyId = DynamicsBodyId(1);

/// Ground `deep` voxels thick with its top at y = 0, and a round rock high
/// above it, `radius` voxels large.
fn scene(options: SurfaceMeshOptions, deep: i64, radius: f32) -> VoxelCollisionScene {
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 32, [], options)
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
    let mesh =
        svc_mesh::mesh_surface_region(body.cells(), whole, VOXEL, body.texture_origin(), options)
            .unwrap()
            .unwrap()
            .into_payload();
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
            let mut scene = scene(SurfaceMeshOptions::with_mode(mode), deep, 6.0);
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

/// Take a ball out of a cliff that faces +z, its middle at the face, and let
/// `act` push it. Returns how far it is from there after each step of a second.
fn out_of_a_cliff(mode: SurfaceMode, act: impl Fn(&mut DynamicsSolver)) -> Vec<[f64; 3]> {
    let options = SurfaceMeshOptions::with_mode(mode);
    let mut scene =
        VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 32, [], options.clone())
            .unwrap();
    let size = [48, 48, 24];
    let cells = (0..size[0] * size[1] * size[2])
        .map(|at| [at % 48, at / 48 % 48, at / (48 * 48)].map(|at| at as f32 + 0.5));
    let cliff = VoxelDensityEdit::Region {
        min: [0; 3],
        size,
        densities: (cells.map(|[x, y, z]| z - 20.0 + (0.7 * x).sin() * (0.5 * y).cos())).collect(),
        materials: vec![1; (size[0] * size[1] * size[2]) as usize],
    };
    VoxelDensityEditService::apply(&mut scene, &[cliff]).unwrap();
    let near = |at: &[i64; 3]| {
        let [x, y, z] = at.map(|at| at as f32 + 0.5);
        (x - 24.0).powi(2) + (y - 24.0).powi(2) + (z - 20.0).powi(2) < 9.0 * 9.0
    };
    let ball = scene.solid_voxels().into_iter().filter(near);
    let detached = scene.detach_voxels(ball.collect::<Vec<_>>()).unwrap();
    VoxelDensityEditService::apply(&mut scene, &[detached.broken.unwrap()]).unwrap();

    let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
    scene.bind_dynamics_environment(&mut solver);
    let input = DynamicsVoxelBodyInput::new(BODY, 2000.0);
    solver.insert_voxel_body(input, &detached.body).unwrap();
    let surface = voxel_body_surface(&detached.body, &options).unwrap();
    solver.set_voxel_body_surface(BODY, surface).unwrap();
    let from = solver.voxel_body_pose(BODY).unwrap().translation;
    act(&mut solver);
    let mut path = Vec::new();
    for _ in 0..60 {
        solver.step(1.0 / 60.0, 1, &[]).unwrap();
        let at = solver.voxel_body_pose(BODY).unwrap().translation;
        path.push([at.x - from.x, at.y - from.y, at.z - from.z]);
    }
    path
}

fn push(solver: &mut DynamicsSolver, velocity: [f64; 3]) {
    let (mass, about) = solver.voxel_body_mass(BODY).unwrap();
    let pose = solver.voxel_body_pose(BODY).unwrap();
    let middle = pose.to_world(about.center_of_mass);
    let impulse = velocity.map(|speed| speed * mass);
    (solver.apply_impulse_at_point(BODY, [middle.x, middle.y, middle.z], impulse)).unwrap();
}

#[test]
fn a_rough_rock_is_hit_where_it_was_once_it_is_loose() {
    let rough = MaterialSurface {
        mode: SurfaceMode::DualContouring,
        character: SurfaceCharacter {
            roughness: 0.5,
            ..SurfaceCharacter::default()
        },
    };
    let options = SurfaceMeshOptions {
        materials: SurfaceMaterials::new([(1, rough)]).unwrap(),
        ..SurfaceMeshOptions::default()
    };
    let mut scene = scene(options.clone(), 3, 6.0);
    // Straight down on to the top, at 81 places.
    let rays = (0..81).map(|at| [at % 9, at / 9].map(|at| 0.11 * f64::from(at - 4)));
    let rays = rays.map(|[x, z]| [x, 20.0, z]).collect::<Vec<_>>();
    let down = [0.0, -1.0, 0.0];
    let held = (rays.iter())
        .map(|from| scene.raycast(*from, down, 20.0).unwrap().distance)
        .collect::<Vec<_>>();

    let body = take(&mut scene);
    let mut solver = DynamicsSolver::new([0.0; 3]);
    let input = DynamicsVoxelBodyInput::new(BODY, 2000.0);
    solver.insert_voxel_body(input, &body).unwrap();
    let surface = voxel_body_surface(&body, &options).unwrap();
    solver.set_voxel_body_surface(BODY, surface).unwrap();
    for (from, held) in std::iter::zip(rays, held) {
        let hit = solver.cast_ray(from, down, 20.0, DynamicsRayFilter::default());
        let loose = hit.unwrap().distance;
        assert!((held - loose).abs() < 1e-4, "{held} m, then {loose}");
    }
}

#[test]
fn a_smooth_piece_stays_in_its_hole_until_it_is_pushed_out() {
    for mode in [SurfaceMode::DualContouring, SurfaceMode::MarchingCubes] {
        let far = |at: &[f64; 3]| at.iter().map(|at| at * at).sum::<f64>().sqrt();
        let left_alone = out_of_a_cliff(mode, |_| ());
        let moved = left_alone.iter().map(far).fold(0.0, f64::max);
        assert!(moved < 0.5 * VOXEL, "{mode:?}: {moved} m");

        let pushed = out_of_a_cliff(mode, |solver| push(solver, [0.0, 0.0, 6.0]));
        assert!(pushed[59][2] > 4.0, "{mode:?}: {:?}", pushed[59]);

        // Blow upon blow drives it no deeper than the voxel that one may.
        let beaten = out_of_a_cliff(mode, |solver| {
            for _ in 0..30 {
                push(solver, [0.0, 0.0, -2.0]);
                solver.step(1.0 / 60.0, 10, &[]).unwrap();
            }
        });
        assert!(beaten[59][2] > -1.5 * VOXEL, "{mode:?}: {:?}", beaten[59]);
    }
}
