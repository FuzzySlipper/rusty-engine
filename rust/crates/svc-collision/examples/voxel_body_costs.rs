//! What voxel bodies cost the solver: edits, pieces, later steps and queries,
//! and the same cells as merged boxes for comparison.
//!
//! `cargo run --release -p svc-collision --example voxel_body_costs -- <part>`
//!
//! A part is `edits`, `pieces`, `steps`, `queries` or `boxes`; without one, all
//! run. Every time is in microseconds, as median / 95th percentile / worst.

use std::collections::BTreeSet;
use std::hint::black_box;
use std::time::Instant;

use core_space::{
    ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, LocalVoxelRegion, VoxelGridSpec, WorldPos,
};
use core_voxel::VoxelValue;
use parry3d_f64::math::IVector;
use rapier3d_f64::prelude::{
    ColliderBuilder, MassProperties, PhysicsWorld, Pose, RigidBodyBuilder, RigidBodyHandle,
    SharedShape, Vector,
};
use svc_collision::{
    CollisionProjection, DynamicsAction, DynamicsBodyId, DynamicsRayFilter, DynamicsSolver,
    DynamicsVoxelBodyInput, DynamicsWaterPlane, DynamicsWind,
};
use svc_spatial::VoxelWorld;
use svc_volume::{
    VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBodyEdit, VoxelBodyId, VoxelBodyPlan,
    VoxelBodyPose, VoxelBrush, VoxelBrushShape, VoxelChunk, VoxelPieces,
};

const CELL: f64 = 0.125;
const DENSITY: f64 = 1000.0;
const TICK: f64 = 1.0 / 60.0;
const GRAVITY: [f64; 3] = [0.0, -9.81, 0.0];
const BODY: DynamicsBodyId = DynamicsBodyId(1);
const PIECES: u64 = 1000;
const SIZES: [(&str, [u32; 3]); 4] = [
    ("pillar 10x24x10", [10, 24, 10]),
    ("wall 64x32x8", [64, 32, 8]),
    ("block 64x64x64", [64, 64, 64]),
    ("block 128x128x128", [128, 128, 128]),
];

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        (self.0 >> 33) as f64 / (1u64 << 31) as f64
    }
}

fn shown(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    format!("{:.1} / {:.1} / {:.1}", at(0.5), at(0.95), at(1.0))
}

fn timed<T>(times: &mut Vec<f64>, run: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = black_box(run());
    times.push(started.elapsed().as_secs_f64() * 1e6);
    result
}

fn block(dims: [u32; 3], fixed: bool) -> VoxelBody {
    let [x, y, z] = dims;
    let values = vec![VoxelValue::solid_raw(1); (x * y * z) as usize];
    let body = VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), CELL, &values).unwrap();
    let feet = LocalVoxelRegion::new(LocalVoxelCoord::new(0, 0, 0), LocalVoxelCoord::new(x, 1, z));
    match fixed {
        true => body.with_support(feet.iter()),
        false => body,
    }
}

fn input(id: DynamicsBodyId) -> DynamicsVoxelBodyInput {
    DynamicsVoxelBodyInput::new(id, DENSITY)
}

/// 64 by 64 metres of scene voxels with their top at y = 0.
fn floor() -> CollisionProjection {
    let dims = ChunkDims::cubic(16).unwrap();
    let mut world = VoxelWorld::new(VoxelGridSpec::new(GridId::new(0), 1.0, dims).unwrap());
    let mut chunk = VoxelChunk::new(GridId::new(0), dims);
    for z in 0..16 {
        for x in 0..16 {
            let cell = LocalVoxelCoord::new(x, 15, z);
            chunk.set(cell, VoxelValue::solid_raw(1)).unwrap();
        }
    }
    for z in -2..2 {
        for x in -2..2 {
            world.insert(ChunkCoord::new(x, -1, z), chunk.clone());
        }
    }
    CollisionProjection::build(&world)
}

fn solver() -> DynamicsSolver {
    let mut solver = DynamicsSolver::new(GRAVITY);
    solver.bind_environment(&floor());
    solver
}

