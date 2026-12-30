//! What the solver finds contacts with: Parry's own, told three things more.
//!
//! **Sides that are not there.** A chunk collides as merged boxes, each on its
//! own, and every chunk as its own collider. What slides over the floor they
//! make comes to the side of each next box, which the box before it covers, and
//! would be stopped or thrown up by it (#12186). [`SceneBoxes`] tells which
//! those are.
//!
//! **Which way voxel bodies move.** A fast body looks for contacts as far off
//! as it moves in the step, and Rapier asks for them on every side: bodies
//! blown apart look for each other all the way (#12248), and one that lands
//! for every triangle around it (#12312). [`VoxelMotions`] tells where one can
//! still matter.
//!
//! **Where smooth ground goes on level,** also from one of its parts to the
//! next: there the corners of a voxel body are enough. [`SmoothGround`] tells.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, RwLock};

use core_space::{ChunkCoord, VoxelGridSpec, WorldPos, WorldVec};
use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::query::details::{
    contact_manifolds_voxels_composite_shape, contact_manifolds_voxels_voxels, NormalConstraints,
    ShapeCastOptions, VoxelsMotion,
};
use parry3d_f64::query::{
    ClosestPoints, Contact, ContactManifold, ContactManifoldsWorkspace, DefaultQueryDispatcher,
    NonlinearRigidMotion, PersistentQueryDispatcher, QueryDispatcher, ShapeCastHit, ShapeDistance,
    ShapeIntersection, TrackedContact, Unsupported,
};
use parry3d_f64::shape::{Compound, Shape};
use rapier3d_f64::geometry::{ContactData, ContactManifoldData};
use rapier3d_f64::prelude::{PhysicsWorld, RigidBody};

use crate::changes::extend;
use crate::ground::SmoothGround;
use crate::nested::NestedBodies;
use crate::CollisionProjection;

/// How far past a side the cell that may cover it is looked for, in voxels.
const PAST: Real = 1.0e-3;

/// How little a contact may lean towards a side and still not be on it.
const LEAN: Real = 1.0e-3;

/// How deep, in voxels, a contact may be and still be one of passing over a
/// seam. What is deeper is inside the scene, and every way out will do.
const DEEP: Real = 0.25;

/// How far down a side, in metres, a contact must reach for what is there to
/// be stopped by it, or this share of a voxel where that is less. What lies on
/// the scene sinks in by a little, and would hook on to the edge of each hole.
const HOOK: Real = 5.0e-3;
const HOOK_SHARE: Real = 0.1;

/// The boxes of every chunk in the solver's scene.
#[derive(Default)]
pub(crate) struct SceneBoxes {
    chunks: BTreeMap<ChunkCoord, crate::ChunkCubes>,
    /// The grid, and what takes a point in the shapes' frame to it.
    grid: Option<(VoxelGridSpec, WorldVec)>,
}

impl SceneBoxes {
    /// Follow `projection`, whose chunks differ from the last one's in
    /// `changed`.
    pub fn follow(&mut self, projection: &CollisionProjection, changed: &[ChunkCoord]) {
        let to_grid = projection.shape_shift - projection.world_offset;
        self.grid = Some((projection.grid, to_grid));
        let mut have = Vec::with_capacity(changed.len());
        for chunk in changed {
            let collider = projection.chunks.get(chunk);
            match collider.and_then(|collider| collider.cubes.as_ref()) {
                Some(cubes) => have.push((*chunk, cubes.clone())),
                None => drop(self.chunks.remove(chunk)),
            }
        }
        extend(&mut self.chunks, have);
    }

