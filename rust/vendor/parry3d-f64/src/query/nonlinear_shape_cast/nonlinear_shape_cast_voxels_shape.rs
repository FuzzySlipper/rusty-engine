use crate::bounding_volume::BoundingVolume;
use crate::math::Real;
use crate::query::shape_cast::cast_along_voxels;
use crate::query::{NonlinearRigidMotion, QueryDispatcher, ShapeCastHit};
use crate::shape::{Cuboid, Shape, Voxels};

/// Time Of Impact of a voxels shape with any other shape, under a rigid motion (translation + rotation).
pub fn cast_shapes_nonlinear_voxels_shape<D>(
    dispatcher: &D,
    motion1: &NonlinearRigidMotion,
    g1: &Voxels,
    motion2: &NonlinearRigidMotion,
    g2: &dyn Shape,
    start_time: Real,
    end_time: Real,
    stop_at_penetration: bool,
) -> Option<ShapeCastHit>
where
    D: ?Sized + QueryDispatcher,
{
    // HACK: really supporting nonlinear shape-casting on a rotating voxels shape would
    //       be extremely inefficient without any sort of hierarchical traversal on the voxel.
    //       So for now we assume that the voxels shape only has a translational motion.
    //       We can fix that once we introduce a sparse representation (and its accompanying
    //       acceleration structure) for the voxels shape.
    let mut motion2 = *motion2;
    let mut motion1 = *motion1;
    // The voxels are held where they are at `start_time`. A motion runs from time
    // zero, so what they have moved by then goes back into where the shape starts.
    motion2.start.translation += motion1.linvel * start_time;
    motion2.linvel -= motion1.linvel;
    motion1.freeze(start_time);
    let pos1 = motion1.position_at_time(start_time);

    // PERF: This will be fairly efficient if the shape being cast has a size in the same order
    // of magnitude as the voxels, and if it doesn’t have a significant off-center angular
    // motion. Otherwise, this method will be fairly slow, and would require an acceleration
    // structure to improve.

    // What the shape's turning alone reaches, its center of rotation held
    // still. A point that turns by an angle `a` at a distance `r` strays at most
    // `r * a² / 8` from the straight line between its ends, and never over `2r`.
    let duration = end_time - start_time;
    let mut end = motion2.position_at_time(end_time);
    end.translation -= motion2.linvel * duration;
    let bounds = g2.compute_local_aabb();
    let reach = bounds.half_extents() + (bounds.center() - motion2.local_center).abs();
    #[cfg(feature = "dim2")]
    let angle = motion2.angvel.abs() * duration;
    #[cfg(feature = "dim3")]
    let angle = motion2.angvel.length() * duration;
    let stray = reach.length() * (angle * angle / 8.0).min(2.0);
    let start_aabb2_1 = g2
        .compute_aabb(&pos1.inv_mul(&motion2.position_at_time(start_time)))
        .merged(&g2.compute_aabb(&pos1.inv_mul(&end)))
        .loosened(stray);

    let cuboid = Cuboid::new(g1.voxel_size() / 2.0);
    cast_along_voxels(
        g1,
        &start_aabb2_1,
        pos1.rotation.inverse() * motion2.linvel,
        start_time,
        end_time,
        |center, end_time| {
            let mut hit = dispatcher
                .cast_shapes_nonlinear(
                    &motion1.prepend_translation(center),
                    &cuboid,
                    &motion2,
                    g2,
                    start_time,
                    end_time,
                    stop_at_penetration,
                )
                .ok()
                .flatten()?;
            // From the voxel's own frame to the shape's.
            hit.witness1 += center;
            Some(hit)
        },
    )
}

/// Time Of Impact of any shape with a composite shape, under a rigid motion (translation + rotation).
pub fn cast_shapes_nonlinear_shape_voxels<D>(
    dispatcher: &D,
    motion1: &NonlinearRigidMotion,
    g1: &dyn Shape,
    motion2: &NonlinearRigidMotion,
    g2: &Voxels,
    start_time: Real,
    end_time: Real,
    stop_at_penetration: bool,
) -> Option<ShapeCastHit>
where
    D: ?Sized + QueryDispatcher,
{
    cast_shapes_nonlinear_voxels_shape(
        dispatcher,
        motion2,
        g2,
        motion1,
        g1,
        start_time,
        end_time,
        stop_at_penetration,
    )
    .map(|hit| hit.swapped())
}
