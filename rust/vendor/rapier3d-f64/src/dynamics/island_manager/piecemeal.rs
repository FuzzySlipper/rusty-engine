//! Rusty (#12818): a heap sleeps and wakes piece by piece.
//!
//! Upstream an island, which is all that touches, slept once every body in it had been still
//! for a while, and woke as one. A room full of fallen things is one island: a chip that
//! rattled on top of it kept hundreds awake that lay still, and one that came to touch it woke
//! them all again. Here a body that has been still for long enough sleeps unless something that
//! moves could move it, and what moves wakes only what it could. To what is awake, a body
//! asleep is a wall.
//!
//! Nothing sleeps on what is awake. A wall presses on nothing: what lay under one that slept
//! carried less than it had to, and all of it at once when that woke, which passed for a blow.

use super::persistent::JointLinkKey;
use super::{INVALID_ISLAND, Island, IslandManager};
use crate::alloc_prelude::*;
use crate::dynamics::{ImpulseJointSet, RigidBody, RigidBodyHandle, RigidBodySet};
use crate::geometry::{ColliderSet, ContactPair, NarrowPhase};
use crate::math::{Real, Vector};
use crate::utils::DotProduct;
use alloc::collections::{BTreeMap, BTreeSet, BinaryHeap};
use core::cmp::Ordering;

/// Bodies fall asleep out of an island that stays awake in every so manieth step: each time,
/// the solver's graph of contacts is built anew.
const STEPS_BETWEEN: u32 = 8;

/// A body rests on another where the way from that one to it points up at least so much.
const UP: Real = 0.3;

/// A body asleep wakes when its load is another by this much of its own weight and of what it
/// bore: under a crate put on it, but not under a chip, nor when a heap shifts its weight a little
/// from one to the other, which it does for seconds without anything to be seen of it.
const LEANS: Real = 0.5;

/// And when it no longer touches what carried this much of its weight.
const HOLDS: Real = 0.05;

/// A body that lay still while others pushed it needs a push so many times as hard to be moved
/// after all.
const HARDER: Real = 2.0;

/// In so many steps, what a body has shown to bear counts for half: about as long as it has to
/// be still before it sleeps. Twice as long each time it was woken and did not move.
const HALF_LIFE: Real = 30.0;

/// So many steps after a push harder than any it bore, a body stays awake.
const MAY_MOVE: u32 = 8;

/// What moves, and the speed it could give to what it touches.
#[derive(Clone, Copy, PartialEq)]
struct Push {
    speed: Real,
    body: RigidBodyHandle,
    /// By a kinematic body, or by what one carries: whatever lies on it goes with it.
    carried: bool,
}

impl Eq for Push {}

impl Ord for Push {
    fn cmp(&self, other: &Self) -> Ordering {
        // The same in every run, whatever order the bodies are listed in.
        (self.speed.total_cmp(&other.speed))
            .then_with(|| other.body.into_raw_parts().cmp(&self.body.into_raw_parts()))
    }
}

impl PartialOrd for Push {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// What a body was given by others that move.
#[derive(Clone, Copy, Default)]
struct Given {
    /// The step it was reached in last, the speed, and whether it is carried.
    step: u32,
    speed: Real,
    carried: bool,
    /// The last step in which it was given more than it had shown to bear.
    roused: u32,
    /// What it bore as of `bore_step`, and no more than that once it sleeps.
    bore: Real,
    bore_step: u32,
    most: Real,
    /// How often it was woken since it last moved.
    unmoved: i32,
}

/// How fast moving bodies could make the others move, found anew in each step.
#[derive(Clone, Default)]
pub(crate) struct Pushes {
    queue: BinaryHeap<Push>,
    /// By a body's index.
    given: Vec<Given>,
    step: u32,
}

impl Pushes {
    fn begin(&mut self) {
        self.queue.clear();
        self.step += 1;
    }

    fn of(&mut self, body: RigidBodyHandle) -> &mut Given {
        let index = body.into_raw_parts().0 as usize;
        if self.given.len() <= index {
            self.given.resize(index + 1, Given::default());
        }
        &mut self.given[index]
    }

