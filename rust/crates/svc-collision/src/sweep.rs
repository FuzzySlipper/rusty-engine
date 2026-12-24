//! A character's capsule swept at a mesh.
//!
//! Parry casts the capsule at every triangle whose box its own box comes to.
//! On a floor of fine triangles those are all that are under it, which it comes
//! to at once, and each cast takes microseconds (#12247). Most of them are met
//! later than the nearest one, or never, which how far they are apart tells at
//! a fraction of the cost.

use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::partitioning::BvhNode;
use parry3d_f64::query::details::closest_points_segment_segment_with_locations_nD as closest_on_segments;
use parry3d_f64::query::{
    cast_shapes, PointQuery, Ray, RayCast, ShapeCastHit, ShapeCastOptions, Unsupported,
};
use parry3d_f64::shape::{Capsule, Segment, Shape, Triangle};

/// How near a triangle has to be told apart from one that is touched. Parry's
/// answers are asked for up to there, as they come out by less than this.
const NEARLY: Real = 1.0e-4;

/// How often a capsule is moved up to a triangle at most.
const LOOKS: usize = 4;

/// `cast_shapes` of a capsule moving by `motion` at a shape that stands still.
/// A hit later than `until` may be left out.
pub(crate) fn cast_capsule(
    pose: &Pose,
    motion: Vector,
    capsule: &Capsule,
    shape_pose: &Pose,
    shape: &dyn Shape,
    until: Real,
    options: ShapeCastOptions,
) -> Result<Option<ShapeCastHit>, Unsupported> {
    let Some(mesh) = shape.as_trimesh() else {
        return cast_shapes(
            pose,
            motion,
            capsule,
            shape_pose,
            Vector::ZERO,
            shape,
            options,
        );
    };
    let pose = shape_pose.inv_mul(pose);
    let motion = shape_pose.rotation.inverse() * motion;
    let sweep = Sweep {
        axis: capsule.segment.transformed(&pose),
        motion,
        reach: capsule.radius + options.target_distance,
    };
    let bounds = capsule.compute_aabb(&pose);
    let ray = Ray::new(Vector::ZERO, motion);
    let from = -bounds.center();
    let around = bounds.half_extents() + Vector::splat(options.target_distance);
    let bounds_met = |node: &BvhNode, best| {
        Aabb::new(node.mins() + from - around, node.maxs() + from + around)
            .cast_local_ray(&ray, best, true)
            .unwrap_or(Real::MAX)
    };
    let cast = |id| {
        let triangle = mesh.triangle(id);
        let still = Vector::ZERO;
        let at = &Pose::IDENTITY;
        cast_shapes(at, still, &triangle, &pose, motion, capsule, options).ok()?
    };
    let latest = options.max_time_of_impact;
    let nearly = |id, best| sweep.meets(&mesh.triangle(id), best);
    let nearest = mesh.bvh().find_best(latest, bounds_met, nearly);
    let first = nearest.and_then(|(id, _)| cast(id));
    let until = first.map_or(until, |hit| hit.time_of_impact.min(until));
    // What is met as soon as that one, or so nearly that only the cast tells.
    let hit = mesh.bvh().find_best(latest, bounds_met, |id, best| {
        sweep.meets(&mesh.triangle(id), best.min(until))?;
        cast(id)
    });
    Ok(hit.map(|(id, mut hit)| {
        hit.subshape1 = id;
        hit.swapped()
    }))
}

/// A capsule on its way, in the frame of a mesh.
struct Sweep {
    axis: Segment,
    motion: Vector,
    /// How near its axis comes to what it touches.
    reach: Real,
}

impl Sweep {
    /// A time before which it does not touch `triangle`, and mostly just before
    /// it does. None if it does not by the time `until`.
    ///
    /// Two things with a gap between them stay apart at least until the motion
    /// along the gap has closed it, whatever else they do. So it is moved on
    /// that far, to look again.
    fn meets(&self, triangle: &Triangle, until: Real) -> Option<Real> {
        let mut time = 0.0;
        for _ in 0..LOOKS {
            let gap = gap(&self.axis, self.motion * time, triangle);
            let width = gap.length();
            let left = width - self.reach - NEARLY;
            if left <= 0.0 {
                break;
            }
            let closing = gap.dot(self.motion) / width;
            if closing <= 0.0 {
                return None;
            }
            time += left / closing;
            if time > until {
                return None;
            }
        }
        Some(time)
    }
}

/// From the point of `segment`, moved by `moved`, that is nearest to `triangle`
/// to the one it is nearest to. Zero if they cross.
fn gap(segment: &Segment, moved: Vector, triangle: &Triangle) -> Vector {
    let (a, b) = (segment.a + moved, segment.b + moved);
    nearest(a, b, triangle).map_or(Vector::ZERO, |(on_axis, on_triangle)| on_triangle - on_axis)
}

