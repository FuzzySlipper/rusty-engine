use core_ids::EntityId;
use core_math::Vec3;
use engine_spatial::{
    EntityMotionCommand, EntityMotionError, EntityMotionOutcome, EntityMotionService,
    EntityTransform, MotionBounds, MotionSpatialEntity,
};

fn unit_box(entity: u64, x: f32) -> MotionSpatialEntity {
    MotionSpatialEntity {
        entity: EntityId::new(entity),
        transform: EntityTransform::at(Vec3::new(x, 0.0, 0.0)),
        bounds: MotionBounds {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        },
        collision_enabled: true,
        collision_static: false,
        has_transform_parent: false,
    }
}

#[test]
fn a_box_slides_along_the_one_it_meets() {
    let wall = MotionSpatialEntity {
        collision_static: true,
        ..unit_box(2, 2.0)
    };
    let view = [unit_box(1, 0.0), wall];
    let resolution = EntityMotionService
        .resolve(
            &view,
            EntityMotionCommand {
                entity: EntityId::new(1),
                delta: Vec3::new(2.0, 1.0, 0.0),
            },
        )
        .expect("slide");
    assert_eq!(
        resolution.outcome,
        EntityMotionOutcome::Slid {
            to: Vec3::new(0.0, 1.0, 0.0),
            blocked_axes: [true, false, false],
        }
    );
    assert_eq!(resolution.hit, Some(EntityId::new(2)));

    let immovable = EntityMotionService.resolve(
        &view,
        EntityMotionCommand {
            entity: EntityId::new(2),
            delta: Vec3::new(1.0, 0.0, 0.0),
        },
    );
    assert_eq!(
        immovable,
        Err(EntityMotionError::Immovable {
            entity: EntityId::new(2)
        })
    );
}