    fn push(&mut self, push: Push) {
        let step = self.step;
        let given = self.of(push.body);
        if given.step != step {
            (given.step, given.speed, given.carried) = (step, 0.0, false);
        }
        if given.speed < push.speed || push.carried && !given.carried {
            given.speed = given.speed.max(push.speed);
            given.carried |= push.carried;
            self.queue.push(push);
        }
    }

    /// Whether `body`, given `push`, may move of it. It bears it otherwise.
    fn may_move(&mut self, push: Push, asleep: bool) -> bool {
        let step = self.step;
        let given = self.of(push.body);
        let since = (step - given.bore_step) as Real;
        let half_life = HALF_LIFE * (2.0 as Real).powi(given.unmoved);
        let bore = given.bore * (0.5 as Real).powf(since / half_life);
        let moves = push.carried || push.speed > HARDER * bore;
        given.bore = bore.max(push.speed);
        given.bore_step = step;
        if moves {
            given.roused = step;
        }
        if asleep && !moves {
            given.bore = given.bore.min(given.most);
        } else {
            given.most = given.bore;
        }
        moves
    }

    /// Whether `body` was given less than it bears for a while.
    fn bears_all(&self, body: RigidBodyHandle) -> bool {
        let given = self.given.get(body.into_raw_parts().0 as usize);
        given.is_none_or(|given| self.step - given.roused > MAY_MOVE)
    }

    /// A body is gone, and another may have its index.
    pub(super) fn forget(&mut self, body: RigidBodyHandle) {
        *self.of(body) = Given::default();
    }
}

/// The speed of what moves fastest of a body.
fn speed_of(rb: &RigidBody) -> Real {
    rb.vels.linvel.length() + rb.vels.angvel.gdot(rb.vels.angvel).sqrt() * rb.mprops.max_extent()
}

/// The speed below which a body counts as still.
fn least_of(rb: &RigidBody, length_unit: Real) -> Real {
    rb.activation.normalized_linear_threshold.max(0.0) * length_unit
}

/// How long a body has to be still before it sleeps: for one that reaches a metre from its
/// middle as long as it says, and for a smaller one less, as it also tips over and falls sooner,
/// by the root of its size. Not so what a force pulls at, as water that slops to and fro does: it
/// slept at the height of each pull, and woke at the next.
fn rest_of(rb: &RigidBody, length_unit: Real) -> Real {
    if rb.forces.user_force != Vector::ZERO {
        return rb.activation.time_until_sleep;
    }
    rb.activation.time_until_sleep * (rb.mprops.max_extent() / length_unit).sqrt().min(1.0)
}

/// How much of its speed one body gives to another that it pushes.
fn share(pushing: &RigidBody, pushed: &RigidBody) -> Real {
    let theirs = pushed.mprops.local_mprops.inv_mass;
    let both = pushing.mprops.local_mprops.inv_mass + theirs;
    theirs / both.max(Real::MIN_POSITIVE)
}

/// What rests on `body`, by any of its contacts.
fn resting_on<'a>(
    body: &'a RigidBody,
    colliders: &'a ColliderSet,
    narrow_phase: &'a NarrowPhase,
    up: Vector,
) -> impl Iterator<Item = RigidBodyHandle> + 'a {
    body.colliders.0.iter().flat_map(move |collider| {
        let pairs = narrow_phase.contact_pairs_with(*collider);
        pairs.filter_map(move |pair| {
            let first = pair.collider1 == *collider;
            let other = if first {
                pair.collider2
            } else {
                pair.collider1
            };
            let other = colliders.get(other)?.parent?.handle;
            rests(pair, first, up).then_some(other)
        })
    })
}

/// Whether the second of a pair rests on the `first`, or the other way round.
fn rests(pair: &ContactPair, first: bool, up: Vector) -> bool {
    let away = if first { up } else { -up };
    (pair.solver_manifolds().iter()).any(|manifold| {
        manifold.data.num_active_contacts() > 0 && manifold.data.normal.dot(away) > UP
    })
}

