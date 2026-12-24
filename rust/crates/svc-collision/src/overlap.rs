//! How deep a character's capsule is in boxes and meshes.
//!
//! Parry solves for each box and triangle near the capsule in many iterations,
//! microseconds each. Around a character among broken voxels there are hundreds
//! of boxes or thousands of triangles, and it measures several times as it
//! looks for a way out: 45 ms a step in broken cubes and over 180 in a broken
//! smooth surface (#12540). How deep a capsule is in one of them can be said
//! outright: it is a segment with a radius.

use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::partitioning::{BvhLeafCost, BvhNode};
use parry3d_f64::query::details::closest_points_segment_segment_with_locations_nD as closest_on_segments;
use parry3d_f64::query::{contact, Contact, PointQuery, Unsupported};
use parry3d_f64::shape::{Capsule, Compound, Segment, Shape, Triangle};

use crate::sweep::nearest;
use crate::{world_to_point, CharacterCapsule};

/// The deepest overlap of a capsule with the axis-aligned boxes of a cube
/// collider, measured directly: broken voxels have hundreds of boxes within a
/// character, and parry solves for each one in many iterations, and finds none
/// for a capsule well inside a large box. A capsule overlaps a box when its
/// axis segment comes within its radius of it. With the axis outside the box
/// the overlap is that shortfall, along the closest approach; with the axis
/// inside, it is the shortest way out of the box.
pub(crate) fn capsule_in_boxes(capsule: CharacterCapsule, cubes: &Compound) -> Option<Contact> {
    let center = [capsule.center.x, capsule.center.y, capsule.center.z];
    let (low, high) = (
        capsule.center.y - capsule.half_height,
        capsule.center.y + capsule.half_height,
    );
    let around = Aabb::from_half_extents(
        world_to_point(capsule.center),
        Vector::new(
            capsule.radius,
            capsule.half_height + capsule.radius,
            capsule.radius,
        ),
    );
    let mut deepest: Option<Contact> = None;
    for index in cubes.bvh().intersect_aabb(&around) {
        let (pose, shape) = &cubes.shapes()[index as usize];
        let Some(cuboid) = shape.as_cuboid() else {
            continue;
        };
        let middle = [pose.translation.x, pose.translation.y, pose.translation.z];
        let half = [
            cuboid.half_extents.x,
            cuboid.half_extents.y,
            cuboid.half_extents.z,
        ];
        let (min, max) = (
            std::array::from_fn::<Real, 3, _>(|axis| middle[axis] - half[axis]),
            std::array::from_fn::<Real, 3, _>(|axis| middle[axis] + half[axis]),
        );
        // The axis point closest to the box, and the box point closest to it.
        let mut axis_point = center;
        axis_point[1] = middle[1].clamp(low, high);
        let closest: [Real; 3] =
            std::array::from_fn(|axis| axis_point[axis].clamp(min[axis], max[axis]));
        let gap: [Real; 3] = std::array::from_fn(|axis| axis_point[axis] - closest[axis]);
        let distance = (gap[0] * gap[0] + gap[1] * gap[1] + gap[2] * gap[2]).sqrt();
        let (depth, normal, face) = if distance > 0.0 {
            if distance >= capsule.radius {
                continue;
            }
            (
                capsule.radius - distance,
                gap.map(|value| value / distance),
                closest,
            )
        } else {
            // The axis is inside: the shortest exit, by axis and side.
            let reach = [
                capsule.radius,
                capsule.half_height + capsule.radius,
                capsule.radius,
            ];
            let mut exit: Option<(Real, usize, Real)> = None;
            for axis in 0..3 {
                let below = (center[axis] + reach[axis]) - min[axis];
                let above = max[axis] - (center[axis] - reach[axis]);
                let (depth, side) = if above <= below {
                    (above, 1.0)
                } else {
                    (below, -1.0)
                };
                if exit.is_none_or(|(least, _, _)| depth < least) {
                    exit = Some((depth, axis, side));
                }
            }
            let (depth, axis, side) = exit.expect("three axes");
            let mut normal = [0.0; 3];
            normal[axis] = side;
            // The part of the axis in the box may be anywhere along it.
            let mut face = closest;
            face[axis] = if side > 0.0 { max[axis] } else { min[axis] };
            (depth, normal, face)
        };
        if deepest
            .as_ref()
            .is_some_and(|current| -current.dist >= depth)
        {
            continue;
        }
        let normal = Vector::new(normal[0], normal[1], normal[2]);
        let face = Vector::new(face[0], face[1], face[2]);
        deepest = Some(Contact::new(
            face - normal * depth,
            face,
            -normal,
            normal,
            -depth,
        ));
    }
    deepest
}

