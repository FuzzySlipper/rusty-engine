use crate::bounding_volume::{Aabb, BoundingVolume};
use crate::math::{IVector, IVectorExt, Pose, Real, Vector, VectorExt};
use crate::query::{QueryDispatcher, ShapeCastHit, ShapeCastOptions};
use crate::shape::{Cuboid, Shape, Voxels};

/// How much wider than the shape the cells are looked for, as a share of a
/// cell: what the shape only touches counts, and rounding leaves none out.
const TOUCH: Real = 1.0e-3;

/// The earliest hit `cast` finds among the voxels a box reaches between
/// `start_time` and `end_time`, moving at `vel` from `start` in the voxels'
/// frame.
///
/// `cast` is given the center of a voxel, and the time of the earliest hit so
/// far, after which none counts. Voxels are taken layer by layer as the box reaches them, and
/// no further than the earliest hit so far.
pub(crate) fn cast_along_voxels(
    voxels: &Voxels,
    start: &Aabb,
    vel: Vector,
    start_time: Real,
    end_time: Real,
    mut cast: impl FnMut(Vector, Real) -> Option<ShapeCastHit>,
) -> Option<ShapeCastHit> {
    #[cfg(feature = "dim2")]
    let axes = [0, 1];
    #[cfg(feature = "dim3")]
    let axes = [0, 1, 2];

    let size = voxels.voxel_size();
    let start = start.loosened(TOUCH * size.min_element());
    let mut hit: Option<ShapeCastHit> = None;
    let mut smallest_t = end_time;
    let mut check = |mins: IVector, maxs: IVector, smallest_t: &mut Real| {
        for vox in voxels.voxels_in_range(mins, maxs) {
            if vox.state.is_empty() {
                continue;
            }
            // PERF: could we check the canonical shape instead, and deduplicate accordingly?
            if let Some(new_hit) = cast(voxels.voxel_center(vox.grid_coords), *smallest_t) {
                // The first counts at the very end of the cast too.
                if hit.is_none() || new_hit.time_of_impact < *smallest_t {
                    *smallest_t = new_hit.time_of_impact;
                    hit = Some(new_hit);
                }
            }
        }
    };

    let [mut mins, mut maxs] = voxels.voxel_range_intersecting_local_aabb(&start);
    check(mins, maxs, &mut smallest_t);

    let [domain_mins, domain_maxs] = voxels.domain();
    let domain = voxels.voxel_range_aabb(domain_mins, domain_maxs);

    loop {
        // The next layer the front of the box reaches, and after how long.
        let reached = voxels.voxel_range_aabb(mins, maxs);
        let mut next = (Real::MAX, 0);
        for i in axes {
            let v = vel.vget(i);
            let t = if v > 0.0 {
                (reached.maxs.vget(i) - start.maxs.vget(i)) / v
            } else if v < 0.0 {
                (reached.mins.vget(i) - start.mins.vget(i)) / v
            } else {
                continue;
            };
            if t < next.0 {
                next = (t, i);
            }
        }
        let (t, axis) = next;
        if t == Real::MAX || start_time + t > smallest_t {
            break;
        }

        let now = Aabb::new(start.mins + vel * t, start.maxs + vel * t);
        if axes.iter().any(|&i| {
            let v = vel.vget(i);
            (v >= 0.0 && now.mins.vget(i) > domain.maxs.vget(i))
                || (v <= 0.0 && now.maxs.vget(i) < domain.mins.vget(i))
        }) {
            break;
        }

        // Across the layer: from where the back of the box is by now to where
        // its front has reached.
        let [now_mins, now_maxs] = voxels.voxel_range_intersecting_local_aabb(&now);
        for i in axes {
            if vel.vget(i) > 0.0 {
                mins.ivset(i, now_mins.ivget(i));
            } else if vel.vget(i) < 0.0 {
                maxs.ivset(i, now_maxs.ivget(i));
            }
        }
        let (mut layer_mins, mut layer_maxs) = (mins, maxs);
        if vel.vget(axis) > 0.0 {
            layer_mins.ivset(axis, maxs.ivget(axis));
            maxs.ivset(axis, maxs.ivget(axis) + 1);
            layer_maxs.ivset(axis, maxs.ivget(axis));
        } else {
            layer_maxs.ivset(axis, mins.ivget(axis));
            mins.ivset(axis, mins.ivget(axis) - 1);
            layer_mins.ivset(axis, mins.ivget(axis));
        }
        check(layer_mins, layer_maxs, &mut smallest_t);
    }

    hit
}

/// Time Of Impact of a voxels shape with any other shape, under a translational movement.
pub fn cast_shapes_voxels_shape<D>(
    dispatcher: &D,
    pos12: &Pose,
    vel12: Vector,
    g1: &Voxels,
    g2: &dyn Shape,
    options: ShapeCastOptions,
) -> Option<ShapeCastHit>
where
    D: ?Sized + QueryDispatcher,
{
    let start_aabb2_1 = g2.compute_aabb(pos12).loosened(options.target_distance);
    let cuboid = Cuboid::new(g1.voxel_size() / 2.0);

    cast_along_voxels(
        g1,
        &start_aabb2_1,
        vel12,
        0.0,
        options.max_time_of_impact,
        |center, max_time_of_impact| {
            let options = ShapeCastOptions {
                max_time_of_impact,
                ..options
            };
            let vox_pos12 = Pose::from_translation(center).inverse() * pos12;
            let mut hit = dispatcher
                .cast_shapes(&vox_pos12, vel12, &cuboid, g2, options)
                .ok()
                .flatten()?;
            // The hit is expressed in the voxel cuboid's frame, i.e. the shape's
            // frame translated by `center`. Shift `witness1` back; the normals
            // and `witness2` are unaffected by a translation.
            hit.witness1 += center;
            Some(hit)
        },
    )
}

/// Time Of Impact of any shape with a composite shape, under a rigid motion (translation + rotation).
pub fn cast_shapes_shape_voxels<D>(
    dispatcher: &D,
    pos12: &Pose,
    vel12: Vector,
    g1: &dyn Shape,
    g2: &Voxels,
    options: ShapeCastOptions,
) -> Option<ShapeCastHit>
where
    D: ?Sized + QueryDispatcher,
{
    cast_shapes_voxels_shape(
        dispatcher,
        &pos12.inverse(),
        -(pos12.rotation.inverse() * vel12),
        g2,
        g1,
        options,
    )
    .map(|time_of_impact| time_of_impact.swapped())
}