/// One batch of `hits` spheres of `radius` cells around a place on the +Z face.
fn batch(rng: &mut Rng, dims: [u32; 3], hits: usize, radius: f64) -> Vec<VoxelBrush> {
    let dims = dims.map(f64::from);
    let at = [rng.unit() * dims[0], rng.unit() * dims[1], dims[2]];
    (0..hits)
        .map(|_| {
            let mut spread = || (rng.unit() - 0.5) * radius * 4.0;
            let center = [at[0] + spread(), at[1] + spread(), at[2] + 0.5 * spread()];
            VoxelBrush {
                center: center.map(|at| at * CELL),
                shape: VoxelBrushShape::Sphere {
                    radius: radius * CELL,
                },
                power: Some(1.0),
                scorch: None,
            }
        })
        .collect()
}

/// A body in the solver with the cells physics follows.
struct Held {
    solver: DynamicsSolver,
    bodies: VoxelBodies,
    id: VoxelBodyId,
    next: u64,
}

impl Held {
    fn new(mut solver: DynamicsSolver, body: VoxelBody) -> Self {
        solver.insert_voxel_body(input(BODY), &body).unwrap();
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(body);
        Self {
            solver,
            bodies,
            id,
            next: PIECES,
        }
    }

    fn decide(&mut self, brushes: &[VoxelBrush]) -> Option<VoxelBodyEdit> {
        let body = self.bodies.get_mut(self.id)?;
        body.set_pose(self.solver.voxel_body_pose(BODY).unwrap());
        let batch = VoxelBodyBatch {
            brushes,
            pieces: VoxelPieces::Split { rubble_below: 8 },
            ..Default::default()
        };
        self.bodies.edit(self.id, &batch)
    }

    fn apply(&mut self, edit: &VoxelBodyEdit) -> Vec<DynamicsBodyId> {
        let children: Vec<_> = (self.next..)
            .map(DynamicsBodyId)
            .take(edit.children.len())
            .collect();
        self.next += children.len() as u64;
        self.solver.edit_voxel_body(BODY, edit, &children).unwrap();
        children
    }
}

/// Nothing but a nudge that keeps the body from falling asleep.
fn awake() -> [DynamicsAction; 1] {
    [DynamicsAction::impulse(BODY, [0.0; 3])]
}

fn key(cell: LocalVoxelCoord) -> IVector {
    IVector::new(i64::from(cell.x), i64::from(cell.y), i64::from(cell.z))
}

fn keys(body: &VoxelBody) -> Vec<IVector> {
    body.solid().iter().map(key).collect()
}

/// Forty batches at fresh copies of each body: the solver's edit alone, the
/// decision before it, the step after it, and what building the whole
/// collider again with its mass would take instead.
fn edits() {
    println!("edits: decide | solver edit | next step | whole rebuild instead");
    for (name, dims) in SIZES {
        for fixed in [true, false] {
            for (hits, radius) in [(1, 2.5), (8, 2.5), (1, 8.0)] {
                let (mut decided, mut applied) = (Vec::new(), Vec::new());
                let (mut stepped, mut rebuilt) = (Vec::new(), Vec::new());
                let (mut cells, mut pieces) = (0, 0);
                let mut rng = Rng(7);
                for _ in 0..2 {
                    let mut held = Held::new(solver(), block(dims, fixed));
                    held.solver.step(TICK, 30, &[]).unwrap();
                    for shot in 0..40 {
                        let brushes = batch(&mut rng, dims, hits, radius);
                        let Some(edit) = timed(&mut decided, || held.decide(&brushes)) else {
                            decided.pop();
                            continue;
                        };
                        let children = timed(&mut applied, || held.apply(&edit));
                        cells += edit.vacated.len();
                        pieces += children.len();
                        timed(&mut stepped, || held.solver.step(TICK, 1, &[]).unwrap());
                        for child in children {
                            held.solver.remove_body(child);
                        }
                        if shot % 10 == 0 {
                            if let Some(body) = held.bodies.get(held.id) {
                                let keys = keys(body);
                                timed(&mut rebuilt, || {
                                    let shape = SharedShape::voxels(Vector::splat(CELL), &keys);
                                    (shape.mass_properties(DENSITY), shape)
                                });
                            }
                        }
                        if !held.solver.is_voxel_body(BODY) {
                            break;
                        }
                    }
                }
                println!(
                    "  {name} {}, {hits} x r{radius}: {} | {} | {} | {}  ({} edits, {:.0} cells each, {pieces} pieces)",
                    if fixed { "fixed" } else { "moving" },
                    shown(decided),
                    shown(applied.clone()),
                    shown(stepped),
                    shown(rebuilt),
                    applied.len(),
                    cells as f64 / applied.len() as f64,
                );
            }
        }
    }
}