/// The points of the segment from `a` to `b` and of `triangle` that are nearest
/// to each other. None if the two cross.
pub(crate) fn nearest(a: Vector, b: Vector, triangle: &Triangle) -> Option<(Vector, Vector)> {
    if crosses(a, b, triangle) {
        return None;
    }
    // Two that do not cross are nearest at an end of one or between two edges.
    let mut nearest = (a, a);
    let mut least = Real::MAX;
    let mut keep = |on_axis: Vector, on_triangle: Vector| {
        let length = (on_triangle - on_axis).length_squared();
        if length < least {
            (nearest, least) = ((on_axis, on_triangle), length);
        }
    };
    for end in [a, b] {
        keep(end, triangle.project_local_point(end, true).point);
    }
    for edge in triangle.edges() {
        let (on_axis, on_edge) = closest_on_segments((&a, &b), (&edge.a, &edge.b));
        keep(
            Segment::new(a, b).point_at(&on_axis),
            edge.point_at(&on_edge),
        );
    }
    Some(nearest)
}

/// Whether the segment from `a` to `b` goes through `triangle`.
fn crosses(a: Vector, b: Vector, triangle: &Triangle) -> bool {
    let normal = (triangle.b - triangle.a).cross(triangle.c - triangle.a);
    let (from, to) = (normal.dot(a - triangle.a), normal.dot(b - triangle.a));
    if from * to > 0.0 || from == to {
        return false;
    }
    let point = a + (b - a) * (from / (from - to));
    triangle
        .edges()
        .iter()
        .all(|edge| normal.dot((edge.b - edge.a).cross(point - edge.a)) >= 0.0)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use parry3d_f64::query::ShapeCastStatus;
    use parry3d_f64::shape::TriMesh;

    /// Ground of uneven triangles 0.1 across, with a wall as rough along it.
    pub(crate) fn rough_mesh() -> TriMesh {
        const SIDE: u32 = 40;
        let mut points = Vec::new();
        let mut triangles = Vec::new();
        for wall in [false, true] {
            let start = points.len() as u32;
            for i in 0..=SIDE {
                for j in 0..=SIDE {
                    let (u, v) = (f64::from(i) * 0.1, f64::from(j) * 0.1);
                    let bump = 0.05 * ((u * 7.0).sin() * (v * 5.0).cos() + (u * v * 3.0).sin());
                    points.push(if wall {
                        Vector::new(4.0 + bump, v, u)
                    } else {
                        Vector::new(u, bump, v)
                    });
                }
            }
            for i in 0..SIDE {
                for j in 0..SIDE {
                    let at = start + i * (SIDE + 1) + j;
                    triangles.push([at, at + 1, at + SIDE + 1]);
                    triangles.push([at + 1, at + SIDE + 2, at + SIDE + 1]);
                }
            }
        }
        TriMesh::new(points, triangles).expect("a mesh")
    }

    /// All there is to a hit, to compare.
    fn parts(hit: ShapeCastHit) -> (Real, [Vector; 4], ShapeCastStatus, [u32; 2]) {
        (
            hit.time_of_impact,
            [hit.witness1, hit.witness2, hit.normal1, hit.normal2],
            hit.status,
            [hit.subshape1, hit.subshape2],
        )
    }

    #[test]
    fn a_sweep_hits_what_casting_at_every_triangle_hits() {
        let mesh = rough_mesh();
        let capsule = Capsule::new_y(0.5, 0.3);
        let options = ShapeCastOptions {
            max_time_of_impact: 1.0,
            target_distance: 0.02,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let shape_pose = Pose::translation(0.3, -0.2, 0.1);
        let mut state = 7_u64;
        let mut random = |from: f64, to: f64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            from + (to - from) * ((state >> 33) as f64 / (1_u64 << 31) as f64)
        };
        let (mut hits, mut touching) = (0, 0);
        for _ in 0..3000 {
            let pose = Pose::translation(random(0.5, 4.3), random(0.5, 1.4), random(0.5, 3.8));
            let reach = random(0.01, 1.0);
            let motion = Vector::new(
                random(-reach, reach),
                random(-reach, reach),
                random(-reach, reach),
            );
            let swept = cast_capsule(&pose, motion, &capsule, &shape_pose, &mesh, 1.0, options);
            let cast = cast_shapes(
                &pose,
                motion,
                &capsule,
                &shape_pose,
                Vector::ZERO,
                &mesh,
                options,
            );
            let (swept, cast) = (swept.expect("supported"), cast.expect("supported"));
            assert_eq!(swept.map(parts), cast.map(parts));
            if let Some(hit) = cast {
                hits += 1;
                touching += usize::from(hit.time_of_impact == 0.0);
            }
        }
        assert!(touching > 300 && hits - touching > 300, "{hits} {touching}");
    }
}
