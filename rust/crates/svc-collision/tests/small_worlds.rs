//! A world with few bodies awake, or with cloth, is stepped on the caller's thread
//! alone (#12668, #12699).

use std::sync::mpsc::channel;
use std::time::Duration;

use svc_collision::{
    CollisionProjection, DynamicsAction, DynamicsBodyId, DynamicsBodyInput, DynamicsShape,
    DynamicsSoftBodyCellModel, DynamicsSoftBodyId, DynamicsSoftBodyInput, DynamicsSoftBodyMaterial,
    DynamicsSoftBodyShape, DynamicsSoftBodySolver, DynamicsSolver,
};
use svc_spatial::VoxelWorld;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_volume::VoxelChunk;

const TICK: f64 = 1.0 / 60.0;
const AWAKE: usize = 24;
/// More than Rapier hands to one thread at once.
const ASLEEP: usize = 2_500;
const APART: f64 = 1.2;
const HALF: f64 = 0.4;

/// The width of a chunk of the floor, in metres.
const CHUNK: u32 = 32;
/// Half the width of a board that lies on more cells of one chunk than Parry
/// looks at on one thread.
const BOARD: f64 = 12.0;

/// A level floor, 192 metres each way, of cubes of one metre that touch only
/// at their edges, so that each is a shape of its own.
fn floor() -> CollisionProjection {
    let dims = ChunkDims::cubic(CHUNK).expect("dims");
    let grid = VoxelGridSpec::new(GridId::new(0), 1.0, dims).expect("grid");
    let mut world = VoxelWorld::new(grid);
    let mut chunk = VoxelChunk::new(GridId::new(0), dims);
    for (x, z) in (0..CHUNK).flat_map(|x| (0..CHUNK).map(move |z| (x, z))) {
        if (x + z) % 2 == 0 {
            let at = LocalVoxelCoord::new(x, CHUNK - 1, z);
            chunk.set(at, VoxelValue::solid_raw(1)).expect("cell");
        }
    }
    for at in 0..6 * 6 {
        let at = ChunkCoord::new(at % 6 - 3, -1, at / 6 - 3);
        world.insert(at, chunk.clone());
    }
    CollisionProjection::build(&world)
}

fn cube(id: usize) -> DynamicsBodyInput {
    let across = ((AWAKE + ASLEEP) as f64).sqrt().ceil() as usize;
    let [x, z] = [id % across, id / across].map(|at| (at as f64 - across as f64 / 2.0) * APART);
    DynamicsBodyInput {
        id: DynamicsBodyId(id as u64),
        translation: [x, HALF, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
        shape: DynamicsShape::Cuboid {
            half_extents: [HALF; 3],
        },
        mass: 50.0,
        mass_properties: None,
        linear_velocity: [0.0; 3],
        angular_velocity: [0.0; 3],
        locked_translation_axes: [false; 3],
        locked_rotation_axes: [false; 3],
        linear_damping: 0.0,
        angular_damping: 0.0,
        gravity_scale: 1.0,
        friction: 0.5,
        restitution: 0.0,
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        enabled: true,
        sleeping: id >= AWAKE,
        continuous_collision: false,
        sleep: Default::default(),
    }
}

/// Does `work` while each of Rayon's global threads waits for it to be over:
/// all that they could do for a step stays undone.
fn while_shared_threads_are_busy<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let mut held = Vec::new();
    for _ in 0..rayon::current_num_threads() {
        let (hold, until) = channel::<()>();
        held.push(hold);
        rayon::spawn(move || {
            let _ = until.recv();
        });
    }
    let (done, all_done) = channel();
    std::thread::spawn(move || done.send(work()).expect("the test waits"));
    let made = all_done.recv_timeout(Duration::from_secs(60));
    made.expect("a small world's step waits for another thread")
}

#[test]
fn a_small_world_is_stepped_while_every_shared_thread_is_busy() {
    let first = while_shared_threads_are_busy(|| {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        solver.bind_environment(&floor());
        for id in 0..AWAKE + ASLEEP {
            solver.insert_body(cube(id)).expect("insert");
        }
        // Over the cubes, in the middle of a chunk.
        let middle = f64::from(CHUNK) / 2.0;
        let mut board = cube(AWAKE + ASLEEP);
        board.sleeping = false;
        board.translation = [middle + 64.0, 0.1, middle + 64.0];
        board.linear_velocity = [2.0, 0.0, 0.0];
        board.shape = DynamicsShape::Cuboid {
            half_extents: [BOARD, 0.1, BOARD],
        };
        solver.insert_body(board).expect("insert");
        for step in 0..240 {
            // A second of hops, and then they fall asleep.
            let hops = (0..AWAKE).filter(|id| step < 60 && (step + id) % 20 == 0);
            let hops: Vec<_> = hops
                .map(|id| DynamicsAction::impulse(DynamicsBodyId(id as u64), [40.0, 120.0, 15.0]))
                .collect();
            solver.step(TICK, 1, &hops).expect("step");
        }
        solver.body(DynamicsBodyId(0))
    });
    assert!(
        first.expect("the first cube").sleeping,
        "it hopped and lay down"
    );
}

/// Particles across and down a sheet: more than Rapier fills, or tests against
/// the sheet itself, on one thread.
const SHEET: u32 = 48;

#[test]
fn cloth_is_stepped_while_every_shared_thread_is_busy() {
    let highest = while_shared_threads_are_busy(|| {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        solver.bind_environment(&floor());
        for id in [1, 2] {
            let sheet = DynamicsSoftBodyInput {
                id: DynamicsSoftBodyId(id),
                shape: DynamicsSoftBodyShape::Cloth {
                    origin: [3.0 * id as f64, 0.1, 1.0],
                    across: [0.05, 0.0, 0.0],
                    down: [0.0, 0.0, 0.05],
                    columns: SHEET,
                    rows: SHEET,
                },
                mass: 1.0,
                particle_radius: None,
                linear_damping: 0.0,
                gravity_scale: 1.0,
                cell_model: DynamicsSoftBodyCellModel::Volume,
                solver: DynamicsSoftBodySolver::Constraints,
                material: DynamicsSoftBodyMaterial::default(),
                volume_preservation: false,
                volume_factor: 1.0,
                shape_matching: false,
                self_contacts: true,
                collision_groups: u32::MAX,
                collision_mask: u32::MAX,
                friction: 0.5,
                restitution: 0.0,
                extra_substeps: 0,
                extra_iterations: 0,
                can_sleep: true,
                pinned: Vec::new(),
            };
            solver.insert_soft_body(sheet).expect("insert");
        }
        for _ in 0..20 {
            solver.step(TICK, 1, &[]).expect("step");
        }
        let sheet = solver.soft_body(DynamicsSoftBodyId(1));
        sheet.expect("the first sheet").bounds_max[1]
    });
    assert!(highest > 0.0, "the floor's cubes hold it up: {highest}");
}
