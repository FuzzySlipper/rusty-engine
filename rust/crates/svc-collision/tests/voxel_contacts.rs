//! The contacts of a Parry `Voxels` with a scene of boxes and with another,
//! straight from Parry.

use std::collections::BTreeSet;

use parry3d_f64::math::{IVector, Pose, Vector};
use parry3d_f64::query::{ContactManifold, DefaultQueryDispatcher, PersistentQueryDispatcher};
use parry3d_f64::shape::{Compound, SharedShape, TriMesh, TriMeshFlags, Voxels};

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
