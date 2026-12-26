//! The contacts of a Parry `Voxels` with a scene of boxes and with another,
//! straight from Parry.

use std::collections::BTreeSet;

use parry3d_f64::math::{IVector, Pose, Vector};
use parry3d_f64::query::details::{
    contact_manifolds_voxels_composite_shape, contact_manifolds_voxels_voxels, VoxelsMotion,
};
use parry3d_f64::query::{ContactManifold, DefaultQueryDispatcher, PersistentQueryDispatcher};
use parry3d_f64::shape::{Compound, Shape, SharedShape, TriMesh, TriMeshFlags, Voxels};

const CELL: f64 = 0.0625;
/// How many columns of cells a pillar is each way, and how high its cut goes
/// up and down.
const WIDE: i64 = 16;
const RAGGED: i64 = 6;
const HIGH: i64 = 20;
/// A column's own box and the eight around it.
const AROUND: usize = 9;

/// Where the cut goes through a column.
fn cut(x: i64, z: i64) -> i64 {
    (x * 7 + z * 5 + x * z * 3) % RAGGED
}

/// A pillar cut raggedly, back on its stub: each of its columns stands on the
/// box it was cut from, and is asked about no more than those around it. Every
/// voxel of the cut was tested with nearly every box of it (#12289).
#[test]
fn a_pillar_on_its_ragged_stub_meets_each_box_under_it_and_few_others() {
    let columns = || (0..WIDE).flat_map(|x| (0..WIDE).map(move |z| (x, z)));
    let cells: Vec<_> = columns()
        .flat_map(|(x, z)| (cut(x, z)..HIGH).map(move |y| IVector::new(x, y, z)))
        .collect();
    let pillar = Voxels::new(Vector::splat(CELL), &cells);
    let boxes = columns().map(|(x, z)| {
        let height = (cut(x, z) + RAGGED) as f64;
        let middle = Vector::new(x as f64 + 0.5, height / 2.0 - RAGGED as f64, z as f64 + 0.5);
        let half = Vector::new(0.5, height / 2.0, 0.5) * CELL;
        (
            Pose::from_translation(middle * CELL),
            SharedShape::cuboid(half.x, half.y, half.z),
        )
    });
    let stub = Compound::new(boxes.collect());

    let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
    DefaultQueryDispatcher
        .contact_manifolds(
            &Pose::IDENTITY,
            &pillar,
            &stub,
            2.0e-3,
            &mut manifolds,
            &mut None,
        )
        .expect("voxels and a compound");

    let under: BTreeSet<u32> = manifolds
        .iter()
        .filter(|manifold| manifold.local_n1.y < -0.999 && !manifold.points.is_empty())
        .map(|manifold| manifold.subshape2)
        .collect();
    assert_eq!(under.len(), columns().count(), "boxes stood on");
    // A ragged cut has a few voxels of each column beside those boxes.
    let most = columns().count() * AROUND * 2;
    assert!(manifolds.len() < most, "{} tested", manifolds.len());
}

/// A piece that is blown out of ragged boxes, half a metre in this step, is told
/// of those its flight brings near, not of all within half a metre: that was a
/// few milliseconds for forty voxels (#12819).
#[test]
fn a_piece_blown_out_of_ragged_boxes_meets_those_in_its_way() {
    const ROOM: std::ops::Range<i64> = 6..10;
    const NEAR: f64 = 0.02;
    const MOST: usize = 4000;
    let cells = |wide: i64| {
        (0..wide).flat_map(move |x| (0..wide).flat_map(move |y| (0..wide).map(move |z| [x, y, z])))
    };
    let filled = |[x, y, z]: [i64; 3]| (x * 7 + y * 13 + z * 5 + x * y * 3 + y * z * 11) % 10 < 7;
    let piece: Vec<_> = cells(4)
        .filter(|cell| filled(*cell))
        .map(|[x, y, z]| IVector::new(x, y, z))
        .collect();
    let piece = Voxels::new(Vector::splat(CELL), &piece);
    let boxes = cells(16)
        .filter(|cell| filled(*cell) && !cell.iter().all(|at| ROOM.contains(at)))
        .map(|cell| {
            let [x, y, z] = cell.map(|at| (at - ROOM.start) as f64 + 0.5);
            let half = 0.5 * CELL;
            (
                Pose::from_translation(Vector::new(x, y, z) * CELL),
                SharedShape::cuboid(half, half, half),
            )
        });
    let scene = Compound::new(boxes.collect());
    // The boxes come towards the piece.
    let motion = VoxelsMotion {
        linear: Vector::new(-0.1, 0.05, -0.48),
        angular: Vector::ZERO,
        swing: 0.0,
        near: NEAR,
    };
    let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
    contact_manifolds_voxels_composite_shape(
        &DefaultQueryDispatcher,
        &Pose::IDENTITY,
        &piece,
        &scene,
        motion.linear.length(),
        Some(&motion),
        &mut manifolds,
        &mut None,
        false,
    );
    assert!(manifolds.len() < MOST, "{} told of", manifolds.len());
    let mut ahead = 0;
    for manifold in &manifolds {
        // As far as it gets there if something else turns it aside.
        let to = 0.5 * (motion.linear.length() - motion.linear.dot(manifold.local_n1));
        let closing = |dist: f64| dist <= to + NEAR + 1.0e-9;
        assert!(
            manifold.points.iter().any(|point| closing(point.dist)),
            "{manifold:?}"
        );
        ahead += usize::from(manifold.local_n1.z > 0.9);
    }
    assert!(ahead > 0, "nothing in its way");
}

