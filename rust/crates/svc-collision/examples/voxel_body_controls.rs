//! The voxel bodies pillar and door, cut by the real edit and dropped by the
//! real solver, as runs any drawing path can play.
//!
//! `cargo run --release -p svc-collision --example voxel_body_controls -- <directory>`
//!
//! Writes `pillar.json` and `door.json`, each a fixture [`Replay`] from the
//! whole block to rest, and prints where everything stood and what touched
//! what. Tick 0 is the scene as it stands; the cut and the push land in tick 1.

use std::collections::BTreeMap;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use svc_collision::{
    CollisionProjection, DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSolver,
    DynamicsVoxelBodyInput,
};
use svc_spatial::VoxelWorld;
use svc_volume::{
    VacatedTo, VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBrush, VoxelBrushShape, VoxelChunk,
    VoxelPieces,
};
use voxel_bodies_fixture::controls::{StructuralControl, CONTROLS, CONTROL_TICKS, PILLAR};
use voxel_bodies_fixture::replay::{Event, Replay};
use voxel_bodies_fixture::shots::Edit;
use voxel_bodies_fixture::{Grid, Pose, STEPS_PER_SECOND, VOXEL_SIZE};

/// Rest is looked for this long.
const MOST_TICKS: u32 = 600;
/// The ordinary body the pillar's top lands on: its half edge, centre and mass.
const BOX: (f64, [f64; 3], f64) = (0.25, [2.2, 0.25, 0.6], 50.0);
const BOX_ID: DynamicsBodyId = DynamicsBodyId(100);
/// The block keeps this identity; the pieces take the ones after it.
const BLOCK: DynamicsBodyId = DynamicsBodyId(1);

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
    for z in -1..1 {
        for x in -1..1 {
            world.insert(ChunkCoord::new(x, -1, z), chunk.clone());
        }
    }
    CollisionProjection::build(&world)
}

