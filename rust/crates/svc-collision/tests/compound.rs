//! Bodies made of several shapes (#12294): together they weigh, float, blow
//! about and collide as what they make up.

use std::sync::Arc;

use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
use core_voxel::VoxelValue;
use rapier3d_f64::prelude::{Rotation, Vector};

use svc_collision::{
    submerged, CollisionProjection, DynamicsBodyId, DynamicsBodyInput, DynamicsCompound,
    DynamicsConvex, DynamicsPart, DynamicsRayFilter, DynamicsShape, DynamicsSolver,
    DynamicsWaterPlane, DynamicsWind,
};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

const TICK: f64 = 1.0 / 60.0;
const GRAVITY: [f64; 3] = [0.0, -9.81, 0.0];
const LEVEL: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

fn body(id: u64, shape: DynamicsShape, mass: f64, translation: [f64; 3]) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id: DynamicsBodyId(id),
        translation,
        rotation: LEVEL,
        shape,
        mass,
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

fn cuboid(half_extents: [f64; 3]) -> DynamicsShape {
    DynamicsShape::Cuboid { half_extents }
}

fn part(shape: DynamicsShape, translation: [f64; 3]) -> DynamicsPart {
    DynamicsPart {
        translation,
        rotation: LEVEL,
        shape,
    }
}

fn compound(parts: Vec<DynamicsPart>) -> DynamicsShape {
    DynamicsShape::Compound(Arc::new(DynamicsCompound::new(parts)))
}

/// The corners of a box, and points within it that its hull leaves out.
fn hull(centre: [f64; 3], half: [f64; 3]) -> DynamicsShape {
    let corners = (0..8).map(|corner| {
        std::array::from_fn(|axis| {
            let side = if corner >> axis & 1 == 0 { -1.0 } else { 1.0 };
            centre[axis] + side * half[axis]
        })
    });
    let points: Vec<_> = corners.chain([centre]).collect();
    DynamicsShape::Convex(Arc::new(DynamicsConvex::of(&points).unwrap()))
}

/// The box [-1, 1] × [-0.3, 0.3] × [-0.5, 0.5], cut into three.
fn cut_box() -> DynamicsShape {
    compound(vec![
        part(cuboid([0.25, 0.3, 0.5]), [-0.75, 0.0, 0.0]),
        // The same as a hull, and as a box on its side.
        part(hull([0.1, 0.0, 0.0], [0.5, 0.3, 0.5]), [-0.1, 0.0, 0.0]),
        DynamicsPart {
            rotation: [
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
            ..part(cuboid([0.3, 0.25, 0.5]), [0.75, 0.0, 0.0])
        },
    ])
}

fn close(a: [f64; 3], b: [f64; 3], within: f64) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= within)
}

/// An open box: a floor and four walls, their inside 2 × 1 × 2 m.
fn tray() -> DynamicsShape {
    compound(vec![
        part(cuboid([1.1, 0.1, 1.1]), [0.0, 0.0, 0.0]),
        part(cuboid([0.05, 0.5, 1.1]), [-1.05, 0.6, 0.0]),
        part(cuboid([0.05, 0.5, 1.1]), [1.05, 0.6, 0.0]),
        part(cuboid([1.0, 0.5, 0.05]), [0.0, 0.6, -1.05]),
        part(cuboid([1.0, 0.5, 0.05]), [0.0, 0.6, 1.05]),
    ])
}

