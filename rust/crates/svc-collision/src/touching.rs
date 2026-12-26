//! What touches after a step. Of hundreds of bodies that lie about most sleep,
//! and what they touch, where and how hard stays what it was: it is read once
//! and kept until something of them wakes or is changed (#12541).

use std::collections::BTreeMap;

use rapier3d_f64::prelude::*;
#[cfg(not(target_family = "wasm"))]
use rayon::prelude::*;

use crate::dynamics::{dynamic_id, DynamicsContact, DynamicsSolver};
use crate::shape::DynamicsShape;
use crate::soft_body::soft_id;
use crate::DynamicsBodyId;

/// The contacts between what sleeps, or what sleeps and what never moves.
#[derive(Debug, Default)]
pub(crate) struct StillContacts {
    /// In order, as they were read last.
    contacts: Vec<Contact>,
    /// The bodies whose contacts were read after the last step, in order: all
    /// that were awake then or a step before, since one that falls asleep in a
    /// step still moves as it is read. `contacts` has none of theirs.
    watched: Vec<RigidBodyHandle>,
    awake: Vec<RigidBodyHandle>,
    /// What changed since without having to wake: bodies, and new things of the
    /// environment.
    changed: Vec<RigidBodyHandle>,
    placed: Vec<ColliderHandle>,
    /// Whether `contacts` are all there are.
    known: bool,
    /// What was reshaped apart from what sleeps on it. Rapier has forgotten how
    /// hard that presses, and what is kept has not.
    #[cfg(test)]
    reshaped: Vec<(u32, u32)>,
}

impl StillContacts {
    /// A body is new, or was moved or changed.
    pub(crate) fn change(&mut self, body: RigidBodyHandle) {
        self.changed.push(body);
    }

    /// A part of the environment is new.
    pub(crate) fn place(&mut self, collider: ColliderHandle) {
        self.placed.push(collider);
    }

    /// A part of the environment or of a body has another shape, but not where
    /// it touches anything that sleeps: that presses on it as before.
    pub(crate) fn reshape(&mut self, _collider: ColliderHandle) {
        #[cfg(test)]
        self.reshaped.push(_collider.into_raw_parts());
    }

    pub(crate) fn remove(&mut self, body: RigidBodyHandle) {
        self.contacts.retain(|contact| !contact.is_of(&[body]));
    }

    /// Everything was moved.
    pub(crate) fn forget(&mut self) {
        self.known = false;
    }
}

#[derive(Debug, Clone, Copy)]
struct Contact {
    said: DynamicsContact,
    /// The collider of what it names second: one body may lie on several things
    /// of the environment.
    other: (u32, u32),
    bodies: [Option<RigidBodyHandle>; 2],
}

impl Contact {
    fn is_of(&self, bodies: &[RigidBodyHandle]) -> bool {
        self.bodies.iter().flatten().any(|body| has(bodies, *body))
    }

    fn order(&self) -> (DynamicsBodyId, Option<DynamicsBodyId>, (u32, u32)) {
        (self.said.first, self.said.second, self.other)
    }
}

/// Whether bodies in order have one among them.
fn has(bodies: &[RigidBodyHandle], body: RigidBodyHandle) -> bool {
    let place = |body: &RigidBodyHandle| body.into_raw_parts();
    bodies.binary_search_by_key(&place(&body), place).is_ok()
}

fn in_order(mut bodies: Vec<RigidBodyHandle>) -> Vec<RigidBodyHandle> {
    bodies.sort_unstable_by_key(|body| body.into_raw_parts());
    bodies.dedup();
    bodies
}

/// What a pair of colliders says, and which they are.
struct Part {
    said: Contact,
    colliders: [(u32, u32); 2],
    /// Whether the body it names first is of the second collider.
    turned: bool,
    /// Whether one of its bodies has several shapes.
    several: bool,
}

type Pair = (DynamicsBodyId, Option<DynamicsBodyId>, Option<(u32, u32)>);

