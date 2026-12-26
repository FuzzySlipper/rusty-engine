//! Voxel bodies in the solver: the campaign's pillar and door shot apart and
//! left to fall, and the edits, motion and queries around them.

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec, WorldPos};
use core_voxel::VoxelValue;
use parry3d_f64::math::{Pose, Rotation, Vector};
use svc_collision::{
    CollisionProjection, DynamicsAction, DynamicsBodyId, DynamicsBodyInput, DynamicsJoint,
    DynamicsJointFrame, DynamicsJointLimit, DynamicsRayFilter, DynamicsShape, DynamicsSleep,
    DynamicsSolver, DynamicsTether, DynamicsTetherEndpoint, DynamicsVoxelBodyInput,
    DynamicsVoxelWeight, DynamicsWaterPlane, DynamicsWind,
};
use svc_spatial::VoxelWorld;
use svc_volume::{
    VoxelBodies, VoxelBody, VoxelBodyEdit, VoxelBodyId, VoxelBodyKind, VoxelBodyPlan,
    VoxelBodyPose, VoxelChunk,
};
use voxel_bodies_fixture::controls::{StructuralControl, CONTROL_TICKS, DOOR, PILLAR};
use voxel_bodies_fixture::VOXEL_SIZE;

const TICK: f64 = 1.0 / 60.0;
const GRAVITY: [f64; 3] = [0.0, -9.81, 0.0];
const STONE: VoxelValue = VoxelValue::solid_raw(1);
const BRICK: VoxelValue = VoxelValue::solid_raw(2);
const WOOD: VoxelValue = VoxelValue::solid_raw(3);
const CHAR: VoxelValue = VoxelValue::solid_raw(4);
const WATER: DynamicsWaterPlane = DynamicsWaterPlane {
    min: [-50.0; 2],
    max: [50.0; 2],
    surface: 0.0,
    current: [0.0; 2],
    density: 1000.0,
    linear_drag: 2.0,
    angular_drag: 2.0,
};
const BODY: DynamicsBodyId = DynamicsBodyId(1);
const PIECE: DynamicsBodyId = DynamicsBodyId(2);
const OTHER: DynamicsBodyId = DynamicsBodyId(3);

fn l(x: u32, y: u32, z: u32) -> LocalVoxelCoord {
    LocalVoxelCoord::new(x, y, z)
}

/// A solid block of the campaign's voxels at `pose`.
fn block(dims: [u32; 3], pose: VoxelBodyPose) -> VoxelBody {
    block_of(VOXEL_SIZE, dims, pose)
}

fn block_of(cell_size: f64, dims: [u32; 3], pose: VoxelBodyPose) -> VoxelBody {
    let [x, y, z] = dims;
    let values = vec![STONE; (x * y * z) as usize];
    VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), cell_size, &values)
        .unwrap()
        .with_pose(pose)
}

fn at(x: f64, y: f64, z: f64) -> VoxelBodyPose {
    VoxelBodyPose::at(WorldPos::new(x, y, z))
}

fn control(control: &StructuralControl, pose: VoxelBodyPose) -> VoxelBody {
    let body = block(control.dims, pose);
    let anchors: Vec<_> = body
        .solid()
        .iter()
        .filter(|cell| control.is_anchor(cell.to_array()))
        .collect();
    body.with_support(anchors)
}

/// One body and its pieces, as the service that edits them holds them.
struct Edited {
    bodies: VoxelBodies,
    id: VoxelBodyId,
}

impl Edited {
    fn insert(solver: &mut DynamicsSolver, input: DynamicsVoxelBodyInput, body: VoxelBody) -> Self {
        assert_eq!(solver.insert_voxel_body(input, &body), Ok(None));
        let mut bodies = VoxelBodies::default();
        let id = bodies.insert(body);
        Self { bodies, id }
    }

    fn body(&self) -> &VoxelBody {
        self.bodies.get(self.id).unwrap()
    }

    /// Destroy the cells `remove` names and let the pieces beside the first
    /// come loose as `PIECE`, `OTHER` and so on.
    fn cut(
        &mut self,
        solver: &mut DynamicsSolver,
        remove: impl Fn([u32; 3]) -> bool,
    ) -> VoxelBodyEdit {
        let body = self.body();
        let (destroyed, left): (Vec<_>, Vec<_>) = body
            .solid()
            .iter()
            .partition(|cell| remove(cell.to_array()));
        let mut pieces = pieces(left);
        // What holds on keeps the identity, or else the largest.
        let keeps = pieces
            .iter()
            .enumerate()
            .max_by_key(|(index, piece)| {
                let held = piece.iter().any(|cell| body.support().contains(*cell));
                (held, piece.len(), usize::MAX - index)
            })
            .map(|(index, _)| index);
        if let Some(keeps) = keeps {
            pieces.remove(keeps);
        }
        let plan = VoxelBodyPlan {
            destroyed,
            children: pieces,
            ..Default::default()
        };
        let body = self.bodies.get_mut(self.id).unwrap();
        body.set_pose(solver.voxel_body_pose(BODY).unwrap());
        let edit = self.bodies.commit(self.id, &plan).unwrap();
        let children: Vec<_> = (0..edit.children.len() as u64)
            .map(|child| DynamicsBodyId(PIECE.0 + child))
            .collect();
        solver.edit_voxel_body(BODY, &edit, &children).unwrap();
        edit
    }
}

/// The six-connected pieces of `cells`, in the order of their first cells.
fn pieces(mut cells: Vec<LocalVoxelCoord>) -> Vec<Vec<LocalVoxelCoord>> {
    let mut pieces = Vec::new();
    while !cells.is_empty() {
        let mut piece = vec![cells.remove(0)];
        let mut next = 0;
        while next < piece.len() {
            let from = piece[next].to_array();
            next += 1;
            cells.retain(|cell| {
                let apart: u32 = cell
                    .to_array()
                    .iter()
                    .zip(from)
                    .map(|(a, b)| a.abs_diff(b))
                    .sum();
                if apart == 1 {
                    piece.push(*cell);
                }
                apart != 1
            });
        }
        pieces.push(piece);
    }
    pieces
}

/// A floor of ordinary scene voxels with its top at y = 0.
fn floor() -> CollisionProjection {
    floor_of(1.0, |_, _| false)
}

/// Four by four chunks of floor, with a second cell below the first where
/// `under` says: the scene merges such a floor into many boxes.
fn floor_of(cell_size: f64, under: impl Fn(u32, u32) -> bool) -> CollisionProjection {
    let dims = ChunkDims::cubic(16).unwrap();
    let grid = VoxelGridSpec::new(GridId::new(0), cell_size, dims).unwrap();
    let mut world = VoxelWorld::new(grid);
    let mut chunk = VoxelChunk::new(GridId::new(0), dims);
    for z in 0..16 {
        for x in 0..16 {
            chunk.set(l(x, 15, z), STONE).unwrap();
            if under(x, z) {
                chunk.set(l(x, 14, z), STONE).unwrap();
            }
        }
    }
    for z in -2..2 {
        for x in -2..2 {
            world.insert(ChunkCoord::new(x, -1, z), chunk.clone());
        }
    }
    CollisionProjection::build(&world)
}

fn world() -> DynamicsSolver {
    let mut solver = DynamicsSolver::new(GRAVITY);
    solver.bind_environment(&floor());
    solver
}

fn solid_body(id: DynamicsBodyId, shape: DynamicsShape, at: [f64; 3]) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id,
        translation: at,
        rotation: [0.0, 0.0, 0.0, 1.0],
        shape,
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
        sleeping: false,
        continuous_collision: false,
        sleep: Default::default(),
    }
}

fn step(solver: &mut DynamicsSolver, ticks: u32) {
    for _ in 0..ticks {
        solver.step(TICK, 1, &[]).unwrap();
    }
}

fn contact(solver: &DynamicsSolver, first: DynamicsBodyId, second: Option<DynamicsBodyId>) -> bool {
    solver
        .contacts()
        .iter()
        .any(|contact| contact.first == first && contact.second == second)
}

/// The mass, centre and inertia about it of a body's cells, in its frame,
/// summed one cell at a time.
fn weigh(body: &VoxelBody, density: f64) -> (f64, [f64; 3], [[f64; 3]; 3]) {
    let edge = body.cell_size();
    let cell = density * edge.powi(3);
    let count = f64::from(body.solid().count());
    let mut centre = [0.0; 3];
    for at in body.solid().iter() {
        for (centre, at) in centre.iter_mut().zip(body.cell_center(at)) {
            *centre += at / count;
        }
    }
    let mut inertia = [[0.0; 3]; 3];
    for at in body.solid().iter() {
        let at = body.cell_center(at);
        let r: [f64; 3] = std::array::from_fn(|axis| at[axis] - centre[axis]);
        let squared: f64 = r.iter().map(|r| r * r).sum();
        for (row, line) in inertia.iter_mut().enumerate() {
            for (column, entry) in line.iter_mut().enumerate() {
                *entry -= cell * r[row] * r[column];
                if row == column {
                    *entry += cell * (squared + edge * edge / 6.0);
                }
            }
        }
    }
    (cell * count, centre, inertia)
}