    /// Whether a solid cell covers the `side` (-1 or 1) of the box `part`
    /// across `axis`, where `point`, in the box's frame, is nearest to it.
    fn covers(&self, boxes: &Compound, part: u32, point: Vector, axis: usize, side: Real) -> bool {
        let Some((grid, to_grid)) = &self.grid else {
            return false;
        };
        let (pose, shape) = &boxes.shapes()[part as usize];
        let Some(cuboid) = shape.as_cuboid() else {
            return false;
        };
        let half = cuboid.half_extents;
        let past = PAST * grid.voxel_size();
        let mut beyond = point.clamp(past - half, half - past);
        beyond[axis] = side * (half[axis] + past);
        let beyond = *pose * beyond;
        let at = WorldPos::new(beyond.x, beyond.y, beyond.z) + *to_grid;
        let chunk = grid.voxel_to_chunk(grid.world_to_voxel(at));
        self.chunks.get(&chunk).is_some_and(|cubes| match cubes {
            crate::ChunkCubes::Compound(boxes) => {
                let at = Aabb::new(beyond, beyond);
                let covered = boxes.bvh().intersect_aabb(&at).next().is_some();
                covered
            }
            crate::ChunkCubes::Voxels { shape, pose, .. } => {
                let key = shape.voxel_at_point(beyond - pose.translation);
                shape.voxel_state(key).is_some_and(|v| !v.is_empty())
            }
        })
    }

    /// Whether a contact at `point` of the box `part`, along `normal` out of
    /// it, is on a side that is not there.
    fn hides(&self, boxes: &Compound, part: u32, point: Vector, normal: Vector) -> bool {
        self.sides(boxes, part, point, PAST).any(|(axis, side)| {
            normal[axis] * side > LEAN && self.covers(boxes, part, point, axis, side)
        })
    }

    /// Whether a contact straight at a side of the box `part` reaches in by
    /// less than `hook` voxels from an edge that is there.
    fn grazes(
        &self,
        boxes: &Compound,
        part: u32,
        first: Vector,
        others: impl Iterator<Item = Vector> + Clone,
        normal: Vector,
        hook: Real,
    ) -> bool {
        self.sides(boxes, part, first, hook).any(|(axis, side)| {
            normal[axis].abs() < LEAN
                && others.clone().all(|point| {
                    self.sides(boxes, part, point, hook)
                        .any(|near| near == (axis, side))
                })
                && !self.covers(boxes, part, first, axis, side)
        })
    }

    /// The sides of the box `part` that `point` is within `near` voxels of.
    fn sides<'a>(
        &self,
        boxes: &'a Compound,
        part: u32,
        point: Vector,
        near: Real,
    ) -> impl Iterator<Item = (usize, Real)> + 'a {
        let near = near * self.voxel_size();
        let cuboid = boxes.shapes()[part as usize].1.as_cuboid();
        cuboid.into_iter().flat_map(move |cuboid| {
            let half = cuboid.half_extents;
            [0, 1, 2]
                .into_iter()
                .flat_map(|axis| [(axis, -1.0), (axis, 1.0)])
                .filter(move |(axis, side)| half[*axis] - side * point[*axis] < near)
        })
    }

    fn voxel_size(&self) -> Real {
        self.grid
            .as_ref()
            .map_or(1.0, |(grid, _)| grid.voxel_size())
    }
}

/// How each voxel body is to move in the step, by where its voxels are in
/// memory: a shape is all the solver's contacts are asked of. Empty where no
/// voxel body is fast enough for it to matter. What is in neither list stands
/// still: it sleeps, or is no body's.
#[derive(Default)]
pub(crate) struct VoxelMotions {
    /// How near Rapier solves a contact, however slow.
    near: Real,
    of: HashMap<usize, VoxelMotion>,
    /// Shapes made of parts or voxels whose bodies are awake and go another way
    /// than theirs says.
    others: HashSet<usize>,
}

/// How far a body moves and turns in the step.
struct VoxelMotion {
    pose: Pose,
    linear: Vector,
    angular: Vector,
    /// What it turns about.
    center: Vector,
    /// How far the turn takes any part of it at most.
    swing: Real,
}

