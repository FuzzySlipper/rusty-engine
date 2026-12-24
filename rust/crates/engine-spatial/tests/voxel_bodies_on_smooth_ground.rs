//! Voxel bodies on ground whose surface is reconstructed (#12298). It is made
//! of triangles, which have no thickness: a body lies on it where it is drawn,
//! does not pass through it however thin the ground is, and slides over the
//! edges between them. Cube ground, made of boxes, is what it is held to.
use core_space::{ChunkDims, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, SurfaceMode, VoxelBody, VoxelBodyPose, VoxelCollisionScene,
    VoxelEdit, VoxelEditService,
};
use svc_collision::{DynamicsBodyId, DynamicsSolver, DynamicsVoxelBodyInput};

const VOXEL: f64 = 0.125;
const BODY: DynamicsBodyId = DynamicsBodyId(1);
const MODES: [SurfaceMode; 3] = [
    SurfaceMode::GreedyCubes,
    SurfaceMode::DualContouring,
    SurfaceMode::MarchingCubes,
];
const DEPTHS: [i64; 4] = [1, 2, 3, 6];
const STEP: f64 = 1.0 / 60.0;
const UPRIGHT: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

/// Flat ground, `deep` voxels of it, with its top at 0.
fn ground(mode: SurfaceMode, deep: i64) -> VoxelCollisionScene {
    const HALF: i64 = 36;
    let voxels = (-HALF..HALF).flat_map(move |x| {
        (-HALF..HALF).flat_map(move |z| {
            (-deep..0).map(move |y| MaterialVoxel {
                address: [x, y, z],
                material_slot: 1,
                state: 0,
            })
        })
    });
    let options = SurfaceMeshOptions::with_mode(mode);
    VoxelCollisionScene::from_material_voxels_with_mesh_options(VOXEL, 32, voxels, options).unwrap()
}

/// A cube of `edge` voxels over `scene`.
struct Thrown {
    solver: DynamicsSolver,
    size: f64,
}

impl Thrown {
    fn new(
        scene: &VoxelCollisionScene,
        edge: u32,
        at: [f64; 3],
        rotation: [f64; 4],
        input: DynamicsVoxelBodyInput,
    ) -> Self {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        scene.bind_dynamics_environment(&mut solver);
        let mut pose = VoxelBodyPose::at(WorldPos::new(at[0], at[1], at[2]));
        pose.rotation = rotation;
        let voxels = vec![VoxelValue::solid_raw(1); edge.pow(3) as usize];
        let body = VoxelBody::new(ChunkDims::cubic(edge).unwrap(), VOXEL, &voxels)
            .unwrap()
            .with_pose(pose);
        solver.insert_voxel_body(input, &body).unwrap();
        Self {
            solver,
            size: f64::from(edge) * VOXEL,
        }
    }

    fn step(&mut self) {
        self.solver.step(STEP, 1, &[]).unwrap();
    }

    fn sleeping(&self) -> bool {
        self.solver.body(BODY).unwrap().sleeping
    }

    /// How high its lowest corner is.
    fn lowest(&self) -> f64 {
        let pose = self.solver.voxel_body_pose(BODY).unwrap();
        let [x, y, z, w] = pose.rotation;
        let up = [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ];
        let below: f64 = up.iter().map(|up| (up * self.size).min(0.0)).sum();
        pose.translation.y + below
    }
}

/// A turn that leaves no face level, another for each `seed`.
fn tilted(seed: u32) -> [f64; 4] {
    let turn = [1.0, 1.7, 2.9].map(|step| (f64::from(seed) * step + step).sin());
    let length = (turn.iter().map(|part| part * part).sum::<f64>() + 1.0).sqrt();
    [
        turn[0] / length,
        turn[1] / length,
        turn[2] / length,
        1.0 / length,
    ]
}

#[test]
fn a_dropped_body_lies_on_the_surface_however_thin_the_ground_is() {
    // A level one arrives 0.12 m a step, at another height above the ground
    // each: some are in by more than half a voxel when they first touch.
    const LEVEL: u32 = 12;
    for mode in MODES {
        for deep in DEPTHS {
            let scene = ground(mode, deep);
            for edge in [2, 4] {
                for seed in 0..24 {
                    let rotation = if seed < LEVEL { UPRIGHT } else { tilted(seed) };
                    let start = [0.03, 2.5 + f64::from(seed) * 0.011, 0.04];
                    let mut input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
                    // What a sweep would stop, the contacts must hold.
                    input.continuous_collision = false;
                    let mut body = Thrown::new(&scene, edge, start, rotation, input);
                    for _ in 0..240 {
                        body.step();
                        if body.sleeping() {
                            break;
                        }
                    }
                    let low = body.lowest();
                    assert!(
                        low.abs() < 0.005,
                        "{mode:?}, {deep} deep: cube {seed} of {edge} lies {low:.3} m high"
                    );
                    assert!(
                        seed >= LEVEL || body.sleeping(),
                        "{mode:?}: a level cube is awake"
                    );
                }
            }
        }
    }
}