/// One layer cut out of a block, so everything above it leaves as one piece.
fn pieces() {
    println!("pieces: solver edit that makes one | the piece's Voxels alone | its first step | its second");
    for dims in [
        [2, 4, 2],
        [10, 24, 10],
        [32, 34, 32],
        [64, 66, 64],
        [96, 114, 96],
    ] {
        let [x, y, z] = dims;
        let (mut applied, mut shape, mut first, mut second) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut count = 0;
        for _ in 0..if x < 64 { 30 } else { 5 } {
            let mut held = Held::new(solver(), block(dims, true));
            held.solver.step(TICK, 1, &[]).unwrap();
            let layer = |from: u32, to: u32| {
                LocalVoxelRegion::new(
                    LocalVoxelCoord::new(0, from, 0),
                    LocalVoxelCoord::new(x, to, z),
                )
                .iter()
                .collect::<Vec<_>>()
            };
            let plan = VoxelBodyPlan {
                destroyed: layer(1, 2),
                children: vec![layer(2, y)],
                ..Default::default()
            };
            let edit = held.bodies.commit(held.id, &plan).unwrap();
            timed(&mut applied, || held.apply(&edit));
            let keys = keys(held.bodies.get(edit.children[0].id).unwrap());
            count = keys.len();
            timed(&mut shape, || {
                SharedShape::voxels(Vector::splat(CELL), &keys)
            });
            timed(&mut first, || held.solver.step(TICK, 1, &[]).unwrap());
            timed(&mut second, || held.solver.step(TICK, 1, &[]).unwrap());
        }
        println!(
            "  {count} cells: {} | {} | {} | {}",
            shown(applied),
            shown(shape),
            shown(first),
            shown(second)
        );
    }
}

/// A body's grid origin such that its middle stands over the world's origin.
fn over_origin(dims: [u32; 3], y: f64) -> VoxelBodyPose {
    let [x, _, z] = dims.map(|cells| -0.5 * CELL * f64::from(cells));
    VoxelBodyPose::at(WorldPos::new(x, y, z))
}

/// Steps of bodies that lie on the scene and are kept awake, whole and shot
/// about, and of heaps of debris.
fn steps() {
    println!("steps, on the scene's floor and awake");
    for (name, dims) in SIZES {
        for shots in [0, 60] {
            let body = block(dims, false).with_pose(over_origin(dims, 0.0));
            let mut held = Held::new(solver(), body);
            let mut rng = Rng(3);
            for _ in 0..shots {
                let mut brushes = batch(&mut rng, dims, 1, 2.5);
                // On the face it lies on.
                let [x, y, _] = brushes[0].center;
                brushes[0].center = [x, 0.0, y.min(CELL * f64::from(dims[2]))];
                if let Some(edit) = held.decide(&brushes) {
                    for child in held.apply(&edit) {
                        held.solver.remove_body(child);
                    }
                }
            }
            held.solver.step(TICK, 30, &[]).unwrap();
            let mut times = Vec::new();
            for _ in 0..200 {
                timed(&mut times, || held.solver.step(TICK, 1, &awake()).unwrap());
            }
            println!("  {name}, {shots} craters under it: {}", shown(times));
        }
    }
    for (count, edge, across) in [
        (20, 4, 5),
        (100, 4, 5),
        (400, 4, 5),
        (1000, 4, 10),
        (2000, 4, 10),
        (100, 8, 5),
        (20, 16, 5),
    ] {
        let mut solver = solver();
        let mut rng = Rng(5);
        for at in 0..count {
            let size = f64::from(edge) * CELL * 1.3;
            let place = [at % across, at / (across * across), at / across % across]
                .map(|at| f64::from(at) * size);
            let pose = VoxelBodyPose::at(WorldPos::new(
                place[0] + 0.2 * rng.unit(),
                place[1] + 0.3,
                place[2] + 0.2 * rng.unit(),
            ));
            let id = DynamicsBodyId(PIECES + at as u64);
            solver
                .insert_voxel_body(input(id), &block([edge; 3], false).with_pose(pose))
                .unwrap();
        }
        let mut falling = Vec::new();
        let mut rest = None;
        for tick in 0..600 {
            timed(&mut falling, || solver.step(TICK, 1, &[]).unwrap());
            let awake = (0..count).any(|at| {
                !solver
                    .body(DynamicsBodyId(PIECES + at as u64))
                    .unwrap()
                    .sleeping
            });
            if !awake {
                rest = Some(tick);
                break;
            }
        }
        let mut asleep = Vec::new();
        for _ in 0..50 {
            timed(&mut asleep, || solver.step(TICK, 1, &[]).unwrap());
        }
        println!(
            "  heap of {count} pieces of {edge}^3: {} until rest at tick {rest:?}, then {}",
            shown(falling),
            shown(asleep)
        );
    }
}

