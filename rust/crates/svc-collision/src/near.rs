//! What stands near a character, to ask many questions of.
//!
//! Whether a body can stand at a place and get out of it on every side takes
//! tens of questions of the few triangles around it. Each asked the whole scene
//! for them anew, and parry then solved for every one in many iterations
//! (#12601). A capsule that moves straight on takes up all that is within its
//! radius of the parallelogram its axis passes over, and how near a triangle or
//! a box comes to that can be said outright.

use core_space::{WorldPos, WorldVec};
use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::shape::{Capsule, Shape, Triangle};
use std::ops::ControlFlow;
use std::sync::OnceLock;

use crate::sweep::cast_at_triangles;
use crate::{
    admit_character_query, character_cast_options, character_hit, swept_capsule_bounds,
    world_to_point, CharacterCapsule, CharacterCapsuleCastHit, CharacterCollisionQueryError,
    CharacterCollisionSource, CollisionProjection, WorldAabb,
};

/// What a scene's collision is made of.
#[derive(Clone, Copy)]
enum Piece {
    /// An axis-aligned box of voxels, solid within.
    Box(Aabb),
    Triangle(Triangle),
}

/// The collision of a scene within a box, to ask about capsules that stay in it.
pub struct NearCollision {
    within: Aabb,
    boxes: Vec<Aabb>,
    /// Each with the number of what it is part of.
    triangles: Vec<(Aabb, Triangle, u32)>,
    sources: Vec<CharacterCollisionSource>,
}

/// The collision between two corners, taken out of the scene once it is asked
/// for.
pub struct Surroundings {
    min: WorldPos,
    max: WorldPos,
    collision: OnceLock<NearCollision>,
}

impl Surroundings {
    pub fn new(min: WorldPos, max: WorldPos) -> Self {
        Self {
            min,
            max,
            collision: OnceLock::new(),
        }
    }

    pub fn collision(&self, projection: &CollisionProjection) -> &NearCollision {
        (self.collision).get_or_init(|| projection.near_collision(self.min, self.max))
    }
}

impl CollisionProjection {
    /// The collision between two corners.
    pub fn near_collision(&self, min: WorldPos, max: WorldPos) -> NearCollision {
        let mut near = NearCollision {
            within: Aabb::new(world_to_point(min), world_to_point(max)),
            boxes: Vec::new(),
            triangles: Vec::new(),
            sources: Vec::new(),
        };
        let _ = self.each_near(Some(WorldAabb { min, max }), |source, piece| {
            match piece {
                Piece::Box(piece) => near.boxes.push(piece),
                Piece::Triangle(piece) => {
                    if near.sources.last() != Some(&source) {
                        near.sources.push(source);
                    }
                    let source = near.sources.len() as u32 - 1;
                    near.triangles.push((bounds_of(&piece), piece, source));
                }
            }
            ControlFlow::Continue(())
        });
        near
    }