pub(crate) fn address(shape: &dyn Shape) -> usize {
    std::ptr::from_ref(shape).cast::<()>() as usize
}

impl VoxelMotions {
    /// Follow the bodies that are awake into the next step. `is_voxels` says
    /// which are voxel bodies.
    pub fn follow(&mut self, world: &PhysicsWorld, is_voxels: impl Fn(&RigidBody) -> bool) {
        let dt = world.integration_parameters.dt;
        self.near = world.integration_parameters.prediction_distance();
        self.of.clear();
        self.others.clear();
        // Two of them as fast as this stay near, whichever way they move.
        let slow = 0.5 * self.near / dt;
        // Hundreds more may sleep, and to go through those is what would cost.
        // A piece that has just come loose is active from the step on.
        let awake = || {
            (world.islands.active_bodies())
                .chain(world.bodies.changed_since_step())
                .map(|handle| &world.bodies[handle])
                .filter(|body| !body.is_sleeping() && !body.is_fixed())
        };
        if !awake().any(|body| body.linvel().length() > slow && is_voxels(body)) {
            return;
        }
        for body in awake() {
            let colliders = body.colliders().iter();
            let mut colliders = colliders.map(|collider| &world.colliders[*collider]);
            if body.is_kinematic() || !is_voxels(body) {
                let of_parts = |shape: &dyn Shape| {
                    shape.as_composite_shape().is_some() || shape.as_voxels().is_some()
                };
                let shapes = colliders.map(|collider| collider.shape());
                self.others
                    .extend(shapes.filter(|shape| of_parts(*shape)).map(address));
                continue;
            }
            let Some(collider) = colliders.next() else {
                continue;
            };
            let shape = collider.shape();
            let bounds = shape.compute_local_aabb();
            // A new body has its own only in the step.
            let center = collider.mass_properties().local_com;
            let far = (bounds.maxs - center).max(center - bounds.mins).length();
            let motion = VoxelMotion {
                pose: *body.position(),
                linear: body.linvel() * dt,
                angular: body.angvel() * dt,
                center: *body.position() * center,
                swing: body.angvel().length() * far * dt,
            };
            self.of.insert(address(shape), motion);
        }
    }

    /// How the second of two shapes, at `pos12` from the first, moves past it
    /// in this step, if that is known and one of them is a voxel body that is
    /// awake.
    fn between(&self, pos12: &Pose, g1: &dyn Shape, g2: &dyn Shape) -> Option<VoxelsMotion> {
        let known = |shape: &dyn Shape| !self.others.contains(&address(shape));
        let [one, two] = [g1, g2].map(|shape| self.of.get(&address(shape)));
        let pose = match (one, two) {
            (Some(one), _) => one.pose,
            (_, Some(two)) => two.pose * pos12.inverse(),
            _ => return None,
        };
        (known(g1) && known(g2)).then(|| self.past(&pose, one, two))
    }

    /// How `two` moves past `one`, whose frame is at `pose`, in that frame.
    fn past(
        &self,
        pose: &Pose,
        one: Option<&VoxelMotion>,
        two: Option<&VoxelMotion>,
    ) -> VoxelsMotion {
        let at = pose.translation;
        let moved = |body: &VoxelMotion| body.linear + body.angular.cross(at - body.center);
        let turned = |body: &VoxelMotion| body.angular;
        let still = Vector::ZERO;
        let back = pose.rotation.inverse();
        VoxelsMotion {
            linear: back * (two.map_or(still, moved) - one.map_or(still, moved)),
            angular: back * (two.map_or(still, turned) - one.map_or(still, turned)),
            swing: [one, two].iter().flatten().map(|body| body.swing).sum(),
            near: self.near,
        }
    }
}

/// Parry's own answers, but for contacts with [`SceneBoxes`] and
/// [`SmoothGround`], and of voxel bodies.
pub(crate) struct SceneContacts {
    pub boxes: Arc<RwLock<SceneBoxes>>,
    pub ground: Arc<RwLock<SmoothGround>>,
    pub motions: Arc<RwLock<VoxelMotions>>,
    pub nested: Arc<RwLock<NestedBodies>>,
}

