use core_ids::EntityId;
use core_math::Vec3;

use crate::EntityTransform;

/// An axis-aligned box in its entity's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionBounds {
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityMotionCommand {
    pub entity: EntityId,
    pub delta: Vec3,
}

/// One entity a motion resolution reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpatialEntity {
    pub entity: EntityId,
    pub transform: EntityTransform,
    pub bounds: MotionBounds,
    pub collision_enabled: bool,
    pub collision_static: bool,
    pub has_transform_parent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EntityMotionOutcome {
    Moved { to: Vec3 },
    Blocked { at: Vec3 },
    Slid { to: Vec3, blocked_axes: [bool; 3] },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityMotionResolution {
    pub entity: EntityId,
    pub from: Vec3,
    pub outcome: EntityMotionOutcome,
    pub hit: Option<EntityId>,
}

impl EntityMotionResolution {
    pub const fn resolved_position(self) -> Vec3 {
        match self.outcome {
            EntityMotionOutcome::Moved { to } | EntityMotionOutcome::Slid { to, .. } => to,
            EntityMotionOutcome::Blocked { at } => at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityMotionError {
    Immovable { entity: EntityId },
    MissingCollider { entity: EntityId },
    ParentedEntity { entity: EntityId },
    InvalidDelta { entity: EntityId },
    InvalidSpatialView { entity: EntityId },
}

impl std::fmt::Display for EntityMotionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "entity motion rejected: {self:?}")
    }
}

impl std::error::Error for EntityMotionError {}

#[derive(Debug, Default, Clone, Copy)]
pub struct EntityMotionService;

impl EntityMotionService {
    /// Move one entity of `view` by the command's delta, stopping each axis at
    /// the first collider it would overlap.
    pub fn resolve(
        self,
        view: &[MotionSpatialEntity],
        command: EntityMotionCommand,
    ) -> Result<EntityMotionResolution, EntityMotionError> {
        let entity = command.entity;
        if !is_finite(command.delta) {
            return Err(EntityMotionError::InvalidDelta { entity });
        }
        let mover = view
            .iter()
            .find(|candidate| candidate.entity == entity)
            .copied()
            .ok_or(EntityMotionError::MissingCollider { entity })?;
        if !is_valid_spatial_entity(mover) {
            return Err(EntityMotionError::InvalidSpatialView { entity });
        }
        if mover.has_transform_parent {
            return Err(EntityMotionError::ParentedEntity { entity });
        }
        if !mover.collision_enabled {
            return Err(EntityMotionError::MissingCollider { entity });
        }
        if mover.collision_static {
            return Err(EntityMotionError::Immovable { entity });
        }
        let mover_bounds = mover.bounds;
        let from = mover.transform.translation;
        let obstacles = view
            .iter()
            .copied()
            .filter(|candidate| candidate.entity != entity)
            .filter(|candidate| is_valid_spatial_entity(*candidate) && candidate.collision_enabled)
            .map(|candidate| {
                (
                    candidate.entity,
                    offset_bounds(candidate.bounds, candidate.transform.translation),
                )
            })
            .collect::<Vec<_>>();
        Ok(resolve_spatial_motion(
            entity,
            mover_bounds,
            from,
            obstacles,
            command.delta,
        ))
    }
}

fn resolve_spatial_motion(
    entity: EntityId,
    mover_bounds: MotionBounds,
    from: Vec3,
    obstacles: Vec<(EntityId, MotionBounds)>,
    delta: Vec3,
) -> EntityMotionResolution {
    let mut position = from;
    let mut blocked_axes = [false; 3];
    let mut hit = None;
    for (axis, blocked) in blocked_axes.iter_mut().enumerate() {
        let step = axis_component(delta, axis);
        if step == 0.0 {
            continue;
        }
        let mut candidate = position;
        set_axis(&mut candidate, axis, axis_component(position, axis) + step);
        let mover_world = offset_bounds(mover_bounds, candidate);
        if let Some((obstacle, _)) = obstacles
            .iter()
            .find(|(_, bounds)| overlaps(mover_world, *bounds))
        {
            *blocked = true;
            hit.get_or_insert(*obstacle);
        } else {
            position = candidate;
        }
    }
    let outcome = if !blocked_axes.iter().any(|blocked| *blocked) {
        EntityMotionOutcome::Moved { to: position }
    } else if position == from {
        EntityMotionOutcome::Blocked { at: from }
    } else {
        EntityMotionOutcome::Slid {
            to: position,
            blocked_axes,
        }
    };
    EntityMotionResolution {
        entity,
        from,
        outcome,
        hit,
    }
}

fn is_valid_spatial_entity(entity: MotionSpatialEntity) -> bool {
    is_finite(entity.transform.translation)
        && is_finite(entity.bounds.min)
        && is_finite(entity.bounds.max)
        && entity.bounds.min.x <= entity.bounds.max.x
        && entity.bounds.min.y <= entity.bounds.max.y
        && entity.bounds.min.z <= entity.bounds.max.z
}

fn offset_bounds(bounds: MotionBounds, origin: Vec3) -> MotionBounds {
    MotionBounds {
        min: bounds.min + origin,
        max: bounds.max + origin,
    }
}

fn overlaps(left: MotionBounds, right: MotionBounds) -> bool {
    left.min.x < right.max.x
        && left.max.x > right.min.x
        && left.min.y < right.max.y
        && left.max.y > right.min.y
        && left.min.z < right.max.z
        && left.max.z > right.min.z
}

fn axis_component(value: Vec3, axis: usize) -> f32 {
    match axis {
        0 => value.x,
        1 => value.y,
        _ => value.z,
    }
}

fn set_axis(value: &mut Vec3, axis: usize, component: f32) {
    match axis {
        0 => value.x = component,
        1 => value.y = component,
        _ => value.z = component,
    }
}

fn is_finite(value: Vec3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}
