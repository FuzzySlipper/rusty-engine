//! What a character step makes of the bodies of a Dynamics world.
//!
//! The solver knows nothing of a character, so a body moves into one freely and
//! the character's next step answers: it is moved out of the way, or let through
//! where there is no room. What it touched, how fast that was moving and what it
//! would push back with go into the receipt; the caller decides what they do.

use core_math::Vec3;
use core_space::{WorldPos, WorldVec};
use svc_collision::{
    cast_character_capsule_against_bodies, CharacterBody, CharacterCapsule,
    CharacterCollisionQueryError, CharacterCollisionQueryStats, CharacterCollisionSource,
    DynamicsAnchorObservation, DynamicsBodyId, DynamicsRayFilter, DynamicsSolver,
};

use crate::{CharacterControllerConfig, EntityTransform, Quat};

/// Whether a character moves so little over what holds it that it is at rest.
pub(crate) fn stands_still(velocity: Vec3) -> bool {
    const STANDING_STILL: f32 = 0.1;
    velocity.length() < STANDING_STILL
}

/// The bodies of a Dynamics world a step meets by their own shapes.
#[derive(Clone, Copy)]
pub struct CharacterDynamics<'a> {
    pub solver: &'a DynamicsSolver,
    pub filter: DynamicsRayFilter,
    /// A body lighter than this, in kilograms, does not hold the character up
    /// or stop it: the character goes through it and the receipt says so.
    pub solid_mass: f64,
}

impl std::fmt::Debug for CharacterDynamics<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CharacterDynamics")
            .field("filter", &self.filter)
            .field("solid_mass", &self.solid_mass)
            .finish_non_exhaustive()
    }
}

impl CharacterDynamics<'_> {
    /// Where a body is now, as what carries a character: none for one that no
    /// longer holds it up.
    pub(crate) fn pose(&self, id: DynamicsBodyId) -> Option<EntityTransform> {
        let solver = self.solver;
        if !solver.may_hold_character(id, self.filter, self.solid_mass) {
            return None;
        }
        let body = solver.body(id)?;
        let [x, y, z, w] = body.rotation.map(|value| value as f32);
        Some(EntityTransform {
            translation: vec3(body.translation),
            rotation: Quat::new(x, y, z, w),
            scale: Vec3::ONE,
        })
    }
}

/// How a character and a body met, from the least to the most that came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CharacterBodyTouchKind {
    /// They went through each other: the body is lighter than
    /// [`CharacterDynamics::solid_mass`], or crossed the character within one
    /// step.
    Passed,
    /// The body stopped the character, turned it aside or holds it up.
    Met,
    /// The body moved into the character, which was moved out of its way.
    Pushed,
    /// The body moved into the character, which had nowhere to go. The body does
    /// not hold it for this step.
    Crushed,
}

/// A body a character touched in one step: once each, where they met fastest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterBodyTouch {
    pub body: DynamicsBodyId,
    pub kind: CharacterBodyTouchKind,
    /// Where on the body, in its own frame.
    pub local_anchor: Vec3,
    /// The same in the world, how fast the body moves there, and how it would
    /// answer an impulse.
    pub anchor: DynamicsAnchorObservation,
    /// Out of the body, towards the character.
    pub normal: Vec3,
    /// How fast they came together along `normal`, in metres a second.
    pub approach_speed: f32,
    /// How deep the body was in the character, in metres.
    pub depth: f32,
    /// What the character of `external_motion.authored_mass` gives the body at
    /// that point, in newton seconds: what stops them coming together, no more
    /// than `external_motion.maximum_dynamic_impulse`, and its weight over the
    /// step if it stands there.
    pub impulse: Vec3,
}

/// A touch as a step finds it.
#[derive(Clone, Copy)]
pub(crate) struct Touch {
    body: DynamicsBodyId,
    kind: CharacterBodyTouchKind,
    point: WorldPos,
    normal: Vec3,
    approach: f32,
    depth: f32,
    /// How long the character stood there, in seconds.
    stood: f32,
}

/// What a command's sub-steps touched, a body once.
#[derive(Default, Clone)]
pub(crate) struct Touches(Vec<Touch>);

impl Touches {
    /// `velocity` is the character's.
    pub(crate) fn note(
        &mut self,
        body: &CharacterBody<'_>,
        kind: CharacterBodyTouchKind,
        point: WorldPos,
        normal: WorldVec,
        velocity: Vec3,
        depth: f64,
    ) {
        let theirs = body.velocity_at(point);
        let approach = (theirs.x - f64::from(velocity.x)) * normal.x
            + (theirs.y - f64::from(velocity.y)) * normal.y
            + (theirs.z - f64::from(velocity.z)) * normal.z;
        self.add(Touch {
            body: body.id,
            kind,
            point,
            normal: Vec3::new(normal.x as f32, normal.y as f32, normal.z as f32),
            approach: approach.max(0.0) as f32,
            depth: depth as f32,
            stood: 0.0,
        });
    }