/// Weighed and floated, a box cut into parts is the box.
#[test]
fn parts_of_a_box_weigh_and_float_as_the_box() {
    let whole = cuboid([1.0, 0.3, 0.5]);
    let mut solver = DynamicsSolver::new(GRAVITY);
    let turn = 0.4_f64;
    for (id, shape) in [(1, whole.clone()), (2, cut_box())] {
        let at = [20.0 * id as f64, 0.1, 0.0];
        solver
            .insert_body(DynamicsBodyInput {
                rotation: [0.0, 0.0, (0.5 * turn).sin(), (0.5 * turn).cos()],
                ..body(id, shape, 700.0, at)
            })
            .unwrap();
    }
    let [one, two] = [1, 2].map(|id| solver.body_mass(DynamicsBodyId(id)).unwrap());
    assert!((one.0 - 700.0).abs() < 1.0e-9 && (two.0 - 700.0).abs() < 1.0e-9);
    assert!(close(two.1.center_of_mass, [0.0; 3], 1.0e-12));
    let mut moments = [one, two].map(|(_, mass)| mass.principal_inertia);
    // The axes may come in another order.
    moments
        .iter_mut()
        .for_each(|all| all.sort_by(f64::total_cmp));
    assert!(close(moments[0], moments[1], 1.0e-6), "{moments:?}");

    solver
        .set_water(
            vec![DynamicsWaterPlane {
                min: [-1000.0; 2],
                max: [1000.0; 2],
                surface: 0.0,
                current: [0.0; 2],
                density: 1000.0,
                linear_drag: 1.0,
                angular_drag: 1.0,
            }],
            [1, 2].map(DynamicsBodyId),
        )
        .unwrap();
    for step in 0..300 {
        solver.step(TICK, 1, &[]).unwrap();
        let [one, two] = [1, 2].map(|id| solver.body(DynamicsBodyId(id)).unwrap());
        let two_at = [
            two.translation[0] - 20.0,
            two.translation[1],
            two.translation[2],
        ];
        assert!(
            close(one.translation, two_at, 2.0e-3),
            "{step}: {one:?} {two:?}"
        );
        assert!(close(one.angular_velocity, two.angular_velocity, 5.0e-3));
    }
}

/// The wind pushes at a body's outline: what stands behind something else, or
/// inside it, is not pushed again.
#[test]
fn a_wind_pushes_at_the_outline_of_a_body() {
    let post = |x: f64| part(cuboid([0.1, 1.0, 0.1]), [x, 0.0, 0.0]);
    // What they show along x and along z, in square metres.
    let bodies = [
        (cut_box(), [0.6, 1.2]),
        (hull([0.0; 3], [1.0, 0.3, 0.5]), [0.6, 1.2]),
        (compound(vec![post(-1.0), post(0.0), post(1.0)]), [0.4, 1.2]),
        (tray(), [2.2 * 1.2; 2]),
    ];
    for (shape, areas) in bodies {
        for (axis, area) in [0, 2].into_iter().zip(areas) {
            let mut solver = DynamicsSolver::new([0.0; 3]);
            let id = DynamicsBodyId(1);
            let still = body(1, shape.clone(), 1000.0, [0.0; 3]);
            solver.insert_body(still).unwrap();
            let mut wind = [0.0; 3];
            wind[axis] = 10.0;
            let wind = DynamicsWind { wind, drag: 0.6 };
            solver.set_body_wind(id, Some(wind)).unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            let pushed = solver.body(id).unwrap().linear_velocity[axis] * 1000.0 / TICK;
            let expected = 0.6 * area * 100.0;
            // A thin post is a few rays wide.
            assert!(
                (pushed - expected).abs() < 0.1 * expected,
                "{pushed} for {expected}: {shape:?}"
            );
        }
    }
}

/// Any one shape, by itself or as the only one of several.
#[test]
fn a_part_floats_wherever_it_is_placed() {
    let place = [0.3, -0.2, 0.5];
    let turn = [
        0.18257418583505536,
        0.3651483716701107,
        0.5477225575051661,
        0.7302967433402214,
    ];
    let shapes = [
        cuboid([0.4, 0.2, 0.7]),
        hull([0.0; 3], [0.4, 0.2, 0.7]),
        DynamicsShape::CylinderY {
            half_height: 0.5,
            radius: 0.3,
        },
        DynamicsShape::CapsuleY {
            half_height: 0.5,
            radius: 0.3,
        },
        DynamicsShape::Sphere { radius: 0.4 },
    ];
    for shape in shapes {
        for level in [-0.6, -0.3, 0.0, 0.2, 0.9] {
            let alone = submerged(&shape, place.into(), rotation(turn), level);
            let one = compound(vec![DynamicsPart {
                translation: place,
                rotation: turn,
                shape: shape.clone(),
            }]);
            let placed = submerged(&one, [0.0; 3].into(), rotation(LEVEL), level);
            assert!((alone.volume - placed.volume).abs() < 1.0e-12, "{shape:?}");
            assert!((alone.centroid - placed.centroid).length() < 1.0e-9);
        }
    }
    // A box and its hull hold the same water.
    for level in [-0.4, 0.0, 0.3] {
        let [one, two] = [cuboid([0.4, 0.2, 0.7]), hull([0.0; 3], [0.4, 0.2, 0.7])]
            .map(|shape| submerged(&shape, place.into(), rotation(turn), level));
        assert!((one.volume - two.volume).abs() < 1.0e-12);
        assert!((one.centroid - two.centroid).length() < 1.0e-9);
    }
}