impl PersistentQueryDispatcher<ContactManifoldData, ContactData> for SceneContacts {
    fn contact_manifolds(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        prediction: Real,
        manifolds: &mut Vec<ContactManifold<ContactManifoldData, ContactData>>,
        workspace: &mut Option<ContactManifoldsWorkspace>,
    ) -> Result<(), Unsupported> {
        if let (Some(voxels1), Some(voxels2)) = (g1.as_voxels(), g2.as_voxels()) {
            let motions = self.motions.read().expect("the voxel bodies' motions");
            let motion = motions.between(pos12, g1, g2);
            contact_manifolds_voxels_voxels(
                pos12,
                voxels1,
                voxels2,
                prediction,
                motion.as_ref(),
                manifolds,
                workspace,
            );
            return Ok(());
        }
        let of_parts = match (g1.as_voxels(), g2.as_voxels()) {
            (Some(voxels), _) => g2.as_composite_shape().map(|parts| (voxels, parts, false)),
            (_, Some(voxels)) => g1.as_composite_shape().map(|parts| (voxels, parts, true)),
            _ => None,
        };
        if let Some((voxels, parts, flipped)) = of_parts {
            let (body, scene) = if flipped { (g2, g1) } else { (g1, g2) };
            let motions = self.motions.read().expect("the voxel bodies' motions");
            // Of voxels that stand still nothing is known, as of a soft surface,
            // which goes as it likes.
            let moves = motions.of.contains_key(&address(body)) && !parts.is_deformable();
            let along = if flipped { pos12.inverse() } else { *pos12 };
            let motion = moves
                .then(|| motions.between(&along, body, scene))
                .flatten();
            drop(motions);
            let ground = self.ground.read().expect("the smooth ground");
            let ground = ground.part(scene);
            contact_manifolds_voxels_composite_shape(
                &DefaultQueryDispatcher,
                &along,
                voxels,
                ground.as_ref().map_or(parts, |ground| ground),
                prediction,
                motion.as_ref(),
                manifolds,
                workspace,
                flipped,
            );
        } else {
            DefaultQueryDispatcher
                .contact_manifolds(pos12, g1, g2, prediction, manifolds, workspace)?;
        }
        (self.nested.read().expect("the nested bodies")).ease(g1, g2, manifolds);
        // A compound of boxes is a chunk, one of hulls a voxel body's surface.
        fn chunk(shape: &dyn Shape) -> Option<&Compound> {
            let boxes = shape.as_compound()?;
            boxes.shapes()[0].1.as_cuboid().map(|_| boxes)
        }
        let (boxes, first) = match (chunk(g1), chunk(g2)) {
            (Some(boxes), _) => (boxes, true),
            (_, Some(boxes)) => (boxes, false),
            _ => return Ok(()),
        };
        let scene = self.boxes.read().expect("the scene's boxes");
        let voxel = scene.voxel_size();
        let hook = (HOOK / voxel).min(HOOK_SHARE);
        for manifold in manifolds {
            let (part, normal) = if first {
                (manifold.subshape1, manifold.local_n1)
            } else {
                (manifold.subshape2, manifold.local_n2)
            };
            let on_box = |contact: &TrackedContact<ContactData>| {
                if first {
                    contact.local_p1
                } else {
                    contact.local_p2
                }
            };
            let found = manifold.points.len();
            manifold.points.retain(|contact| {
                contact.dist < -DEEP * voxel || !scene.hides(boxes, part, on_box(contact), normal)
            });
            // What is left has the normal of an edge that is not there. Where
            // it touches, it holds the body up; where it does not, it would
            // only turn the normals it is merged with.
            if manifold.points.len() < found && manifold.points.iter().all(|left| left.dist > 0.0) {
                manifold.points.clear();
            }
            // One point is that of a round shape, or of an edge across an edge.
            if let [point, others @ ..] = &manifold.points[..] {
                let others_on_box = others.iter().map(on_box);
                if !others.is_empty()
                    && scene.grazes(boxes, part, on_box(point), others_on_box, normal, hook)
                {
                    manifold.points.clear();
                }
            }
        }
        Ok(())
    }