fn close(a: [f64; 3], b: [f64; 3], within: f64) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < within)
}

fn world_of(body: &VoxelBody, local: [f64; 3]) -> [f64; 3] {
    let at = body.pose().to_world(local);
    [at.x, at.y, at.z]
}

#[test]
fn a_severed_pillar_top_falls_on_a_box_and_everything_comes_to_rest() {
    let run = || {
        let mut solver = world();
        let input = DynamicsVoxelBodyInput::new(BODY, PILLAR.density);
        let body = control(&PILLAR, at(0.0, 0.0, 0.0));
        let mut pillar = Edited::insert(&mut solver, input, body);
        let box_at = [2.2, 0.25, 0.6];
        let shape = DynamicsShape::Cuboid {
            half_extents: [0.25; 3],
        };
        solver
            .insert_body(solid_body(OTHER, shape, box_at))
            .unwrap();
        step(&mut solver, 60);
        assert_eq!(
            solver.body(BODY).unwrap().translation,
            [0.0; 3],
            "held by its foot"
        );
        assert!(solver.body(OTHER).unwrap().sleeping);

        let edit = pillar.cut(&mut solver, |cell| PILLAR.removes(cell));
        assert_eq!((edit.children.len(), edit.freed()), (1, false));
        solver
            .apply_impulse_at_point(
                PIECE,
                PILLAR.impulse.point.map(|at| at * VOXEL_SIZE),
                PILLAR.impulse.newton_seconds,
            )
            .unwrap();
        // 720 cells of 0.125 m at 1000 kg/m3.
        let mass = 720.0 * VOXEL_SIZE.powi(3) * PILLAR.density;
        let pushed = solver.body(PIECE).unwrap();
        let speed = PILLAR.impulse.newton_seconds[0] / mass;
        assert!((pushed.linear_velocity[0] - speed).abs() < 1e-9);
        assert!(pushed.angular_velocity[2] < -0.1, "hit above its middle");

        let (mut hit_stump, mut hit_box) = (false, false);
        for _ in 0..CONTROL_TICKS {
            step(&mut solver, 1);
            hit_stump |= contact(&solver, BODY, Some(PIECE));
            hit_box |= contact(&solver, PIECE, Some(OTHER)) || contact(&solver, OTHER, Some(PIECE));
        }
        assert!(hit_stump && hit_box);
        assert!(contact(&solver, PIECE, None), "on the floor");
        let recorded = solver.body(PIECE).unwrap();
        step(&mut solver, 120);
        let (piece, knocked) = (solver.body(PIECE).unwrap(), solver.body(OTHER).unwrap());
        assert!(piece.sleeping && knocked.sleeping);
        assert!(knocked.translation[0] > box_at[0] + 0.2, "{knocked:?}");
        assert_eq!(solver.body(BODY).unwrap().translation, [0.0; 3]);
        // No cell of it is in the floor.
        let body = pillar.bodies.get_mut(edit.children[0].id).unwrap();
        body.set_pose(solver.voxel_body_pose(PIECE).unwrap());
        for cell in body.solid().iter() {
            assert!(world_of(body, body.cell_center(cell))[1] > 0.4 * VOXEL_SIZE);
        }
        (recorded, piece, knocked)
    };
    assert_eq!(run(), run(), "the same run twice");
}

/// A ball shot at the middle of the door.
fn shoot(solver: &mut DynamicsSolver) -> [f64; 3] {
    let ball = DynamicsShape::Sphere { radius: 0.2 };
    solver
        .insert_body(DynamicsBodyInput {
            mass: 1.0,
            gravity_scale: 0.0,
            linear_velocity: [0.0, 0.0, -40.0],
            continuous_collision: true,
            ..solid_body(OTHER, ball, [1.0, 1.25, 2.0])
        })
        .unwrap();
    step(solver, 6);
    let at = solver.body(OTHER).unwrap().translation;
    solver.remove_body(OTHER);
    at
}

#[test]
fn a_door_stops_a_shot_until_it_has_a_hole_then_comes_off_its_hinges_and_lies_down() {
    let mut solver = world();
    let input = DynamicsVoxelBodyInput::new(BODY, DOOR.density);
    let mut door = Edited::insert(&mut solver, input, control(&DOOR, at(0.0, 0.0, 0.0)));
    assert!(shoot(&mut solver)[2] > 0.375, "stopped by the door");

    // The hole first, with the hinges left on.
    let edit = door.cut(&mut solver, |cell| DOOR.cut.contains(cell));
    assert!(!edit.freed() && edit.children.is_empty());
    let through = shoot(&mut solver);
    assert!((through[2] - (2.0 - 40.0 * 6.0 * TICK)).abs() < 1e-6);
    assert!(close(through, [1.0, 1.25, through[2]], 1e-6), "untouched");
    assert_eq!(solver.body(BODY).unwrap().translation, [0.0; 3]);

    // Then the hinges: the same body falls.
    let edit = door.cut(&mut solver, |cell| DOOR.is_anchor(cell));
    assert!(edit.freed() && edit.children.is_empty());
    assert_eq!(edit.after.unwrap().solid_count, 632);
    solver
        .apply_impulse_at_point(
            BODY,
            DOOR.impulse.point.map(|at| at * VOXEL_SIZE),
            DOOR.impulse.newton_seconds,
        )
        .unwrap();
    step(&mut solver, CONTROL_TICKS);
    let down = solver.body(BODY).unwrap();
    assert!(down.sleeping && contact(&solver, BODY, None));
    // Flat: its thin axis points up.
    let body = door.bodies.get_mut(door.id).unwrap();
    body.set_pose(solver.voxel_body_pose(BODY).unwrap());
    let (back, front) = (world_of(body, [0.0; 3]), world_of(body, [0.0, 0.0, 0.375]));
    assert!(((front[1] - back[1]).abs() - 0.375).abs() < 0.01);
}

/// Cut a spinning, drifting body off its centre: both pieces have the mass,
/// centre and inertia of their own cells, and every point of them the
/// velocity it had.
#[test]
fn an_off_centre_cut_leaves_each_piece_the_motion_its_matter_had() {
    let mut solver = DynamicsSolver::new([0.0; 3]);
    let (half, density) = (std::f64::consts::FRAC_1_SQRT_2, 640.0);
    let start = VoxelBodyPose {
        translation: WorldPos::new(3.0, -2.0, 7.0),
        rotation: [0.6 * half, 0.0, 0.8 * half, half],
    };
    let input = DynamicsVoxelBodyInput {
        linear_velocity: [1.0, -2.0, 0.5],
        angular_velocity: [0.7, 1.9, -1.1],
        ..DynamicsVoxelBodyInput::new(BODY, density)
    };
    let mut bar = Edited::insert(&mut solver, input, block([20, 6, 4], start));
    step(&mut solver, 15);

    let before = solver.body(BODY).unwrap();
    let old = solver.observe_anchor(BODY, [0.0; 3]).unwrap();
    let velocity = |point: [f64; 3]| -> [f64; 3] {
        let r: [f64; 3] = std::array::from_fn(|axis| point[axis] - old.center_of_mass[axis]);
        let [x, y, z] = before.angular_velocity;
        let turn = [
            y * r[2] - z * r[1],
            z * r[0] - x * r[2],
            x * r[1] - y * r[0],
        ];
        std::array::from_fn(|axis| before.linear_velocity[axis] + turn[axis])
    };
    // Through at x = 13, and a bite out of one corner of the longer part.
    let edit = bar.cut(&mut solver, |[x, y, z]| {
        x == 13 || (x < 5 && y > 2 && z < 2)
    });
    assert_eq!(edit.children.len(), 1);

    let masses = [(BODY, bar.id), (PIECE, edit.children[0].id)].map(|(id, voxels)| {
        let body = bar.bodies.get(voxels).unwrap();
        let (mass, centre, inertia) = weigh(body, density);
        let now = solver.body(id).unwrap();
        let pose = body.pose().translation;
        assert!(close(now.translation, [pose.x, pose.y, pose.z], 1e-12));
        assert!(close(now.angular_velocity, before.angular_velocity, 1e-12));
        for corner in [[0.0; 3], [1.0, 0.7, 0.2]] {
            let seen = solver.observe_anchor(id, corner).unwrap();
            assert!(close(seen.center_of_mass, world_of(body, centre), 1e-9));
            assert!(close(seen.point_velocity, velocity(seen.point), 1e-9));
        }
        // A push on the centre moves it by its mass; a twist turns it by its
        // inertia, taken from the cells and turned into the world.
        let mut probe = DynamicsAction::impulse(id, [mass, 0.0, 0.0]);
        let spin = [0.03, -0.05, 0.02];
        let turned = |local| {
            let (to, from) = (body.pose().to_world(local), body.pose().translation);
            [to.x - from.x, to.y - from.y, to.z - from.z]
        };
        let axes = [
            turned([1.0, 0.0, 0.0]),
            turned([0.0, 1.0, 0.0]),
            turned([0.0, 0.0, 1.0]),
        ];
        let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let local = axes.map(|axis| dot(axis, spin));
        let torque = inertia.map(|row| dot(row, local));
        probe.torque_impulse =
            std::array::from_fn(|axis| (0..3).map(|i| axes[i][axis] * torque[i]).sum());
        (probe, now, spin)
    });
    for (probe, now, spin) in masses {
        // Read the kick off a step so short that nothing else changes.
        solver.step(1e-9, 1, &[probe]).unwrap();
        let after = solver.body(probe.body).unwrap();
        let [x, y, z] = now.linear_velocity;
        assert!(close(after.linear_velocity, [x + 1.0, y, z], 1e-6));
        let expected = std::array::from_fn(|axis| now.angular_velocity[axis] + spin[axis]);
        assert!(close(after.angular_velocity, expected, 1e-6), "{after:?}");
    }
}

