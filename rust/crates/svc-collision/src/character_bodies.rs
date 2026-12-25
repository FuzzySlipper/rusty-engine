//! A character's capsule against the bodies of a Dynamics world, each by its
//! own shape where it stands now.

use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry3d_f64::math::{Pose, Vector};
use parry3d_f64::query::{PointQuery, Ray, ShapeCastHit, ShapeCastOptions};
use parry3d_f64::shape::{Capsule, Cuboid, Shape};
use rapier3d_f64::prelude::{Collider, RigidBody};

use core_space::{WorldPos, WorldVec};

use crate::overlap::capsule_in_shape;
use crate::sweep::cast_capsule;
use crate::voxel_body::Moving;
use crate::voxel_sweep::{capsule_in_voxels, cast_capsule_at_voxels};
use crate::{
    admit_character_query, keep_deepest_character_overlap, keep_nearest_character_hit,
    CharacterCapsule, CharacterCapsuleCastHit, CharacterCapsuleOverlap,
    CharacterCollisionQueryError, CharacterCollisionQueryStats, CharacterCollisionSource,
    DynamicsBodyId, DynamicsRayFilter, DynamicsSolver,
};

/// One collider of a body near a character.
pub struct CharacterBody<'a> {
    pub id: DynamicsBodyId,
    /// Whether the solver has it at rest and asleep.
    pub sleeping: bool,
    /// Whether it stops a character and holds it up: it has the mass for it, or
    /// is fixed or placed rather than pushed.
    pub solid: bool,
    shape: &'a dyn Shape,
    pose: Pose,
    bounds: Aabb,
    moving: Moving,
}

impl CharacterBody<'_> {
    /// How fast its matter at a place in the world is moving, in metres a
    /// second.
    pub fn velocity_at(&self, point: WorldPos) -> WorldVec {
        let at = self.moving.at(Vector::new(point.x, point.y, point.z));
        WorldVec::new(at.x, at.y, at.z)
    }
}

/// A box that stops a character and is in no world: what would be there.
#[derive(Debug, Clone)]
pub struct SolidBox {
    shape: Cuboid,
    pose: Pose,
}

impl SolidBox {
    /// Around a centre, turned about the vertical by `turn` radians, from +z
    /// towards +x.
    pub fn new(center: WorldPos, half_extents: WorldVec, turn: f64) -> Self {
        let half = Vector::new(half_extents.x, half_extents.y, half_extents.z);
        Self {
            shape: Cuboid::new(half),
            pose: Pose::new(
                Vector::new(center.x, center.y, center.z),
                Vector::new(0.0, turn, 0.0),
            ),
        }
    }

    /// The least box along the axes around it.
    pub fn bounds(&self) -> [WorldPos; 2] {
        let bounds = self.shape.compute_aabb(&self.pose);
        [bounds.mins, bounds.maxs].map(|at| WorldPos::new(at.x, at.y, at.z))
    }

    /// Its sides from one height to another, seen from above.
    pub fn walls(&self, [low, high]: [f64; 2]) -> Option<[[[f64; 2]; 2]; 4]> {
        let half = self.shape.half_extents;
        let up = self.pose.translation.y;
        let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[x, z]| {
            let corner = self.pose * Vector::new(x * half.x, 0.0, z * half.z);
            [corner.x, corner.z]
        });
        (up + half.y > low && up - half.y < high)
            .then(|| [0, 1, 2, 3].map(|at| [corners[at], corners[(at + 1) % 4]]))
    }

    /// Seen from above, how far it is from the straight way between two places,
    /// where they are not in it.
    pub fn across(&self, [from, to]: [WorldPos; 2]) -> f64 {
        let half = [self.shape.half_extents.x, self.shape.half_extents.z];
        let local = |at: WorldPos| {
            let middle = self.pose.translation;
            let off = Vector::new(at.x - middle.x, 0.0, at.z - middle.z);
            let off = self.pose.rotation.inverse() * off;
            [off.x, off.z]
        };
        let (from, to) = (local(from), local(to));
        let outside = |at: [f64; 2]| {
            let [x, z] = [0, 1].map(|axis| (at[axis].abs() - half[axis]).max(0.0));
            x.hypot(z)
        };
        let ends = outside(from).min(outside(to));
        let way = [to[0] - from[0], to[1] - from[1]];
        let long = way[0] * way[0] + way[1] * way[1];
        if long == 0.0 || ends == 0.0 {
            return ends;
        }
        // Of its corners, how far each is to one side of the way, and off it.
        let corners = [[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]].map(|[x, z]| {
            let off = [x * half[0] - from[0], z * half[1] - from[1]];
            let share = (off[0] * way[0] + off[1] * way[1]) / long;
            let share = share.clamp(0.0, 1.0);
            let aside = off[0] * way[1] - off[1] * way[0];
            let least = (off[0] - way[0] * share).hypot(off[1] - way[1] * share);
            (aside, least)
        });
        let beyond = (0..2).any(|axis| {
            from[axis].min(to[axis]) > half[axis] || from[axis].max(to[axis]) < -half[axis]
        });
        let beside = corners.iter().all(|(aside, _)| *aside > 0.0)
            || corners.iter().all(|(aside, _)| *aside < 0.0);
        if !beyond && !beside {
            return 0.0;
        }
        corners.iter().fold(ends, |least, (_, off)| least.min(*off))
    }

    /// Whether a capsule meets it on its way, which leads neither up nor down.
    pub fn is_met(&self, capsule: CharacterCapsule, way: WorldVec) -> bool {
        // Upright both, they are apart as far across as they are in height.
        let up = (capsule.center.y - self.pose.translation.y).abs();
        let up = (up - capsule.half_height - self.shape.half_extents.y).max(0.0);
        let from = capsule.center;
        let to = WorldPos::new(from.x + way.x, from.y, from.z + way.z);
        up < capsule.radius && self.across([from, to]).hypot(up) < capsule.radius
    }

    /// Where a ray straight down from outside meets it first within
    /// `distance`: the height, and how far up the surface faces.
    pub fn under(&self, from: WorldPos, distance: f64) -> Option<(f64, f64)> {
        let down = Ray::new(
            Vector::new(from.x, from.y, from.z),
            Vector::new(0.0, -1.0, 0.0),
        );
        if self.shape.contains_point(&self.pose, down.origin) {
            return None;
        }
        let shape: &dyn Shape = &self.shape;
        let hit = shape.cast_ray_and_get_normal(&self.pose, &down, distance, true)?;
        Some((from.y - hit.time_of_impact, hit.normal.y))
    }

    /// As one a character meets: solid, and at rest.
    pub fn body(&self) -> CharacterBody<'_> {
        CharacterBody {
            id: DynamicsBodyId(0),
            sleeping: true,
            solid: true,
            shape: &self.shape,
            pose: self.pose,
            bounds: self.shape.compute_aabb(&self.pose),
            moving: Moving::STILL,
        }
    }
}