/// What flies past a wall may hit something on the way that turns it aside, so
/// it is told of the wall if it is within half its way in this step. When it was
/// not, pieces that burst apart ended up in each other (#12819).
#[test]
fn a_cell_that_flies_past_a_wall_is_told_of_it() {
    const NEAR: f64 = 0.02;
    const WAY: f64 = 0.4;
    let cell = Voxels::new(Vector::splat(CELL), &[IVector::ZERO]);
    let middle = Pose::from_translation(Vector::splat(0.5 * CELL));
    let half = 0.5 * CELL;
    let block = Compound::new(vec![(middle, SharedShape::cuboid(half, half, half))]);
    let motion = VoxelsMotion {
        linear: Vector::new(0.0, 0.0, -WAY),
        angular: Vector::ZERO,
        swing: 0.0,
        near: NEAR,
    };
    let told = |to: Vector, gap: f64| {
        let at = Pose::from_translation(to * (CELL + gap));
        [true, false].map(|of_boxes| {
            let mut found: Vec<ContactManifold<(), ()>> = Vec::new();
            let (around, motion) = (&DefaultQueryDispatcher, Some(&motion));
            if of_boxes {
                contact_manifolds_voxels_composite_shape(
                    around, &at, &cell, &block, WAY, motion, &mut found, &mut None, false,
                );
            } else {
                contact_manifolds_voxels_voxels(
                    &at, &cell, &cell, WAY, motion, &mut found, &mut None,
                );
            }
            found.iter().any(|manifold| !manifold.points.is_empty())
        })
    };
    assert_eq!(told(Vector::Z, 0.95 * WAY), [true; 2], "ahead");
    assert_eq!(told(Vector::X, 0.45 * WAY), [true; 2], "beside it");
    assert_eq!(told(Vector::X, 0.6 * WAY), [false; 2], "too far beside it");
    assert_eq!(told(-Vector::Z, 0.1 * WAY), [false; 2], "behind");
}

/// A plate of cells with a checkerboard of single ones on the side `tips` is.
fn studded(wide: i64, tips: i64) -> Voxels {
    let columns = (0..wide).flat_map(|x| (0..wide).map(move |z| (x, z)));
    let cells: Vec<_> = columns
        .flat_map(|(x, z)| {
            let tip = (x + z) % 2 == 0;
            [0].into_iter()
                .chain(tip.then_some(tips))
                .map(move |y| IVector::new(x, y, z))
        })
        .collect();
    Voxels::new(Vector::splat(CELL), &cells)
}

/// Two plates tip to tip: thousands of boxes that each meet one, and corners
/// that four of them share. Every point is there once (#12248).
#[test]
fn two_studded_plates_touch_once_at_each_corner_of_a_stud() {
    const PLATE: i64 = 64;
    const GAP: f64 = 1.0e-3;
    let (below, above) = (studded(PLATE, 1), studded(PLATE, -1));
    let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
    DefaultQueryDispatcher
        .contact_manifolds(
            &Pose::from_translation(Vector::new(0.0, 3.0 * CELL + GAP, 0.0)),
            &below,
            &above,
            2.0 * GAP,
            &mut manifolds,
            &mut None,
        )
        .expect("two voxel shapes");
    let corner = |at: f64| (at / CELL).round() as i64;
    let points = || manifolds.iter().flat_map(|manifold| &manifold.points);
    let corners: BTreeSet<_> = points()
        .map(|point| (corner(point.local_p1.x), corner(point.local_p1.z)))
        .collect();
    // All corners of the grid but two of its own, where there is no stud.
    let studded = (PLATE + 1) * (PLATE + 1) - 2;
    assert_eq!(corners.len() as i64, studded, "corners touched");
    assert_eq!(points().count() as i64, studded, "points");
}