/// `contact` of a capsule and a shape, where they overlap.
pub(crate) fn capsule_in_shape(
    pose: &Pose,
    capsule: &Capsule,
    shape_pose: &Pose,
    shape: &dyn Shape,
) -> Result<Option<Contact>, Unsupported> {
    let Some(mesh) = shape.as_trimesh() else {
        return contact(pose, capsule, shape_pose, shape, 0.0);
    };
    let axis = capsule.segment.transformed(&shape_pose.inv_mul(pose));
    let (a, b, radius) = (axis.a, axis.b, capsule.radius);
    let around = Aabb::new(a.min(b), a.max(b));
    // No triangle in a box is deeper than the capsule is in the box.
    let in_bounds = |node: &BvhNode, _| -depth_in_bounds(&around, radius, node);
    let deepest = mesh.bvh().find_best(0.0, in_bounds, |id, _| {
        capsule_in_triangle(a, b, radius, &mesh.triangle(id))
    });
    Ok(deepest.map(|(_, overlap)| {
        let out = shape_pose.rotation * overlap.out;
        let point = shape_pose.transform_point(overlap.point);
        Contact::new(
            point - out * overlap.depth,
            point,
            -out,
            out,
            -overlap.depth,
        )
    }))
}

/// How deep a capsule is in a triangle.
struct Overlap {
    depth: Real,
    /// The shortest way out of the triangle.
    out: Vector,
    /// Where it leaves the triangle.
    point: Vector,
}

impl BvhLeafCost for Overlap {
    fn cost(&self) -> Real {
        -self.depth
    }
}

/// How far a capsule with an axis within `axis` would have to move at most to
/// come out of all there is in `node`; not above zero if it touches nothing.
fn depth_in_bounds(axis: &Aabb, radius: Real, node: &BvhNode) -> Real {
    let (below, above) = (axis.maxs - node.mins(), node.maxs() - axis.mins);
    let within = below.min(above);
    let apart = (-within).max(Vector::ZERO);
    if apart == Vector::ZERO {
        radius + within.min_element()
    } else {
        radius - apart.length()
    }
}

