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
    if let Some(voxels) = shape.as_voxels() {
        if options.stop_at_penetration {
            return Ok(crate::voxel_sweep::cast_capsule_at_voxels(
                pose,
                motion,
                capsule,
                shape_pose,
                voxels,
                options.target_distance,
                options.max_time_of_impact.min(until),
            ));
        }
    }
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
    let cast = |id| cast_at(&mesh.triangle(id), &pose, motion, capsule, options);
    let latest = options.max_time_of_impact;
    let nearly = |id, best| sweep.meets(&mesh.triangle(id), best);
    let nearest = mesh.bvh().find_best(latest, bounds_met, nearly);
    let first = nearest.and_then(|(id, _)| cast(id));
    let until = first.map_or(until, |hit| hit.time_of_impact.min(until));
    // What is met as soon as that one, or so nearly that only the cast tells.
    let hit = mesh.bvh().find_best(latest, bounds_met, |id, best| {
        if nearest.is_some_and(|(nearest, _)| nearest == id) {
            return first;
        }
        sweep.meets(&mesh.triangle(id), best.min(until))?;
        cast(id)
    });
    Ok(hit.map(|(id, mut hit)| {
        hit.subshape1 = id;
        hit.swapped()
    }))
}

/// The nearest of what casting a capsule at some triangles hits, seen from the
/// triangle, and which it is.
pub(crate) fn cast_at_triangles<'a, Id: Copy>(
    pose: &Pose,
    motion: Vector,
    capsule: &Capsule,
    triangles: impl Iterator<Item = (&'a Triangle, Id)> + Clone,
    options: ShapeCastOptions,
) -> Option<(Id, ShapeCastHit)> {
    let sweep = Sweep {
        axis: capsule.segment.transformed(pose),
        motion,
        reach: capsule.radius + options.target_distance,
    };
    let latest = options.max_time_of_impact;
    let mut nearest: Option<(Real, usize, &Triangle, Id)> = None;
    for (at, (triangle, id)) in triangles.clone().enumerate() {
        let until = nearest.map_or(latest, |(time, ..)| time);
        if let Some(time) = sweep.meets(triangle, until).filter(|time| *time < until) {
            nearest = Some((time, at, triangle, id));
        }
    }
    let (_, first, triangle, id) = nearest?;
    let cast = |triangle| cast_at(triangle, pose, motion, capsule, options);
    let mut best = cast(triangle).map(|hit| (id, hit));
    for (at, (triangle, id)) in triangles.enumerate() {
        let until = best.map_or(latest, |(_, hit)| hit.time_of_impact);
        if at == first || sweep.meets(triangle, until).is_none() {
            continue;
        }
        if let Some(hit) = cast(triangle).filter(|hit| hit.time_of_impact < until) {
            best = Some((id, hit));
        }
    }
    best
}

/// What casting a capsule at a triangle hits, seen from the triangle.
fn cast_at(
    triangle: &Triangle,
    pose: &Pose,
    motion: Vector,
    capsule: &Capsule,
    options: ShapeCastOptions,
) -> Option<ShapeCastHit> {
    let (at, still) = (&Pose::IDENTITY, Vector::ZERO);
    cast_shapes(at, still, triangle, pose, motion, capsule, options).ok()?
}

/// A capsule on its way, in the frame of a mesh.
struct Sweep {
    axis: Segment,
    motion: Vector,
    /// How near its axis comes to what it touches.
    reach: Real,
}

impl Sweep {
    /// A time before which it does not touch `triangle`, just before it does.
    /// None if it does not by the time `until`.
    ///
    /// The axis is at the triangle when its lower end is in what the triangle
    /// passes over as it is moved back along the axis, a prism. It touches
    /// where that end, which moves on a line, comes as near to the prism as
    /// the reach is: near one of its sides, or an edge, or a corner.
    fn meets(&self, triangle: &Triangle, until: Real) -> Option<Real> {
        let (end, motion) = (self.axis.a, self.motion);
        let back = self.axis.a - self.axis.b;
        let reach = self.reach + NEARLY;
        let low = [triangle.a, triangle.b, triangle.c].map(|corner| corner - end);
        let normal = (low[1] - low[0]).cross(low[2] - low[0]);
        // As soon as it can be that near the triangle's plane at all.
        let (over, along) = (normal.dot(low[0]), normal.dot(back));
        let (least, most) = (over + along.min(0.0), over + along.max(0.0));
        let (thick, closing) = (reach * normal.length(), normal.dot(motion));
        if least > thick && closing * until < least - thick
            || most < -thick && closing * until > most + thick
        {
            return None;
        }
        let high = low.map(|corner| corner + back);
        let mut first = until;
        let mut touched = false;
        let mut keep = |time: Option<Real>| {
            if let Some(time) = time.filter(|time| *time <= first) {
                (first, touched) = (time, true);
            }
        };
        let upright = back != Vector::ZERO;
        let sides = [(0, 1), (1, 2), (2, 0)];
        for corners in std::iter::once(&low).chain(upright.then_some(&high)) {
            let [a, b, c] = *corners;
            keep(near_side(a, [b - a, c - a], false, motion, reach));
            for (from, to) in sides {
                keep(near_edge(
                    corners[from],
                    corners[to] - corners[from],
                    motion,
                    reach,
                ));
            }
            for corner in corners {
                keep(near_middle(*corner, motion, reach));
            }
        }
        if upright {
            for (from, to) in sides {
                keep(near_side(
                    low[from],
                    [low[to] - low[from], back],
                    true,
                    motion,
                    reach,
                ));
                keep(near_edge(low[from], back, motion, reach));
            }
            if crosses(self.axis.a, self.axis.b, triangle) {
                keep(Some(0.0));
            }
        }
        touched.then_some(first)
    }
}