#[test]
fn a_sleeper_falls_when_the_cells_under_it_go() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let shelf = block([16, 2, 16], at(0.0, 0.0, 0.0)).with_support([l(0, 0, 0)]);
    let input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
    let mut shelf = Edited::insert(&mut solver, input, shelf);
    let cube = DynamicsShape::Cuboid {
        half_extents: [0.2; 3],
    };
    let stack = [OTHER, DynamicsBodyId(4)];
    for (level, id) in stack.into_iter().enumerate() {
        let y = 0.25 + 0.2 + 0.4 * level as f64;
        solver
            .insert_body(solid_body(id, cube.clone(), [1.2, y, 1.2]))
            .unwrap();
    }
    step(&mut solver, 120);
    assert!(stack.iter().all(|&id| solver.body(id).unwrap().sleeping));

    // Paint wakes nothing.
    let plan = VoxelBodyPlan {
        repainted: vec![(l(9, 1, 9), VoxelValue::solid_raw(2))],
        ..Default::default()
    };
    let paint = shelf.bodies.commit(shelf.id, &plan).unwrap();
    assert_eq!(solver.edit_voxel_body(BODY, &paint, &[]), Ok(Vec::new()));
    step(&mut solver, 1);
    assert!(stack.iter().all(|&id| solver.body(id).unwrap().sleeping));

    let edit = shelf.cut(&mut solver, |[x, _, z]| {
        (5..15).contains(&x) && (5..15).contains(&z)
    });
    assert!(edit.children.is_empty() && !edit.freed());
    step(&mut solver, 60);
    for id in stack {
        let fallen = solver.body(id).unwrap();
        assert!(
            !fallen.sleeping && fallen.translation[1] < -2.0,
            "{fallen:?}"
        );
    }
}

#[test]
fn a_beam_that_embers_eat_sleeps_on_until_it_loses_a_hold_or_some_weight() {
    // Asleep on the floor, with a box asleep on its first four cells.
    let asleep = || {
        let mut solver = world();
        let beam = block([16, 4, 4], at(0.0, 0.0, 0.0));
        let input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
        let beam = Edited::insert(&mut solver, input, beam);
        let box_of = DynamicsShape::Cuboid {
            half_extents: [2.0 * VOXEL_SIZE; 3],
        };
        let on = [2.0, 6.0, 2.0].map(|cells| cells * VOXEL_SIZE);
        solver.insert_body(solid_body(OTHER, box_of, on)).unwrap();
        step(&mut solver, 180);
        (solver, beam)
    };
    let sleeping =
        |solver: &DynamicsSolver| [BODY, OTHER].map(|id| solver.body(id).unwrap().sleeping);

    // Cells on top, away from the box, one after another.
    let (mut solver, mut beam) = asleep();
    assert_eq!(sleeping(&solver), [true; 2]);
    let contacts = solver.contacts().to_vec();
    for x in 8..13 {
        beam.cut(&mut solver, |cell| cell == [x, 3, 1]);
        step(&mut solver, 10);
        assert_eq!(sleeping(&solver), [true; 2]);
        assert_eq!(solver.contacts(), contacts);
    }
    // The sixth of its 256 cells makes it 2 % lighter.
    beam.cut(&mut solver, |cell| cell == [13, 3, 1]);
    step(&mut solver, 1);
    assert!(!sleeping(&solver)[0]);

    // One it lies on, and one the box lies on.
    for lost in [[15, 0, 0], [3, 3, 3]] {
        let (mut solver, mut beam) = asleep();
        beam.cut(&mut solver, |cell| cell == lost);
        step(&mut solver, 1);
        assert_eq!(sleeping(&solver), [false; 2], "without {lost:?}");
    }
}

/// A chip off one piece of a heap woke all that touched the piece (#12818).
#[test]
fn an_edit_wakes_what_the_lost_cells_touched_and_nothing_else() {
    let mut solver = world();
    // A beam that lies on two blocks.
    let blocks = [(OTHER, 2.0), (DynamicsBodyId(4), 14.0)];
    for (id, x) in blocks {
        let shape = DynamicsShape::Cuboid {
            half_extents: [2.0 * VOXEL_SIZE; 3],
        };
        let place = [x, 2.0, 2.0].map(|cells| cells * VOXEL_SIZE);
        solver.insert_body(solid_body(id, shape, place)).unwrap();
    }
    let beam = block([16, 4, 4], at(0.0, 4.0 * VOXEL_SIZE, 0.0));
    let input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
    let mut beam = Edited::insert(&mut solver, input, beam);
    step(&mut solver, 180);
    let sleeping = |solver: &DynamicsSolver| {
        [BODY, blocks[0].0, blocks[1].0].map(|id| solver.body(id).unwrap().sleeping)
    };
    assert_eq!(sleeping(&solver), [true; 3]);

    // From its top, by more than it sleeps through.
    beam.cut(&mut solver, |[x, y, _]| y == 3 && (6..10).contains(&x));
    step(&mut solver, 1);
    assert_eq!(sleeping(&solver), [false, true, true]);
    step(&mut solver, 180);
    assert_eq!(sleeping(&solver), [true; 3]);

    beam.cut(&mut solver, |cell| cell == [3, 0, 3]);
    step(&mut solver, 1);
    assert_eq!(sleeping(&solver), [false, false, true]);
}

#[test]
fn a_piece_rests_on_another_voxel_body_and_wakes_when_it_is_shot() {
    let mut solver = world();
    let table = block([24, 4, 24], at(0.0, 0.0, 0.0)).with_support([l(0, 0, 0)]);
    let mut table = Edited::insert(
        &mut solver,
        DynamicsVoxelBodyInput::new(BODY, 1000.0),
        table,
    );
    // Turned about every axis, so it lands on a corner and rolls flat.
    let falling = block(
        [6, 9, 5],
        VoxelBodyPose {
            translation: WorldPos::new(1.5, 1.5, 1.5),
            rotation: [0.5, 0.1, 0.5, 0.7],
        },
    );
    solver
        .insert_voxel_body(DynamicsVoxelBodyInput::new(PIECE, 1000.0), &falling)
        .unwrap();
    step(&mut solver, 300);
    let rest = solver.body(PIECE).unwrap();
    assert!(rest.sleeping && contact(&solver, BODY, Some(PIECE)));
    let lowest = |solver: &DynamicsSolver| {
        let pose = solver.voxel_body_pose(PIECE).unwrap();
        falling
            .solid()
            .iter()
            .map(|cell| pose.to_world(falling.cell_center(cell)).y)
            .fold(f64::MAX, f64::min)
    };
    let edge = 0.5 * VOXEL_SIZE;
    assert!((lowest(&solver) - (0.5 + edge)).abs() < 0.01, "flat on top");

    table.cut(&mut solver, |[x, _, z]| x > 0 || z > 0);
    step(&mut solver, 240);
    assert!((lowest(&solver) - edge).abs() < 0.01, "flat on the floor");
}