/// A hull with sloping sides, and a deck on two lying cylinders, hold as much
/// water at any tilt as a fine sampling finds, with its middle where that does.
#[test]
fn a_tilted_hull_and_a_body_of_several_shapes_match_a_fine_sampling() {
    let half = |y: f64| [0.9 + y, 0.35 + 0.625 * y];
    let corners: Vec<[f64; 3]> = (0..8)
        .map(|corner| {
            let y = if corner < 4 { 0.0 } else { 0.4 };
            let [x, z] = half(y);
            let side = |bit: i32| if corner >> bit & 1 == 0 { -1.0 } else { 1.0 };
            [side(0) * x, y, side(1) * z]
        })
        .collect();
    let punt = DynamicsShape::Convex(Arc::new(DynamicsConvex::of(&corners).unwrap()));
    let float = |z: f64| DynamicsPart {
        rotation: Rotation::from_rotation_z(std::f64::consts::FRAC_PI_2).to_array(),
        ..part(
            DynamicsShape::CylinderY {
                half_height: 1.0,
                radius: 0.25,
            },
            [0.0, 0.0, z],
        )
    };
    let deck = part(cuboid([0.9, 0.05, 0.8]), [0.0, 0.3, 0.0]);
    let catamaran = compound(vec![deck, float(-0.6), float(0.6)]);
    let in_punt = |p: Vector| {
        let [x, z] = half(p.y);
        (0.0..=0.4).contains(&p.y) && p.x.abs() <= x && p.z.abs() <= z
    };
    let in_catamaran = |p: Vector| {
        let float = |z: f64| p.x.abs() <= 1.0 && p.y.hypot(p.z - z) <= 0.25;
        let deck = p.x.abs() <= 0.9 && (p.y - 0.3).abs() <= 0.05 && p.z.abs() <= 0.8;
        deck || float(-0.6) || float(0.6)
    };
    let inside: [&dyn Fn(Vector) -> bool; 2] = [&in_punt, &in_catamaran];
    const ACROSS: i32 = 130;
    const REACH: f64 = 1.5;
    let cell = 2.0 * REACH / f64::from(ACROSS);
    for (shape, inside) in [punt, catamaran].iter().zip(inside) {
        for (tilt, level) in [(0.1, 0.12), (0.3, 0.0), (0.7, 0.25), (1.4, -0.2)] {
            let turn = Rotation::from_rotation_x(0.6 * tilt) * Rotation::from_rotation_z(tilt);
            let (mut count, mut sum) = (0.0, Vector::ZERO);
            let at = |i: i32| (f64::from(i) + 0.5) * cell - REACH;
            // Layers from the surface down.
            let below = |j: i32| level - (f64::from(j) + 0.5) * cell;
            for n in 0..ACROSS.pow(3) {
                let (i, j, k) = (n % ACROSS, n / ACROSS % ACROSS, n / ACROSS / ACROSS);
                let p = Vector::new(at(i), below(j), at(k));
                if inside(turn.inverse() * p) {
                    count += 1.0;
                    sum += p;
                }
            }
            let water = submerged(shape, Vector::ZERO, turn, level);
            let volume = count * cell.powi(3);
            let apart = (water.centroid - sum / count).length();
            assert!(
                (water.volume - volume).abs() < 0.02 * volume && apart < 0.01,
                "tilt {tilt}, surface {level}: {water:?} against {volume} at {}",
                sum / count
            );
        }
    }
}

fn rotation([x, y, z, w]: [f64; 4]) -> Rotation {
    Rotation::from_xyzw(x, y, z, w)
}

