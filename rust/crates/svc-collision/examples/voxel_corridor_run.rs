//! The hero sequence of the voxel bodies corridor, cut by the real edit and
//! dropped by the real solver, as the run every drawing path plays.
//!
//! `cargo run --release -p svc-collision --example voxel_corridor_run -- FILE`
//!
//! Writes one fixture [`Replay`]. The recording the fixture ships is this
//! example's: record it again after a change to the corridor or its shots.
//! In each tick the shots land on the scene as it stood, and then it steps.

use std::collections::BTreeMap;

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use svc_collision::{
    DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSolver, DynamicsVoxelBodyInput,
};
use svc_volume::{
    VacatedTo, VoxelBodies, VoxelBody, VoxelBodyBatch, VoxelBodyId, VoxelBodyPose, VoxelBrush,
    VoxelBrushShape, VoxelPieces, VoxelScorch,
};
use voxel_bodies_fixture::{
    corridor::{corridor, DENSITY},
    material::palette,
    replay::{Event, Replay, RUBBLE},
    shots::{first_hit, hero, Cue, Edit, BLAST_POWER, HERO_TICKS, SCORCH},
    staging::{drone_pose, panel_pose, Prop, CRATE, DRONE},
    CellBox, Grid, Impulse, Pose, STEPS_PER_SECOND, VOXEL_SIZE,
};

/// The two props' identities, above every voxel body's.
const CRATE_ID: DynamicsBodyId = DynamicsBodyId(1000);
const DRONE_ID: DynamicsBodyId = DynamicsBodyId(1001);

struct Actor {
    /// Its identity in the recording and the solver.
    id: u32,
    name: String,
    cells: VoxelBodyId,
    carried: bool,
}

struct Run {
    solver: DynamicsSolver,
    bodies: VoxelBodies,
    actors: Vec<Actor>,
    next: u32,
    resistances: Vec<(u16, f32)>,
    scorches: Vec<VoxelScorch>,
    /// Where everything stood when it was last recorded.
    last: BTreeMap<DynamicsBodyId, Pose>,
}

/// To a micrometre: finer than anything shows, and shorter to write.
fn written(pose: Pose) -> Pose {
    let round = |part: f64| (part * 1e6).round() / 1e6;
    Pose {
        translation: pose.translation.map(round),
        rotation: pose.rotation.map(round),
    }
}

fn placed(pose: Pose) -> VoxelBodyPose {
    let [x, y, z] = pose.translation;
    VoxelBodyPose {
        translation: WorldPos::new(x, y, z),
        rotation: pose.rotation,
    }
}

fn cells_of(body: &VoxelBody) -> Grid {
    let mut grid = Grid::filled(body.dims().to_array(), 0);
    for cell in body.solid().iter() {
        let slot = body.value(cell).material().expect("a solid cell").raw();
        grid.set(cell.to_array(), slot as u8);
    }
    grid
}

fn sphere(centre: [f64; 3], radius: f64, power: u8) -> VoxelBrush {
    VoxelBrush {
        center: centre.map(|at| at * VOXEL_SIZE),
        shape: VoxelBrushShape::Sphere {
            radius: radius * VOXEL_SIZE,
        },
        power: Some(power.into()),
        scorch: Some(SCORCH * VOXEL_SIZE),
    }
}