    /// Whether an upright capsule meets anything as it moves by `translation`,
    /// or where it is. None if that is not told here: it moves aslant past
    /// boxes.
    pub fn character_capsule_meets(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
    ) -> Result<Option<bool>, CharacterCollisionQueryError> {
        let (capsule, _) = admit_character_query(capsule, translation, 0.0)?;
        let sweep = Sweep::new(capsule, translation);
        let bounds = swept_capsule_bounds(capsule, translation, 0.0);
        let mut told = true;
        let met = self.each_near(bounds, |_, piece| {
            let meets = match piece {
                Piece::Box(_) if !sweep.is_level() => {
                    told = false;
                    return ControlFlow::Break(());
                }
                Piece::Box(piece) => sweep.meets_box(&piece),
                Piece::Triangle(piece) => sweep.meets_triangle(&piece),
            };
            match meets {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        });
        Ok(told.then_some(met.is_break()))
    }

    /// Visits the collision within `bounds`, in the runtime frame.
    fn each_near(
        &self,
        bounds: Option<WorldAabb>,
        mut visit: impl FnMut(CharacterCollisionSource, Piece) -> ControlFlow<()>,
    ) -> ControlFlow<()> {
        let around = |shift: Vector| {
            bounds.map_or(
                Aabb::new(Vector::splat(-Real::MAX), Vector::splat(Real::MAX)),
                |bounds| {
                    let (min, max) = bounds.corners();
                    Aabb::new(world_to_point(min) - shift, world_to_point(max) - shift)
                },
            )
        };
        let shift = self.shape_pose().translation;
        let query = around(shift);
        for (coord, collider) in self.character_candidates(bounds) {
            let source = CharacterCollisionSource::VoxelChunk(*coord);
            if let Some(cubes) = &collider.cubes {
                match cubes {
                    crate::ChunkCubes::Compound(cubes) => {
                        for index in cubes.bvh().intersect_aabb(&query) {
                            let (pose, shape) = &cubes.shapes()[index as usize];
                            if let Some(cuboid) = shape.as_cuboid() {
                                let middle = pose.translation + shift;
                                let piece = Aabb::from_half_extents(middle, cuboid.half_extents);
                                visit(source, Piece::Box(piece))?;
                            }
                        }
                    }
                    crate::ChunkCubes::Voxels { shape, pose, .. } => {
                        let offset = pose.translation + shift;
                        let world_bounds = shape.compute_aabb(&Pose::from_translation(offset));
                        let clamped_min = query.mins.max(world_bounds.mins);
                        let clamped_max = query.maxs.min(world_bounds.maxs);
                        if clamped_min.x <= clamped_max.x
                            && clamped_min.y <= clamped_max.y
                            && clamped_min.z <= clamped_max.z
                        {
                            let local_query =
                                Aabb::new(clamped_min - offset, clamped_max - offset);
                            let half = shape.voxel_size() * 0.5;
                            for vox in shape.voxels_intersecting_local_aabb(&local_query) {
                                let piece = Aabb::from_half_extents(vox.center + offset, half);
                                visit(source, Piece::Box(piece))?;
                            }
                        }
                    }
                }
            }
            for part in collider.surfaces() {
                for triangle in part.shape.bvh().intersect_aabb(&query) {
                    let triangle = moved(part.shape.triangle(triangle), shift);
                    visit(source, Piece::Triangle(triangle))?;
                }
            }
        }
        let shift = self.static_meshes.shape_pose().translation;
        let query = around(shift);
        for (instance, asset, shape) in self.static_meshes.shapes_near(bounds) {
            let source = CharacterCollisionSource::StaticMesh { instance, asset };
            if let Some(mesh) = shape.as_trimesh() {
                for triangle in mesh.bvh().intersect_aabb(&query) {
                    let triangle = moved(mesh.triangle(triangle), shift);
                    visit(source, Piece::Triangle(triangle))?;
                }
            }
        }
        ControlFlow::Continue(())
    }
}

impl NearCollision {
    /// The walls from one height to another as they are seen from above, each
    /// stretch from one point to another. A wall that is not upright is where
    /// it is widest; what is flatter than it is steep is a floor or a ceiling.
    pub fn walls(&self, [low, high]: [f64; 2], mut visit: impl FnMut([[f64; 2]; 2])) {
        for piece in &self.boxes {
            if piece.maxs.y > low && piece.mins.y < high {
                let ([ax, az], [bx, bz]) =
                    ([piece.mins.x, piece.mins.z], [piece.maxs.x, piece.maxs.z]);
                let corners = [[ax, az], [bx, az], [bx, bz], [ax, bz]];
                (0..4).for_each(|at| visit([corners[at], corners[(at + 1) % 4]]));
            }
        }
        for (around, Triangle { a, b, c }, _) in &self.triangles {
            let normal = (*b - *a).cross(*c - *a);
            if around.maxs.y <= low
                || around.mins.y >= high
                || normal.y * normal.y * 2.0 > normal.length_squared()
            {
                continue;
            }
            // Its corners between the heights, and where its sides cross them.
            let mut points = [[0.0; 2]; 9];
            let mut count = 0;
            for [from, to] in edges([*a, *b, *c]) {
                if (low..=high).contains(&from.y) {
                    points[count] = [from.x, from.z];
                    count += 1;
                }
                for height in [low, high] {
                    if (from.y < height) != (to.y < height) {
                        let at = from + (to - from) * ((height - from.y) / (to.y - from.y));
                        points[count] = [at.x, at.z];
                        count += 1;
                    }
                }
            }
            let points = &points[..count];
            let long = |[a, b]: [[f64; 2]; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
            let pairs = points.iter().flat_map(|a| points.iter().map(|b| [*a, *b]));
            if let Some(widest) = pairs.max_by(|a, b| long(*a).total_cmp(&long(*b))) {
                visit(widest);
            }
        }
    }

    /// Whether an upright capsule meets anything as it moves by `translation`,
    /// or where it is. None if that is not told here: it leaves the box, or
    /// moves aslant among boxes.
    pub fn meets(&self, capsule: CharacterCapsule, translation: WorldVec) -> Option<bool> {
        let sweep = Sweep::new(capsule, translation);
        let bounds = sweep.bounds();
        let level = sweep.is_level() || self.boxes.is_empty();
        (level && self.within.contains(&bounds)).then(|| {
            let mut triangles = self.triangles.iter();
            self.boxes.iter().any(|piece| sweep.meets_box(piece))
                || triangles.any(|(around, piece, _)| {
                    overlap(around, &bounds) && sweep.meets_triangle(piece)
                })
        })
    }

    /// The nearest hit of an upright capsule that moves by `translation`, as
    /// [`CollisionProjection::cast_character_capsule_with_stats`] has it. None
    /// if that is not told here: it leaves the box, or comes by boxes.
    pub fn cast(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        contact_skin: f64,
    ) -> Option<Option<CharacterCapsuleCastHit>> {
        let wide = CharacterCapsule {
            radius: capsule.radius + contact_skin,
            ..capsule
        };
        let sweep = Sweep::new(wide, translation);
        let bounds = sweep.bounds();
        let by_boxes = || self.boxes.iter().any(|piece| overlap(piece, &bounds));
        if !self.within.contains(&bounds) || by_boxes() {
            return None;
        }
        let triangles = self.triangles.iter();
        let triangles = triangles.filter(|(around, ..)| overlap(around, &bounds));
        let hit = cast_at_triangles(
            &Pose::from_translation(world_to_point(capsule.center)),
            Vector::new(translation.x, translation.y, translation.z),
            &Capsule::new_y(capsule.half_height, capsule.radius),
            triangles.map(|(_, triangle, source)| (triangle, *source)),
            character_cast_options(contact_skin),
        );
        Some(hit.map(|(source, hit)| character_hit(self.sources[source as usize], &hit)))
    }
}

fn moved(triangle: Triangle, by: Vector) -> Triangle {
    Triangle::new(triangle.a + by, triangle.b + by, triangle.c + by)
}

fn bounds_of(Triangle { a, b, c }: &Triangle) -> Aabb {
    Aabb::new(a.min(*b).min(*c), a.max(*b).max(*c))
}

fn overlap(one: &Aabb, other: &Aabb) -> bool {
    one.mins.cmple(other.maxs).all() && one.maxs.cmpge(other.mins).all()
}

/// An upright capsule that moves straight on.
struct Sweep {
    /// The lower end of its axis at the start.
    from: Vector,
    /// From there to the upper end.
    up: Vector,
    along: Vector,
    radius: Real,
}

impl Sweep {
    fn new(capsule: CharacterCapsule, translation: WorldVec) -> Self {
        let half = Vector::new(0.0, capsule.half_height.max(0.0), 0.0);
        let mut sweep = Self {
            from: world_to_point(capsule.center) - half,
            up: half * 2.0,
            along: Vector::new(translation.x, translation.y, translation.z),
            radius: capsule.radius.max(0.0),
        };
        // Straight up or down it is a longer capsule that stays.
        if sweep.along.x == 0.0 && sweep.along.z == 0.0 {
            sweep.from.y += sweep.along.y.min(0.0);
            sweep.up.y += sweep.along.y.abs();
            sweep.along = Vector::ZERO;
        }
        sweep
    }