#[test]
fn joints_and_ropes_hold_on_to_a_body_through_its_edits() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let beam = block([16, 2, 2], at(0.0, 0.0, 0.0)).with_support([l(0, 0, 0)]);
    let mut beam = Edited::insert(&mut solver, DynamicsVoxelBodyInput::new(BODY, 1000.0), beam);
    let ball = DynamicsShape::Sphere { radius: 0.1 };
    let hung = DynamicsBodyId(4);
    solver
        .insert_body(solid_body(OTHER, ball.clone(), [0.5, -0.5, 0.125]))
        .unwrap();
    solver
        .insert_body(solid_body(hung, ball, [0.25, -1.0, 0.125]))
        .unwrap();
    let frame = |anchor| DynamicsJointFrame {
        anchor,
        rotation: [0.0, 0.0, 0.0, 1.0],
    };
    solver
        .set_joint(DynamicsJoint {
            id: 7,
            first: BODY,
            second: OTHER,
            first_frame: frame([0.5, -0.1, 0.125]),
            second_frame: frame([0.0, 0.4, 0.0]),
            limit: DynamicsJointLimit::Cone {
                swing: 0.5,
                twist_min: -0.5,
                twist_max: 0.5,
            },
            damping: 0.0,
            contacts_enabled: false,
        })
        .unwrap();
    solver
        .set_tether(DynamicsTether {
            id: 9,
            first: DynamicsTetherEndpoint::Body {
                body: BODY,
                local_anchor: [0.25, 0.0, 0.125],
            },
            second: DynamicsTetherEndpoint::Body {
                body: hung,
                local_anchor: [0.0; 3],
            },
            maximum_length: 1.0,
            target_length: 1.0,
            reel_speed: 0.0,
            contacts_enabled: true,
        })
        .unwrap();
    step(&mut solver, 30);
    beam.cut(&mut solver, |[x, _, _]| x == 8);
    step(&mut solver, 60);
    let held = solver.body(OTHER).unwrap().translation;
    assert!((held[1] + 0.5).abs() < 0.02, "{held:?}");
    assert!((solver.body(hung).unwrap().translation[1] + 1.0).abs() < 0.02);
    assert!(solver.body(PIECE).unwrap().translation[1] < -4.0);

    // Freed, it falls with both of them on it.
    beam.cut(&mut solver, |cell| cell == [0, 0, 0]);
    step(&mut solver, 30);
    let (fallen, held) = (
        solver.body(BODY).unwrap().translation[1],
        solver.body(OTHER).unwrap().translation[1],
    );
    assert!(fallen < -0.5 && held < -1.0, "{fallen} {held}");
    assert_eq!((solver.joint_count(), solver.tether_count()), (1, 1));

    // With its last cell gone it is gone, and what hung from it is loose.
    let last = beam.bodies.get(beam.id).unwrap().solid().iter().collect();
    let plan = VoxelBodyPlan {
        destroyed: last,
        ..Default::default()
    };
    let edit = beam.bodies.commit(beam.id, &plan).unwrap();
    assert_eq!(solver.edit_voxel_body(BODY, &edit, &[]), Ok(vec![9]));
    assert!(solver.body(BODY).is_none() && !solver.is_voxel_body(BODY));
    assert_eq!((solver.joint_count(), solver.tether_count()), (0, 0));
    step(&mut solver, 1);
}

#[test]
fn a_ray_meets_the_cells_a_moved_and_edited_body_has_now() {
    let mut solver = DynamicsSolver::new([0.0; 3]);
    let input = DynamicsVoxelBodyInput {
        collision_groups: 0b10,
        ..DynamicsVoxelBodyInput::new(BODY, 1000.0)
    };
    let mut wall = Edited::insert(&mut solver, input, block([8, 8, 2], at(0.0, 0.0, 0.0)));
    let behind = DynamicsShape::Sphere { radius: 0.5 };
    solver
        .insert_body(solid_body(OTHER, behind, [0.5, 0.5, -3.0]))
        .unwrap();
    // Straight at the middle of cell (3, 4, 1).
    let from = [0.4375, 0.5625, 5.0];
    let every = DynamicsRayFilter::default();
    let cast = |solver: &DynamicsSolver, from, direction, filter| {
        solver.cast_ray(from, direction, 100.0, filter)
    };
    let hit = cast(&solver, from, [0.0, 0.0, -2.0], every).unwrap();
    assert_eq!((hit.body, hit.voxel.unwrap().cell), (BODY, l(3, 4, 1)));
    assert!((hit.distance - 4.75).abs() < 1e-9);
    assert_eq!(hit.normal, [0.0, 0.0, 1.0]);
    let others = DynamicsRayFilter {
        collision_mask: !0b10,
        ..every
    };
    let past = DynamicsRayFilter {
        ignore: Some(BODY),
        ..every
    };
    for filter in [others, past] {
        let hit = cast(&solver, from, [0.0, 0.0, -1.0], filter);
        assert_eq!(hit.map(|hit| (hit.body, hit.voxel)), Some((OTHER, None)));
    }

    // Through the front cell, without a step, and then the one behind it.
    for (cell, next) in [(l(3, 4, 1), (BODY, 4.875)), (l(3, 4, 0), (OTHER, 7.5))] {
        wall.cut(&mut solver, |at| at == cell.to_array());
        let hit = cast(&solver, from, [0.0, 0.0, -1.0], every).unwrap();
        assert_eq!(hit.body, next.0);
        assert!((hit.distance - next.1).abs() < 0.02, "{hit:?}");
    }

    // Turned a quarter about Y and moved, again without a step.
    let half = std::f64::consts::FRAC_1_SQRT_2;
    solver
        .set_body_motion(
            BODY,
            [10.0, 0.0, 0.0],
            [0.0, half, 0.0, half],
            [0.0; 3],
            [0.0; 3],
            false,
        )
        .unwrap();
    // The wall's +Z faces +X now, and its +X faces -Z.
    let hit = cast(&solver, [20.0, 0.5625, -0.3125], [-1.0, 0.0, 0.0], every).unwrap();
    let voxel = hit.voxel.unwrap();
    assert_eq!((hit.body, voxel.cell), (BODY, l(2, 4, 1)));
    assert!(close(voxel.local_point, [0.3125, 0.5625, 0.25], 1e-9));
    assert!(close(hit.normal, [1.0, 0.0, 0.0], 1e-9));
    assert_eq!(cast(&solver, from, [0.0; 3], every), None);
}

/// A body that is moved kinematically while it still has support is fixed
/// again when it is let go, and one that lost it falls.
#[test]
fn a_released_body_is_fixed_while_it_has_support() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let lift = block([8, 2, 8], at(0.0, 0.0, 0.0)).with_support([l(0, 0, 0)]);
    let mut lift = Edited::insert(&mut solver, DynamicsVoxelBodyInput::new(BODY, 1000.0), lift);
    let up = |y| Some(([0.0, y, 0.0], [0.0, 0.0, 0.0, 1.0]));
    solver.set_body_kinematic(BODY, up(0.05)).unwrap();
    step(&mut solver, 1);
    // A piece shot off it moves on at its speed.
    lift.cut(&mut solver, |[x, _, _]| x == 5);
    let piece = solver.body(PIECE).unwrap();
    assert!(close(piece.linear_velocity, [0.0, 0.05 / TICK, 0.0], 1e-9));
    solver.set_body_kinematic(BODY, None).unwrap();
    step(&mut solver, 30);
    assert_eq!(solver.body(BODY).unwrap().translation, [0.0, 0.05, 0.0]);

    solver.set_body_kinematic(BODY, up(0.05)).unwrap();
    lift.cut(&mut solver, |cell| cell == [0, 0, 0]);
    step(&mut solver, 30);
    assert_eq!(solver.body(BODY).unwrap().translation, [0.0, 0.05, 0.0]);
    solver.set_body_kinematic(BODY, None).unwrap();
    step(&mut solver, 30);
    assert!(solver.body(BODY).unwrap().translation[1] < -1.0);
}