#[test]
fn a_fast_body_stops_at_the_surface_of_ground_one_voxel_deep() {
    for mode in MODES {
        let scene = ground(mode, 1);
        for seed in 0..60 {
            let start = [0.03 + f64::from(seed % 7) * 0.03, 1.5, 0.04];
            let mut input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
            input.linear_velocity = [0.0, -20.0 - f64::from(seed % 5), 0.0];
            let mut body = Thrown::new(&scene, 2, start, tilted(seed), input);
            for step in 0..30 {
                body.step();
                let low = body.lowest();
                // A voxel in by more than half went on out of the other side.
                assert!(
                    low > -VOXEL / 2.0,
                    "{mode:?}, throw {seed}: {low:.3} m high after step {step}"
                );
            }
        }
    }
}

#[test]
fn a_body_slides_over_the_triangles_as_over_a_box() {
    const SPEED: f64 = 6.0;
    let slides = MODES.map(|mode| {
        let scene = ground(mode, 6);
        [0.0_f64, 0.4, 0.9, 1.3].map(|heading| {
            let along = [heading.cos(), heading.sin()];
            let start = [-2.5 * along[0], 0.001, -2.5 * along[1]];
            let half = heading * 0.35;
            let mut input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
            input.friction = 0.2;
            input.linear_velocity = [SPEED * along[0], 0.0, SPEED * along[1]];
            let rotation = [0.0, half.sin(), 0.0, half.cos()];
            let mut body = Thrown::new(&scene, 4, start, rotation, input);
            for _ in 0..45 {
                body.step();
                let up = body.solver.body(BODY).unwrap().linear_velocity[1];
                assert!(
                    up < 0.1,
                    "{mode:?}, heading {heading}: thrown up at {up:.2} m/s"
                );
            }
            let end = body.solver.voxel_body_pose(BODY).unwrap().translation;
            (end.x - start[0]).hypot(end.z - start[2])
        })
    });
    for (mode, smooth) in MODES.iter().zip(&slides).skip(1) {
        for (smooth, cubes) in smooth.iter().zip(&slides[0]) {
            assert!(
                (smooth - cubes).abs() < 0.05,
                "{mode:?}: {smooth:.2} m, and {cubes:.2} m on cubes"
            );
        }
    }
}

/// The far end of a body that lands on an edge comes down faster than the body
/// did (#12312).
#[test]
fn a_large_body_that_slaps_down_stays_on_the_surface() {
    for mode in MODES {
        let scene = ground(mode, 6);
        for seed in 0..60 {
            let start = [0.03, 3.5 + f64::from(seed) * 0.011, 0.04];
            let mut input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
            input.linear_velocity = [0.0, -10.0, 0.0];
            let mut body = Thrown::new(&scene, 12, start, tilted(seed), input);
            for step in 0..60 {
                body.step();
                let low = body.lowest();
                assert!(
                    low > -VOXEL * 0.6,
                    "{mode:?}, throw {seed}: {low:.3} m high after step {step}"
                );
            }
        }
    }
}

/// Ground that goes on level holds a body by its corners, also from one chunk
/// to the next (#12312). Where it does no more, its edge does.
#[test]
fn a_body_over_a_new_edge_is_held_by_that() {
    for mode in MODES {
        let mut scene = ground(mode, 6);
        // Two chunks meet at 0, under the body and beside its middle.
        let start = [-0.7, 0.001, 0.04];
        let mut input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
        input.sleeping = false;
        let mut body = Thrown::new(&scene, 8, start, UPRIGHT, input);
        for _ in 0..10 {
            body.step();
        }
        let hole =
            (0..12).flat_map(|x| (-6..16).flat_map(move |z| (-6..0).map(move |y| [x, y, z])));
        let hole: Vec<_> = hole.map(|address| VoxelEdit::Clear { address }).collect();
        VoxelEditService::apply(&mut scene, &hole).unwrap();
        scene.bind_dynamics_environment(&mut body.solver);
        for _ in 0..120 {
            body.step();
        }
        let low = body.lowest();
        assert!(low.abs() < 0.01, "{mode:?}: the body is {low:.3} m high");
    }
}