/// The control's one batch: its boxes and its sphere, with power to spare.
fn brushes(control: &StructuralControl) -> Vec<VoxelBrush> {
    let brush = |center: [f64; 3], shape| VoxelBrush {
        center,
        shape,
        power: Some(f32::MAX),
        scorch: None,
    };
    let boxes = control.removed_boxes.iter().map(|part| {
        let edge = |axis: usize, sign: f64| {
            0.5 * VOXEL_SIZE * (f64::from(part.max[axis]) + sign * f64::from(part.min[axis]))
        };
        brush(
            std::array::from_fn(|axis| edge(axis, 1.0)),
            VoxelBrushShape::Box {
                half_extents: std::array::from_fn(|axis| edge(axis, -1.0)),
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
        )
    });
    let sphere = brush(
        control.cut.centre.map(|at| at * VOXEL_SIZE),
        VoxelBrushShape::Sphere {
            radius: control.cut.radius * VOXEL_SIZE,
        },
    );
    boxes.chain([sphere]).collect()
}

fn pose(solver: &DynamicsSolver, id: DynamicsBodyId) -> Pose {
    let body = solver.body(id).unwrap();
    Pose {
        translation: body.translation,
        rotation: body.rotation,
    }
}

fn grid(body: &VoxelBody) -> Grid {
    let mut grid = Grid::filled(body.dims().to_array(), 0);
    for cell in body.solid().iter() {
        grid.set(cell.to_array(), 1);
    }
    grid
}

/// What touched what: the first and last tick, and the hardest one with its
/// impulse in newton-seconds.
type Touches = BTreeMap<(String, String), (u32, u32, u32, f64)>;

fn run(control: &StructuralControl) -> Replay {
    let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
    solver.bind_environment(&floor());
    let whole = control.grid();
    let values = vec![VoxelValue::solid_raw(control.material.into()); whole.cells.len()];
    let [x, y, z] = control.dims;
    let body = VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), VOXEL_SIZE, &values).unwrap();
    let anchors: Vec<_> = body
        .solid()
        .iter()
        .filter(|cell| control.is_anchor(cell.to_array()))
        .collect();
    let body = body.with_support(anchors);
    let input = DynamicsVoxelBodyInput::new(BLOCK, control.density);
    solver.insert_voxel_body(input, &body).unwrap();
    let mut bodies = VoxelBodies::default();
    let block = bodies.insert(body);

    let mut names = BTreeMap::from([(BLOCK, control.name.to_owned())]);
    let mut first = vec![Event::Create {
        body: BLOCK.0 as u32,
        name: control.name.to_owned(),
        grid: whole,
        pose: pose(&solver, BLOCK),
        fixed: true,
        parent: None,
    }];
    if control.name == PILLAR.name {
        let (half, centre, mass) = BOX;
        solver
            .insert_body(DynamicsBodyInput {
                id: BOX_ID,
                translation: centre,
                rotation: [0.0, 0.0, 0.0, 1.0],
                shape: DynamicsShape::Cuboid {
                    half_extents: [half; 3],
                },
                mass,
                mass_properties: None,
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                locked_translation_axes: [false; 3],
                locked_rotation_axes: [false; 3],
                linear_damping: 0.0,
                angular_damping: 0.0,
                gravity_scale: 1.0,
                friction: input.friction,
                restitution: input.restitution,
                collision_groups: input.collision_groups,
                collision_mask: input.collision_mask,
                enabled: true,
                sleeping: false,
                continuous_collision: false,
                sleep: Default::default(),
            })
            .unwrap();
        names.insert(BOX_ID, "box".to_owned());
        first.push(Event::MoveProp {
            name: "box".to_owned(),
            pose: pose(&solver, BOX_ID),
        });
    }

    // The cut, and the push on what it freed.
    let brushes = brushes(control);
    let batch = VoxelBodyBatch {
        brushes: &brushes,
        pieces: VoxelPieces::Split { rubble_below: 1 },
        ..Default::default()
    };
    let edit = bodies.edit(block, &batch).unwrap();
    let children: Vec<_> = (0..edit.children.len() as u64)
        .map(|child| DynamicsBodyId(BLOCK.0 + 1 + child))
        .collect();
    solver.edit_voxel_body(BLOCK, &edit, &children).unwrap();
    let free = *children.first().unwrap_or(&BLOCK);
    solver
        .apply_impulse_at_point(
            free,
            control.impulse.point.map(|at| at * VOXEL_SIZE),
            control.impulse.newton_seconds,
        )
        .unwrap();
    let index = |cell: LocalVoxelCoord| cell.x + x * (cell.y + y * cell.z);
    let mut cut = vec![Event::Edit {
        body: BLOCK.0 as u32,
        edit: Edit {
            removed: edit.vacated.iter().map(|cell| index(cell.cell)).collect(),
            painted: Vec::new(),
        },
        rubble: edit
            .vacated
            .iter()
            .filter(|cell| matches!(cell.to, VacatedTo::Rubble(_)))
            .count() as u32,
    }];
    if edit.freed() {
        cut.push(Event::Freed {
            body: BLOCK.0 as u32,
        });
    }
    for (child, &id) in edit.children.iter().zip(&children) {
        let name = format!("{} piece", control.name);
        cut.push(Event::Create {
            body: id.0 as u32,
            name: name.clone(),
            grid: grid(bodies.get(child.id).unwrap()),
            pose: pose(&solver, id),
            fixed: false,
            parent: Some((BLOCK.0 as u32, child.offset.to_array())),
        });
        names.insert(id, name);
    }

    println!("{}", control.name);
    let mut ticks = vec![first];
    let mut last: BTreeMap<_, _> = names.keys().map(|&id| (id, pose(&solver, id))).collect();
    let mut touches = Touches::new();
    let mut rest = None;
    for tick in 1..=MOST_TICKS {
        solver
            .step(1.0 / f64::from(STEPS_PER_SECOND), 1, &[])
            .unwrap();
        let mut events = if tick == 1 {
            std::mem::take(&mut cut)
        } else {
            Vec::new()
        };
        for (&id, name) in &names {
            let now = pose(&solver, id);
            if last.insert(id, now) == Some(now) {
                continue;
            }
            events.push(if id == BOX_ID {
                Event::MoveProp {
                    name: name.clone(),
                    pose: now,
                }
            } else {
                Event::Move {
                    body: id.0 as u32,
                    pose: now,
                }
            });
        }
        ticks.push(events);
        for contact in solver.contacts() {
            let name = |id| names[&id].clone();
            let mut pair = [
                name(contact.first),
                contact.second.map_or("floor".to_owned(), name),
            ];
            pair.sort();
            let [a, b] = pair;
            let touch = touches.entry((a, b)).or_insert((tick, tick, tick, 0.0));
            touch.1 = tick;
            if contact.impulse_magnitude > touch.3 {
                (touch.2, touch.3) = (tick, contact.impulse_magnitude);
            }
        }
        let asleep = names.keys().all(|&id| {
            let body = solver.body(id).unwrap();
            body.sleeping || id == BLOCK && !edit.freed()
        });
        if asleep && rest.is_none() {
            rest = Some(tick);
        }
        let now = tick % 30 == 0 && tick <= CONTROL_TICKS;
        if now || rest == Some(tick) {
            for (&id, name) in &names {
                let body = solver.body(id).unwrap();
                println!(
                    "  tick {tick:3} {name:13} at {:?} turned {:?} moving {:.4} m/s{}",
                    body.translation.map(|at| (at * 1e4).round() / 1e4),
                    body.rotation.map(|at| (at * 1e4).round() / 1e4),
                    body.linear_velocity
                        .iter()
                        .map(|v| v * v)
                        .sum::<f64>()
                        .sqrt(),
                    if body.sleeping { ", asleep" } else { "" },
                );
            }
        }
        if rest.is_some() && tick >= CONTROL_TICKS {
            break;
        }
    }
    for ((a, b), (from, to, hardest, impulse)) in &touches {
        println!("  {a} on {b}: ticks {from} to {to}, hardest {impulse:.0} N s at tick {hardest}");
    }
    println!("  at rest from tick {rest:?}");
    Replay {
        voxel_size: VOXEL_SIZE,
        steps_per_second: STEPS_PER_SECOND,
        ticks,
    }
}

fn main() {
    let directory = std::env::args().nth(1).map(std::path::PathBuf::from);
    for control in CONTROLS {
        let replay = run(&control);
        if let Some(directory) = &directory {
            let path = directory.join(format!("{}.json", control.name));
            std::fs::write(&path, serde_json::to_vec(&replay).unwrap()).unwrap();
            println!("  {}", path.display());
        }
    }
}