/// Rays, and what water and wind add to a step.
fn queries() {
    println!("queries");
    for (bodies, dims) in [(1, [64, 32, 8]), (100, [8, 8, 8]), (1000, [8, 8, 8])] {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        for at in 0..bodies {
            let pose = VoxelBodyPose::at(WorldPos::new(
                f64::from(at % 10) * 3.0,
                f64::from(at / 10 % 10) * 3.0,
                f64::from(at / 100) * 3.0,
            ));
            let id = DynamicsBodyId(at as u64);
            solver
                .insert_voxel_body(input(id), &block(dims, false).with_pose(pose))
                .unwrap();
        }
        let mut rng = Rng(11);
        let (mut times, mut hits) = (Vec::new(), 0);
        for _ in 0..2000 {
            let mut at = || rng.unit() * 8.0;
            let (from, to) = ([at(), at(), -20.0], [at(), at(), 8.0]);
            let along = std::array::from_fn(|axis| to[axis] - from[axis]);
            let filter = DynamicsRayFilter::default();
            hits +=
                timed(&mut times, || solver.cast_ray(from, along, 100.0, filter)).is_some() as u32;
        }
        println!(
            "  ray past {bodies} bodies of {dims:?}: {} ({hits} of 2000 hit)",
            shown(times)
        );
    }
    for (name, dims) in SIZES {
        let mut row = Vec::new();
        for what in ["still air", "water", "wind"] {
            let mut solver = DynamicsSolver::new([0.0; 3]);
            solver
                .insert_voxel_body(input(BODY), &block(dims, false))
                .unwrap();
            match what {
                "water" => {
                    let water = DynamicsWaterPlane {
                        min: [-50.0; 2],
                        max: [50.0; 2],
                        surface: 0.5 * CELL * f64::from(dims[1]),
                        current: [0.0; 2],
                        density: 1000.0,
                        linear_drag: 1.0,
                        angular_drag: 1.0,
                    };
                    solver.set_water(vec![water], Some(&[BODY])).unwrap();
                }
                "wind" => {
                    let wind = DynamicsWind {
                        wind: [3.0, 0.0, 0.0],
                        drag: 1.0,
                    };
                    solver.set_body_wind(BODY, Some(wind)).unwrap();
                }
                _ => {}
            }
            let mut times = Vec::new();
            for _ in 0..50 {
                timed(&mut times, || solver.step(TICK, 1, &awake()).unwrap());
            }
            row.push(format!("{what} {}", shown(times)));
        }
        println!("  a step of {name} afloat: {}", row.join(" | "));
    }
}

/// Merge cells into boxes as the scene's chunks do: along X, then Y, then Z.
fn boxes_of(body: &VoxelBody) -> Vec<(Pose, SharedShape)> {
    let mut open: BTreeSet<[u32; 3]> = body
        .solid()
        .iter()
        .map(|cell| [cell.z, cell.y, cell.x])
        .collect();
    let mut boxes = Vec::new();
    while let Some(min) = open.first().copied() {
        let mut max = min;
        for axis in [2, 1, 0] {
            loop {
                let mut from = min;
                let mut to = max;
                from[axis] = max[axis] + 1;
                to[axis] = from[axis];
                let all = (from[0]..=to[0]).all(|z| {
                    (from[1]..=to[1]).all(|y| (from[2]..=to[2]).all(|x| open.contains(&[z, y, x])))
                });
                if !all {
                    break;
                }
                max[axis] += 1;
            }
        }
        for z in min[0]..=max[0] {
            for y in min[1]..=max[1] {
                for x in min[2]..=max[2] {
                    open.remove(&[z, y, x]);
                }
            }
        }
        let half = |axis: usize| 0.5 * CELL * f64::from(max[axis] + 1 - min[axis]);
        let middle = |axis: usize| 0.5 * CELL * f64::from(max[axis] + 1 + min[axis]);
        boxes.push((
            Pose::from_translation(Vector::new(middle(2), middle(1), middle(0))),
            SharedShape::cuboid(half(2), half(1), half(0)),
        ));
    }
    boxes
}