/// Of so many bodies the contacts are read as one piece of work.
#[cfg(not(target_family = "wasm"))]
const AT_ONCE: usize = 16;

/// The world as contacts are read of it, by several threads.
#[derive(Clone, Copy)]
struct Reader<'a> {
    bodies: &'a RigidBodySet,
    colliders: &'a ColliderSet,
    pairs: &'a NarrowPhase,
    shapes: &'a BTreeMap<DynamicsBodyId, DynamicsShape>,
}

impl DynamicsSolver {
    /// Read what touches after a step, ordered by body identity.
    pub(crate) fn read_contacts(&mut self) {
        let awake = in_order(self.world.islands.active_bodies().collect());
        let mut watched = std::mem::take(&mut self.still.awake);
        watched.extend(&awake);
        watched.append(&mut self.still.changed);
        for collider in std::mem::take(&mut self.still.placed) {
            let touching = self.world.contact_pairs_with(collider);
            let sides = touching.flat_map(|pair| [pair.collider1, pair.collider2]);
            watched.extend(sides.filter_map(|side| self.world.colliders.get(side)?.parent()));
        }
        let watched = in_order(watched);
        let before = std::mem::replace(&mut self.still.watched, watched);
        self.still.awake = awake;
        let watched = &self.still.watched;
        let mut still = std::mem::take(&mut self.still.contacts);
        let without = |of: &[RigidBodyHandle], those: &[RigidBodyHandle]| -> Vec<_> {
            of.iter()
                .filter(|body| !has(those, **body))
                .copied()
                .collect()
        };
        if self.still.known {
            let entered = without(watched, &before);
            if !entered.is_empty() {
                still.retain(|contact| !contact.is_of(&entered));
            }
            let left = self.read_of(&without(&before, watched));
            let rest = still.len();
            still.extend(left.iter().filter(|contact| !contact.is_of(watched)));
            for contact in &mut still[rest..] {
                contact.said.still = true;
            }
            if still.len() > rest {
                still.sort_by_key(Contact::order);
            }
        } else {
            still = self.read_all();
            still.retain(|contact| !contact.is_of(watched));
            for contact in &mut still {
                contact.said.still = true;
            }
        }
        let moving = self.read_of(watched);
        let mut rest = still.iter().peekable();
        self.contacts.clear();
        for moving in &moving {
            while let Some(contact) = rest.next_if(|rest| rest.order() < moving.order()) {
                self.contacts.push(contact.said);
            }
            self.contacts.push(moving.said);
        }
        self.contacts.extend(rest.map(|contact| contact.said));
        self.still.contacts = still;
        self.still.known = true;
        #[cfg(test)]
        self.check_contacts();
    }

    fn reader(&self) -> Reader<'_> {
        Reader {
            bodies: &self.world.bodies,
            colliders: &self.world.colliders,
            pairs: &self.world.narrow_phase,
            shapes: &self.shapes,
        }
    }

    /// The contacts that `bodies`, in order, are in. They are read on the
    /// threads the world was stepped on: hundreds of awake bodies took a
    /// quarter of a step (#12818).
    fn read_of(&self, bodies: &[RigidBodyHandle]) -> Vec<Contact> {
        let reader = self.reader();
        let some = |some: &[RigidBodyHandle]| reader.of(some, bodies);
        #[cfg(not(target_family = "wasm"))]
        if let Some(threads) = (self.world.thread_pool()).filter(|_| bodies.len() > AT_ONCE) {
            let some = bodies.par_chunks(AT_ONCE).flat_map_iter(some);
            return in_one(threads.install(|| some.collect()));
        }
        in_one(some(bodies))
    }

    fn read_all(&self) -> Vec<Contact> {
        let reader = self.reader();
        let pairs = self.world.contact_pairs();
        in_one(pairs.filter_map(|pair| reader.read(pair)).collect())
    }
}