#[test]
fn new_properties_leave_the_shape_and_its_ropes_alone() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let input = DynamicsVoxelBodyInput::new(BODY, 1000.0);
    solver
        .insert_voxel_body(input, &block([4, 4, 4], at(0.0, 0.0, 0.0)))
        .unwrap();
    let changed = DynamicsVoxelBodyInput {
        density: -5.0,
        gravity_scale: 0.0,
        linear_velocity: [1.0, 1.0, 0.0],
        locked_translation_axes: [false, true, false],
        ..input
    };
    assert_eq!(
        solver.set_voxel_body_properties(changed),
        Ok(Some("body")),
        "a negative density counts as none, and is said"
    );
    let changed = DynamicsVoxelBodyInput {
        density: 500.0,
        ..changed
    };
    assert_eq!(solver.set_voxel_body_properties(changed), Ok(None));
    step(&mut solver, 60);
    let moved = solver.body(BODY).unwrap();
    assert!(close(moved.translation, [1.0, 0.0, 0.0], 1e-9), "{moved:?}");
    let light = solver.observe_anchor(BODY, [0.25; 3]).unwrap();
    assert!((light.response[0][0] - 1.0 / (500.0 * 0.125)).abs() < 1e-12);
    // A body without a cell has no shape to stand on.
    let empty = VoxelBody::new(
        ChunkDims::cubic(1).unwrap(),
        VOXEL_SIZE,
        &[VoxelValue::EMPTY],
    );
    assert!(solver
        .insert_voxel_body(DynamicsVoxelBodyInput::new(OTHER, 1.0), &empty.unwrap())
        .is_err());
}

/// Sleep set and then set back to the default is the default, for the body and
/// for the pieces that come off it.
#[test]
fn sleep_set_back_to_the_default_is_the_default() {
    let falls_asleep = |custom: Option<DynamicsSleep>| {
        let mut solver = world();
        let input = DynamicsVoxelBodyInput::new(BODY, PILLAR.density);
        let first = DynamicsVoxelBodyInput {
            sleep: custom.unwrap_or_default(),
            ..input
        };
        let body = block([8, 4, 4], at(0.0, 0.0, 0.0));
        let mut edited = Edited::insert(&mut solver, first, body);
        if custom.is_some() {
            solver.set_voxel_body_properties(input).unwrap();
        }
        edited.cut(&mut solver, |[x, _, _]| x == 3);
        let mut asleep = [None; 2];
        for tick in 0..120 {
            step(&mut solver, 1);
            for (asleep, id) in asleep.iter_mut().zip([BODY, PIECE]) {
                if solver.body(id).unwrap().sleeping {
                    asleep.get_or_insert(tick);
                }
            }
        }
        asleep
    };
    let new = falls_asleep(None);
    assert!(new.iter().all(Option::is_some), "{new:?}");
    for sleep in [
        DynamicsSleep {
            linear_speed: 0.0,
            seconds: 30.0,
        },
        DynamicsSleep {
            linear_speed: 1e-9,
            seconds: 0.0,
        },
    ] {
        assert_eq!(falls_asleep(Some(sleep)), new, "{sleep:?}");
    }
}

/// A post of brick up to `bricks` cells and of wood above, which has no weight
/// of its own and is as heavy as the body says.
fn brick_and_wood(bricks: u32, dims: [u32; 3], pose: VoxelBodyPose) -> VoxelBody {
    let [x, y, z] = dims;
    // X-fastest, then Y.
    let values: Vec<_> = (0..x * y * z)
        .map(|cell| if cell / x % y < bricks { BRICK } else { WOOD })
        .collect();
    VoxelBody::new(ChunkDims::new(x, y, z).unwrap(), VOXEL_SIZE, &values)
        .unwrap()
        .with_pose(pose)
}

fn weighs(value: VoxelValue, density: f64) -> DynamicsVoxelWeight {
    DynamicsVoxelWeight {
        material: value.material().unwrap(),
        density,
    }
}

/// A body of two materials balances in the heavy one, its pieces weigh what
/// their own cells do, and a cell that burns to char is as light as that.
#[test]
fn a_body_weighs_by_its_materials_through_cuts_and_paint() {
    const LIGHT: f64 = 500.0;
    const HEAVY: f64 = 1800.0;
    const BURNT: f64 = 200.0;
    let mut solver = world();
    let input = DynamicsVoxelBodyInput::new(BODY, LIGHT);
    let post = brick_and_wood(8, [4, 16, 4], at(0.0, 0.0, 0.0));
    let weights = [weighs(BRICK, HEAVY), weighs(CHAR, BURNT)];
    solver
        .insert_weighed_voxel_body(input, &post, &weights)
        .unwrap();
    let mut bodies = VoxelBodies::default();
    let id = bodies.insert(post);
    let mut post = Edited { bodies, id };

    let half = 128.0 * VOXEL_SIZE.powi(3);
    let (mass, properties) = solver.voxel_body_mass(BODY).unwrap();
    assert!((mass - half * (LIGHT + HEAVY)).abs() < 1e-9);
    let [x, y, z] = properties.center_of_mass;
    let middle = VOXEL_SIZE * (4.0 * HEAVY + 12.0 * LIGHT) / (HEAVY + LIGHT);
    assert!(close(
        [x, y, z],
        [2.0 * VOXEL_SIZE, middle, 2.0 * VOXEL_SIZE],
        1e-12
    ));
    assert!(y < 8.0 * VOXEL_SIZE, "in the brick");

    // Asleep where it stands, it wakes for what makes it lighter and for no
    // other paint.
    step(&mut solver, 200);
    let paint = |solver: &mut DynamicsSolver, post: &mut Edited, value| {
        let top = post.body().solid().iter().filter(|cell| cell.y >= 12);
        let plan = VoxelBodyPlan {
            repainted: top.map(|cell| (cell, value)).collect(),
            ..Default::default()
        };
        let edit = post.bodies.commit(post.id, &plan).unwrap();
        solver.edit_voxel_body(BODY, &edit, &[]).unwrap();
        solver.body(BODY).unwrap().sleeping
    };
    assert!(solver.body(BODY).unwrap().sleeping);
    assert!(paint(&mut solver, &mut post, STONE), "as heavy as wood");
    assert!(!paint(&mut solver, &mut post, CHAR));
    let (mass, _) = solver.voxel_body_mass(BODY).unwrap();
    assert!((mass - half * (HEAVY + 0.5 * LIGHT + 0.5 * BURNT)).abs() < 1e-9);

    // Two rows of brick and two of wood go, and it is in two.
    post.cut(&mut solver, |[_, y, _]| (6..10).contains(&y));
    let rows = 16.0 * VOXEL_SIZE.powi(3);
    let mut halves = [BODY, PIECE].map(|id| solver.voxel_body_mass(id).unwrap().0 / rows);
    halves.sort_by(f64::total_cmp);
    assert!((halves[0] - (2.0 * LIGHT + 4.0 * BURNT)).abs() < 1e-9);
    assert!((halves[1] - 6.0 * HEAVY).abs() < 1e-9);
}

/// Water holds a body up by its cells and gravity pulls at what they weigh: a
/// post with a foot of brick stands up in it, however it was laid there.
#[test]
fn a_post_with_a_heavy_foot_stands_up_in_the_water() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let input = DynamicsVoxelBodyInput::new(BODY, 400.0);
    let lies = VoxelBodyPose {
        translation: WorldPos::new(0.0, 0.0, 0.0),
        rotation: Rotation::from_rotation_z(1.4).to_array(),
    };
    let post = brick_and_wood(4, [4, 24, 4], lies);
    solver
        .insert_weighed_voxel_body(input, &post, &[weighs(BRICK, 2000.0)])
        .unwrap();
    solver.set_water(vec![WATER], Some(&[BODY])).unwrap();
    step(&mut solver, 900);
    let rotation = Rotation::from_array(solver.body(BODY).unwrap().rotation);
    let up = rotation * Vector::Y;
    assert!(up.y > 0.999, "{up}");
    let under = solver.water_readout(BODY).unwrap().submerged_fraction;
    let expected = (4.0 * 2.0 + 20.0 * 0.4) / 24.0;
    assert!((under - expected).abs() < 0.01, "{under}");
}

/// Water set once takes what comes into the world after it, and both halves of
/// what breaks in two; a body that is carried is not in it.
#[test]
fn water_that_takes_all_bodies_takes_the_pieces_that_break_off_them() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    solver.set_water(vec![WATER], None).unwrap();
    let input = DynamicsVoxelBodyInput::new(BODY, 500.0);
    let mut raft = Edited::insert(&mut solver, input, block([32, 4, 12], at(0.0, -0.2, 0.0)));
    let carried = DynamicsVoxelBodyInput::new(OTHER, 500.0);
    let sunk = block([4; 3], at(20.0, -3.0, 0.0));
    assert_eq!(solver.insert_voxel_body(carried, &sunk), Ok(None));
    let held = ([20.0, -3.0, 0.0], [0.0, 0.0, 0.0, 1.0]);
    solver.set_body_kinematic(OTHER, Some(held)).unwrap();
    step(&mut solver, 60);
    assert_eq!(solver.floating().collect::<Vec<_>>(), [BODY, OTHER]);
    assert_eq!(solver.water_readout(OTHER).unwrap().submerged_fraction, 0.0);

    let edit = raft.cut(&mut solver, |[x, _, _]| (15..17).contains(&x));
    assert_eq!(edit.children.len(), 1);
    step(&mut solver, 600);
    for half in [BODY, PIECE] {
        let fraction = solver.water_readout(half).unwrap().submerged_fraction;
        assert!((fraction - 0.5).abs() < 0.02, "{half:?}: {fraction}");
    }
    solver.set_water(vec![WATER], Some(&[PIECE])).unwrap();
    assert_eq!(solver.floating().collect::<Vec<_>>(), [PIECE]);
}