/// What is hollow is hollow: a ball dropped into a tray lies on its floor,
/// and is one contact however many of the parts it touches.
#[test]
fn a_ball_lies_in_a_tray_made_of_boxes() {
    for swapped in [false, true] {
        let (tray_id, ball_id) = if swapped { (2, 1) } else { (1, 2) };
        let mut solver = DynamicsSolver::new(GRAVITY);
        let ball = body(
            ball_id,
            DynamicsShape::Sphere { radius: 0.2 },
            5.0,
            [0.7, 1.5, 0.7],
        );
        let tray = body(tray_id, tray(), 100.0, [0.0; 3]);
        let mut bodies = [tray, ball];
        bodies.sort_by_key(|body| body.id);
        for mut body in bodies {
            // Its share is not in a contact's impulse.
            body.friction = 0.0;
            solver.insert_body(body).unwrap();
        }
        // Tipped toward a corner.
        let (x, z) = (-0.15_f64, 0.15_f64);
        let norm = (1.0 + x * x + z * z).sqrt();
        let tipped = [z / norm, 0.0, x / norm, 1.0 / norm];
        solver
            .set_body_kinematic(DynamicsBodyId(tray_id), Some(([0.0; 3], tipped)))
            .unwrap();
        for _ in 0..600 {
            solver.step(TICK, 1, &[]).unwrap();
        }
        let ball = solver.body(DynamicsBodyId(ball_id)).unwrap();
        // Against the floor and both walls of the corner, in the tray's space.
        let local = rotation(tipped).inverse() * Vector::from(ball.translation);
        assert!(close(local.to_array(), [0.8, 0.3, 0.8], 0.02), "{local:?}");
        let [contact] = solver.contacts() else {
            panic!("{:?}", solver.contacts());
        };
        // It carries the ball: what its three parts do adds up to its weight.
        let weight = 5.0 * 9.81 * TICK;
        let onto_ball = if contact.first.0 == ball_id {
            -1.0
        } else {
            1.0
        };
        let up = contact.impulse.map(|value| onto_ball * value);
        assert!(close(up, [0.0, weight, 0.0], 0.05 * weight), "{contact:?}");
        assert!(contact.impulse_magnitude > weight);
    }
}

/// Another body meets the part that is there, and nothing between them.
#[test]
fn a_body_passes_where_there_is_no_part() {
    // A gate: two posts 2 m apart.
    let gate = compound(vec![
        part(cuboid([0.1, 1.0, 0.1]), [-1.0, 0.0, 0.0]),
        part(cuboid([0.1, 1.0, 0.1]), [1.0, 0.0, 0.0]),
    ]);
    for (x, through) in [(0.0, true), (0.9, false)] {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        solver
            .insert_body(body(1, gate.clone(), 1.0e6, [0.0; 3]))
            .unwrap();
        solver
            .insert_body(DynamicsBodyInput {
                linear_velocity: [0.0, 0.0, 5.0],
                ..body(
                    2,
                    DynamicsShape::Sphere { radius: 0.3 },
                    1.0,
                    [x, 0.0, -2.0],
                )
            })
            .unwrap();
        solver.step(TICK, 60, &[]).unwrap();
        let at = solver.body(DynamicsBodyId(2)).unwrap().translation;
        assert_eq!(at[2] > 1.0, through, "{at:?}");
        // A ray along its way sees the same.
        let from = [x, 0.0, -2.0];
        let filter = DynamicsRayFilter {
            collision_mask: u32::MAX,
            ignore: Some(DynamicsBodyId(2)),
        };
        let hit = solver.cast_ray([from[0] + 0.05, 0.0, -2.0], [0.0, 0.0, 1.0], 10.0, filter);
        assert_eq!(hit.is_none(), through, "{hit:?}");
        if let Some(hit) = hit {
            assert!((hit.distance - 1.9).abs() < 1.0e-3, "{hit:?}");
        }
    }
}