impl DynamicsSolver {
    /// Every enabled body with a collider that `capsule` may meet within
    /// `reach` metres, or that came as close in the last `seconds` at the speed
    /// it has, and the one that `holds` the character, however far its colliders
    /// are. The static environment is not in it. A body lighter than
    /// `solid_mass`, in kilograms, is not solid to a character.
    pub fn character_bodies(
        &self,
        capsule: CharacterCapsule,
        reach: f64,
        seconds: f64,
        holds: Option<DynamicsBodyId>,
        filter: DynamicsRayFilter,
        solid_mass: f64,
    ) -> Vec<CharacterBody<'_>> {
        let place = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
        let near = Capsule::new_y(capsule.half_height, capsule.radius)
            .compute_aabb(&place)
            .loosened(reach);
        let mut bodies = Vec::new();
        for (&id, &handle) in &self.bodies {
            let body = &self.world.bodies[handle];
            if !meets_characters(id, body, filter) {
                continue;
            }
            let near = near.loosened(body.linvel().length() * seconds);
            let mut moving = None;
            for &collider in body.colliders() {
                let collider = &self.world.colliders[collider];
                if !in_mask(collider, filter) {
                    continue;
                }
                // A collider follows a moved body only in the next step.
                let pose =
                    body.position() * collider.position_wrt_parent().unwrap_or(&Pose::IDENTITY);
                let bounds = collider.shape().compute_aabb(&pose);
                if holds != Some(id) && !bounds.intersects(&near) {
                    continue;
                }
                bodies.push(CharacterBody {
                    id,
                    sleeping: body.is_sleeping(),
                    solid: is_solid(body, solid_mass),
                    shape: collider.shape(),
                    pose,
                    bounds,
                    moving: *moving.get_or_insert_with(|| Moving::of(body)),
                });
            }
        }
        bodies
    }

    /// Whether a body that held a character up still can, by the rules of
    /// [`Self::character_bodies`], wherever it is.
    pub fn may_hold_character(
        &self,
        id: DynamicsBodyId,
        filter: DynamicsRayFilter,
        solid_mass: f64,
    ) -> bool {
        self.bodies.get(&id).is_some_and(|&handle| {
            let body = &self.world.bodies[handle];
            let mut colliders = body.colliders().iter();
            meets_characters(id, body, filter)
                && is_solid(body, solid_mass)
                && colliders.any(|&collider| in_mask(&self.world.colliders[collider], filter))
        })
    }
}

fn meets_characters(id: DynamicsBodyId, body: &RigidBody, filter: DynamicsRayFilter) -> bool {
    body.is_enabled() && filter.ignore != Some(id)
}

fn in_mask(collider: &Collider, filter: DynamicsRayFilter) -> bool {
    collider.collision_groups().memberships.bits() & filter.collision_mask != 0
}

fn is_solid(body: &RigidBody, solid_mass: f64) -> bool {
    !body.is_dynamic() || body.mass() >= solid_mass
}