/// The same body as voxels and as a compound of merged boxes, dropped on one
/// box and in a scene's room, and slid over another voxel body.
fn boxes() {
    println!("the same cells as voxels and as merged boxes");
    for (name, dims) in &SIZES[..3] {
        for shots in [0, 20, 100] {
            let mut bodies = VoxelBodies::default();
            let id = bodies.insert(block(*dims, false));
            let mut rng = Rng(9);
            for _ in 0..shots {
                let brushes = batch(&mut rng, *dims, 1, 2.5);
                let batch = VoxelBodyBatch {
                    brushes: &brushes,
                    pieces: VoxelPieces::Split { rubble_below: 8 },
                    ..Default::default()
                };
                bodies.edit(id, &batch);
            }
            let body = bodies.get(id).unwrap();
            let keys = keys(body);
            let (mut merging, mut building) = (Vec::new(), [Vec::new(), Vec::new()]);
            let merged = timed(&mut merging, || boxes_of(body));
            let mut shapes = Vec::new();
            for _ in 0..5 {
                shapes = vec![
                    timed(&mut building[0], || {
                        SharedShape::voxels(Vector::splat(CELL), &keys)
                    }),
                    timed(&mut building[1], || SharedShape::compound(merged.clone())),
                ];
            }
            let mass = shapes[0].mass_properties(DENSITY);
            println!(
                "  {name}, {shots} shots, {} cells, {} boxes",
                keys.len(),
                merged.len()
            );
            // Only the cells on the outside can be the lowest.
            let hull: Vec<_> = body
                .solid()
                .iter()
                .filter(|cell| {
                    let at = cell.to_array();
                    let ends = |axis: usize, step: i64| {
                        let mut next = at.map(i64::from);
                        next[axis] += step;
                        u32::try_from(next[axis]).is_err()
                            || !body.solid().contains(LocalVoxelCoord::new(
                                next[0] as u32,
                                next[1] as u32,
                                next[2] as u32,
                            ))
                    };
                    (0..3).any(|axis| ends(axis, -1) || ends(axis, 1))
                })
                .map(key)
                .collect();
            for ((kind, shape), built) in ["voxels", "boxes"].into_iter().zip(&shapes).zip(building)
            {
                let slab = ColliderBuilder::cuboid(50.0, 1.0, 50.0);
                let slab = slab.translation(Vector::new(0.0, -1.0, 0.0));
                println!("    {kind}: made in {}", shown(built));
                println!(
                    "      dropped on one box: {}",
                    dropped(slab, shape, mass, &hull)
                );
                println!(
                    "      dropped in a room: {}",
                    dropped(room(), shape, mass, &hull)
                );
                println!("      slid over voxels: {}", slid(shape, mass));
            }
        }
    }
}

fn raw_world(
    floor: ColliderBuilder,
    shape: &SharedShape,
    mass: MassProperties,
    body: RigidBodyBuilder,
) -> (PhysicsWorld, RigidBodyHandle) {
    let mut world = PhysicsWorld {
        gravity: Vector::from(GRAVITY),
        ..PhysicsWorld::default()
    };
    world.integration_parameters.dt = TICK;
    world.insert_collider(floor, None);
    let collider = ColliderBuilder::new(shape.clone()).mass_properties(mass);
    let (handle, _) = world.insert(body, collider);
    (world, handle)
}