    /// The character stands on a body, or hangs on it, for `seconds`. One that
    /// `rests` there gives a sleeping body no weight, or nothing it stands on
    /// would ever sleep.
    pub(crate) fn stand(
        &mut self,
        body: &CharacterBody<'_>,
        point: Vec3,
        normal: Vec3,
        rests: bool,
        seconds: f32,
    ) {
        self.add(Touch {
            body: body.id,
            kind: CharacterBodyTouchKind::Met,
            point: WorldPos::new(point.x.into(), point.y.into(), point.z.into()),
            normal,
            approach: 0.0,
            depth: 0.0,
            stood: if body.sleeping && rests { 0.0 } else { seconds },
        });
    }

    pub(crate) fn has(&self, body: DynamicsBodyId) -> bool {
        self.0.iter().any(|touch| touch.body == body)
    }

    /// There was no room for the character beside this body.
    pub(crate) fn crush(&mut self, body: DynamicsBodyId) {
        for touch in self.0.iter_mut().filter(|touch| touch.body == body) {
            touch.kind = CharacterBodyTouchKind::Crushed;
        }
    }

    pub(crate) fn extend(&mut self, later: Self) {
        for touch in later.0 {
            self.add(touch);
        }
    }

    fn add(&mut self, new: Touch) {
        let Some(old) = self.0.iter_mut().find(|touch| touch.body == new.body) else {
            self.0.push(new);
            return;
        };
        let (kind, depth) = (old.kind.max(new.kind), old.depth.max(new.depth));
        let stood = old.stood + new.stood;
        // Where it only stands is where its weight goes.
        if new.approach > old.approach || (old.approach == 0.0 && new.stood > 0.0) {
            *old = new;
        }
        (old.kind, old.depth, old.stood) = (kind, depth, stood);
    }

    /// What to tell of them, the hardest touch first.
    pub(crate) fn told(
        self,
        solver: &DynamicsSolver,
        config: &CharacterControllerConfig,
    ) -> Vec<CharacterBodyTouch> {
        let mass = config.external_motion.authored_mass;
        let most = config.external_motion.maximum_dynamic_impulse;
        let told = |touch: Touch| {
            let local_anchor = solver.local_anchor(touch.body, touch.point)?;
            let anchor = solver.observe_anchor(touch.body, local_anchor)?;
            let normal = touch.normal;
            let [x, y, z] = anchor.response.map(vec3);
            let gives = (x * normal.x + y * normal.y + z * normal.z).dot(normal);
            let stop = (touch.approach / (1.0 / mass + gives.max(0.0))).min(most);
            let weight = mass * config.vertical.gravity * touch.stood;
            Some(CharacterBodyTouch {
                body: touch.body,
                kind: touch.kind,
                local_anchor: vec3(local_anchor),
                anchor,
                normal,
                approach_speed: touch.approach,
                depth: touch.depth,
                impulse: normal * -stop - Vec3::new(0.0, weight, 0.0),
            })
        };
        let mut touches: Vec<_> = self.0.into_iter().filter_map(told).collect();
        touches.sort_by(|a, b| {
            (b.kind.cmp(&a.kind)).then(b.approach_speed.total_cmp(&a.approach_speed))
        });
        touches
    }
}

/// The bodies that went through the character, or it through them, as it moved
/// from `before` by `displacement` over `seconds`: those that cannot stop it, and
/// those that were too fast to be met where a step looks.
pub(crate) fn note_passed(
    touches: &mut Touches,
    bodies: &[CharacterBody<'_>],
    before: CharacterCapsule,
    displacement: Vec3,
    seconds: f32,
    stats: &mut CharacterCollisionQueryStats,
) -> Result<(), CharacterCollisionQueryError> {
    let velocity = displacement * (1.0 / seconds);
    for body in bodies {
        if touches.has(body.id) {
            continue;
        }
        // Seen from where the body is now.
        let theirs = body.velocity_at(before.center);
        let ahead = WorldVec::new(theirs.x, theirs.y, theirs.z);
        let seconds = f64::from(seconds);
        let start = CharacterCapsule {
            center: WorldPos::new(
                before.center.x + ahead.x * seconds,
                before.center.y + ahead.y * seconds,
                before.center.z + ahead.z * seconds,
            ),
            ..before
        };
        let motion = WorldVec::new(
            f64::from(displacement.x) - ahead.x * seconds,
            f64::from(displacement.y) - ahead.y * seconds,
            f64::from(displacement.z) - ahead.z * seconds,
        );
        let hit = cast_character_capsule_against_bodies(start, motion, 0.0, [body], stats)?;
        if let Some(hit) = hit {
            let kind = CharacterBodyTouchKind::Passed;
            touches.note(body, kind, hit.point, hit.normal, velocity, 0.0);
        }
    }
    Ok(())
}

/// The body a surface is of.
pub(crate) fn body_of<'a>(
    bodies: &'a [CharacterBody<'a>],
    source: CharacterCollisionSource,
) -> Option<&'a CharacterBody<'a>> {
    let CharacterCollisionSource::DynamicsBody(id) = source else {
        return None;
    };
    bodies.iter().find(|body| body.id == id)
}

fn vec3(value: [f64; 3]) -> Vec3 {
    let [x, y, z] = value.map(|value| value as f32);
    Vec3::new(x, y, z)
}