/// Half as dense as water, a slab floats half under; with cells shot out of
/// it, the wind has less to push on and the water less to hold.
#[test]
fn water_and_wind_take_the_cells_that_are_left() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let input = DynamicsVoxelBodyInput::new(BODY, 500.0);
    let mut raft = Edited::insert(&mut solver, input, block([16, 4, 16], at(0.0, -0.2, 0.0)));
    solver.set_water(vec![WATER], Some(&[BODY])).unwrap();
    step(&mut solver, 600);
    let level = |solver: &DynamicsSolver| solver.body(BODY).unwrap().translation[1];
    assert!((level(&solver) + 0.25).abs() < 0.01, "{}", level(&solver));
    raft.cut(&mut solver, |[x, _, z]| {
        (4..12).contains(&x) && (4..12).contains(&z)
    });
    step(&mut solver, 600);
    let readout = solver.water_readout(BODY).unwrap();
    assert!((level(&solver) + 0.25).abs() < 0.01);
    assert!((readout.submerged_fraction - 0.5).abs() < 0.02);
    let weight = 768.0 * VOXEL_SIZE.powi(3) * 500.0 * 9.81;
    assert!((readout.buoyancy[1] / weight - 1.0).abs() < 0.02);

    let push = |cut: bool| {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let sheet = block([8, 8, 1], at(0.0, 0.0, 0.0));
        let mut sheet = Edited::insert(&mut solver, input, sheet);
        if cut {
            sheet.cut(&mut solver, |[x, y, _]| {
                (2..6).contains(&x) && (2..6).contains(&y)
            });
        }
        let wind = DynamicsWind {
            wind: [0.0, 0.0, 10.0],
            drag: 0.6,
        };
        solver.set_body_wind(BODY, Some(wind)).unwrap();
        step(&mut solver, 1);
        let mass = f64::from(sheet.body().solid().count()) * VOXEL_SIZE.powi(3) * 500.0;
        solver.body(BODY).unwrap().linear_velocity[2] * mass / TICK
    };
    assert!((push(false) - 60.0).abs() < 0.5, "a square metre of it");
    assert!((push(true) - 45.0).abs() < 0.5, "a quarter less");
}

/// Debris and a whole door thrown faster than their own thickness a tick, from
/// distances that put the wall at every part of a tick's travel.
#[test]
fn fast_pieces_stop_at_thin_walls_and_the_scene() {
    const TICKS: u32 = 8;
    let thrown = |dims: [u32; 3], towards: [f64; 3], from: [f64; 3], speed: f64, wall: usize| {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        match wall {
            0 => {
                solver.bind_environment(&floor());
            }
            1 => {
                let shape = DynamicsShape::Cuboid {
                    half_extents: [4.0, 4.0, 0.05],
                };
                let wall = DynamicsBodyInput {
                    locked_translation_axes: [true; 3],
                    locked_rotation_axes: [true; 3],
                    ..solid_body(OTHER, shape, [0.0, 0.0, -0.05])
                };
                solver.insert_body(wall).unwrap();
            }
            _ => {
                let wall =
                    block([32, 32, 1], at(-2.0, -2.0, -VOXEL_SIZE)).with_support([l(0, 0, 0)]);
                let input = DynamicsVoxelBodyInput::new(OTHER, DOOR.density);
                solver.insert_voxel_body(input, &wall).unwrap();
            }
        }
        let input = DynamicsVoxelBodyInput {
            linear_velocity: towards.map(|axis| axis * speed),
            ..DynamicsVoxelBodyInput::new(BODY, DOOR.density)
        };
        let [x, y, z] = from;
        solver
            .insert_voxel_body(input, &block(dims, at(x, y, z)))
            .unwrap();
        step(&mut solver, TICKS);
        let at = solver.body(BODY).unwrap().translation;
        // How far its near face is past the wall's.
        (0..3).map(|axis| at[axis] * towards[axis]).sum::<f64>()
    };
    for dims in [[2, 2, 2], [8, 16, 2]] {
        for speed in [20.0, 40.0, 100.0] {
            for part in 0..5 {
                let gap = 1.0 + f64::from(part) / 5.0 * speed * TICK;
                let down = thrown(dims, [0.0, -1.0, 0.0], [0.0, gap, 0.0], speed, 0);
                assert!(down < 0.05, "the floor at {speed} m/s: {down}");
                for wall in [1, 2] {
                    let past = thrown(dims, [0.0, 0.0, -1.0], [0.0, 0.0, gap], speed, wall);
                    assert!(past < 0.05, "wall {wall} at {speed} m/s: {past}");
                }
            }
        }
    }
}

/// A scene is boxes side by side. A piece that slides over them keeps its
/// height and its way, whatever seams it crosses, straight or askew.
#[test]
fn a_piece_slides_over_the_seams_of_the_scene() {
    let floors = [
        floor_of(0.125, |_, _| false),
        floor_of(0.25, |x, z| (x * 7 + z * 13 + x * z) % 5 < 2),
    ];
    for floor in &floors {
        for dims in [[4, 4, 4], [16, 20, 3]] {
            for turn in [0.0_f64, 0.3] {
                let (sin, cos) = (0.5 * turn).sin_cos();
                let pose = VoxelBodyPose {
                    translation: WorldPos::new(-2.4131, 0.001, 0.0177),
                    rotation: [0.0, sin, 0.0, cos],
                };
                let input = DynamicsVoxelBodyInput {
                    linear_velocity: [3.0, 0.0, 0.3],
                    friction: 0.0,
                    ..DynamicsVoxelBodyInput::new(BODY, PILLAR.density)
                };
                let mut solver = DynamicsSolver::new(GRAVITY);
                solver.bind_environment(floor);
                solver.insert_voxel_body(input, &block(dims, pose)).unwrap();
                let mut highest = 0.0_f64;
                for _ in 0..90 {
                    step(&mut solver, 1);
                    highest = highest.max(solver.body(BODY).unwrap().translation[1]);
                }
                let end = solver.body(BODY).unwrap().translation;
                // The floor's own friction, averaged with the piece's none,
                // stops it in 1.84 m.
                assert!((end[0] + 2.4131 - 1.84).abs() < 0.05, "{dims:?}: {end:?}");
                assert!(highest < 0.004, "{dims:?}: {highest}");
            }
        }
    }
}

/// Cells of a few millimetres hold a body up: on one large box of the scene,
/// on boxes as small as they are, and on another body's cells.
#[test]
fn small_cells_hold_a_body_up() {
    for cell_size in [0.002, 0.004, 0.006, 0.008, 0.012] {
        let uneven = floor_of(cell_size, |x, z| (x * 7 + z * 13 + x * z) % 5 < 2);
        for (floor, name) in [(floor(), "one box"), (uneven, "many boxes")] {
            let size = 16.0 * cell_size;
            let mut solver = DynamicsSolver::new(GRAVITY);
            solver.bind_environment(&floor);
            for (id, height) in [(BODY, 0.05), (OTHER, size + 0.01)] {
                let input = DynamicsVoxelBodyInput::new(id, PILLAR.density);
                let pose = at(0.3 * cell_size, height, 0.3 * cell_size);
                solver
                    .insert_voxel_body(input, &block_of(cell_size, [16; 3], pose))
                    .unwrap();
                step(&mut solver, 120);
            }
            for (id, height) in [(BODY, 0.0), (OTHER, size)] {
                let off = solver.body(id).unwrap().translation[1] - height;
                assert!(off.abs() < 0.0015, "{cell_size}, {name}, {id:?}: {off}");
            }
        }
    }
}

