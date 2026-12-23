//! Pieces that lie where they broke off.
//!
//! A block of a [surface](crate::voxel_surface) collides as its convex hull,
//! which fills its dents, and the hole a piece came out of has a bump in each
//! of them. Such a piece starts up to a voxel deep in what it broke from, and
//! would be thrown out of it, or hook on to every lip on its way out. So where a
//! new body started, each of its hulls may stay as deep in each thing as it was.
//! Once the body is on its way out they may be a voxel deeper in what it started
//! in, and no more: it crushes the lips in its way.

use std::collections::{HashMap, HashSet};

use parry3d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::query::ContactManifold;
use parry3d_f64::shape::Shape;
use rapier3d_f64::geometry::{ContactData, ContactManifoldData};
use rapier3d_f64::prelude::{PhysicsWorld, RigidBodyHandle};

use crate::seams::address;

/// What lies on something sinks in by less than this, in metres.
const RESTING: Real = 0.01;

/// Deeper than anything starts, in metres: how deep a body may be until its
/// first step tells how deep it is.
const NOT_KNOWN: Real = 1.0e3;

/// What is faster than this, in metres a second, is on its way out. What only
/// sinks into its place does not get so fast.
const MOVING: Real = 1.0;

type Block = [u32; 3];
/// Another voxel body, or anything else.
type Other = Option<RigidBodyHandle>;
type Manifold = ContactManifold<ContactManifoldData, ContactData>;

/// The bodies that are still in what they started in.
#[derive(Default)]
pub(crate) struct NestedBodies {
    nested: HashMap<RigidBodyHandle, Nested>,
    /// Every voxel body, by where its shape is in memory: a shape is all the
    /// solver's contacts are asked of.
    shapes: HashMap<usize, RigidBodyHandle>,
}

struct Nested {
    voxel: Real,
    /// The block of each hull.
    blocks: Vec<Block>,
    /// Nothing until the first step.
    start: Option<Start>,
    /// Where it is in the next step, and whether it was ever on its way out.
    pose: Pose,
    pushed: bool,
}

struct Start {
    /// What it took up, and a voxel around it.
    place: Aabb,
    /// What it was in, and how deep each block was.
    others: HashSet<Other>,
    depths: HashMap<(Other, Block), Real>,
}

impl Nested {
    /// How deep a hull may be in another thing at `point`, in its own frame.
    fn allows(&self, other: Other, hull: u32, point: Vector) -> Real {
        let Some(start) = &self.start else {
            return NOT_KNOWN;
        };
        if !start.others.contains(&other) || !start.place.contains_local_point(self.pose * point) {
            return 0.0;
        }
        let block = self.blocks[hull as usize];
        let depth = start.depths.get(&(other, block)).copied().unwrap_or(0.0);
        depth + if self.pushed { self.voxel } else { 0.0 }
    }
}

impl NestedBodies {
    /// A new body, which may start inside something.
    pub fn insert(&mut self, body: RigidBodyHandle, voxel: Real) {
        let nested = Nested {
            voxel,
            blocks: Vec::new(),
            start: None,
            pose: Pose::IDENTITY,
            pushed: false,
        };
        self.nested.insert(body, nested);
    }

    /// The world moves by `by`.
    pub fn translate(&mut self, by: Vector) {
        let starts = self
            .nested
            .values_mut()
            .filter_map(|nested| nested.start.as_mut());
        starts.for_each(|start| start.place = start.place.translated(by));
    }

    /// The blocks a body has now, in the order of its hulls.
    pub fn set_blocks(&mut self, body: RigidBodyHandle, blocks: impl Iterator<Item = Block>) {
        if let Some(nested) = self.nested.get_mut(&body) {
            nested.blocks = blocks.collect();
        }
    }

    /// Follow the voxel `bodies` into the next step.
    pub fn follow(&mut self, world: &PhysicsWorld, bodies: impl Iterator<Item = RigidBodyHandle>) {
        self.shapes.clear();
        self.nested.retain(|handle, nested| {
            let Some(body) = world.bodies.get(*handle) else {
                return false;
            };
            nested.pushed |= body.linvel().length() > MOVING;
            nested.pose = *body.position();
            let now = world.colliders[body.colliders()[0]].compute_aabb();
            (nested.start.as_ref()).is_none_or(|start| start.place.intersects(&now))
        });
        if self.nested.is_empty() {
            return;
        }
        let shape = |body: RigidBodyHandle| {
            address(world.colliders[world.bodies[body].colliders()[0]].shape())
        };
        self.shapes.extend(bodies.map(|body| (shape(body), body)));
    }

    /// Take from the contacts of a pair how deep it may be.
    pub fn ease(&self, g1: &dyn Shape, g2: &dyn Shape, manifolds: &mut [Manifold]) {
        if self.shapes.is_empty() {
            return;
        }
        let [one, two] = [g1, g2].map(|shape| self.shapes.get(&address(shape)).copied());
        let nested = |body: Other| body.and_then(|body| self.nested.get(&body));
        let (first, second) = (nested(one), nested(two));
        if first.is_none() && second.is_none() {
            return;
        }
        for manifold in manifolds {
            let (hull1, hull2) = (manifold.subshape1, manifold.subshape2);
            for contact in &mut manifold.points {
                let first = first.map_or(0.0, |body| body.allows(two, hull1, contact.local_p1));
                let second = second.map_or(0.0, |body| body.allows(one, hull2, contact.local_p2));
                contact.dist += first.max(second);
            }
        }
    }

    /// See in the first step of each how deep it starts, and after it what it
    /// still touches: what it is clear of it may meet again as anything else.
    pub fn start(&mut self, world: &PhysicsWorld) {
        self.nested.retain(|handle, nested| {
            let body = &world.bodies[*handle];
            let collider = body.colliders()[0];
            if let Some(start) = &mut nested.start {
                if !body.is_sleeping() {
                    let touched: HashSet<Other> = (world.contact_pairs_with(collider))
                        .filter(|pair| pair.manifolds().iter().any(|with| !with.points.is_empty()))
                        .flat_map(|pair| [pair.collider1, pair.collider2])
                        .filter(|with| *with != collider)
                        .map(|with| world.colliders[with].parent())
                        .collect();
                    start.others.retain(|other| touched.contains(other));
                }
                return !start.others.is_empty();
            }
            if !body.is_dynamic() {
                return true;
            }
            let mut depths = HashMap::<(Other, Block), Real>::new();
            for pair in world.contact_pairs_with(collider) {
                let first = pair.collider1 == collider;
                let other = if first {
                    pair.collider2
                } else {
                    pair.collider1
                };
                let other = world.colliders[other].parent();
                for manifold in pair.manifolds() {
                    let hull = [manifold.subshape2, manifold.subshape1][usize::from(first)];
                    let nearest = (manifold.points.iter())
                        .map(|contact| contact.dist)
                        .fold(NOT_KNOWN, Real::min);
                    let depth = NOT_KNOWN - nearest;
                    if depth > RESTING {
                        let block = (other, nested.blocks[hull as usize]);
                        let deepest = depths.entry(block).or_default();
                        *deepest = deepest.max(depth);
                    }
                }
            }
            let others: HashSet<_> = depths.keys().map(|(other, _)| *other).collect();
            let inside = !others.is_empty();
            nested.start = Some(Start {
                place: (world.colliders[collider].compute_aabb()).loosened(nested.voxel),
                others,
                depths,
            });
            inside
        });
    }
}