/// How deep a capsule with the axis from `a` to `b` is in a triangle. Beside it,
/// that is by how much it is nearer than its radius. Where the axis goes through
/// the triangle it first has to come out: past an end of the axis or an edge.
fn capsule_in_triangle(a: Vector, b: Vector, radius: Real, triangle: &Triangle) -> Option<Overlap> {
    /// An axis nearer than this touches, and has no direction to the triangle.
    const TOUCHES: Real = 1.0e-9;
    if let Some((on_axis, point)) = nearest(a, b, triangle) {
        let away = on_axis - point;
        let distance = away.length();
        if distance > TOUCHES {
            return (distance < radius).then(|| Overlap {
                depth: radius - distance,
                out: away / distance,
                point,
            });
        }
    }
    /// What of the two touches last as the axis comes out.
    enum Last {
        End(Vector),
        Edge(Segment),
    }
    let mut least: Option<(Real, Vector, Last)> = None;
    let mut keep = |exit: Real, out: Vector, last: Last| {
        let exit = exit.max(0.0);
        if least.as_ref().is_none_or(|(shortest, ..)| exit < *shortest) {
            least = Some((exit, out, last));
        }
    };
    let corners = [triangle.a, triangle.b, triangle.c];
    let normal = (triangle.b - triangle.a).cross(triangle.c - triangle.a);
    if let Some(normal) = normal.try_normalize() {
        for out in [normal, -normal] {
            let (at_a, at_b) = (out.dot(triangle.a - a), out.dot(triangle.a - b));
            let (exit, end) = if at_a > at_b { (at_a, a) } else { (at_b, b) };
            keep(exit, out, Last::End(end));
        }
    }
    for edge in 0..3 {
        let [from, to, across] = std::array::from_fn(|corner| corners[(edge + corner) % 3]);
        let Some(side) = (to - from).cross(b - a).try_normalize() else {
            continue;
        };
        let out = if side.dot(from - across) > 0.0 {
            side
        } else {
            -side
        };
        let exit = out.dot(from - a);
        // On the edge a bare line is out of this triangle at once, but the
        // next one goes on from there: only its ends say how deep it is.
        if radius > 0.0 || exit > TOUCHES {
            keep(exit, out, Last::Edge(Segment::new(from, to)));
        }
    }
    least.map(|(exit, out, last)| Overlap {
        depth: radius + exit,
        out,
        point: match last {
            Last::End(end) => triangle.project_local_point(end + out * exit, true).point,
            Last::Edge(edge) => {
                let axis = (&(a + out * exit), &(b + out * exit));
                edge.point_at(&closest_on_segments(axis, (&edge.a, &edge.b)).1)
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sweep::tests::rough_mesh;
    use core_space::WorldPos;
    use parry3d_f64::shape::{Cuboid, SharedShape};

    /// Numbers that are the same every time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, from: Real, to: Real) -> Real {
            let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = next.wrapping_add(1_442_695_040_888_963_407);
            from + (to - from) * ((self.0 >> 33) as Real / (1_u64 << 31) as Real)
        }

        fn point(&mut self, reach: Real) -> Vector {
            let mut roll = || self.roll(-reach, reach);
            Vector::new(roll(), roll(), roll())
        }
    }

    /// How far `point` is from the axis from `a` to `b` once that is out: the
    /// capsule's radius, if it is where the two touched last.
    fn touched_last(a: Vector, b: Vector, out: Vector, depth: Real, point: Vector) -> Real {
        let moved = Segment::new(a + out * depth, b + out * depth);
        moved.distance_to_local_point(point, true)
    }

    #[test]
    fn a_capsule_through_the_edge_of_a_slope_leaves_it_at_the_edge() {
        let slope = Triangle::new(
            Vector::new(0.0, 0.0, -1.0),
            Vector::new(0.0, 0.0, 1.0),
            Vector::new(1.0, -1.0, 0.0),
        );
        let (a, b) = (Vector::new(0.1, -0.55, 0.0), Vector::new(0.1, 0.55, 0.0));
        let overlap = capsule_in_triangle(a, b, 0.35, &slope).expect("goes through");
        assert!((overlap.depth - 0.45).abs() < 1.0e-9, "{}", overlap.depth);
        assert!(overlap.out.distance(-Vector::X) < 1.0e-9);
        assert!(overlap.point.length() < 1.0e-9, "{}", overlap.point);
    }

    #[test]
    fn a_capsule_leaves_a_box_where_the_two_touched_last() {
        const RADIUS: Real = 0.35;
        const HALF_HEIGHT: Real = 0.55;
        let leaves = |at: Vector, middle: Vector, half: Vector| {
            let shape = SharedShape::new(Cuboid::new(half));
            let boxes = Compound::new(vec![(Pose::from_translation(middle), shape)]);
            let capsule = CharacterCapsule {
                center: WorldPos::new(at.x, at.y, at.z),
                half_height: HALF_HEIGHT,
                radius: RADIUS,
            };
            let contact = capsule_in_boxes(capsule, &boxes)?;
            let up = Vector::Y * HALF_HEIGHT;
            let (out, depth, point) = (contact.normal2, -contact.dist, contact.point2);
            let within = (point - middle).abs() - half;
            assert!(
                within.max_element().abs() < 1.0e-9,
                "{point} is off the box"
            );
            let left = touched_last(at - up, at + up, out, depth, point);
            assert!((left - RADIUS).abs() < 1.0e-6, "{left} from where it left");
            Some(contact)
        };
        // A voxel well above the capsule's middle, left to the west.
        let half = Vector::splat(0.03125);
        let voxel = Vector::new(0.03125, 0.34375, 0.03125);
        let contact = leaves(Vector::new(0.01, 0.0, 0.03), voxel, half).expect("in it");
        assert!(contact.normal2.distance(-Vector::X) < 1.0e-9);
        assert!((contact.point2.y - 0.34375).abs() <= 0.03125);
        let (mut dice, mut inside) = (Dice(5), 0);
        for _ in 0..4000 {
            let half = Vector::new(
                dice.roll(0.03, 0.8),
                dice.roll(0.03, 0.8),
                dice.roll(0.03, 0.8),
            );
            let contact = leaves(dice.point(0.8), dice.point(0.8), half);
            inside += usize::from(contact.is_some_and(|contact| -contact.dist > RADIUS));
        }
        assert!(inside > 300, "{inside}");
    }

    #[test]
    fn a_capsule_comes_out_of_a_triangle_the_shortest_way() {
        const RADIUS: Real = 0.3;
        let mut dice = Dice(3);
        let (mut beside, mut through) = (0, 0);
        for _ in 0..4000 {
            let triangle = Triangle::new(dice.point(1.0), dice.point(1.0), dice.point(1.0));
            let (a, b) = (dice.point(0.8), dice.point(0.8));
            let apart =
                |by: Vector| nearest(a + by, b + by, &triangle).map_or(0.0, |(p, q)| p.distance(q));
            let Some(overlap) = capsule_in_triangle(a, b, RADIUS, &triangle) else {
                assert!(apart(Vector::ZERO) >= RADIUS);
                continue;
            };
            if overlap.depth > RADIUS {
                through += 1;
            } else {
                beside += 1;
            }
            let out = apart(overlap.out * (overlap.depth + 1.0e-9));
            assert!(out >= RADIUS - 1.0e-6, "{out} after {}", overlap.depth);
            let on_triangle = triangle.distance_to_local_point(overlap.point, true);
            assert!(on_triangle < 1.0e-6, "{on_triangle} off the triangle");
            let left = touched_last(a, b, overlap.out, overlap.depth, overlap.point);
            assert!((left - RADIUS).abs() < 1.0e-6, "{left} from where it left");
            for _ in 0..60 {
                let way = dice.point(1.0).normalize();
                let short = apart(way * (overlap.depth - 1.0e-6));
                assert!(short < RADIUS, "{way} is shorter than {}", overlap.depth);
            }
        }
        assert!(beside > 500 && through > 300, "{beside} {through}");
    }

    #[test]
    fn a_capsule_is_as_deep_in_a_mesh_and_in_boxes_as_solving_for_each_says() {
        /// How far off the solver may be: it closes in on a round side in steps.
        const SOLVED_WITHIN: Real = 1.0e-4;
        let mut dice = Dice(7);
        let boxes = (0..600)
            .map(|_| {
                let at = dice.point(1.5) + Vector::new(2.0, 1.0, 2.0);
                let half = Vector::new(dice.roll(0.03, 0.2), 0.03, dice.roll(0.03, 0.1));
                let shape = SharedShape::new(Cuboid::new(half));
                (Pose::from_translation(at), shape)
            })
            .collect();
        let (mesh, boxes) = (rough_mesh(), Compound::new(boxes));
        let (radius, half_height) = (0.3, 0.5);
        let capsule = Capsule::new_y(half_height, radius);
        let shape_pose = Pose::translation(0.3, -0.2, 0.1);
        let mut deep = [0; 2];
        for _ in 0..1500 {
            let at = Vector::new(
                dice.roll(0.5, 4.3),
                dice.roll(-0.6, 1.4),
                dice.roll(0.5, 3.8),
            );
            let pose = Pose::from_translation(at);
            let in_frame = CharacterCapsule {
                center: WorldPos::new(at.x, at.y, at.z),
                half_height,
                radius,
            };
            let solved = |pose, shape: &dyn Shape| {
                contact(&Pose::from_translation(at), &capsule, &pose, shape, 0.0)
                    .expect("supported")
                    .filter(|contact| contact.dist < 0.0)
            };
            let in_mesh = capsule_in_shape(&pose, &capsule, &shape_pose, &mesh);
            for (kind, said, solved) in [
                (0, in_mesh.expect("supported"), solved(shape_pose, &mesh)),
                (
                    1,
                    capsule_in_boxes(in_frame, &boxes),
                    solved(Pose::IDENTITY, &boxes),
                ),
            ] {
                let depth = |contact: Option<Contact>| contact.map_or(0.0, |contact| -contact.dist);
                assert!(
                    (depth(said) - depth(solved)).abs() < SOLVED_WITHIN,
                    "{kind} at {at}: {said:?}, solved {solved:?}"
                );
                deep[kind] += usize::from(depth(said) > radius);
            }
        }
        assert!(deep.iter().all(|&deep| deep > 100), "{deep:?}");
    }
}