/// Whether the cells of two cubes of `count` cells a side share any space.
fn overlap(solver: &DynamicsSolver, count: u32, cell_size: f64) -> bool {
    let pose = |id| {
        let body = solver.body(id).unwrap();
        Pose::from_parts(
            Vector::from(body.translation),
            Rotation::from_array(body.rotation),
        )
    };
    let between = pose(BODY).inverse() * pose(OTHER);
    let middle = |at: u32| (f64::from(at) + 0.5) * cell_size;
    let within = 0.25 * cell_size..(f64::from(count) - 0.25) * cell_size;
    (0..count.pow(3)).any(|cell| {
        let (x, y, z) = (
            cell % count,
            cell / count % count,
            cell / count.pow(2) % count,
        );
        let at = between * Vector::new(middle(x), middle(y), middle(z));
        (0..3).all(|axis| within.contains(&at[axis]))
    })
}

/// Dropped from high enough to fall far more than a cell in a tick, a body
/// stops on another one, whatever part of a tick is left when it gets there.
#[test]
fn a_fast_body_never_ends_inside_another() {
    for (cell_size, heights) in [
        (VOXEL_SIZE, [10.0, 15.0, 30.0]),
        (0.012, [0.033, 0.3, 1.0]),
        (0.004, [0.033, 0.1, 0.3]),
    ] {
        for height in heights {
            for part in 0..3 {
                let height = height * (1.0 + 0.03 * f64::from(part));
                let mut solver = world();
                for (id, above) in [(BODY, 0.0), (OTHER, 16.0 * cell_size + height)] {
                    let input = DynamicsVoxelBodyInput::new(id, PILLAR.density);
                    let body = block_of(cell_size, [16; 3], at(0.0, above, 0.0));
                    solver.insert_voxel_body(input, &body).unwrap();
                }
                let falls = (2.0 * height / 9.81).sqrt() / TICK;
                step(&mut solver, falls as u32 + 60);
                assert!(
                    !overlap(&solver, 16, cell_size),
                    "{cell_size} from {height}"
                );
            }
        }
    }
}

/// And such a body slides over the seams of the scene.
#[test]
fn small_cells_slide_over_the_seams_of_the_scene() {
    for (scene, speeds) in [
        (0.004, &[0.5][..]),
        (0.012, &[0.5]),
        (0.05, &[0.5, 3.0]),
        (0.25, &[0.5, 3.0]),
    ] {
        let floor = floor_of(scene, |x, z| (x * 7 + z * 13 + x * z) % 5 < 2);
        for cell_size in [0.002, 0.004, 0.008, 0.012, 0.02] {
            for &speed in speeds {
                let input = DynamicsVoxelBodyInput {
                    linear_velocity: [speed, 0.0, 0.1 * speed],
                    friction: 0.0,
                    ..DynamicsVoxelBodyInput::new(BODY, PILLAR.density)
                };
                let start = -24.0 * scene;
                let pose = at(start, 0.0005, 0.3 * cell_size);
                let mut solver = DynamicsSolver::new(GRAVITY);
                solver.bind_environment(&floor);
                solver
                    .insert_voxel_body(input, &block_of(cell_size, [8; 3], pose))
                    .unwrap();
                let mut highest = 0.0_f64;
                for _ in 0..90 {
                    step(&mut solver, 1);
                    highest = highest.max(solver.body(BODY).unwrap().translation[1]);
                }
                let slid = solver.body(BODY).unwrap().translation[0] - start;
                // As far as half the scene's friction lets it.
                let expected = speed * speed * 1.84 / 9.0;
                assert!(
                    (slid - expected).abs() < 0.01 && highest < 0.0008,
                    "{cell_size} on {scene} at {speed} m/s: slid {slid}, up {highest}"
                );
            }
        }
    }
}

/// Thrown at the scene from the side and at its outer edge, fast pieces still
/// stop: nothing that hits by more than a graze goes through.
#[test]
fn fast_pieces_stop_at_the_scene_from_any_side() {
    let floor = floor_of(0.25, |x, z| (x * 7 + z * 13 + x * z) % 5 < 2);
    for speed in [20.0, 60.0] {
        for down in [0.2, 0.5, 1.0] {
            for part in 0..5 {
                let along = [1.0, -down, 0.3];
                let length = (1.0 + down * down + 0.09_f64).sqrt();
                let height = 0.4 + f64::from(part) / 5.0 * speed * TICK * down / length;
                let input = DynamicsVoxelBodyInput {
                    linear_velocity: along.map(|axis| axis * speed / length),
                    ..DynamicsVoxelBodyInput::new(BODY, PILLAR.density)
                };
                let mut solver = DynamicsSolver::new([0.0; 3]);
                solver.bind_environment(&floor);
                solver
                    .insert_voxel_body(input, &block([4, 4, 4], at(-5.0, height, -1.0)))
                    .unwrap();
                for _ in 0..12 {
                    step(&mut solver, 1);
                    let now = solver.body(BODY).unwrap().translation;
                    let over = now[0] > -8.0 && now[0] < 7.0 && now[2].abs() < 7.0;
                    assert!(!over || now[1] > -0.8, "{speed} m/s, {down} down: {now:?}");
                }
            }
        }
    }
    // The floor's rim, a quarter of a metre high, from outside.
    for part in 0..5 {
        let away = 1.0 + f64::from(part) / 5.0 * 40.0 * TICK;
        let input = DynamicsVoxelBodyInput {
            linear_velocity: [40.0, 0.0, 0.0],
            ..DynamicsVoxelBodyInput::new(BODY, PILLAR.density)
        };
        let mut solver = DynamicsSolver::new([0.0; 3]);
        solver.bind_environment(&floor);
        solver
            .insert_voxel_body(input, &block([4, 4, 4], at(-8.5 - away, -0.375, 0.1)))
            .unwrap();
        step(&mut solver, 6);
        let now = solver.body(BODY).unwrap();
        // It may tumble over the rim, but not fly on.
        assert!(now.linear_velocity[0] < 4.0, "{now:?}");
    }
}

/// The solver keeps a list of the ground that fast things are stopped by. The
/// ground may come and go while one flies.
#[test]
fn ground_that_comes_and_goes_stops_a_fast_body() {
    let floor = floor_of(0.05, |_, _| false);
    let dims = ChunkDims::cubic(16).unwrap();
    let grid = VoxelGridSpec::new(GridId::new(0), 0.05, dims).unwrap();
    let nothing = CollisionProjection::build(&VoxelWorld::new(grid));
    let thrown = |solver: &mut DynamicsSolver, id: u64, height: f64, speed: f64| {
        let half_extents = [0.04; 3];
        let body = DynamicsShape::Cuboid { half_extents };
        let body = DynamicsBodyInput {
            linear_velocity: [0.0, speed, 0.0],
            ..solid_body(DynamicsBodyId(id), body, [0.1 * id as f64, height, 0.3])
        };
        solver.insert_body(body).unwrap();
    };
    for part in 0..10 {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        // One that always flies keeps the list in use.
        thrown(&mut solver, 1, 1000.0, 60.0);
        for (id, ground) in [(2, &floor), (3, &nothing), (4, &floor)] {
            solver.bind_environment(ground);
            step(&mut solver, 2);
            thrown(&mut solver, id, 5.0 + 0.1 * f64::from(part), -60.0);
            step(&mut solver, 10);
            let height = solver.body(DynamicsBodyId(id)).unwrap().translation[1];
            assert_eq!(height > -0.1, id != 3, "{id} is at {height}");
            solver.remove_body(DynamicsBodyId(id));
        }
    }
}

/// A long wall that lands on one end slaps down over its whole length. The end
/// still in the air is stopped by the same contact as the end on the ground.
#[test]
fn a_wall_that_slaps_down_stays_out_of_the_ground() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let ground = DynamicsShape::Cuboid {
        half_extents: [20.0, 1.0, 20.0],
    };
    let ground = DynamicsBodyInput {
        locked_translation_axes: [true; 3],
        locked_rotation_axes: [true; 3],
        ..solid_body(OTHER, ground, [0.0, -1.0, 0.0])
    };
    solver.insert_body(ground).unwrap();
    let (sin, cos) = 0.35_f64.sin_cos();
    let pose = VoxelBodyPose {
        translation: WorldPos::new(-3.0, 0.02, 0.0),
        rotation: [0.0, 0.0, sin, cos],
    };
    let input = DynamicsVoxelBodyInput::new(BODY, PILLAR.density);
    let mut wall = block([64, 8, 32], pose);
    solver.insert_voxel_body(input, &wall).unwrap();
    let mut deepest = 0.0_f64;
    for _ in 0..90 {
        step(&mut solver, 1);
        wall.set_pose(solver.voxel_body_pose(BODY).unwrap());
        for corner in [[0.0; 3], [8.0, 0.0, 0.0]] {
            deepest = deepest.max(-world_of(&wall, corner)[1]);
        }
    }
    assert!(deepest < 0.01, "{deepest}");
    assert!(world_of(&wall, [8.0, 0.0, 0.0])[1] < 0.01, "it lies down");
}