/// Bumpy ground with its vertices listed once, and once more for every
/// triangle that has them, as Parry merges them for the first of the flags.
#[test]
fn edge_normals_once_touched_are_those_made_at_once() {
    const WIDE: u32 = 12;
    let at = |x: u32, z: u32| {
        let (x, z) = (f64::from(x), f64::from(z));
        Vector::new(x, (x * 1.3).sin() + (z * 0.9).cos(), z) * CELL
    };
    let squares = (0..WIDE).flat_map(|z| (0..WIDE).map(move |x| (x, z)));
    let vertices: Vec<_> = squares
        .flat_map(|(x, z)| {
            let [a, b, c, d] = [at(x, z), at(x, z + 1), at(x + 1, z), at(x + 1, z + 1)];
            [a, b, c, c, b, d]
        })
        .collect();
    let triangles: Vec<_> = (0..WIDE * WIDE * 2)
        .map(|triangle| [0, 1, 2].map(|corner| triangle * 3 + corner))
        .collect();
    let mesh = |flags| TriMesh::with_flags(vertices.clone(), triangles.clone(), flags).unwrap();
    let at_once = mesh(TriMeshFlags::FIX_INTERNAL_EDGES);
    let once_touched = mesh(TriMeshFlags::FIX_INTERNAL_EDGES_ONCE_TOUCHED);
    for triangle in 0..triangles.len() as u32 {
        let [expected, found] = [&at_once, &once_touched]
            .map(|mesh| mesh.triangle_normal_constraints(triangle).unwrap());
        assert_eq!(expected.face, found.face);
        for (expected, found) in expected.edges.iter().zip(&found.edges) {
            assert!(
                (expected - found).length() < 1.0e-9,
                "triangle {triangle}: {found:?}, not {expected:?}"
            );
        }
    }
}

/// A piece that lies on another that came to rest leaning. Products make those
/// a mesh of merged boxes, whose long triangles have bounds as large as the
/// piece, and every voxel was tested with nearly all of them: up to 21,000
/// manifolds in each step (#12306).
#[test]
fn a_plate_on_a_leaning_mesh_of_boxes_touches_it_in_few_manifolds() {
    const LONG: i64 = 32;
    const DEPTH: f64 = 0.004;
    let columns = || (0..LONG).flat_map(|x| (0..LONG).map(move |z| (x, z)));
    let rough = |x: i64, z: i64| cut(x / 2, z / 2);
    let cells: Vec<_> = columns()
        .flat_map(|(x, z)| (rough(x, z)..RAGGED + 2).map(move |y| IVector::new(x, y, z)))
        .collect();
    let plate = Voxels::new(Vector::splat(CELL), &cells);

    // What it broke off, as rows of boxes with every side of each, all leaning.
    let lean = Pose::from_parts(
        Vector::new(3.0, 1.0, -2.0),
        parry3d_f64::math::Rotation::from_scaled_axis(Vector::new(0.4, 0.3, -0.5)),
    );
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for level in -4..RAGGED {
        for z in (0..LONG).step_by(2) {
            let solid = |x: i64| x < LONG && level < rough(x, z);
            let mut x = 0;
            while x < LONG {
                let from = x;
                while solid(x) {
                    x += 2;
                }
                if x == from {
                    x += 2;
                    continue;
                }
                let first = points.len() as u32;
                for corner in 0..8 {
                    let at = [(from, x), (level, level + 1), (z, z + 2)];
                    let [x, y, z] = std::array::from_fn(|k| match corner >> k & 1 {
                        0 => at[k].0 as f64,
                        _ => at[k].1 as f64,
                    });
                    points.push(lean * (Vector::new(x, y, z) * CELL));
                }
                for [a, b, c, d] in [
                    [0, 4, 6, 2],
                    [1, 3, 7, 5],
                    [0, 1, 5, 4],
                    [2, 6, 7, 3],
                    [0, 2, 3, 1],
                    [4, 5, 7, 6],
                ] {
                    triangles.push([first + a, first + b, first + c]);
                    triangles.push([first + a, first + c, first + d]);
                }
            }
        }
    }
    let mesh = TriMesh::new(points, triangles).expect("mesh");

    let down = Pose::from_translation(Vector::new(0.0, -DEPTH, 0.0));
    let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
    DefaultQueryDispatcher
        .contact_manifolds(
            &(lean * down),
            &mesh,
            &plate,
            2.0e-3,
            &mut manifolds,
            &mut None,
        )
        .expect("a mesh and voxels");

    let up = lean.rotation * Vector::Y;
    let held = |manifold: &&ContactManifold<(), ()>| manifold.local_n1.dot(up) > 0.999;
    let levels: Vec<f64> = manifolds
        .iter()
        .filter(held)
        .flat_map(|manifold| manifold.points.iter().map(|point| point.dist))
        .collect();
    let deep = levels.iter().filter(|dist| **dist < 0.0);
    let holding = deep.filter(|dist| (*dist + DEPTH).abs() < 1.0e-9).count();
    assert!(holding >= 100, "{holding} points hold the plate");
    let deepest = levels.iter().copied().fold(0.0, f64::min);
    assert!(deepest > -1.1 * DEPTH, "{deepest} is deeper than the plate");
    assert!(manifolds.len() < 20, "{} manifolds", manifolds.len());
}