/// When a point that starts at the origin comes within `reach` of a flat side
/// over or under it: a triangle, or with `whole` a parallelogram.
fn near_side(
    corner: Vector,
    [one, other]: [Vector; 2],
    whole: bool,
    motion: Vector,
    reach: Real,
) -> Option<Real> {
    let normal = one.cross(other);
    let area = normal.length_squared();
    let (over, closing) = (normal.dot(corner), normal.dot(motion));
    let thick = reach * area.sqrt();
    let time = if over.abs() <= thick {
        0.0
    } else {
        let time = (over - thick.copysign(over)) / closing;
        if !(time >= 0.0 && time.is_finite()) {
            return None;
        }
        time
    };
    let point = motion * time - corner;
    let by_one = normal.dot(point.cross(other));
    let by_other = normal.dot(one.cross(point));
    let most = if whole {
        by_one.max(by_other)
    } else {
        by_one + by_other
    };
    (area > 0.0 && by_one >= 0.0 && by_other >= 0.0 && most <= area).then_some(time)
}

/// When it comes within `reach` of an edge from beside.
fn near_edge(corner: Vector, edge: Vector, motion: Vector, reach: Real) -> Option<Real> {
    let square = edge.length_squared();
    let across = |line: Vector| line - edge * (line.dot(edge) / square);
    let time = near_middle(across(corner), across(motion), reach)?;
    let part = (motion * time - corner).dot(edge);
    (0.0..=square).contains(&part).then_some(time)
}

/// When a point moving from the origin by `motion` is `reach` from `middle`.
fn near_middle(middle: Vector, motion: Vector, reach: Real) -> Option<Real> {
    let left = middle.length_squared() - reach * reach;
    if left <= 0.0 {
        return Some(0.0);
    }
    let (closing, square) = (middle.dot(motion), motion.length_squared());
    let within = closing * closing - square * left;
    (closing > 0.0 && within >= 0.0).then(|| left / (closing + within.sqrt()))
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

    /// The time told is at most that of a cast, and as near before it as the
    /// slack makes it where the two do not graze.
    #[test]
    fn a_sweep_knows_when_it_comes_to_a_triangle() {
        let mut state = 11_u64;
        let mut random = |around: f64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            around * ((state >> 33) as f64 / (1_u64 << 30) as f64 - 1.0)
        };
        let (mut hits, mut close) = (0, 0);
        for round in 0..40_000 {
            let mut point =
                |around: f64| Vector::new(random(around), random(around), random(around));
            let triangle = Triangle::new(point(1.0), point(1.0), point(1.0));
            let (at, mut motion) = (point(1.0), point(1.0));
            if round % 3 == 0 {
                (motion.x, motion.z) = (0.0, 0.0);
            }
            let half = (random(0.5)).max(0.0);
            let capsule = Capsule::new_y(half, 0.05 + random(0.2).abs());
            let pose = Pose::from_translation(at);
            let sweep = Sweep {
                axis: capsule.segment.transformed(&pose),
                motion,
                reach: capsule.radius,
            };
            let options = ShapeCastOptions {
                max_time_of_impact: 1.0,
                ..ShapeCastOptions::default()
            };
            let hit = cast_at(&triangle, &pose, motion, &capsule, options);
            let time = sweep.meets(&triangle, 1.0);
            if let Some(hit) = hit {
                hits += 1;
                let time = time.expect("told of what a cast hits");
                assert!(time <= hit.time_of_impact + 1.0e-9, "{time} {hit:?}");
                close += usize::from(hit.time_of_impact - time < 0.002);
                assert!(sweep.meets(&triangle, time * 0.99 - 1.0e-9).is_none() || time == 0.0);
            } else if time.is_some() {
                // Only what goes by within the slack.
                let less = Sweep {
                    reach: capsule.radius - 2.0 * NEARLY,
                    ..sweep
                };
                assert_eq!(
                    less.meets(&triangle, 1.0),
                    None,
                    "{triangle:?} {at:?} {motion:?}"
                );
            }
        }
        assert!(hits > 5_000 && close * 100 > hits * 97, "{close} of {hits}");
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