fn cut_box(part: &CellBox) -> VoxelBrush {
    let middle = |axis: usize| f64::from(part.max[axis] + part.min[axis]);
    let size = |axis: usize| f64::from(part.max[axis] - part.min[axis]);
    VoxelBrush {
        center: std::array::from_fn(|axis| middle(axis) * 0.5 * VOXEL_SIZE),
        shape: VoxelBrushShape::Box {
            half_extents: std::array::from_fn(|axis| size(axis) * 0.5 * VOXEL_SIZE),
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        power: Some(f32::MAX),
        scorch: None,
    }
}

impl Run {
    fn start() -> (Self, Vec<Event>) {
        let mut run = Self {
            solver: DynamicsSolver::new([0.0, -9.81, 0.0]),
            bodies: VoxelBodies::default(),
            actors: Vec::new(),
            next: 1,
            resistances: palette()
                .map(|(id, entry)| (id.into(), entry.resistance.into()))
                .collect(),
            scorches: palette()
                .filter(|(id, entry)| entry.scorched != *id)
                .map(|(id, entry)| VoxelScorch {
                    slot: id.into(),
                    variant: 0,
                    to_slot: entry.scorched.into(),
                    to_variant: 0,
                })
                .collect(),
            last: BTreeMap::new(),
        };
        let mut events = Vec::new();
        for part in corridor() {
            let values: Vec<_> = part
                .grid
                .cells
                .iter()
                .map(|&byte| match byte {
                    0 => VoxelValue::EMPTY,
                    slot => VoxelValue::solid_raw(slot.into()),
                })
                .collect();
            let [x, y, z] = part.grid.dims;
            let dims = ChunkDims::new(x, y, z).unwrap();
            let body = VoxelBody::new(dims, VOXEL_SIZE, &values).unwrap();
            let held: Vec<_> = body
                .solid()
                .iter()
                .filter(|cell| {
                    let cell = cell.to_array();
                    part.anchors.iter().any(|anchor| anchor.contains(cell))
                })
                .collect();
            let pose = if part.carried {
                panel_pose(0)
            } else {
                Pose::at(part.origin.map(|edge| f64::from(edge) * VOXEL_SIZE))
            };
            let body = body.with_support(held).with_pose(placed(pose));
            let id = run.next;
            run.next += 1;
            let solver_id = DynamicsBodyId(id.into());
            // The hall is large and never moves; the rest may fly.
            let input = DynamicsVoxelBodyInput {
                continuous_collision: id > 1,
                ..DynamicsVoxelBodyInput::new(solver_id, DENSITY)
            };
            run.solver.insert_voxel_body(input, &body).unwrap();
            if part.carried {
                let placement = (pose.translation, pose.rotation);
                run.solver
                    .set_body_kinematic(solver_id, Some(placement))
                    .unwrap();
            }
            run.actors.push(Actor {
                id,
                name: part.name.to_owned(),
                cells: run.bodies.insert(body),
                carried: part.carried,
            });
            run.last.insert(solver_id, written(pose));
            events.push(Event::Create {
                body: id,
                name: part.name.to_owned(),
                grid: part.grid,
                pose: written(pose),
                fixed: !part.anchors.is_empty(),
                parent: None,
            });
        }
        for (id, prop) in [(CRATE_ID, CRATE), (DRONE_ID, DRONE)] {
            run.prop(id, &prop);
            let pose = Pose::at(prop.position);
            run.last.insert(id, written(pose));
            events.push(Event::MoveProp {
                name: prop.name.to_owned(),
                pose: written(pose),
            });
        }
        run.solver
            .set_body_kinematic(DRONE_ID, Some((DRONE.position, [0.0, 0.0, 0.0, 1.0])))
            .unwrap();
        (run, events)
    }

    fn prop(&mut self, id: DynamicsBodyId, prop: &Prop) {
        let volume: f64 = prop.half_extents.iter().map(|half| 2.0 * half).product();
        let behaviour = DynamicsVoxelBodyInput::new(id, prop.density);
        self.solver
            .insert_body(DynamicsBodyInput {
                id,
                translation: prop.position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                shape: DynamicsShape::Cuboid {
                    half_extents: prop.half_extents,
                },
                mass: volume * prop.density,
                mass_properties: None,
                linear_velocity: [0.0; 3],
                angular_velocity: [0.0; 3],
                locked_translation_axes: [false; 3],
                locked_rotation_axes: [false; 3],
                linear_damping: 0.0,
                angular_damping: 0.0,
                gravity_scale: 1.0,
                friction: behaviour.friction,
                restitution: 0.0,
                collision_groups: behaviour.collision_groups,
                collision_mask: behaviour.collision_mask,
                enabled: true,
                sleeping: false,
                continuous_collision: true,
                sleep: Default::default(),
            })
            .unwrap();
    }

    fn pose(&self, id: DynamicsBodyId) -> Pose {
        let body = self.solver.body(id).unwrap();
        Pose {
            translation: body.translation,
            rotation: body.rotation,
        }
    }

    /// Every cue of a tick against the scene as the tick began, one batch a
    /// body.
    fn fire(&mut self, cues: &[Cue], events: &mut Vec<Event>) {
        let mut hits: BTreeMap<usize, (Vec<VoxelBrush>, Option<Impulse>)> = BTreeMap::new();
        for cue in cues {
            match cue {
                Cue::Shot(shot) => {
                    let nearest = self
                        .actors
                        .iter()
                        .enumerate()
                        .filter_map(|(at, actor)| {
                            let pose = self.pose(DynamicsBodyId(actor.id.into()));
                            let origin = pose
                                .local(shot.origin.map(|edge| edge * VOXEL_SIZE))
                                .map(|edge| edge / VOXEL_SIZE);
                            let along = pose.local_direction(shot.direction);
                            let grid = cells_of(self.bodies.get(actor.cells)?);
                            let (_, distance) = first_hit(&grid, origin, along)?;
                            let deep = distance + shot.bite();
                            let centre =
                                std::array::from_fn(|axis| origin[axis] + along[axis] * deep);
                            Some((at, distance, centre))
                        })
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    if let Some((at, _, centre)) = nearest {
                        let hit = hits.entry(at).or_default();
                        hit.0.push(sphere(centre, shot.radius, shot.power));
                    }
                }
                Cue::Charge(charge) => {
                    let mut actors = self.actors.iter();
                    let at = actors.position(|actor| actor.name == charge.body);
                    let hit = hits.entry(at.expect("a charge names a body")).or_default();
                    if let Some(cut) = charge.cut {
                        hit.0.push(sphere(cut.centre, cut.radius, BLAST_POWER));
                    }
                    hit.0.extend(charge.boxes.iter().map(cut_box));
                    hit.1 = charge.impulse;
                }
            }
        }
        let mut gone = Vec::new();
        for (at, (brushes, impulse)) in hits {
            if self.hit(at, &brushes, impulse, events) {
                gone.push(at);
            }
        }
        for at in gone.into_iter().rev() {
            self.actors.remove(at);
        }
    }

    /// One batch on one body. Returns whether nothing of it is left.
    fn hit(
        &mut self,
        at: usize,
        brushes: &[VoxelBrush],
        impulse: Option<Impulse>,
        events: &mut Vec<Event>,
    ) -> bool {
        let Actor {
            id,
            ref name,
            cells,
            ..
        } = self.actors[at];
        let name = name.clone();
        let solver_id = DynamicsBodyId(id.into());
        let before = self.pose(solver_id);
        self.bodies
            .get_mut(cells)
            .expect("a live body")
            .set_pose(placed(before));
        let batch = VoxelBodyBatch {
            brushes,
            resistances: &self.resistances,
            scorches: &self.scorches,
            shatters: &[],
            jolts: &[],
            pieces: VoxelPieces::Split {
                rubble_below: RUBBLE as u32,
            },
            cells: &[],
        };
        let Some(edit) = self.bodies.edit(cells, &batch) else {
            return false;
        };
        let children: Vec<_> = edit
            .children
            .iter()
            .map(|_| {
                self.next += 1;
                self.next - 1
            })
            .collect();
        let solver_children: Vec<_> = children
            .iter()
            .map(|&child| DynamicsBodyId(child.into()))
            .collect();
        self.solver
            .edit_voxel_body(solver_id, &edit, &solver_children)
            .unwrap();
        if let Some(impulse) = impulse {
            // On the piece that came free, at a point of the parent's cells.
            self.solver
                .apply_impulse_at_point(
                    *solver_children.first().unwrap_or(&solver_id),
                    before.point(impulse.point.map(|edge| edge * VOXEL_SIZE)),
                    impulse.newton_seconds,
                )
                .unwrap();
        }

        let [x, y, _] = edit.dims.to_array();
        let index = |cell: LocalVoxelCoord| cell.x + x * (cell.y + y * cell.z);
        let rubble = edit
            .vacated
            .iter()
            .filter(|cell| matches!(cell.to, VacatedTo::Rubble(_)));
        events.push(Event::Edit {
            body: id,
            rubble: rubble.count() as u32,
            edit: Edit {
                removed: edit.vacated.iter().map(|cell| index(cell.cell)).collect(),
                painted: edit
                    .repainted
                    .iter()
                    .map(|cell| {
                        let slot = cell.after.material().expect("a painted cell").raw();
                        (index(cell.cell), slot as u8)
                    })
                    .collect(),
            },
        });
        if edit.after.is_none() {
            events.push(Event::Destroy { body: id });
            self.last.remove(&solver_id);
        } else if edit.freed() {
            events.push(Event::Freed { body: id });
        }
        for (child, id) in edit.children.iter().zip(children) {
            let solver_id = DynamicsBodyId(id.into());
            let pose = written(self.pose(solver_id));
            let name = format!("{name} piece");
            events.push(Event::Create {
                body: id,
                name: name.clone(),
                grid: cells_of(self.bodies.get(child.id).unwrap()),
                pose,
                fixed: false,
                parent: Some((self.actors[at].id, child.offset.to_array())),
            });
            self.last.insert(solver_id, pose);
            self.actors.push(Actor {
                id,
                name,
                cells: child.id,
                carried: false,
            });
        }
        edit.after.is_none()
    }

    fn step(&mut self, tick: u32, events: &mut Vec<Event>) {
        let mut moves = vec![(DRONE_ID, drone_pose(tick))];
        let carried = self.actors.iter().filter(|actor| actor.carried);
        moves.extend(carried.map(|actor| (DynamicsBodyId(actor.id.into()), panel_pose(tick))));
        for (id, pose) in moves {
            self.solver
                .set_body_kinematic(id, Some((pose.translation, pose.rotation)))
                .unwrap();
        }
        self.solver
            .step(1.0 / f64::from(STEPS_PER_SECOND), 1, &[])
            .unwrap();
        let ids: Vec<_> = self.last.keys().copied().collect();
        for id in ids {
            let pose = written(self.pose(id));
            if self.last.insert(id, pose) == Some(pose) {
                continue;
            }
            let prop = [(CRATE_ID, CRATE), (DRONE_ID, DRONE)]
                .into_iter()
                .find(|(prop, _)| *prop == id);
            events.push(match prop {
                Some((_, prop)) => Event::MoveProp {
                    name: prop.name.to_owned(),
                    pose,
                },
                None => Event::Move {
                    body: id.0 as u32,
                    pose,
                },
            });
        }
    }
}

fn main() {
    let path = std::env::args().nth(1).expect("a file to write");
    let (mut run, first) = Run::start();
    let cues = hero();
    let mut ticks = vec![first];
    for tick in 1..HERO_TICKS {
        let now: Vec<_> = cues
            .iter()
            .filter(|(at, _)| *at == tick)
            .map(|(_, cue)| *cue)
            .collect();
        let mut events = Vec::new();
        run.fire(&now, &mut events);
        for event in &events {
            match event {
                Event::Edit { body, edit, rubble } => println!(
                    "tick {tick}: body {body} loses {} cells, {rubble} as rubble",
                    edit.removed.len()
                ),
                Event::Create { body, name, .. } => println!("tick {tick}: {name} is body {body}"),
                Event::Freed { body } => println!("tick {tick}: body {body} is free"),
                Event::Destroy { body } => println!("tick {tick}: body {body} is gone"),
                Event::Move { .. } | Event::MoveProp { .. } => {}
            }
        }
        run.step(tick, &mut events);
        ticks.push(events);
        if tick % 30 == 0 && tick >= 330 {
            for actor in &run.actors {
                let body = run.solver.body(DynamicsBodyId(actor.id.into())).unwrap();
                let speed = body.linear_velocity.iter().map(|v| v * v).sum::<f64>();
                if speed > 0.0 || body.sleeping {
                    println!(
                        "tick {tick}: {} at {:.2?} m, {:.2} m/s{}",
                        actor.name,
                        body.translation,
                        speed.sqrt(),
                        if body.sleeping { ", asleep" } else { "" }
                    );
                }
            }
        }
    }
    let replay = Replay {
        voxel_size: VOXEL_SIZE,
        steps_per_second: STEPS_PER_SECOND,
        ticks,
    };
    std::fs::write(&path, serde_json::to_vec(&replay).unwrap()).unwrap();
}