/// A barrel rolls on its side, and stands on its end.
#[test]
fn a_barrel_rolls_along_a_deck_and_comes_to_rest() {
    let barrel = DynamicsShape::CylinderY {
        half_height: 0.5,
        radius: 0.36,
    };
    let mut solver = DynamicsSolver::new(GRAVITY);
    let deck = part(cuboid([20.0, 0.1, 3.0]), [0.0, -0.1, 0.0]);
    let rail = part(cuboid([20.0, 0.5, 0.1]), [0.0, 0.5, 3.0]);
    solver
        .insert_body(body(1, compound(vec![deck, rail]), 1.0, [0.0; 3]))
        .unwrap();
    solver
        .set_body_kinematic(DynamicsBodyId(1), Some(([0.0; 3], LEVEL)))
        .unwrap();
    let half = std::f64::consts::FRAC_1_SQRT_2;
    solver
        .insert_body(DynamicsBodyInput {
            // Lying across the way it goes.
            rotation: [half, 0.0, 0.0, half],
            linear_velocity: [1.5, 0.0, 0.0],
            ..body(2, barrel.clone(), 40.0, [-3.0, 0.36, 0.0])
        })
        .unwrap();
    solver
        .insert_body(body(3, barrel, 40.0, [-8.0, 0.5, 0.0]))
        .unwrap();
    solver.step(TICK, 60, &[]).unwrap();
    let rolling = solver.body(DynamicsBodyId(2)).unwrap();
    let rim = rolling.angular_velocity[2] * -0.36;
    assert!(rolling.linear_velocity[0] > 0.5, "{rolling:?}");
    assert!(
        (rolling.linear_velocity[0] - rim).abs() < 0.05,
        "{rolling:?}"
    );
    for _ in 0..2400 {
        solver.step(TICK, 1, &[]).unwrap();
    }
    let rolled = solver.body(DynamicsBodyId(2)).unwrap();
    assert!(rolled.linear_velocity[0].abs() < 0.02, "{rolled:?}");
    assert!((rolled.translation[1] - 0.36).abs() < 0.01, "{rolled:?}");
    let standing = solver.body(DynamicsBodyId(3)).unwrap();
    assert!(
        close(standing.translation, [-8.0, 0.5, 0.0], 0.01),
        "{standing:?}"
    );
}

/// A shape that would leave the solver without a number is refused, and takes
/// nothing with it.
#[test]
fn a_shape_without_a_number_is_refused() {
    let mut solver = DynamicsSolver::new(GRAVITY);
    let nan = f64::NAN;
    for shape in [
        compound(Vec::new()),
        compound(vec![part(cuboid([1.0, nan, 1.0]), [0.0; 3])]),
        compound(vec![part(cuboid([1.0; 3]), [nan, 0.0, 0.0])]),
        compound(vec![DynamicsPart {
            rotation: [0.0; 4],
            ..part(cuboid([1.0; 3]), [0.0; 3])
        }]),
    ] {
        assert!(solver.insert_body(body(1, shape, 1.0, [0.0; 3])).is_err());
        assert!(solver.body(DynamicsBodyId(1)).is_none());
    }
    // Points on a line have no hull.
    let line = [0.0, 1.0, 2.0, 3.0].map(|along| [along, 0.0, 0.0]);
    assert!(DynamicsConvex::of(&line).is_none());
    assert!(DynamicsConvex::of(&[[nan; 3]; 5]).is_none());
    // A size below zero is taken as its magnitude, with a word about it.
    let turned = compound(vec![part(cuboid([-1.0, 1.0, 1.0]), [0.0; 3])]);
    let perceived = solver.insert_body(body(1, turned, 1.0, [0.0; 3])).unwrap();
    assert!(perceived.is_some());
}

/// A hull's flat face may have any number of corners, and holds things level
/// all over it. Contacts once knew the first four only: elsewhere on the face
/// a body stood on one point and crept, on this floor 7 cm in half a minute.
#[test]
fn a_face_with_many_corners_holds_things_where_they_stand() {
    // A ship's floor, long and pointed: its flat faces have 26 corners.
    let floor: Vec<[f64; 3]> = (0..=12)
        .flat_map(|station| {
            let along = f64::from(station) / 6.0 - 1.0;
            let side = 2.5 * (1.0 - 0.8 * along * along);
            [-0.2, 0.0]
                .into_iter()
                .flat_map(move |y| [-side, side].into_iter().map(move |x| [x, y, along * 15.0]))
        })
        .collect();
    let floor = DynamicsShape::Convex(Arc::new(DynamicsConvex::of(&floor).unwrap()));
    let heel = Rotation::from_axis_angle(Vector::Z, 0.5f64.to_radians());
    let half_height = 0.5;
    let barrel = DynamicsShape::CylinderY {
        half_height,
        radius: 0.33,
    };
    let places = [[0.0, 0.0], [-1.3, 5.2], [1.0, -4.0], [0.2, 13.0]];
    for shape in [cuboid([0.3, half_height, 0.3]), barrel] {
        let mut solver = DynamicsSolver::new(GRAVITY);
        let mut ground = body(1, floor.clone(), 1000.0, [0.0; 3]);
        ground.rotation = heel.to_array();
        solver.insert_body(ground).unwrap();
        solver
            .set_body_kinematic(DynamicsBodyId(1), Some(([0.0; 3], heel.to_array())))
            .unwrap();
        for (index, [x, z]) in places.into_iter().enumerate() {
            let at = heel * Vector::new(x, half_height, z);
            let mut standing = body(2 + index as u64, shape.clone(), 90.0, at.to_array());
            standing.rotation = heel.to_array();
            solver.insert_body(standing).unwrap();
        }
        for _ in 0..600 {
            solver.step(TICK, 1, &[]).unwrap();
        }
        for (index, [x, z]) in places.into_iter().enumerate() {
            let now = solver.body(DynamicsBodyId(2 + index as u64)).unwrap();
            let now = heel.inverse() * Vector::from_array(now.translation);
            let crept = now.distance(Vector::new(x, half_height, z));
            assert!(crept < 0.002, "{shape:?} at {x}, {z} crept {crept} m");
        }
    }
}

