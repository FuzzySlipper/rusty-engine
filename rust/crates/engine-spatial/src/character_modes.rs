//! Environment-selected movement using the ordinary character collision sweep.
use crate::{CharacterControllerError, EntityTransform};
use core_math::Vec3;
use svc_collision::DynamicsBodyId;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CharacterMovementMode {
    #[default]
    Walking,
    Swimming,
    Climbing,
    Flying,
}

/// Copied, call-local environment facts. Products select the water body or
/// climb rail; the Engine derives overlap, motion and collision constraints.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CharacterMovementRequest {
    pub mode: CharacterMovementMode,
    pub vertical_intent: f32,
    pub speed: f32,
    pub acceleration: f32,
    pub drag: f32,
    /// Water AABB for swimming; the ends of a straight climb rail, which the
    /// character's center follows. The rail may stand, lean or lie level.
    pub minimum: Vec3,
    pub maximum: Vec3,
    /// The Dynamics body a climb rail is part of, with its ends in that body's
    /// frame. The body carries the climber and feels its weight.
    pub rail_body: Option<DynamicsBodyId>,
    /// Gravity fraction in water; buoyancy acceleration is gravity * buoyancy * immersion.
    pub gravity_scale: f32,
    pub buoyancy: f32,
    pub climb_reach: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CharacterMovementFact {
    pub mode: CharacterMovementMode,
    pub immersion: f32,
    pub head_submerged: bool,
    pub climb_attached: bool,
    pub climb_at_bottom: bool,
    pub climb_at_top: bool,
}

impl CharacterMovementRequest {
    /// Admits a trusted movement request. It refuses only a value that is
    /// not finite. Otherwise it returns `Some("movement")` when the request
    /// breaks another documented rule, which the step goes on past: a
    /// negative speed, acceleration or drag counts as zero, and the rest is
    /// used as given.
    pub fn admit(self) -> Result<Option<&'static str>, CharacterControllerError> {
        if self.mode == CharacterMovementMode::Walking {
            return Ok(None);
        }
        // A value that is not finite would stay in the velocity the step
        // returns, or refuse every step at its collision query.
        if ![
            self.vertical_intent,
            self.speed,
            self.acceleration,
            self.drag,
            self.minimum.x,
            self.minimum.y,
            self.minimum.z,
            self.maximum.x,
            self.maximum.y,
            self.maximum.z,
            self.gravity_scale,
            self.buoyancy,
            self.climb_reach,
        ]
        .into_iter()
        .all(f32::is_finite)
        {
            return Err(CharacterControllerError::InvalidCommand);
        }
        Ok(self.documented().then_some("movement"))
    }

    /// Whether the request breaks a rule its fields document.
    fn documented(self) -> bool {
        let values = [
            self.vertical_intent,
            self.speed,
            self.acceleration,
            self.drag,
            self.minimum.x,
            self.minimum.y,
            self.minimum.z,
            self.maximum.x,
            self.maximum.y,
            self.maximum.z,
            self.gravity_scale,
            self.buoyancy,
            self.climb_reach,
        ];
        !values.into_iter().all(f32::is_finite)
            || self.vertical_intent.abs() > 1.0
            || self.speed < 0.0
            || self.acceleration < 0.0
            || self.drag < 0.0
            || self.gravity_scale < 0.0
            || self.buoyancy < 0.0
            || match self.mode {
                CharacterMovementMode::Swimming => {
                    self.minimum.x >= self.maximum.x
                        || self.minimum.y >= self.maximum.y
                        || self.minimum.z >= self.maximum.z
                }
                CharacterMovementMode::Climbing => {
                    self.minimum == self.maximum || self.climb_reach <= 0.0
                }
                _ => false,
            }
    }

    /// The same with its rail where the body it is part of now stands.
    pub(crate) fn on(self, body: EntityTransform) -> Self {
        Self {
            minimum: body.transform_point(self.minimum),
            maximum: body.transform_point(self.maximum),
            ..self
        }
    }

    /// The way along the rail, its length, and how far along it is nearest to a
    /// center, which past an end is outside of the length.
    fn rail(self, center: Vec3) -> (Vec3, f32, f32) {
        let whole = self.maximum - self.minimum;
        let length = whole.length();
        // A rail of no length is a place to hold on to.
        let way = if length > 0.0 {
            whole * (1.0 / length)
        } else {
            Vec3::ZERO
        };
        (way, length, (center - self.minimum).dot(way))
    }

    pub fn observe(self, center: Vec3, height: f32) -> CharacterMovementFact {
        let mut fact = CharacterMovementFact::default();
        match self.mode {
            CharacterMovementMode::Swimming => {
                if center.x >= self.minimum.x
                    && center.x <= self.maximum.x
                    && center.z >= self.minimum.z
                    && center.z <= self.maximum.z
                {
                    let bottom = center.y - height * 0.5;
                    let top = center.y + height * 0.5;
                    fact.immersion = ((top.min(self.maximum.y) - bottom.max(self.minimum.y))
                        / height)
                        .clamp(0.0, 1.0);
                    fact.head_submerged = top < self.maximum.y && top > self.minimum.y;
                    if fact.immersion > 0.0 {
                        fact.mode = self.mode;
                    }
                }
            }
            CharacterMovementMode::Climbing => {
                /// How near to its end a rail is climbed, in metres.
                const AT_END: f32 = 1.0e-3;
                let (way, length, along) = self.rail(center);
                let nearest = self.minimum + way * along.clamp(0.0, length);
                fact.climb_attached = (center - nearest).length() <= self.climb_reach;
                if fact.climb_attached {
                    fact.mode = self.mode;
                    fact.climb_at_bottom = along <= AT_END;
                    fact.climb_at_top = along >= length - AT_END;
                }
            }
            CharacterMovementMode::Flying => fact.mode = self.mode,
            CharacterMovementMode::Walking => {}
        }
        fact
    }

    pub(crate) fn velocity(
        self,
        fact: CharacterMovementFact,
        center: Vec3,
        current: Vec3,
        planar_direction: Vec3,
        gravity: f32,
        dt: f32,
    ) -> Vec3 {
        // A negative or NaN speed, acceleration or drag counts as zero.
        let speed = self.speed.max(0.0);
        let acceleration = self.acceleration.max(0.0);
        let drag = self.drag.max(0.0);
        if fact.mode == CharacterMovementMode::Climbing {
            // Approach the rail through the collision sweep, never teleport to it.
            let (way, length, along) = self.rail(center);
            let aside = self.minimum + way * along - center;
            let next = (along + self.vertical_intent * speed * dt).clamp(0.0, length);
            let climbs = ((next - along) / dt).clamp(-speed, speed);
            return limit(aside * (1.0 / dt), speed) + way * climbs;
        }
        let direction = limit(
            Vec3::new(planar_direction.x, self.vertical_intent, planar_direction.z),
            1.0,
        );
        let target = direction * speed;
        let mut velocity = current + limit(target - current, acceleration * dt);
        if fact.mode == CharacterMovementMode::Swimming {
            velocity.y += gravity * (self.buoyancy * fact.immersion - self.gravity_scale) * dt;
            velocity = velocity * (-drag * fact.immersion * dt).exp();
        } else {
            velocity = velocity * (-drag * dt).exp();
        }
        velocity
    }
}
fn limit(value: Vec3, maximum: f32) -> Vec3 {
    let length = value.length();
    if length > maximum && length > 0.0 {
        value * (maximum / length)
    } else {
        value
    }
}
