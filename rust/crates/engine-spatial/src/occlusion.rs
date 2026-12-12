use std::cmp::Ordering;

use core_ids::EntityId;

use crate::{CollisionRayHit, SpatialCollisionHit, StaticMeshHit, VoxelCollisionScene};

/// One caller-supplied world-space entity box for [`SpatialOcclusionService::cast_ray`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialOcclusionCollider {
    pub entity: EntityId,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

/// One bounded ray against canonical world geometry and caller-supplied entity
/// boxes. World geometry includes the voxel and retained static-mesh
/// projections. Callers normally ignore the source and intended target identities.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialOcclusionQuery<'a> {
    pub origin: [f64; 3],
    pub direction: [f64; 3],
    pub max_distance: f64,
    pub ignored_entities: &'a [EntityId],
}

/// The nearest canonical occluder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpatialOcclusionHit {
    Entity {
        entity: EntityId,
        point: [f64; 3],
        /// The unit normal of the box face the ray entered; zero when the ray
        /// starts inside the box.
        normal: [f64; 3],
        distance: f64,
    },
    Voxel(CollisionRayHit),
    StaticMesh(StaticMeshHit),
}

impl SpatialOcclusionHit {
    pub const fn distance(self) -> f64 {
        match self {
            Self::Entity { distance, .. } => distance,
            Self::Voxel(hit) => hit.distance,
            Self::StaticMesh(hit) => hit.distance,
        }
    }

    pub const fn point(self) -> [f64; 3] {
        match self {
            Self::Entity { point, .. } => point,
            Self::Voxel(hit) => hit.point,
            Self::StaticMesh(hit) => [hit.point.x, hit.point.y, hit.point.z],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialOcclusionError {
    InvalidOrigin,
    InvalidDirection,
    InvalidMaxDistance,
}

impl std::fmt::Display for SpatialOcclusionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "spatial occlusion query rejected: {self:?}")
    }
}

impl std::error::Error for SpatialOcclusionError {}

/// Read-only occlusion over world geometry and caller-supplied entity boxes.
#[derive(Debug, Default, Clone, Copy)]
pub struct SpatialOcclusionService;

impl SpatialOcclusionService {
    /// Return the nearest hit against world geometry and the caller's entity
    /// boxes, using strict distance order. Exact cross-domain ties prefer an
    /// entity so stable entity identity is not lost to coincident voxel
    /// geometry; exact entity ties prefer the lower [`EntityId`].
    ///
    /// A query outside its documented rules ([`SpatialOcclusionQuery::perceived`])
    /// meets nothing.
    pub fn cast_ray(
        scene: &VoxelCollisionScene,
        query: SpatialOcclusionQuery<'_>,
        colliders: impl IntoIterator<Item = SpatialOcclusionCollider>,
    ) -> Result<Option<SpatialOcclusionHit>, SpatialOcclusionError> {
        let Ok(direction) = validate_and_normalize(query) else {
            return Ok(None);
        };
        Ok(nearest_hit(scene, query, direction, colliders))
    }
}

impl SpatialOcclusionQuery<'_> {
    /// The documented rule the query breaks: a finite origin, a finite
    /// direction that is not zero, and a finite, positive distance.
    pub fn perceived(&self) -> Option<SpatialOcclusionError> {
        validate_and_normalize(*self).err()
    }
}

fn nearest_hit(
    scene: &VoxelCollisionScene,
    query: SpatialOcclusionQuery<'_>,
    direction: [f64; 3],
    colliders: impl IntoIterator<Item = SpatialOcclusionCollider>,
) -> Option<SpatialOcclusionHit> {
    let mut nearest = scene
        .raycast_world(query.origin, direction, query.max_distance)
        .map(|hit| match hit {
            SpatialCollisionHit::Voxel(hit) => SpatialOcclusionHit::Voxel(hit),
            SpatialCollisionHit::StaticMesh(hit) => SpatialOcclusionHit::StaticMesh(hit),
        });
    for collider in colliders {
        if query.ignored_entities.contains(&collider.entity) {
            continue;
        }
        let Some((distance, normal)) = ray_aabb_entry(
            query.origin,
            direction,
            query.max_distance,
            collider.min,
            collider.max,
        ) else {
            continue;
        };
        let candidate = SpatialOcclusionHit::Entity {
            entity: collider.entity,
            point: point_at(query.origin, direction, distance),
            normal,
            distance,
        };
        if nearest.is_none_or(|current| hit_precedes(candidate, current)) {
            nearest = Some(candidate);
        }
    }
    nearest
}

fn validate_and_normalize(
    query: SpatialOcclusionQuery<'_>,
) -> Result<[f64; 3], SpatialOcclusionError> {
    if !query.origin.iter().all(|value| value.is_finite()) {
        return Err(SpatialOcclusionError::InvalidOrigin);
    }
    if !query.direction.iter().all(|value| value.is_finite()) {
        return Err(SpatialOcclusionError::InvalidDirection);
    }
    if !query.max_distance.is_finite() || query.max_distance <= 0.0 {
        return Err(SpatialOcclusionError::InvalidMaxDistance);
    }
    let length_squared = query
        .direction
        .iter()
        .map(|value| value * value)
        .sum::<f64>();
    let length = length_squared.sqrt();
    if !length.is_finite() || length <= 0.0 {
        return Err(SpatialOcclusionError::InvalidDirection);
    }
    Ok(query.direction.map(|value| value / length))
}

/// The distance at which the ray enters the box and the entered face's normal.
fn ray_aabb_entry(
    origin: [f64; 3],
    direction: [f64; 3],
    max_distance: f64,
    min: [f64; 3],
    max: [f64; 3],
) -> Option<(f64, [f64; 3])> {
    let mut near = 0.0_f64;
    let mut far = max_distance;
    let mut normal = [0.0; 3];
    for axis in 0..3 {
        if direction[axis] == 0.0 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let first = (min[axis] - origin[axis]) / direction[axis];
        let second = (max[axis] - origin[axis]) / direction[axis];
        let entry = first.min(second);
        if entry > near {
            near = entry;
            normal = [0.0; 3];
            normal[axis] = -direction[axis].signum();
        }
        far = far.min(first.max(second));
        if near > far {
            return None;
        }
    }
    Some((near, normal))
}

fn point_at(origin: [f64; 3], direction: [f64; 3], distance: f64) -> [f64; 3] {
    [
        origin[0] + direction[0] * distance,
        origin[1] + direction[1] * distance,
        origin[2] + direction[2] * distance,
    ]
}

fn hit_precedes(candidate: SpatialOcclusionHit, current: SpatialOcclusionHit) -> bool {
    match candidate.distance().total_cmp(&current.distance()) {
        Ordering::Less => true,
        Ordering::Greater => false,
        Ordering::Equal => tie_key(candidate) < tie_key(current),
    }
}

fn tie_key(hit: SpatialOcclusionHit) -> (u8, u64) {
    match hit {
        SpatialOcclusionHit::Entity { entity, .. } => (0, entity.raw()),
        SpatialOcclusionHit::Voxel(_) => (1, 0),
        SpatialOcclusionHit::StaticMesh(hit) => (2, hit.instance.0),
    }
}