    fn is_level(&self) -> bool {
        self.along.y == 0.0
    }

    fn bounds(&self) -> Aabb {
        let (from, to) = (self.from, self.from + self.along);
        let around = Vector::splat(self.radius);
        Aabb::new(from.min(to) - around, from.max(to) + self.up + around)
    }

    /// Whether what its axis passes over comes nearer than its radius to a
    /// triangle, or goes through it.
    ///
    /// Two flat pieces that are apart are nearest at a corner of the one over
    /// the other, or between two edges. Two that are not have an edge of one
    /// that goes through the other, or are flat on each other.
    fn meets_triangle(&self, triangle: &Triangle) -> bool {
        let reach = self.radius * self.radius;
        let corners = [triangle.a, triangle.b, triangle.c].map(|corner| corner - self.from);
        let [a, b, c] = corners;
        let (up, along) = (self.up, self.along);
        let ends = [Vector::ZERO, up, up + along, along];
        let normal = (b - a).cross(c - a);
        let square = normal.length_squared();
        let heights = ends.map(|end| normal.dot(end - a));
        if all_beyond(heights, reach * square) {
            return false;
        }
        // How far a point is within each side of the triangle, by which way in
        // is over it.
        let within = [(a, b), (b, c), (c, a)].map(|(from, to)| (from, normal.cross(to - from)));
        let beside = |&(from, inward): &(Vector, Vector)| {
            let nearest = ends.map(|end| inward.dot(end - from));
            let most = nearest.into_iter().fold(-Real::MAX, Real::max);
            most < 0.0 && most * most >= reach * inward.length_squared()
        };
        if within.iter().any(beside) {
            return false;
        }
        let under =
            |point: Vector| (within.iter()).all(|&(from, inward)| inward.dot(point - from) >= 0.0);
        if any_near(ends, heights, reach * square, under) {
            return true;
        }
        let side = up.cross(along);
        let area = side.length_squared();
        if area == 0.0 {
            let line = if up == Vector::ZERO { along } else { up };
            return edges(corners).any(|edge| apart(edge, [Vector::ZERO, line]) < reach);
        }
        let heights = corners.map(|corner| side.dot(corner));
        if all_beyond(heights, reach * area) {
            return false;
        }
        let over = |point: Vector| {
            let by_up = side.dot(point.cross(along)) / area;
            let by_along = side.dot(up.cross(point)) / area;
            (0.0..=1.0).contains(&by_up) && (0.0..=1.0).contains(&by_along)
        };
        any_near(corners, heights, reach * area, over)
            || edges(ends).any(|end| edges(corners).any(|edge| apart(edge, end) < reach))
    }

