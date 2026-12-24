//! Bodies crossing the seams of a scene of cubes: between the boxes a chunk
//! is merged into, and between chunks.

use core_space::{
    ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec, WorldPos, WorldVec,
};
use core_voxel::VoxelValue;
use svc_collision::{
    CollisionProjection, DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSolver,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const TICK: f64 = 1.0 / 60.0;
const BODY: DynamicsBodyId = DynamicsBodyId(1);
const CHUNK: u32 = 16;

/// Chunks of voxels of `size`, four each way, with their top at y = 0 and
/// solid where `solid` says for a column and a depth below the top.
fn scene(size: f64, solid: impl Fn(i64, i64, u32) -> bool) -> VoxelWorld {
    let dims = ChunkDims::cubic(CHUNK).unwrap();
    let grid = GridId::new(0);
    let mut world = VoxelWorld::new(VoxelGridSpec::new(grid, size, dims).unwrap());
    for cx in -4..4 {
        for cz in -4..4 {
            let mut chunk = VoxelChunk::new(grid, dims);
            for x in 0..CHUNK {
                for y in 0..CHUNK {
                    for z in 0..CHUNK {
                        let column =
                            |chunk: i64, cell: u32| chunk * i64::from(CHUNK) + i64::from(cell);
                        if solid(column(cx, x), column(cz, z), CHUNK - 1 - y) {
                            let cell = LocalVoxelCoord::new(x, y, z);
                            chunk.set(cell, VoxelValue::solid_raw(1)).unwrap();
                        }
                    }
                }
            }
            world.insert(ChunkCoord::new(cx, -1, cz), chunk);
        }
    }
    world
}

fn sliding(shape: DynamicsShape, at: [f64; 3], speed: f64) -> DynamicsBodyInput {
    let upright = matches!(shape, DynamicsShape::CapsuleY { .. });
    DynamicsBodyInput {
        id: BODY,
        translation: at,
        rotation: [0.0, 0.0, 0.0, 1.0],
        shape,
        mass: 1.0,
        mass_properties: None,
        linear_velocity: [speed, 0.0, 0.0],
        angular_velocity: [0.0; 3],
        locked_translation_axes: [false; 3],
        locked_rotation_axes: [upright; 3],
        linear_damping: 0.0,
        angular_damping: 0.0,
        gravity_scale: 1.0,
        friction: 0.0,
        restitution: 0.0,
        collision_groups: u32::MAX,
        collision_mask: u32::MAX,
        enabled: true,
        sleeping: false,
        continuous_collision: false,
        sleep: Default::default(),
    }
}

const SHAPES: [(DynamicsShape, f64); 4] = [
    (
        DynamicsShape::Cuboid {
            half_extents: [0.45; 3],
        },
        0.45,
    ),
    (DynamicsShape::Sphere { radius: 0.4 }, 0.4),
    (DynamicsShape::Sphere { radius: 0.1 }, 0.1),
    (
        DynamicsShape::CapsuleY {
            half_height: 0.4,
            radius: 0.3,
        },
        0.7,
    ),
];

/// Nothing hops as it slides over a level floor, whatever boxes it is made of,
/// before and after the world's origin moves. A box that partly hangs over
/// holes does not hook on to their edges.
#[test]
fn bodies_slide_level_over_the_seams_of_the_scene() {
    let whole = scene(1.0, |_, _, depth| depth < 4);
    let layered = scene(0.5, |x, z, depth| {
        depth < 3 || depth < 11 && (x * 7 + z * 13 + x * z).rem_euclid(5) < 2
    });
    let holes = scene(1.0, |x, z, depth| {
        depth < 4 && !(depth == 0 && z.rem_euclid(8) == 7 && x.rem_euclid(3) == 1)
    });
    for (floor, world, start) in [
        ("whole", &whole, -60.0),
        ("layered", &layered, -30.0),
        ("holes", &holes, -60.0),
    ] {
        for moved in [0.0, 7.3] {
            let mut projection = CollisionProjection::build(world);
            let grid = world.grid().with_origin(WorldPos::new(moved, 0.0, 0.0));
            let by = WorldVec::new(moved, 0.0, 0.0);
            projection.rebase(grid, by).unwrap();
            for (shape, up) in SHAPES {
                for speed in [3.0, 14.0] {
                    for z in [0.3, 0.67, 1.41] {
                        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
                        solver.bind_environment(&projection);
                        let at = [start + moved, up, z];
                        solver
                            .insert_body(sliding(shape.clone(), at, speed))
                            .unwrap();
                        let mut highest = 0.0_f64;
                        for _ in 0..150 {
                            solver.step(TICK, 1, &[]).unwrap();
                            let now = solver.body(BODY).unwrap().translation;
                            highest = highest.max(now[1] - up);
                        }
                        let went = solver.body(BODY).unwrap().translation[0] - at[0];
                        let what = format!("{shape:?} at {speed} m/s, {z} on {floor}, {moved}");
                        assert!(highest < 0.001, "{what}: up {highest}");
                        // The floor's friction, averaged with the body's none,
                        // stops what does not roll after v² / 5 m.
                        let least = (speed * speed / 4.905).min(speed * 2.5 - 15.4);
                        assert!(went > 0.97 * least, "{what}: went {went} of {least}");
                    }
                }
            }
        }
    }
}

/// The side of a chunk is there once the chunk before it is gone.
#[test]
fn a_side_that_is_dug_free_stops_what_comes_to_it() {
    let mut world = scene(1.0, |_, _, _| true);
    let mut solver = DynamicsSolver::new([0.0; 3]);
    let mut projection = CollisionProjection::build(&world);
    solver.bind_environment(&projection);
    let gone = ChunkCoord::new(-1, -1, 0);
    world.remove(gone);
    projection.reconcile(&world, &[gone]);
    solver.bind_environment(&projection);
    for (shape, _) in SHAPES {
        let mut body = sliding(shape.clone(), [-5.0, -4.0, 5.0], 8.0);
        body.friction = 0.5;
        solver.insert_body(body).unwrap();
        let mut furthest = f64::MIN;
        for _ in 0..120 {
            solver.step(TICK, 1, &[]).unwrap();
            furthest = furthest.max(solver.body(BODY).unwrap().translation[0]);
        }
        assert!((-1.0..0.0).contains(&furthest), "{shape:?}: {furthest}");
        solver.remove_body(BODY);
    }
}

/// What is thrown at rough ground stays out of it, whichever sides of its
/// boxes it comes to.
#[test]
fn bodies_thrown_at_rough_ground_stay_out_of_it() {
    // Humps of up to 1.5 m, in steps of a voxel.
    let ground = scene(0.25, |x, z, depth| {
        let hump = (x as f64 * 0.15).sin() * (z as f64 * 0.125).cos();
        f64::from(depth) >= 3.0 + 3.0 * hump
    });
    let projection = CollisionProjection::build(&ground);
    let mut seed = 1_u64;
    let mut random = |from: f64, to: f64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        from + (to - from) * (seed >> 11) as f64 / (1_u64 << 53) as f64
    };
    let flat = DynamicsShape::Cuboid {
        half_extents: [0.6, 0.1, 0.3],
    };
    let shapes = SHAPES.map(|(shape, _)| shape);
    for throw in 0..200 {
        let shape = shapes.iter().chain([&flat]).nth(throw % 5).unwrap().clone();
        let speed = [2.0, 10.0, 30.0][throw % 3];
        let at = [random(-8.0, 8.0), 1.5, random(-8.0, 8.0)];
        let mut body = sliding(shape.clone(), at, 0.0);
        body.friction = 0.5;
        body.locked_rotation_axes = [false; 3];
        body.angular_velocity = [random(0.0, 6.0); 3];
        body.continuous_collision = throw % 2 == 0;
        body.linear_velocity = [
            random(-speed, speed),
            random(-speed, 0.0),
            random(-speed, speed),
        ];
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        solver.bind_environment(&projection);
        solver.insert_body(body).unwrap();
        for tick in 0..240 {
            solver.step(TICK, 1, &[]).unwrap();
            let [x, y, z] = solver.body(BODY).unwrap().translation;
            let inside = projection.contains_point(WorldPos::new(x, y, z));
            assert!(!inside, "{throw}: {shape:?} at tick {tick}: {x}, {y}, {z}");
        }
    }
}