    fn contact_manifold_convex_convex(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        normal_constraints1: Option<&dyn NormalConstraints>,
        normal_constraints2: Option<&dyn NormalConstraints>,
        prediction: Real,
        manifold: &mut ContactManifold<ContactManifoldData, ContactData>,
    ) -> Result<(), Unsupported> {
        DefaultQueryDispatcher.contact_manifold_convex_convex(
            pos12,
            g1,
            g2,
            normal_constraints1,
            normal_constraints2,
            prediction,
            manifold,
        )
    }
}

impl QueryDispatcher for SceneContacts {
    fn intersection_test(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
    ) -> Result<ShapeIntersection, Unsupported> {
        DefaultQueryDispatcher.intersection_test(pos12, g1, g2)
    }

    fn distance(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
    ) -> Result<ShapeDistance, Unsupported> {
        DefaultQueryDispatcher.distance(pos12, g1, g2)
    }

    fn contact(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        prediction: Real,
    ) -> Result<Option<Contact>, Unsupported> {
        DefaultQueryDispatcher.contact(pos12, g1, g2, prediction)
    }

    fn closest_points(
        &self,
        pos12: &Pose,
        g1: &dyn Shape,
        g2: &dyn Shape,
        max_dist: Real,
    ) -> Result<ClosestPoints, Unsupported> {
        DefaultQueryDispatcher.closest_points(pos12, g1, g2, max_dist)
    }

    fn cast_shapes(
        &self,
        pos12: &Pose,
        local_vel12: Vector,
        g1: &dyn Shape,
        g2: &dyn Shape,
        options: ShapeCastOptions,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        DefaultQueryDispatcher.cast_shapes(pos12, local_vel12, g1, g2, options)
    }

    fn cast_shapes_nonlinear(
        &self,
        motion1: &NonlinearRigidMotion,
        g1: &dyn Shape,
        motion2: &NonlinearRigidMotion,
        g2: &dyn Shape,
        start_time: Real,
        end_time: Real,
        stop_at_penetration: bool,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        DefaultQueryDispatcher.cast_shapes_nonlinear(
            motion1,
            g1,
            motion2,
            g2,
            start_time,
            end_time,
            stop_at_penetration,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d_f64::prelude::{ColliderBuilder, IVector, RigidBodyBuilder};

    /// The step a piece comes loose in is the one with the most to look at:
    /// it lies among all it was broken from (#12819).
    #[test]
    fn how_a_new_piece_moves_is_known_in_its_first_step() {
        const SPEED: Real = 40.0;
        const CELL: Real = 0.1;
        let mut world = PhysicsWorld::default();
        let cells = [IVector::ZERO, IVector::X];
        let piece = ColliderBuilder::voxels(Vector::splat(CELL), &cells).density(500.0);
        let body = RigidBodyBuilder::dynamic()
            .translation(Vector::new(3.0, 0.0, 0.0))
            .linvel(Vector::Z * SPEED);
        let (_, collider) = world.insert(body, piece);
        let mut motions = VoxelMotions::default();
        motions.follow(&world, |_| true);
        let motion = &motions.of[&address(world.colliders[collider].shape())];
        let dt = world.integration_parameters.dt;
        assert!((motion.linear - Vector::Z * SPEED * dt).length() < 1.0e-9);
        let center = Vector::new(3.0 + CELL, 0.5 * CELL, 0.5 * CELL);
        assert!((motion.center - center).length() < 1.0e-9);
    }
}