    /// The same of a box, which is solid, for a sweep that is level.
    fn meets_box(&self, piece: &Aabb) -> bool {
        let reach = self.radius * self.radius;
        let (min, max) = (piece.mins - self.from, piece.maxs - self.from);
        let near = |[x, y, z]: [Real; 3]| {
            let distance = x * x + y * y + z * z;
            distance < reach || distance == 0.0
        };
        let apart = |low: Real, high: Real, min: Real, max: Real| (min - high).max(low - max);
        let above = apart(0.0, self.up.y, min.y, max.y).max(0.0);
        let along = self.along;
        // From above, a line at a rectangle. They cross, or are nearest at an
        // end of the line or a corner.
        let from_end = |x: Real, z: Real| {
            let x = apart(x, x, min.x, max.x).max(0.0);
            let z = apart(z, z, min.z, max.z).max(0.0);
            near([x, above, z])
        };
        if from_end(0.0, 0.0) || along != Vector::ZERO && from_end(along.x, along.z) {
            return true;
        }
        let length = along.x * along.x + along.z * along.z;
        if length == 0.0 {
            return false;
        }
        let mut sides = [0.0; 4];
        let corners = [
            [min.x, min.z],
            [max.x, min.z],
            [max.x, max.z],
            [min.x, max.z],
        ];
        for ([x, z], side) in corners.into_iter().zip(&mut sides) {
            *side = along.x * z - along.z * x;
            let part = (along.x * x + along.z * z) / length;
            let off = *side * *side / length;
            if (0.0..=1.0).contains(&part) && off + above * above < reach {
                return true;
            }
        }
        let (low, high) = span(sides);
        let meets_bounds = apart(along.x.min(0.0), along.x.max(0.0), min.x, max.x) <= 0.0
            && apart(along.z.min(0.0), along.z.max(0.0), min.z, max.z) <= 0.0;
        low <= 0.0 && high >= 0.0 && meets_bounds && near([0.0, above, 0.0])
    }
}

/// The least and the greatest.
fn span<const N: usize>(values: [Real; N]) -> (Real, Real) {
    let start = (Real::MAX, -Real::MAX);
    (values.into_iter()).fold(start, |(low, high), value| {
        (low.min(value), high.max(value))
    })
}

/// Whether heights over a plane are all on one side and none is nearer than one
/// whose square is `reach`.
fn all_beyond<const N: usize>(heights: [Real; N], reach: Real) -> bool {
    let (low, high) = span(heights);
    let least = low.max(-high);
    least > 0.0 && least * least >= reach
}

/// The sides of a polygon.
fn edges<const N: usize>(corners: [Vector; N]) -> impl Iterator<Item = [Vector; 2]> {
    (0..N).map(move |at| [corners[at], corners[(at + 1) % N]])
}

/// Whether one of a polygon's corners is nearer to a plane than one whose
/// square is `reach`, or a side of it goes through, where the plane is `over`
/// something.
fn any_near<const N: usize>(
    corners: [Vector; N],
    heights: [Real; N],
    reach: Real,
    over: impl Fn(Vector) -> bool,
) -> bool {
    (0..N).any(|at| {
        let (from, to) = (heights[at], heights[(at + 1) % N]);
        let corner = corners[at];
        from * from < reach && over(corner)
            || from * to < 0.0
                && over(corner + (corners[(at + 1) % N] - corner) * (from / (from - to)))
    })
}

/// How far apart two lines from point to point come, squared.
fn apart([a, b]: [Vector; 2], [c, d]: [Vector; 2]) -> Real {
    let (one, other, between) = (b - a, d - c, a - c);
    let (one_square, other_square) = (one.length_squared(), other.length_squared());
    let part = |value: Real, square: Real| {
        if square > 0.0 {
            (value / square).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let (alike, by_one, by_other) = (one.dot(other), one.dot(between), other.dot(between));
    // Where the first is nearest to all of the other's line, then the nearest
    // there to that, and once more back.
    let turned = one_square * other_square - alike * alike;
    let on_one = part(alike * by_other - by_one * other_square, turned);
    let on_other = part(alike * on_one + by_other, other_square);
    let on_one = part(alike * on_other - by_one, one_square);
    (between + one * on_one - other * on_other).length_squared()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        StaticMeshAssetId, StaticMeshColliderAsset, StaticMeshColliderInstance,
        StaticMeshInstanceId, StaticMeshTransform,
    };
    use core_space::{ChunkDims, GridId, VoxelGridSpec};
    use parry3d_f64::query::{cast_shapes, distance, ShapeCastOptions};
    use parry3d_f64::shape::Cuboid;
    use svc_spatial::VoxelWorld;

    /// Numbers between two others, the same ones every time.
    struct Random(u64);

    impl Random {
        fn within(&mut self, from: Real, to: Real) -> Real {
            self.0 = (self.0)
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            from + (to - from) * ((self.0 >> 33) as Real / (1_u64 << 31) as Real)
        }

        fn point(&mut self, around: Real) -> Vector {
            let [x, y, z] = std::array::from_fn(|_| self.within(-around, around));
            Vector::new(x, y, z)
        }

        fn capsule(&mut self) -> CharacterCapsule {
            let center = self.point(0.8);
            CharacterCapsule {
                center: WorldPos::new(center.x, center.y, center.z),
                half_height: self.within(-0.3, 0.6).max(0.0),
                radius: self.within(0.05, 0.4),
            }
        }

        /// None, along an axis, level or aslant.
        fn motion(&mut self) -> WorldVec {
            let [x, y, z] = std::array::from_fn(|_| self.within(-0.7, 0.7));
            match self.within(0.0, 6.0) as u32 {
                0 => WorldVec::ZERO,
                1 => WorldVec::new(x, 0.0, 0.0),
                2 => WorldVec::new(0.0, 0.0, z),
                3 => WorldVec::new(0.0, y, 0.0),
                4 => WorldVec::new(x, 0.0, z),
                _ => WorldVec::new(x, y, z),
            }
        }
    }

    /// Whether parry has a capsule meet a shape on its way, asked for a radius
    /// a little smaller and one a little larger: None if they differ, as where
    /// the two just touch.
    fn met(
        capsule: CharacterCapsule,
        motion: WorldVec,
        shape: &dyn parry3d_f64::shape::Shape,
        at: Vector,
    ) -> Option<bool> {
        let center = world_to_point(capsule.center);
        let along = Vector::new(motion.x, motion.y, motion.z);
        let at = Pose::from_translation(at);
        let met = |radius: Real| {
            let body = Capsule::new_y(capsule.half_height, radius);
            let start = Pose::from_translation(center);
            let end = Pose::from_translation(center + along);
            let options = ShapeCastOptions {
                max_time_of_impact: 1.0,
                ..ShapeCastOptions::default()
            };
            let apart = |pose: &Pose| {
                distance(pose, &body, &at, shape)
                    .expect("supported")
                    .distance
            };
            apart(&start) <= 0.0
                || apart(&end) <= 0.0
                || cast_shapes(&start, along, &body, &at, Vector::ZERO, shape, options)
                    .expect("supported")
                    .is_some()
        };
        let [less, more] = [-1.0e-4, 1.0e-4].map(|by| met(capsule.radius + by));
        (less == more).then_some(less)
    }

    #[test]
    fn a_sweep_meets_the_triangles_and_boxes_that_casting_it_hits() {
        let mut random = Random(7);
        let (mut told, mut hits) = ([0; 2], [0; 2]);
        for _ in 0..40_000 {
            let (capsule, motion) = (random.capsule(), random.motion());
            let sweep = Sweep::new(capsule, motion);
            // Half of them upright or level, as walls and floors are.
            let mut corners = [(); 3].map(|()| random.point(1.0));
            match random.within(0.0, 6.0) as u32 {
                0 => corners.iter_mut().for_each(|corner| corner.x = 0.2),
                1 => corners.iter_mut().for_each(|corner| corner.y = 0.2),
                2 => corners.iter_mut().for_each(|corner| corner.z = 0.2),
                _ => {}
            }
            let [a, b, c] = corners;
            let triangle = Triangle::new(a, b, c);
            if let Some(met) = met(capsule, motion, &triangle, Vector::ZERO) {
                let meets = sweep.meets_triangle(&triangle);
                assert_eq!(meets, met, "{capsule:?} by {motion:?} at {triangle:?}");
                told[0] += 1;
                hits[0] += usize::from(met);
            }
            if motion.y != 0.0 && (motion.x != 0.0 || motion.z != 0.0) {
                continue;
            }
            let middle = random.point(0.8);
            let half = Vector::splat(0.5) + random.point(0.45);
            let piece = Aabb::from_half_extents(middle, half);
            if let Some(met) = met(capsule, motion, &Cuboid::new(half), middle) {
                let meets = sweep.meets_box(&piece);
                assert_eq!(meets, met, "{capsule:?} by {motion:?} at {piece:?}");
                told[1] += 1;
                hits[1] += usize::from(met);
            }
        }
        for (told, hits) in told.into_iter().zip(hits) {
            assert!(
                told > 30_000 && hits > 5_000 && told - hits > 5_000,
                "{hits} of {told}"
            );
        }
    }

    #[test]
    fn what_is_near_answers_for_its_own_box_only() {
        let near = NearCollision {
            within: Aabb::new(Vector::splat(-1.0), Vector::splat(1.0)),
            boxes: vec![Aabb::new(Vector::splat(0.5), Vector::splat(0.9))],
            triangles: Vec::new(),
            sources: Vec::new(),
        };
        let capsule = |x| CharacterCapsule {
            center: WorldPos::new(x, 0.6, 0.6),
            half_height: 0.0,
            radius: 0.2,
        };
        let by = |x| WorldVec::new(x, 0.0, 0.0);
        assert_eq!(near.meets(capsule(0.0), WorldVec::ZERO), Some(false));
        assert_eq!(near.meets(capsule(0.0), by(0.4)), Some(true));
        assert_eq!(near.meets(capsule(0.0), by(1.0)), None);
        assert_eq!(near.meets(capsule(0.9), WorldVec::ZERO), None);
        assert_eq!(near.meets(capsule(0.0), WorldVec::new(0.4, 0.1, 0.0)), None);
    }

    /// Over two meshes of rough ground, side by side.
    #[test]
    fn what_is_near_is_hit_as_the_scene_is() {
        let mut random = Random(3);
        let side = 13;
        let mut asset = |id| {
            let points = (0..side * side).map(|at| {
                let along = |at: usize| at as f64 * 0.25;
                [along(at % side), random.within(0.0, 0.4), along(at / side)]
            });
            let faces = (0..(side - 1) * (side - 1)).flat_map(|at| {
                let corner = (at / (side - 1) * side + at % (side - 1)) as u32;
                let next = corner + side as u32;
                [[corner, next, corner + 1], [corner + 1, next, next + 1]]
            });
            StaticMeshColliderAsset::new(StaticMeshAssetId(id), points.collect(), faces.collect())
                .unwrap()
        };
        let assets = [asset(1), asset(2)];
        let place = |id: u64, x| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(id),
            transform: StaticMeshTransform {
                translation: [x, 0.0, -1.5],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let grid = VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(8).unwrap()).unwrap();
        let mut scene = CollisionProjection::build(&VoxelWorld::new(grid));
        let places = [place(1, -3.0), place(2, 0.0)];
        scene.replace_static_meshes(assets, places).unwrap();
        let corner = |x| WorldPos::new(x, x, x);
        let near = scene.near_collision(corner(-1.4), corner(1.4));
        let (mut hits, mut starts, mut outside) = (0, 0, 0);
        for _ in 0..20_000 {
            let (mut capsule, motion) = (random.capsule(), random.motion());
            capsule.center.y = capsule.center.y.abs() + 0.3;
            let Some(hit) = near.cast(capsule, motion, 0.02) else {
                outside += 1;
                continue;
            };
            let (cast, _) = scene
                .cast_character_capsule_with_stats(capsule, motion, 0.02)
                .unwrap();
            assert_eq!(hit.is_some(), cast.is_some(), "{capsule:?} {motion:?}");
            let (Some(hit), Some(cast)) = (hit, cast) else {
                continue;
            };
            assert_eq!(hit.time_of_impact, cast.time_of_impact);
            assert_eq!(hit.start_solid, cast.start_solid);
            // Of those it touches as it starts either may be told.
            if hit.time_of_impact > 0.0 {
                // At an edge of two triangles by either, a rounding apart.
                assert_eq!(hit.source, cast.source);
                assert!(
                    (hit.point - cast.point).length() < 1.0e-5,
                    "{hit:?} {cast:?}"
                );
                assert!(
                    (hit.normal - cast.normal).length() < 1.0e-5,
                    "{hit:?} {cast:?}"
                );
                hits += 1;
            } else {
                starts += 1;
            }
        }
        assert!(
            hits > 1_000 && starts > 1_000 && outside > 1_000,
            "{hits} {starts} {outside}"
        );
    }
}
