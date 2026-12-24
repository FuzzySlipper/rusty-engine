//! A character as a product keeps it between steps: its position and motion,
//! and where the entities around it are.
#![allow(dead_code)]

use core_ids::EntityId;
use core_math::Vec3;
use core_space::{WorldPos, WorldVec};
use engine_spatial::{
    CharacterControllerCommand, CharacterControllerConfig, CharacterControllerError,
    CharacterControllerReceipt, CharacterControllerService, CharacterMeshInstance, CharacterMotion,
    CharacterObstacle, CharacterStepSubject, CharacterSurroundings, EntityTransform,
    VoxelCollisionScene,
};

#[derive(Clone)]
pub struct Walker {
    pub position: Vec3,
    pub motion: CharacterMotion,
    poses: Vec<(EntityId, EntityTransform)>,
    boxes: Vec<(EntityId, Vec3, Vec3)>,
}

impl Walker {
    /// A standing character at rest with nothing around it.
    pub fn at(position: Vec3) -> Self {
        Self {
            position,
            motion: CharacterMotion::at_rest(position.y),
            poses: Vec::new(),
            boxes: Vec::new(),
        }
    }

    /// Adds an entity without a box, such as one a mesh instance stands for.
    pub fn with_entity(mut self, entity: EntityId, translation: Vec3) -> Self {
        self.poses.push((entity, EntityTransform::at(translation)));
        self
    }

    /// Adds an entity whose collider is the box from `min` to `max` around it.
    pub fn with_box(mut self, entity: EntityId, translation: Vec3, min: Vec3, max: Vec3) -> Self {
        self.boxes.push((entity, min, max));
        self.with_entity(entity, translation)
    }

    /// Where an entity around the character is, to read or move.
    pub fn pose(&mut self, entity: EntityId) -> &mut EntityTransform {
        &mut self
            .poses
            .iter_mut()
            .find(|(candidate, _)| *candidate == entity)
            .expect("an entity around the character")
            .1
    }

    pub fn translate(&mut self, entity: EntityId, delta: Vec3) {
        let pose = self.pose(entity);
        pose.translation = pose.translation + delta;
    }

    /// Steps the character among its boxes and keeps the receipt's values.
    pub fn step(
        &mut self,
        service: &mut CharacterControllerService,
        scene: &VoxelCollisionScene,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let obstacles = self
            .boxes
            .iter()
            .map(|&(entity, min, max)| obstacle(entity, self.pose_of(entity), min, max))
            .collect::<Vec<_>>();
        self.step_among(service, scene, config, command, &obstacles, &[])
    }

    /// Steps the character among these colliders instead of its boxes.
    pub fn step_among(
        &mut self,
        service: &mut CharacterControllerService,
        scene: &VoxelCollisionScene,
        config: &CharacterControllerConfig,
        command: CharacterControllerCommand,
        obstacles: &[CharacterObstacle],
        mesh_instances: &[CharacterMeshInstance],
    ) -> Result<CharacterControllerReceipt, CharacterControllerError> {
        let receipt = service.step(
            scene,
            config,
            CharacterStepSubject {
                position: self.position,
                motion: self.motion,
            },
            command,
            CharacterSurroundings {
                obstacles,
                mesh_instances,
                poses: &self.poses,
                dynamics: None,
            },
        )?;
        self.position = receipt.position_after;
        self.motion = receipt.motion_after;
        Ok(receipt)
    }

    fn pose_of(&self, entity: EntityId) -> Vec3 {
        self.poses
            .iter()
            .find(|(candidate, _)| *candidate == entity)
            .expect("every box has a pose")
            .1
            .translation
    }
}

fn obstacle(entity: EntityId, translation: Vec3, min: Vec3, max: Vec3) -> CharacterObstacle {
    let (min, max) = (min + translation, max + translation);
    let center = (min + max) * 0.5;
    let half = (max - min) * 0.5;
    CharacterObstacle {
        id: entity.raw(),
        center: WorldPos::new(center.x.into(), center.y.into(), center.z.into()),
        half_extents: WorldVec::new(half.x.into(), half.y.into(), half.z.into()),
        linear_velocity: WorldVec::ZERO,
        angular_velocity: WorldVec::ZERO,
    }
}