/// The scene's own shape for a room 33 metres wide and 12 high, a compound of
/// boxes 3 metres across.
fn room() -> ColliderBuilder {
    let mut boxes = Vec::new();
    let mut slab = |at: [f64; 3], half: [f64; 3]| {
        let shape = SharedShape::cuboid(half[0], half[1], half[2]);
        boxes.push((Pose::from_translation(Vector::from(at)), shape));
    };
    let along = |at: i32| 3.0 * f64::from(at) - 15.0;
    for a in 0..11 {
        for b in 0..11 {
            slab([along(a), -0.5, along(b)], [1.5, 0.5, 1.5]);
        }
        for up in 0..4 {
            let up = 1.5 + 3.0 * f64::from(up);
            for side in [-17.0, 17.0] {
                slab([along(a), up, side], [1.5, 1.5, 0.5]);
                slab([side, up, along(a)], [0.5, 1.5, 1.5]);
            }
        }
    }
    ColliderBuilder::compound(boxes)
}

/// Turned corner down from half a metre up, until it sleeps.
fn dropped(
    floor: ColliderBuilder,
    shape: &SharedShape,
    mass: MassProperties,
    cells: &[IVector],
) -> String {
    let turn = Vector::new(0.5, 0.2, 0.4);
    let body = RigidBodyBuilder::dynamic().rotation(turn);
    let lowest = |pose: &Pose| {
        let half = Vector::splat(0.5 * CELL);
        let up = pose.rotation.inverse() * Vector::Y;
        let reach = half.dot(up.abs());
        let along = cells.iter().map(|cell| {
            let centre = Vector::new(cell.x as f64, cell.y as f64, cell.z as f64) * CELL + half;
            centre.dot(up)
        });
        pose.translation.y + along.fold(f64::MAX, f64::min) - reach
    };
    let (mut world, handle) = raw_world(floor, shape, mass, body);
    let start = lowest(world.bodies[handle].position());
    world.bodies[handle].set_translation(Vector::new(0.0, 0.5 - start, 0.0), true);
    let (mut times, mut deepest, mut contacts) = (Vec::new(), 0.0_f64, 0);
    let mut rest = None;
    for tick in 0..900 {
        timed(&mut times, || world.step());
        for pair in world.contact_pairs_with(world.bodies[handle].colliders()[0]) {
            let points = pair.manifolds().iter().map(|it| it.points.len());
            contacts = contacts.max(points.sum::<usize>());
        }
        deepest = deepest.max(-lowest(world.bodies[handle].position()));
        if world.bodies[handle].is_sleeping() {
            rest = Some(tick);
            break;
        }
    }
    let left = -lowest(world.bodies[handle].position());
    // Falling and tumbling, before the long settling.
    times.truncate(times.len().min(120));
    format!(
        "{} a step, {contacts} contacts at most, {:.1} mm deep at worst and {:.1} at rest, asleep at {rest:?}",
        shown(times),
        deepest * 1e3,
        left * 1e3
    )
}

/// At 3 m/s without friction along a flat run of voxels: how much an even
/// floor's own seams slow it and lift it.
fn slid(shape: &SharedShape, mass: MassProperties) -> String {
    let run: Vec<_> = (-40..200)
        .flat_map(|x| (-40..80).map(move |z| IVector::new(x, -1, z)))
        .collect();
    let floor = ColliderBuilder::voxels(Vector::splat(CELL), &run).friction(0.0);
    let body = RigidBodyBuilder::dynamic()
        .translation(Vector::new(0.0131, 0.001, 0.0177))
        .linvel(Vector::new(3.0, 0.0, 0.3));
    let (mut world, handle) = raw_world(floor, shape, mass, body);
    let collider = world.bodies[handle].colliders()[0];
    world.colliders[collider].set_friction(0.0);
    let (mut times, mut lifted) = (Vec::new(), 0.0_f64);
    for _ in 0..180 {
        timed(&mut times, || world.step());
        lifted = lifted.max(world.bodies[handle].translation().y);
    }
    format!(
        "{} a step, {:.4} m/s left of 3, lifted {:.2} mm",
        shown(times),
        world.bodies[handle].linvel().x,
        lifted * 1e3
    )
}

fn main() {
    let only = std::env::args().nth(1);
    for (name, part) in [
        ("edits", edits as fn()),
        ("pieces", pieces),
        ("steps", steps),
        ("queries", queries),
        ("boxes", boxes),
    ] {
        if only.as_deref().is_none_or(|only| only == name) {
            part();
        }
    }
}