/// The contacts of pairs in whichever order they were read, those of a body of
/// several shapes with another body, or with one thing of the environment, as
/// one.
fn in_one(mut parts: Vec<Part>) -> Vec<Contact> {
    let mut contacts: Vec<Contact> = Vec::with_capacity(parts.len());
    if parts.iter().any(|part| part.several) {
        parts.sort_by_cached_key(|part| part.colliders);
    }
    let mut found: BTreeMap<Pair, (usize, bool)> = BTreeMap::new();
    for part in parts {
        let Contact { said, other, .. } = part.said;
        if part.several {
            let with = match said.second {
                Some(second) => (said.first.min(second), Some(said.first.max(second)), None),
                None => (said.first, None, Some(other)),
            };
            let next = (contacts.len(), part.turned);
            let (at, way) = *found.entry(with).or_insert(next);
            if let Some(Contact { said: known, .. }) = contacts.get_mut(at) {
                let along = (known.first == said.first) == (way == part.turned);
                add_part(known, &said, if along { 1.0 } else { -1.0 });
                continue;
            }
        }
        contacts.push(part.said);
    }
    contacts.sort_by_cached_key(Contact::order);
    contacts
}

impl Reader<'_> {
    /// The contacts of the pairs that `some` of the bodies in order are in,
    /// each pair with the first of them it comes up for.
    fn of(self, some: &[RigidBodyHandle], bodies: &[RigidBodyHandle]) -> Vec<Part> {
        let is_of = |collider: ColliderHandle| {
            let body = self.colliders[collider].parent();
            body.is_some_and(|body| has(bodies, body))
        };
        let mut read = Vec::new();
        for body in some.iter().filter_map(|body| self.bodies.get(*body)) {
            for &part in body.colliders() {
                let pairs = self.pairs.contact_pairs_with(part);
                // Between two of them it comes up twice.
                let pairs = pairs.filter(|pair| {
                    pair.has_any_active_contact()
                        && (pair.collider1 == part || !is_of(pair.collider1))
                });
                read.extend(pairs.filter_map(|pair| self.read(pair)));
            }
        }
        read
    }

    fn read(self, pair: &ContactPair) -> Option<Part> {
        if !pair.has_any_active_contact() {
            return None;
        }
        let (first, second) = (
            self.colliders[pair.collider1].user_data,
            self.colliders[pair.collider2].user_data,
        );
        // Soft-body contacts are counted on the soft body.
        if soft_id(first).is_some() || soft_id(second).is_some() {
            return None;
        }
        let (first, second, other) = match (dynamic_id(first), dynamic_id(second)) {
            (Some(first), second) => (first, second, pair.collider2),
            (None, Some(second)) => (second, None, pair.collider1),
            (None, None) => return None,
        };
        // An impulse is from the first collider to the second.
        let turned = other == pair.collider1;
        let (point, slip, pace) = self.touching(pair, turned);
        let body = |collider: ColliderHandle| self.colliders[collider].parent();
        let bodies = [body(pair.collider1), body(pair.collider2)];
        let mut masses = bodies.map(|body| {
            let body = body.map(|body| &self.bodies[body]);
            let moves = body.filter(|body| body.is_dynamic());
            moves.map_or(f64::INFINITY, |body| body.mass())
        });
        if turned {
            masses.reverse();
        }
        let contact = DynamicsContact {
            first,
            second,
            masses,
            impulse: pair.total_impulse().to_array(),
            impulse_magnitude: pair.total_impulse_magnitude(),
            point,
            slip,
            pace,
            still: false,
        };
        let several = |id| matches!(self.shapes.get(&id), Some(DynamicsShape::Compound(_)));
        Some(Part {
            said: Contact {
                said: contact,
                other: other.into_raw_parts(),
                bodies,
            },
            colliders: [pair.collider1, pair.collider2].map(ColliderHandle::into_raw_parts),
            turned,
            several: several(first) || second.is_some_and(several),
        })
    }

    /// Where a pair of colliders touches, and how fast the body a contact names
    /// first slides there over the other (collider 2 when `turned`), and goes
    /// along it.
    fn touching(self, pair: &ContactPair, turned: bool) -> ([f64; 3], [f64; 3], f64) {
        let (mut sum, mut normal, mut whole) = (Vector::ZERO, Vector::ZERO, 0.0);
        for manifold in pair.solver_manifolds() {
            let points = manifold.data.solver_contacts.len();
            if points == 0 {
                continue;
            }
            // A contact that carries nothing still says where it is.
            let impulse = (manifold.points.iter())
                .map(|contact| contact.data.impulse)
                .sum::<f64>()
                + f64::MIN_POSITIVE.sqrt();
            for contact in &manifold.data.solver_contacts {
                let (on_first, on_second) = manifold
                    .data
                    .solver_contact_world_points(contact, self.bodies);
                sum += (on_first + on_second) * (0.5 * impulse / points as f64);
            }
            normal += manifold.data.normal * impulse;
            whole += impulse;
        }
        if whole <= 0.0 {
            return ([0.0; 3], [0.0; 3], 0.0);
        }
        let point = sum / whole;
        // At the point, and at the middle.
        let speeds = |collider: ColliderHandle| {
            let body = self.colliders[collider].parent();
            body.map_or([Vector::ZERO; 2], |body| {
                let body = &self.bodies[body];
                [body.velocity_at_point(point), body.linvel()]
            })
        };
        let ([one, middle], [other, others]) = (speeds(pair.collider1), speeds(pair.collider2));
        let mut slides = one - other;
        let goes = middle - others;
        if turned {
            slides = -slides;
        }
        let normal = normal.normalize_or_zero();
        let along = |speed: Vector| speed - normal * speed.dot(normal);
        (
            point.to_array(),
            along(slides).to_array(),
            along(goes).length(),
        )
    }
}