/// Whatever is thrown at a wall of voxels stops at it, however near the wall a
/// step leaves it, and bounces along it without upsetting the solver.
#[test]
fn ordinary_bodies_thrown_at_voxels_stop_at_them() {
    let shapes = [
        (DynamicsShape::Sphere { radius: 0.1 }, 0.1),
        (DynamicsShape::Sphere { radius: 0.25 }, 0.25),
        (
            DynamicsShape::Cuboid {
                half_extents: [0.1; 3],
            },
            0.1,
        ),
        (
            DynamicsShape::CapsuleY {
                half_height: 0.2,
                radius: 0.1,
            },
            0.1,
        ),
    ];
    let wall = block([32, 32, 1], at(-2.0, -2.0, -VOXEL_SIZE)).with_support([l(0, 0, 0)]);
    for (shape, reach) in shapes {
        for speed in [10.0, 20.0, 40.0] {
            for sideways in [0.0, 3.0] {
                for millimetres in 0..30 {
                    let mut solver = DynamicsSolver::new([0.0; 3]);
                    let input = DynamicsVoxelBodyInput::new(OTHER, DOOR.density);
                    solver.insert_voxel_body(input, &wall).unwrap();
                    let gap = 0.001 * f64::from(millimetres) + speed * TICK;
                    let thrown = DynamicsBodyInput {
                        linear_velocity: [sideways, 0.0, -speed],
                        continuous_collision: true,
                        ..solid_body(BODY, shape.clone(), [0.013, 0.021, gap + reach])
                    };
                    solver.insert_body(thrown).unwrap();
                    step(&mut solver, 6);
                    let past = reach - solver.body(BODY).unwrap().translation[2];
                    assert!(past < 0.02, "{shape:?} at {speed} from {gap}: {past}");
                }
            }
        }
    }
}

/// A wall of voxels stops what is thrown at it however the wall is turned.
#[test]
fn a_turned_wall_of_voxels_stops_what_is_thrown_at_it() {
    let shapes = [
        DynamicsShape::Sphere { radius: 0.1 },
        DynamicsShape::Cuboid {
            half_extents: [0.1; 3],
        },
        DynamicsShape::CapsuleY {
            half_height: 0.2,
            radius: 0.1,
        },
    ];
    let (mut through, mut throws) = (Vec::new(), 0);
    for turn in [[0.0, 0.0, 0.0], [0.0, 1.6, 0.0], [0.5, 2.5, 0.3]] {
        let turn = Rotation::from_scaled_axis(Vector::from_array(turn));
        let place = |x, y, z| (turn * Vector::new(x, y, z)).to_array();
        let [x, y, z] = place(-2.0, -2.0, -VOXEL_SIZE);
        let pose = VoxelBodyPose {
            rotation: turn.to_array(),
            ..at(x, y, z)
        };
        let wall = block([32, 32, 1], pose).with_support([l(0, 0, 0)]);
        for shape in shapes.clone() {
            for speed in [20.0, 60.0, 150.0] {
                for part in 0..10 {
                    let mut solver = DynamicsSolver::new([0.0; 3]);
                    let input = DynamicsVoxelBodyInput::new(OTHER, DOOR.density);
                    solver.insert_voxel_body(input, &wall).unwrap();
                    let from = 0.15 + speed * TICK * (0.5 + 0.1 * f64::from(part));
                    let thrown = DynamicsBodyInput {
                        rotation: turn.to_array(),
                        linear_velocity: place(0.1 * speed, 0.0, -speed),
                        continuous_collision: true,
                        ..solid_body(BODY, shape.clone(), place(-0.5, 0.02, from))
                    };
                    solver.insert_body(thrown).unwrap();
                    step(&mut solver, 4);
                    let at = Vector::from_array(solver.body(BODY).unwrap().translation);
                    throws += 1;
                    if (turn.inverse() * at).z < 0.0 {
                        through.push(format!("{turn:?}, {shape:?}, {speed} m/s, {part}"));
                    }
                }
            }
        }
    }
    let count = through.len();
    assert_eq!(count, 0, "of {throws} throws: {:#?}", through.first());
}

/// A crowd is stepped on several threads, which finish in another order every
/// time, and falls the same way every time.
#[test]
fn a_crowd_falls_the_same_way_every_time() {
    const EDGE: u64 = 5;
    let fall = || {
        let mut solver = world();
        for id in 0..EDGE.pow(3) {
            let cell = [id % EDGE, id / EDGE % EDGE, id / EDGE / EDGE].map(|cell| cell as f64);
            let [x, y, z] = cell.map(|cell| (cell - 2.0) * 0.5);
            let mut input = DynamicsVoxelBodyInput::new(DynamicsBodyId(id), 1000.0);
            input.linear_velocity = [z * 4.0, x, -y * 3.0];
            input.continuous_collision = true;
            let body = block([4; 3], at(x, y + 2.0, z));
            assert_eq!(solver.insert_voxel_body(input, &body), Ok(None));
        }
        step(&mut solver, 60);
        (0..EDGE.pow(3))
            .map(move |id| solver.body(DynamicsBodyId(id)).unwrap())
            .collect::<Vec<_>>()
    };
    let first = fall();
    for _ in 0..3 {
        assert!(fall() == first);
    }
}

/// A table of 3 cm cells: a top 24 by 2 by 16 on four legs 2 by 2, 22 high.
fn table(pose: VoxelBodyPose) -> VoxelBody {
    let dims = ChunkDims::new(24, 24, 16).unwrap();
    let mut values = vec![VoxelValue::EMPTY; dims.volume() as usize];
    for (index, value) in values.iter_mut().enumerate() {
        let [x, y, z] = [index % 24, index / 24 % 24, index / (24 * 24)];
        let leg = !(2..22).contains(&x) && !(2..14).contains(&z);
        if y >= 22 || leg {
            *value = WOOD;
        }
    }
    let body = VoxelBody::new(dims, 0.03125, &values).unwrap();
    body.with_pose(pose)
}

/// A solver with a floor whose top is at 0.
fn floored() -> DynamicsSolver {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let floor = DynamicsBodyId(1_000_000);
    let mut slab = DynamicsVoxelBodyInput::new(floor, 1000.0);
    slab.sleeping = true;
    let body = block_of(0.5, [64, 1, 64], at(-16.0, -0.5, -16.0));
    let held: Vec<_> = body.solid().iter().take(1).collect();
    solver
        .insert_voxel_body(slab, &body.with_support(held))
        .unwrap();
    solver
}

#[test]
fn a_body_of_a_kind_weighs_and_falls_as_one_alone_and_a_cut_is_its_own() {
    let mut solver = floored();
    let mut alone = floored();
    let kind = table(VoxelBodyPose::IDENTITY).of_kind(VoxelBodyKind(3));
    let input = |id: u64| DynamicsVoxelBodyInput::new(DynamicsBodyId(id), 600.0);
    let stands = |x: f64| at(x, 0.0, 0.0);
    solver
        .insert_voxel_body(input(9), &kind.clone().with_pose(stands(4.0)))
        .unwrap();
    let first = kind.clone().with_pose(stands(0.0));
    let mut shared = Edited::insert(&mut solver, input(1), first);
    let mut own = Edited::insert(&mut alone, input(1), table(stands(0.0)));
    assert_eq!(solver.voxel_body_mass(BODY), alone.voxel_body_mass(BODY));
    assert_eq!(
        solver.voxel_body_mass(BODY),
        solver.voxel_body_mass(DynamicsBodyId(9))
    );
    // Without two of its legs it tips over; the other goes on standing.
    let legs = |[x, y, z]: [u32; 3]| y < 22 && z < 2 && !(2..22).contains(&x);
    shared.cut(&mut solver, legs);
    own.cut(&mut alone, legs);
    for _ in 0..90 {
        solver.step(TICK, 1, &[]).unwrap();
        alone.step(TICK, 1, &[]).unwrap();
    }
    let [here, there] = [&solver, &alone].map(|solver| solver.voxel_body_pose(BODY).unwrap());
    assert!(here.rotation[0].abs() > 0.1, "it stands: {here:?}");
    let apart = (here.translation - there.translation).length();
    assert!(apart < 1e-3, "{here:?} and {there:?}");
    let other = solver.voxel_body_pose(DynamicsBodyId(9)).unwrap();
    assert!((other.translation - WorldPos::new(4.0, 0.0, 0.0)).length() < 5e-3);
    assert!(other.rotation[3] > 0.999_99);
}