/// Ground comes and goes with the chunks a worker has ready, never at the same
/// step twice. What is far from a pile of bodies does not move it: the pile
/// goes the same way to the last bit, bodies added meanwhile too.
#[test]
fn a_pile_goes_the_same_way_whenever_far_ground_comes() {
    let far = |solid: bool| {
        let (dims, grid) = (ChunkDims::cubic(16).unwrap(), GridId::new(0));
        let mut world = VoxelWorld::new(VoxelGridSpec::new(grid, 1.0, dims).unwrap());
        for at in 0..if solid { 25 } else { 0 } {
            let mut chunk = VoxelChunk::new(grid, dims);
            for x in 0..16 {
                let cell = LocalVoxelCoord::new(x, x * 7 % 16, x);
                chunk.set(cell, VoxelValue::solid_raw(1)).unwrap();
            }
            world.insert(ChunkCoord::new(at % 5 - 2, -40, at / 5 - 2), chunk);
        }
        CollisionProjection::build(&world)
    };
    let (far, none) = (far(true), far(false));
    let tray = compound(vec![
        part(cuboid([2.0, 0.1, 2.0]), [0.0, -0.1, 0.0]),
        part(cuboid([2.0, 2.0, 0.1]), [0.0, 1.0, 2.1]),
        part(cuboid([2.0, 2.0, 0.1]), [0.0, 1.0, -2.1]),
        part(cuboid([0.1, 2.0, 2.0]), [2.1, 1.0, 0.0]),
        part(cuboid([0.1, 2.0, 2.0]), [-2.1, 1.0, 0.0]),
    ]);
    let thing = compound(vec![
        part(cuboid([0.3, 0.1, 0.1]), [0.0; 3]),
        part(cuboid([0.1, 0.3, 0.1]), [0.2, 0.1, 0.0]),
        part(DynamicsShape::Sphere { radius: 0.2 }, [-0.3, 0.0, 0.0]),
    ]);
    // The step at which far ground comes; it goes again 80 steps later, on
    // each side of the one at which more bodies are added.
    let play = |comes: u32| {
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver
            .insert_body(body(1, tray.clone(), 100.0, [0.0; 3]))
            .unwrap();
        let add = |solver: &mut DynamicsSolver, ids: std::ops::Range<u64>| {
            for id in ids {
                let at = [
                    (id % 3) as f64 - 1.0,
                    0.5 + 0.2 * id as f64,
                    (id % 2) as f64,
                ];
                solver
                    .insert_body(body(id, thing.clone(), 5.0, at))
                    .unwrap();
            }
        };
        add(&mut solver, 2..10);
        let mut path = Vec::new();
        for step in 0..400 {
            if step == comes {
                solver.bind_environment(&far);
            }
            if step == comes + 80 {
                solver.bind_environment(&none);
            }
            if step == 100 {
                add(&mut solver, 10..14);
            }
            let tilt = 0.4 * (f64::from(step) * TICK * 3.0).sin();
            let turn = Rotation::from_axis_angle(Vector::Z, tilt).to_array();
            solver
                .set_body_kinematic(DynamicsBodyId(1), Some(([0.0; 3], turn)))
                .unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            path.extend((2..14).filter_map(|id| solver.body(DynamicsBodyId(id))));
        }
        path
    };
    let first = play(5);
    for comes in [15, 40, 1000] {
        let other = play(comes);
        let apart = first.iter().zip(&other).position(|(one, two)| one != two);
        assert_eq!(apart, None, "ground that came at step {comes}");
    }
}