/// Whether a body may sleep while others of its island are awake.
fn sleeps_alone(rb: &RigidBody) -> bool {
    rb.is_dynamic() && rb.is_enabled() && !rb.is_fixed()
}

impl IslandManager {
    /// Whether an island sleeps and wakes as a whole, as upstream: one of a soft body or of a
    /// multibody, which are solved as one.
    fn is_whole(&self, bodies: &RigidBodySet, island: u32) -> bool {
        let Some(island) = self.persistent.islands.get(island as usize) else {
            return true;
        };
        (island.joint_links.iter()).any(|link| !matches!(link.key, JointLinkKey::Impulse(_)))
            || (island.bodies.iter()).any(|body| {
                bodies
                    .get(*body)
                    .is_some_and(|rb| !rb.is_dynamic() && !rb.is_kinematic())
            })
    }

    /// Wakes one body and none of its island, unless that wakes as a whole. Whether it slept.
    pub(super) fn wake_alone(
        &mut self,
        bodies: &mut RigidBodySet,
        handle: RigidBodyHandle,
    ) -> bool {
        let Some(rb) = bodies.get_mut_internal(handle) else {
            return false;
        };
        let (island, chunk) = (rb.ids.island_id, rb.ids.active_island_id as usize);
        if island == INVALID_ISLAND || !self.islands.contains_key(chunk) {
            return false;
        }
        if self.awake_island == Some(chunk) {
            // Told to sleep since the last step, perhaps, but among the awake still.
            let slept = rb.activation.sleeping;
            rb.activation.wake_up(slept);
            return slept;
        }
        rb.activation.wake_up(true);
        self.woken.push(handle);
        if self.is_whole(bodies, island) {
            self.wake_whole(bodies, handle);
            return true;
        }
        self.persistent.islands[island as usize].sleeping = false;
        let mut own = chunk;
        if self.islands[chunk].len() > 1 {
            // Out of the chunk that fell asleep with it, into one of its own.
            let slept = &mut self.islands[chunk].bodies;
            let place = bodies[handle].ids.active_set_id as usize;
            slept.swap_remove(place);
            if let Some(moved) = slept.get(place) {
                bodies.index_mut_internal(*moved).ids.active_set_id = place as u32;
            }
            own = self.free_islands.pop().unwrap_or(self.islands.len());
            self.islands.insert(own, Island::singleton(handle));
            let ids = &mut bodies.index_mut_internal(handle).ids;
            (ids.active_island_id, ids.active_set_id) = (own as u32, 0);
        }
        self.wake_up_island(bodies, own);
        true
    }

    /// Bodies no longer touch, and this much of an impulse held them there. [`Self::stir`] sees
    /// to it.
    pub(crate) fn let_go(&mut self, bodies: [Option<RigidBodyHandle>; 2], held: Real) {
        let bodies = bodies.into_iter().flatten();
        self.let_go.extend(bodies.map(|body| (body, held)));
    }

    /// Wakes what sleeps and lost a hold, or bears another load than it fell asleep under: a crate
    /// that was put on it, however gently.
    fn weigh(
        &mut self,
        bodies: &mut RigidBodySet,
        colliders: &ColliderSet,
        narrow_phase: &NarrowPhase,
        falls: Real,
    ) {
        let slept = |bodies: &RigidBodySet, body: RigidBodyHandle| {
            let rb = bodies.get(body);
            let rb = rb.filter(|rb| sleeps_alone(rb) && rb.activation.sleeping)?;
            Some(rb.mprops.local_mprops.inv_mass)
        };
        for (body, held) in core::mem::take(&mut self.let_go) {
            if slept(bodies, body).is_some_and(|light| held * light > HOLDS * falls) {
                self.wake_alone(bodies, body);
            }
        }
        if self.settled % STEPS_BETWEEN != STEPS_BETWEEN / 2 {
            return;
        }
        // Twice in a row, as what only knocks on it is not there the next time.
        let before = core::mem::take(&mut self.uneven);
        for &body in narrow_phase.frontier() {
            let Some(light) = slept(bodies, body) else {
                continue;
            };
            let (mut load, mut bore) = (Vector::ZERO, 0.0);
            for collider in &bodies[body].colliders.0 {
                for pair in narrow_phase.contact_pairs_with(*collider) {
                    let first = pair.collider1 == *collider;
                    let other = if first {
                        pair.collider2
                    } else {
                        pair.collider1
                    };
                    let other = colliders.get(other).and_then(|other| other.parent);
                    let awake = |rb: &RigidBody| rb.is_dynamic() && !rb.activation.sleeping;
                    if let Some(rested) = pair.rested
                        && other.is_some_and(|other| bodies.get(other.handle).is_some_and(awake))
                    {
                        let more = pair.total_impulse() - rested;
                        load += if first { -more } else { more };
                        bore += rested.length();
                    }
                }
            }
            // One that was woken and did not move bears twice as much the next time: pieces that
            // lean on each other woke each other in turn for half a minute.
            let leans = LEANS * (2.0 as Real).powi(self.pushes.of(body).unmoved);
            if load.length() * light > leans * (falls + bore * light) {
                if before.contains(&body) {
                    self.pushes.of(body).unmoved += 1;
                    self.wake_alone(bodies, body);
                } else {
                    self.uneven.push(body);
                }
            }
        }
    }

