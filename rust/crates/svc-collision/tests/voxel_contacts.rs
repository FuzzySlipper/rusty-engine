//! The contacts of a Parry `Voxels` with a scene of boxes, straight from
//! Parry.

use std::collections::BTreeSet;

use parry3d_f64::math::{IVector, Pose, Vector};
use parry3d_f64::query::{ContactManifold, DefaultQueryDispatcher, PersistentQueryDispatcher};
use parry3d_f64::shape::{Compound, SharedShape, Voxels};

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