/// A block in the empty corner of three cells is held up by the middle one if it
/// is over that at all. Over a sliver it is no deeper than the sliver is wide:
/// the box the cell is tested as goes on under it, and that is empty (#12306).
#[test]
fn a_block_over_an_inside_corner_is_held_by_what_it_is_over() {
    let cells = [[0, 0, 0], [1, 0, 0], [0, 0, 1]].map(IVector::from_array);
    let corner = Voxels::new(Vector::splat(1.0), &cells);
    let middle = Pose::from_translation(Vector::splat(0.5));
    let block = Compound::new(vec![(middle, SharedShape::cuboid(0.5, 0.5, 0.5))]);
    let cell = Voxels::new(Vector::splat(1.0), &[IVector::ZERO]);

    // How deep it is found along a normal, reaching over the middle cell by as
    // much both ways and down by `sunk`.
    let depth = |over: f64, sunk: f64, block: &dyn Shape, normal: Vector| {
        let place = Vector::new(1.0 - over, 1.0 - sunk, 1.0 - over);
        let mut manifolds: Vec<ContactManifold<(), ()>> = Vec::new();
        DefaultQueryDispatcher
            .contact_manifolds(
                &Pose::from_translation(place),
                &corner,
                block,
                2.0e-3,
                &mut manifolds,
                &mut None,
            )
            .expect("voxels and a block");
        let along = manifolds
            .iter()
            .filter(|held| held.local_n1.dot(normal) > 0.999);
        along
            .flat_map(|held| held.points.iter().map(move |point| (held, point)))
            .map(|(held, point)| {
                let part = held.subshape_pos2().copied().unwrap_or(Pose::IDENTITY);
                let apart = place + part * point.local_p2 - point.local_p1;
                assert!((apart - normal * point.dist).length() < 1.0e-9);
                -point.dist
            })
            .reduce(f64::max)
    };
    let is = |found: Option<f64>, expected: f64| {
        let found = found.expect("it is over the cell");
        assert!((found - expected).abs() < 1.0e-6, "{found}, not {expected}");
    };
    for block in [&block as &dyn Shape, &cell] {
        is(depth(0.1, 0.2, block, Vector::Y), 0.2);
        is(depth(0.07, 0.4, block, Vector::Y), 0.07);
        is(depth(0.011, 0.2, block, Vector::Y), 0.011);
        for sliver in [0.01, 0.001] {
            is(depth(sliver, 0.4, block, Vector::X), sliver);
            is(depth(sliver, 0.4, block, Vector::Z), sliver);
        }
        for beside in [0.0, -0.001, -0.01] {
            assert_eq!(depth(beside, 0.2, block, Vector::Y), None, "beside it");
        }
    }
    // Two voxels leave so small a sliver to the ones beside.
    is(depth(0.01, 0.4, &block, Vector::Y), 0.01);
    is(depth(0.001, 0.4, &block, Vector::Y), 0.001);
}