    /// Before a step is solved: wakes what the bodies that move could move, from one to the
    /// next, each with the speed that two that go on together would have. What rests on one that
    /// moves goes with it, or falls, however heavy it is: a tower whose foot gives way wakes in
    /// one step. Remembers whom they reach, for [`Self::settle`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn stir(
        &mut self,
        bodies: &mut RigidBodySet,
        colliders: &ColliderSet,
        narrow_phase: &mut NarrowPhase,
        impulse_joints: &ImpulseJointSet,
        gravity: Vector,
        dt: Real,
        length_unit: Real,
    ) {
        let up = -gravity.normalize_or_zero();
        self.weigh(bodies, colliders, narrow_phase, gravity.length() * dt);
        let mut pushes = core::mem::take(&mut self.pushes);
        pushes.begin();
        let mut moved = Vec::new();
        for body in self.active_bodies() {
            let rb = &bodies[body];
            let (mut speed, least) = (speed_of(rb), least_of(rb, length_unit));
            if rb.is_kinematic() && speed > 0.0 {
                // However slowly it goes, what lies on it goes with it.
                speed = speed.max(2.0 * least);
            }
            if speed >= least && speed > 0.0 {
                pushes.of(body).unmoved = 0;
                pushes.push(Push {
                    speed,
                    body,
                    carried: rb.is_kinematic(),
                });
            }
        }
        while let Some(push) = pushes.queue.pop() {
            let Push { speed, body, carried } = push;
            let given = *pushes.of(body);
            if given.speed > speed && !carried {
                continue;
            }
            let Some(rb) = bodies.get(body) else {
                continue;
            };
            let pushing = rb;
            for collider in &rb.colliders.0 {
                for pair in narrow_phase.contact_pairs_with(*collider) {
                    let first = pair.collider1 == *collider;
                    let other = if first {
                        pair.collider2
                    } else {
                        pair.collider1
                    };
                    let Some(other) = colliders.get(other).and_then(|other| other.parent) else {
                        continue;
                    };
                    // What moves already pushes with its own speed.
                    let lies = |rb: &&RigidBody| {
                        sleeps_alone(rb) && (carried || speed_of(rb) < least_of(rb, length_unit))
                    };
                    let Some(rb) = bodies.get(other.handle).filter(lies) else {
                        continue;
                    };
                    let share = if rests(pair, first, up) {
                        1.0
                    } else {
                        share(pushing, rb)
                    };
                    let push = Push {
                        speed: speed * share,
                        body: other.handle,
                        carried,
                    };
                    let given = *pushes.of(other.handle);
                    let known = given.step == pushes.step
                        && given.speed >= push.speed
                        && (given.carried || !carried);
                    if !known
                        && push.speed >= least_of(rb, length_unit)
                        && pair.has_any_active_contact()
                        && pushes.may_move(push, rb.activation.sleeping)
                    {
                        pushes.push(push);
                    }
                }
            }
            if rb.activation.sleeping {
                moved.push(body);
            }
        }
        self.pushes = pushes;
        for body in moved {
            self.pushes.of(body).unmoved += 1;
            self.wake_alone(bodies, body);
        }
        // What is joined is awake together.
        if !impulse_joints.is_empty() {
            let mut held: Vec<_> = self.active_bodies().collect();
            while let Some(body) = held.pop() {
                for (first, second, _, _) in impulse_joints.attached_enabled_joints(body) {
                    let other = if first == body { second } else { first };
                    if self.wake_alone(bodies, other) {
                        held.push(other);
                    }
                }
            }
        }
        // And all that rests on what woke, and what that is joined to.
        let mut at = 0;
        while let Some(body) = self.woken.get(at).copied() {
            at += 1;
            let Some(rb) = bodies.get(body) else {
                continue;
            };
            let joints = impulse_joints.attached_enabled_joints(body);
            let joined = joints.map(|(first, second, _, _)| if first == body { second } else { first });
            let with: Vec<_> = resting_on(rb, colliders, narrow_phase, up)
                .chain(joined)
                .filter(|other| {
                    let other = bodies.get(*other);
                    other.is_some_and(|other| sleeps_alone(other) && other.activation.sleeping)
                })
                .collect();
            for other in with {
                self.wake_alone(bodies, other);
            }
        }
        // Their pairs carry them in this step already. As they slept, the solver had none of them:
        // a pile fell freely for the step it was woken in (#12442).
        let woken = core::mem::take(&mut self.woken);
        narrow_phase.requalify_pairs_of(&woken, bodies, colliders);
    }

    /// Puts to sleep what has been still for long enough in islands that stay awake, unless
    /// something that moves could move it.
    pub(crate) fn settle(
        &mut self,
        bodies: &mut RigidBodySet,
        colliders: &ColliderSet,
        narrow_phase: &mut NarrowPhase,
        impulse_joints: &ImpulseJointSet,
        gravity: Vector,
        length_unit: Real,
    ) {
        self.settled = self.settled.wrapping_add(1);
        let Some(awake) = self.awake_island.filter(|_| self.settled % STEPS_BETWEEN == 0) else {
            return;
        };
        let still = |rb: &RigidBody, handle| {
            sleeps_alone(rb)
                && rb.activation.time_since_can_sleep >= rest_of(rb, length_unit)
                && rb.ids.island_id != INVALID_ISLAND
                && self.pushes.bears_all(handle)
        };
        let mut whole = BTreeMap::new();
        let mut sleepy: BTreeSet<(u32, u32)> = BTreeSet::new();
        for handle in self.active_bodies() {
            let rb = &bodies[handle];
            if still(rb, handle)
                && !*(whole.entry(rb.ids.island_id))
                    .or_insert_with(|| self.is_whole(bodies, rb.ids.island_id))
            {
                sleepy.insert(handle.into_raw_parts());
            }
        }
        if sleepy.is_empty() {
            return;
        }
        // What rests on something that stays awake does too, and what is joined to it.
        let up = -gravity.normalize_or_zero();
        let mut stay: Vec<_> = (self.active_bodies())
            .filter(|body| !sleepy.contains(&body.into_raw_parts()))
            .collect();
        while let Some(body) = stay.pop() {
            let joints = impulse_joints.attached_enabled_joints(body);
            let joined = joints.map(|(first, second, _, _)| if first == body { second } else { first });
            for other in resting_on(&bodies[body], colliders, narrow_phase, up).chain(joined) {
                if sleepy.remove(&other.into_raw_parts()) {
                    stay.push(other);
                }
            }
        }
        if sleepy.is_empty() {
            return;
        }
        let chunk: Vec<_> = (sleepy.iter())
            .map(|(index, generation)| RigidBodyHandle::from_raw_parts(*index, *generation))
            .collect();
        let awake_len = self.islands[awake].len();
        self.commit_sleeping_chunks(
            bodies,
            narrow_phase,
            awake,
            awake_len,
            vec![chunk.clone()],
        );
        // They are walls now to what is awake beside them.
        narrow_phase.requalify_pairs_of(&chunk, bodies, colliders);
    }
}
