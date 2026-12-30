//! Bones that are in a wall when their ragdoll spawns (#12786).
//!
//! An animation holds a hand in the masonry it leans on, and as the figure
//! goes limp the hand becomes solid in there. Most bones are pushed out in a
//! few steps. One deep in a wall is pushed to several sides at once, stays,
//! and its joints pull at it for as long as the ragdoll lives. So the scene
//! lets go of whatever is still deep in it a moment after the spawn, and that
//! is drawn out at a walk to the figure's own middle, which is on the right
//! side. Pushing it out by its contacts flung one arm in four.

use rapier3d_f64::prelude::{
    ActiveHooks, ColliderHandle, ContactModificationContext, ModifiableContacts, PhysicsHooks,
    PhysicsWorld, RigidBodyHandle, Vector,
};

/// Seconds a bone has to come out by itself.
const BY_ITSELF: f64 = 1.0 / 6.0;
/// Seconds after the spawn from which a bone stays where it is.
const GIVEN_UP: f64 = 3.0;
/// Deeper than this in the scene a bone is wedged, in metres, and out of it
/// once it is no deeper than the second.
const WEDGED: f64 = 0.02;
const OUT: f64 = 0.005;
/// How fast a wedged bone goes to the figure's middle, in m/s.
const PACE: f64 = 1.0;

/// A ragdoll that spawned a moment ago or has bones wedged.
struct Spawned {
    bones: Vec<RigidBodyHandle>,
    seconds: f64,
}

#[derive(Default)]
pub(crate) struct Wedged {
    spawned: Vec<Spawned>,
    /// Which way each wedged bone is drawn in the next step.
    ways: Vec<(ColliderHandle, Vector)>,
}

/// How deep `collider` is in the scene.
pub(crate) fn depth(world: &PhysicsWorld, collider: ColliderHandle) -> f64 {
    (world.narrow_phase.contact_pairs_with(collider))
        .filter(|pair| {
            let other = match pair.collider1 == collider {
                true => pair.collider2,
                false => pair.collider1,
            };
            (world.colliders.get(other)).is_some_and(|other| other.parent().is_none())
        })
        .flat_map(|pair| pair.manifolds())
        .flat_map(|manifold| &manifold.points)
        .fold(0.0, |deepest, point| f64::max(deepest, -point.dist))
}

impl Wedged {
    pub(crate) fn spawned(&mut self, bones: Vec<RigidBodyHandle>) {
        if bones.len() < 2 {
            // Nothing pulls at a lone piece, and it has no other side to go to.
            return;
        }
        self.spawned.push(Spawned {
            bones,
            seconds: 0.0,
        });
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.spawned.is_empty()
    }

    /// After a step of `dt` seconds: draw out the bones that are wedged.
    pub(crate) fn look(
        &mut self,
        world: &mut PhysicsWorld,
        dt: f64,
        pending_active: &mut Vec<RigidBodyHandle>,
    ) {
        self.ways.clear();
        self.spawned.retain_mut(|figure| {
            figure.seconds += dt;
            if figure.seconds < BY_ITSELF {
                return true;
            }
            let handles = figure.bones.iter().copied();
            let bones: Vec<_> = handles
                .filter(|bone| world.bodies.contains(*bone))
                .collect();
            let (mut middle, mut mass) = (Vector::ZERO, 0.0);
            for bone in &bones {
                let body = &world.bodies[*bone];
                middle += body.center_of_mass() * body.mass();
                mass += body.mass();
            }
            middle /= mass;
            let up = -world.gravity.normalize_or_zero();
            let before = self.ways.len();
            // Every bone each time: one that comes out may drag the next in.
            for bone in bones {
                let body = &world.bodies[bone];
                let Some(&part) = body.colliders().first().filter(|_| body.is_dynamic()) else {
                    continue;
                };
                let hooks = world.colliders[part].active_hooks();
                let flag = ActiveHooks::MODIFY_SOLVER_CONTACTS;
                let enough = if hooks.contains(flag) { OUT } else { WEDGED };
                let wedged = figure.seconds < GIVEN_UP && depth(world, part) > enough;
                let to = middle - world.colliders[part].translation();
                let hooks = if wedged { hooks | flag } else { hooks - flag };
                world.colliders[part].set_active_hooks(hooks);
                if wedged {
                    // Never into the ground.
                    let to = to - up * to.dot(up).min(0.0);
                    let way = to.try_normalize().unwrap_or(up);
                    let body = &mut world.bodies[bone];
                    let speed = body.linvel();
                    let more = (PACE - speed.dot(way)).max(0.0);
                    body.set_linvel(speed + way * more, true);
                    if body.linvel().length_squared() > 0.0 {
                        pending_active.push(bone);
                    }
                    self.ways.push((part, way));
                }
            }
            self.ways.len() > before
        });
    }
}

impl PhysicsHooks for Wedged {
    fn modify_solver_contacts(&self, context: &mut ContactModificationContext) {
        let way = |collider| {
            let own = self.ways.iter().find(|(wedged, _)| *wedged == collider);
            own.map(|(_, way)| *way)
        };
        // A normal points from the first collider to the second.
        let way = match (context.rigid_body1, context.rigid_body2) {
            (None, Some(_)) => way(context.collider2),
            (Some(_), None) => way(context.collider1).map(|way| -way),
            _ => None,
        };
        let ModifiableContacts::Rigid(contacts) = &mut context.contacts else {
            return;
        };
        let Some(way) = way else {
            return;
        };
        let deep = (contacts.solver_contacts.iter()).any(|contact| contact.dist < -OUT);
        // The wall is many boxes, and the next one would stop it.
        if deep || contacts.normal.dot(way) < 0.0 {
            contacts.solver_contacts.clear();
        }
    }
}