/// The nearest of `bodies` a capsule meets on its way.
pub fn cast_character_capsule_against_bodies<'a>(
    capsule: CharacterCapsule,
    translation: WorldVec,
    contact_skin: f64,
    bodies: impl IntoIterator<Item = &'a CharacterBody<'a>>,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleCastHit>, CharacterCollisionQueryError> {
    let (capsule, skin) = admit_character_query(capsule, translation, contact_skin)?;
    let start = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let shape = Capsule::new_y(capsule.half_height, capsule.radius);
    let motion = Vector::new(translation.x, translation.y, translation.z);
    let end = Pose::from_translation(start.translation + motion);
    let swept = shape
        .compute_aabb(&start)
        .merged(&shape.compute_aabb(&end))
        .loosened(skin);
    let options = ShapeCastOptions {
        max_time_of_impact: 1.0,
        target_distance: skin,
        stop_at_penetration: true,
        compute_impact_geometry_on_penetration: true,
    };
    let mut best: Option<CharacterCapsuleCastHit> = None;
    for body in bodies {
        stats.active_obstacle_candidates += 1;
        if !body.bounds.intersects(&swept) {
            continue;
        }
        stats.active_obstacle_narrow_phase_queries += 1;
        let until = best.map_or(1.0, |hit| hit.time_of_impact);
        let pose = &body.pose;
        let hit = match body.shape.as_voxels() {
            Some(voxels) => {
                cast_capsule_at_voxels(&start, motion, &shape, pose, voxels, skin, until)
            }
            None => cast_capsule(&start, motion, &shape, pose, body.shape, until, options)
                .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?,
        };
        let hit = hit.map(|hit| ShapeCastHit {
            witness2: pose.transform_point(hit.witness2),
            normal2: pose.transform_vector(hit.normal2),
            ..hit
        });
        keep_nearest_character_hit(
            &mut best,
            CharacterCollisionSource::DynamicsBody(body.id),
            hit,
        );
    }
    Ok(best)
}

/// The one of `bodies` a capsule is deepest in, and the way out of it.
pub fn character_capsule_overlap_bodies<'a>(
    capsule: CharacterCapsule,
    bodies: impl IntoIterator<Item = &'a CharacterBody<'a>>,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<Option<CharacterCapsuleOverlap>, CharacterCollisionQueryError> {
    let (capsule, _) = admit_character_query(capsule, WorldVec::ZERO, 0.0)?;
    let place = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let shape = Capsule::new_y(capsule.half_height, capsule.radius);
    let bounds = shape.compute_aabb(&place);
    let mut best = None;
    for body in bodies {
        stats.active_obstacle_candidates += 1;
        if !body.bounds.intersects(&bounds) {
            continue;
        }
        stats.active_obstacle_narrow_phase_queries += 1;
        let found = match body.shape.as_voxels() {
            Some(voxels) => capsule_in_voxels(&place, &shape, &body.pose, voxels),
            None => capsule_in_shape(&place, &shape, &body.pose, body.shape)
                .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?,
        };
        keep_deepest_character_overlap(
            &mut best,
            CharacterCollisionSource::DynamicsBody(body.id),
            found,
        );
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number from 0 to 1 that follows the one before.
    fn next(state: &mut u64) -> f64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (*state >> 40) as f64 / (1u64 << 24) as f64
    }

    #[test]
    fn a_box_is_met_where_a_cast_at_its_shape_meets_it() {
        let state = &mut 7;
        let (mut met, mut missed) = (0, 0);
        for case in 0..4000 {
            let mut within = |low: f64, high: f64| low + (high - low) * next(state);
            let solid = SolidBox::new(
                WorldPos::new(within(-0.5, 0.5), within(0.0, 3.0), within(-0.5, 0.5)),
                WorldVec::new(within(0.02, 0.8), within(0.1, 1.2), within(0.02, 0.8)),
                within(-3.0, 3.0),
            );
            let capsule = CharacterCapsule {
                center: WorldPos::new(within(-1.5, 1.5), 1.0, within(-1.5, 1.5)),
                half_height: within(0.0, 0.6),
                radius: within(0.05, 0.5),
            };
            let way = match case % 4 {
                0 => WorldVec::ZERO,
                1 => WorldVec::new(within(-1.0, 1.0), 0.0, 0.0),
                _ => WorldVec::new(within(-1.0, 1.0), 0.0, within(-1.0, 1.0)),
            };
            let cast = |radius: f64| {
                let capsule = CharacterCapsule { radius, ..capsule };
                let (body, stats) = (solid.body(), &mut Default::default());
                if way == WorldVec::ZERO {
                    let overlap = character_capsule_overlap_bodies(capsule, [&body], stats);
                    return overlap.unwrap().is_some();
                }
                let hit = cast_character_capsule_against_bodies(capsule, way, 0.0, [&body], stats);
                hit.unwrap().is_some()
            };
            // Where a hair more or less tells, either is right.
            let hair = 1.0e-4;
            if cast(capsule.radius - hair) != cast(capsule.radius + hair) {
                continue;
            }
            let expected = cast(capsule.radius);
            assert_eq!(
                solid.is_met(capsule, way),
                expected,
                "{solid:?} {capsule:?} {way:?}"
            );
            *(if expected { &mut met } else { &mut missed }) += 1;
        }
        assert!(met > 500 && missed > 1000, "{met} {missed}");
    }
}