/// Add what another shape of a pair's bodies touches with, whose impulse is
/// along the known one's or against it.
fn add_part(known: &mut DynamicsContact, contact: &DynamicsContact, sign: f64) {
    for (sum, part) in known.impulse.iter_mut().zip(contact.impulse) {
        *sum += sign * part;
    }
    let whole = known.impulse_magnitude + contact.impulse_magnitude;
    let share = if whole > 0.0 {
        contact.impulse_magnitude / whole
    } else {
        0.5
    };
    // `slip` is of `first` over the other, as the impulse's direction is of the
    // pair's order.
    let slides = if known.first == contact.first {
        1.0
    } else {
        -1.0
    };
    for axis in 0..3 {
        known.point[axis] += share * (contact.point[axis] - known.point[axis]);
        known.slip[axis] += share * (slides * contact.slip[axis] - known.slip[axis]);
    }
    known.pace += share * (contact.pace - known.pace);
    known.impulse_magnitude = whole;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DynamicsBodyInput, DynamicsWaterPlane};

    impl DynamicsSolver {
        /// What is kept is what reading every pair gives, after every step of
        /// this crate's unit tests.
        pub(super) fn check_contacts(&self) {
            let all = self.read_all();
            let reshaped = |contact: &Contact| {
                let bodies = contact.bodies.iter().flatten();
                let mut parts = bodies.flat_map(|body| self.world.bodies[*body].colliders());
                self.still.reshaped.contains(&contact.other)
                    || parts.any(|part| self.still.reshaped.contains(&part.into_raw_parts()))
            };
            let forgotten: Vec<_> = all.iter().map(reshaped).collect();
            let all: Vec<_> = all.iter().map(|contact| contact.said).collect();
            let near = |one: [f64; 3], two: [f64; 3]| {
                (one.iter().zip(two)).all(|(one, two)| (one - two).abs() < 1.0e-9)
            };
            let same =
                all.len() == self.contacts.len()
                    && all.iter().zip(&self.contacts).zip(forgotten).all(
                        |((one, two), forgotten)| {
                            (one.first, one.second) == (two.first, two.second)
                                && (forgotten && two.still
                                    || near(one.impulse, two.impulse)
                                        && near(one.point, two.point)
                                        && near(one.slip, two.slip))
                        },
                    );
            assert!(same, "kept {:?}, there are {all:?}", self.contacts);
        }
    }

    const STEP: f64 = 1.0 / 60.0;

    fn block(id: u64, translation: [f64; 3], half: f64) -> DynamicsBodyInput {
        DynamicsBodyInput {
            id: DynamicsBodyId(id),
            translation,
            rotation: [0.0, 0.0, 0.0, 1.0],
            shape: DynamicsShape::Cuboid {
                half_extents: [half; 3],
            },
            mass: 300.0 * 8.0 * half.powi(3),
            mass_properties: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [false; 3],
            locked_rotation_axes: [false; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 1.0,
            friction: 0.5,
            restitution: 0.0,
            collision_groups: u32::MAX,
            collision_mask: u32::MAX,
            enabled: true,
            sleeping: false,
            continuous_collision: false,
            sleep: Default::default(),
        }
    }

    /// Heaps fall asleep, and one after the other is hit, moved, changed, taken
    /// away or set afloat, while the rest lie still.
    #[test]
    fn what_is_kept_of_sleeping_heaps_is_what_touches() {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        let mut floor = block(1000, [0.0, -30.0, 0.0], 30.0);
        floor.locked_translation_axes = [true; 3];
        floor.locked_rotation_axes = [true; 3];
        solver.insert_body(floor).unwrap();
        let spot = |heap: u64, tier: u64| {
            let turn = heap as f64;
            [3.0 * turn - 9.0, 0.2 + 0.41 * tier as f64, turn.sin()]
        };
        for heap in 0..7 {
            for tier in 0..4 {
                let id = heap * 10 + tier;
                solver
                    .insert_body(block(id, spot(heap, tier), 0.2))
                    .unwrap();
            }
        }
        let run = |solver: &mut DynamicsSolver, steps: u32| {
            let mut still = 0;
            for _ in 0..steps {
                solver.step(STEP, 2, &[]).unwrap();
                still = still.max(solver.contacts().iter().filter(|c| c.still).count());
            }
            still
        };
        assert_eq!(run(&mut solver, 300), 28);
        let id = DynamicsBodyId;
        solver
            .apply_impulse_at_point(id(2), spot(0, 2), [20.0, 0.0, 5.0])
            .unwrap();
        run(&mut solver, 20);
        // Set down upon another heap, asleep.
        let up = [spot(2, 0)[0] + 0.1, spot(2, 4)[1] - 0.01, spot(2, 0)[2]];
        solver
            .set_body_motion(id(13), up, [0.0, 0.0, 0.0, 1.0], [0.0; 3], [0.0; 3], true)
            .unwrap();
        run(&mut solver, 20);
        solver.remove_body(id(30));
        run(&mut solver, 20);
        solver.replace_body(block(41, spot(4, 1), 0.15)).unwrap();
        run(&mut solver, 20);
        solver
            .insert_body(block(99, [spot(5, 0)[0], 3.0, spot(5, 0)[2]], 0.1))
            .unwrap();
        run(&mut solver, 60);
        solver.translate([5.0, 1.0, 0.0]);
        run(&mut solver, 5);
        let water = DynamicsWaterPlane {
            min: [-100.0; 2],
            max: [100.0; 2],
            surface: 1.3,
            current: [0.0; 2],
            density: 1000.0,
            linear_drag: 2.0,
            angular_drag: 2.0,
        };
        solver.set_water(vec![water], None).unwrap();
        run(&mut solver, 60);
        solver.set_water(Vec::new(), None).unwrap();
        assert!(run(&mut solver, 600) > 20);
    }
}
