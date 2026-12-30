use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use core_space::{ChunkCoord, WorldPos};
use parry3d_f64::bounding_volume::BoundingVolume;
use rapier3d_f64::prelude::{
    ActiveHooks, ColliderBuilder, ColliderHandle, Group, IntegrationParameters, InteractionGroups,
    InteractionTestMode, LockedAxes, MassProperties, PhysicsWorld, Pose, RigidBody,
    RigidBodyActivation, RigidBodyBuilder, RigidBodyHandle, RigidBodyType, Rotation, SharedShape,
    Vector,
};

use crate::changes::{extend, State};
use crate::ground::SmoothGround;
use crate::hull::{DynamicsHull, SolverHull, WaterLoad};
use crate::joint::{DynamicsJoint, DynamicsJointError, DynamicsJointMotor, SolverJoint};
use crate::nested::NestedBodies;
use crate::seams::{SceneBoxes, SceneContacts, VoxelMotions};
use crate::shape::{rolling_radius, DynamicsShape};
use crate::soft_body::{
    soft_id, DynamicsSoftBodyError, DynamicsSoftBodyId, DynamicsSoftBodySettings, SolverSoftBody,
    TearEvents,
};
use crate::tether::{
    DynamicsRopeSolverConfig, DynamicsTether, DynamicsTetherError, DynamicsTetherReadout,
    SolverTether,
};
use crate::touching::StillContacts;
use crate::voxel_body::{KindForms, SolverVoxelBody};
use crate::water::{
    shape_volume, submerged_under, DynamicsFluid, DynamicsWaterPlane, DynamicsWaterReadout,
    DynamicsWave, DynamicsWaves, LocalWater, Submerged, Substep, WaterSurface,
};
use crate::wedged::Wedged;
use crate::wind::{DynamicsWind, Face};
use crate::{CellRows, ChunkCollider, CollisionProjection};

const MASS_PROPERTIES_FRAME_NORMALIZATION_TOLERANCE: f64 = 1.0e-3;
/// Rolling resistance as a share of gravity (`DynamicsSolver::resist_rolling`):
/// under Earth's gravity a rolling sphere or capsule's surface speed loses
/// 0.2 m/s every second, which brings a 2 m/s solid ball to rest in about
/// 30 m.
const ROLLING_RESISTANCE: f64 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DynamicsBodyId(pub u64);

/// Authored mass properties for one dynamics body.
///
/// The body's `mass` remains the sole authoritative total mass. This tuple
/// supplies the local center of mass, principal inertia, and the frame in
/// which that diagonal inertia is expressed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsMassProperties {
    pub center_of_mass: [f64; 3],
    pub principal_inertia: [f64; 3],
    pub principal_inertia_local_frame: [f64; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct DynamicsBodyInput {
    pub id: DynamicsBodyId,
    pub translation: [f64; 3],
    /// Quaternion in x/y/z/w order.
    pub rotation: [f64; 4],
    pub shape: DynamicsShape,
    pub mass: f64,
    pub mass_properties: Option<DynamicsMassProperties>,
    pub linear_velocity: [f64; 3],
    pub angular_velocity: [f64; 3],
    /// `true` locks the corresponding world-space X/Y/Z translation axis.
    pub locked_translation_axes: [bool; 3],
    /// `true` locks the corresponding world-space X/Y/Z rotation axis.
    pub locked_rotation_axes: [bool; 3],
    pub linear_damping: f64,
    pub angular_damping: f64,
    pub gravity_scale: f64,
    pub friction: f64,
    pub restitution: f64,
    pub collision_groups: u32,
    pub collision_mask: u32,
    pub enabled: bool,
    pub sleeping: bool,
    pub continuous_collision: bool,
    pub sleep: DynamicsSleep,
}

/// When an awake body may fall asleep. A value that is not positive keeps
/// Rapier's default (0.1 m/s, 0.5 s). Rapier counts spin in the linear
/// speed, measured at the body's farthest point, so there is no angular value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DynamicsSleep {
    /// Speed, in metres per second, below which the body may sleep.
    pub linear_speed: f64,
    /// Seconds the body must stay below `linear_speed` before it sleeps. One
    /// smaller than a metre takes less, by the root of its size.
    pub seconds: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsAction {
    pub body: DynamicsBodyId,
    pub force: [f64; 3],
    pub torque: [f64; 3],
    pub impulse: [f64; 3],
    pub torque_impulse: [f64; 3],
    pub wake: bool,
}

impl DynamicsAction {
    pub const fn impulse(body: DynamicsBodyId, impulse: [f64; 3]) -> Self {
        Self {
            body,
            force: [0.0; 3],
            torque: [0.0; 3],
            impulse,
            torque_impulse: [0.0; 3],
            wake: true,
        }
    }

    fn is_finite(&self) -> bool {
        self.force
            .into_iter()
            .chain(self.torque)
            .chain(self.impulse)
            .chain(self.torque_impulse)
            .all(f64::is_finite)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsBodyOutput {
    pub id: DynamicsBodyId,
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub linear_velocity: [f64; 3],
    pub angular_velocity: [f64; 3],
    pub sleeping: bool,
}

/// A body touching another, or one thing of the environment, over the latest
/// step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsContact {
    pub first: DynamicsBodyId,
    pub second: Option<DynamicsBodyId>,
    /// Of the two, infinite for what nothing can push.
    pub masses: [f64; 2],
    pub impulse: [f64; 3],
    pub impulse_magnitude: f64,
    /// Where they touch: the middle of the touching points, each counted by its
    /// share of the impulse.
    pub point: [f64; 3],
    /// How fast `first` slides over the other there after the step, along the
    /// surface.
    pub slip: [f64; 3],
    /// How fast the middle of `first` goes along the surface beside that of the
    /// other: about the length of `slip` for one that slides, and much more for
    /// one that rolls.
    pub pace: f64,
    /// Both sleep or never move, so it is as it was after the last step.
    pub still: bool,
}

/// Counts from one [`DynamicsSolver::step`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DynamicsStepReceipt {
    pub generation: u64,
    pub body_count: usize,
    pub contact_count: usize,
    pub rope_link_count: usize,
    pub rope_substeps: usize,
    pub rope_iterations: usize,
    /// The small steps a step solves the bodies on ropes in: `rope_substeps` ×
    /// `rope_iterations`, but no fewer than the world's own, and as many in
    /// each of cloth's substeps.
    pub rope_solver_steps: usize,
}

/// What a static-environment rebind changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DynamicsEnvironmentReceipt {
    pub retained: usize,
    pub inserted: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DynamicsError {
    Tether(DynamicsTetherError),
    Joint(DynamicsJointError),
    InvalidStep { actual: f64 },
    UnknownBody { body: DynamicsBodyId },
    InvalidBody { body: DynamicsBodyId },
    InvalidAction { body: DynamicsBodyId },
    InvalidWater { plane: usize },
    InvalidHull { body: DynamicsBodyId },
    SoftBody(DynamicsSoftBodyError),
}

impl DynamicsError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Tether(error) => error.code(),
            Self::Joint(error) => error.code(),
            Self::InvalidStep { .. } => "invalid-dynamics-step",
            Self::UnknownBody { .. } => "unknown-dynamics-body",
            Self::InvalidBody { .. } => "invalid-dynamics-body",
            Self::InvalidAction { .. } => "invalid-dynamics-action",
            Self::InvalidWater { .. } => "invalid-dynamics-water",
            Self::InvalidHull { .. } => "invalid-dynamics-hull",
            Self::SoftBody(error) => error.code(),
        }
    }
}

impl std::fmt::Display for DynamicsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {self:?}", self.code())
    }
}

impl std::error::Error for DynamicsError {}

impl From<DynamicsJointError> for DynamicsError {
    fn from(value: DynamicsJointError) -> Self {
        Self::Joint(value)
    }
}

impl From<DynamicsTetherError> for DynamicsError {
    fn from(value: DynamicsTetherError) -> Self {
        Self::Tether(value)
    }
}

/// Linear point-velocity response to unit world impulses, including locked
/// axes and rotational inertia.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicsAnchorObservation {
    pub point: [f64; 3],
    pub point_velocity: [f64; 3],
    pub center_of_mass: [f64; 3],
    pub response: [[f64; 3]; 3],
}

/// One live Rapier world. Bodies, static environment colliders, rope joints
/// and limited joints persist between steps, so contacts, sleeping and solver
/// warm starts carry over. Changes apply directly; nothing is staged or
/// rolled back.
pub struct DynamicsSolver {
    pub(crate) world: PhysicsWorld,
    pub(crate) bodies: BTreeMap<DynamicsBodyId, RigidBodyHandle>,
    environment: Environment,
    tethers: BTreeMap<u64, SolverTether>,
    joints: BTreeMap<u64, SolverJoint>,
    /// The bodies tethers and joints held as the last step began, in order.
    held: Vec<RigidBodyHandle>,
    rope_solver: DynamicsRopeSolverConfig,
    pub(crate) contacts: Vec<DynamicsContact>,
    /// Those of them between what does not move.
    pub(crate) still: StillContacts,
    tether_readouts: Vec<DynamicsTetherReadout>,
    /// Every body's shape, for the water to measure. A voxel body is in
    /// `voxels` instead.
    pub(crate) shapes: BTreeMap<DynamicsBodyId, DynamicsShape>,
    pub(crate) voxels: BTreeMap<DynamicsBodyId, SolverVoxelBody>,
    /// Number of voxel bodies currently holding a `BodySurface` collider.
    pub(crate) surface_body_count: usize,
    pub(crate) voxel_kinds: KindForms,
    /// How those move, for the solver's contacts between them.
    motions: Arc<RwLock<VoxelMotions>>,
    /// Those that are still in what they broke from.
    pub(crate) nested: Arc<RwLock<NestedBodies>>,
    water: Vec<DynamicsWaterPlane>,
    /// The water that moves while the solver steps, and where in it the first
    /// ends and that ahead of the planes does ([`Self::set_moving_water`]).
    moving: Vec<DynamicsFluid>,
    ahead: [usize; 2],
    /// The bodies the water acts on, and whether it acts on every one that is
    /// dynamic, those that come later too.
    floating: BTreeMap<DynamicsBodyId, Floating>,
    all_float: bool,
    /// The hulls some of them float by.
    hulls: BTreeMap<DynamicsBodyId, SolverHull>,
    /// The bodies the wind blows on.
    blown: BTreeMap<DynamicsBodyId, DynamicsWind>,
    /// Colliders of the bodies the last step swept
    /// ([`Self::look_again_at_swept`]).
    swept: Vec<ColliderHandle>,
    /// Bones that spawned in the scene.
    pub(crate) wedged: Wedged,
    /// Where kinematic bodies are to be by the end of the next step.
    kinematic_targets: BTreeMap<DynamicsBodyId, Pose>,
    pub(crate) soft_bodies: BTreeMap<DynamicsSoftBodyId, SolverSoftBody>,
    pub(crate) soft_settings: DynamicsSoftBodySettings,
    /// Bodies given non-zero velocity since the last `step()`, before Rapier
    /// registers them in `world.islands.active_bodies()`.
    pub(crate) pending_active: Vec<RigidBodyHandle>,
    generation: u64,
}

impl DynamicsSolver {
    pub fn new(gravity: [f64; 3]) -> Self {
        #[cfg(not(target_family = "wasm"))]
        crate::threads::start();
        let environment = Environment::default();
        let mut world = PhysicsWorld {
            gravity: vector(gravity),
            ..PhysicsWorld::default()
        };
        let motions = Arc::<RwLock<VoxelMotions>>::default();
        let nested = Arc::<RwLock<NestedBodies>>::default();
        let contacts = SceneContacts {
            boxes: environment.boxes.clone(),
            ground: environment.ground.clone(),
            motions: motions.clone(),
            nested: nested.clone(),
        };
        world.narrow_phase.set_query_dispatcher(contacts);
        Self {
            world,
            bodies: BTreeMap::new(),
            environment,
            tethers: BTreeMap::new(),
            joints: BTreeMap::new(),
            held: Vec::new(),
            rope_solver: DynamicsRopeSolverConfig::default(),
            contacts: Vec::new(),
            still: StillContacts::default(),
            tether_readouts: Vec::new(),
            shapes: BTreeMap::new(),
            voxels: BTreeMap::new(),
            surface_body_count: 0,
            voxel_kinds: KindForms::default(),
            motions,
            nested,
            water: Vec::new(),
            moving: Vec::new(),
            ahead: [0; 2],
            hulls: BTreeMap::new(),
            floating: BTreeMap::new(),
            all_float: false,
            blown: BTreeMap::new(),
            swept: Vec::new(),
            wedged: Wedged::default(),
            kinematic_targets: BTreeMap::new(),
            soft_bodies: BTreeMap::new(),
            soft_settings: DynamicsSoftBodySettings::default(),
            pending_active: Vec::new(),
            generation: 0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// Contacts from the latest step, ordered by body identity.
    pub fn contacts(&self) -> &[DynamicsContact] {
        &self.contacts
    }

    /// Rope readouts from the latest step.
    pub fn tether_readouts(&self) -> &[DynamicsTetherReadout] {
        &self.tether_readouts
    }

    /// Make `projection` the static environment. Colliders whose shape is
    /// unchanged stay in the world; bodies touching a removed collider wake.
    /// Where a chunk's cubes changed, only what lies at cells that did wakes.
    pub fn bind_environment(
        &mut self,
        projection: &CollisionProjection,
    ) -> DynamicsEnvironmentReceipt {
        let mut receipt = DynamicsEnvironmentReceipt::default();
        let mut removed = Vec::new();
        let chunks_at = projection.shape_pose().translation;
        // A world-origin rebase keeps the shapes and moves them.
        if std::mem::replace(&mut self.environment.chunks_at, chunks_at) != chunks_at {
            self.still.forget();
            for bound in self.environment.chunks.values() {
                place(&mut self.world, &bound.shapes, chunks_at);
            }
        }
        let known = projection.changes.after(self.environment.chunks_state);
        self.environment.chunks_state = projection.changes.state();
        // Of a scene that is not the one it followed, every chunk is asked.
        let (gone, stand): (Vec<_>, Vec<_>) = match known {
            Some(changed) => {
                let (stand, gone) =
                    (changed.into_iter()).partition(|chunk| projection.chunks.contains_key(chunk));
                (gone, stand)
            }
            None => (
                (self.environment.chunks.keys().copied())
                    .filter(|chunk| !projection.chunks.contains_key(chunk))
                    .collect(),
                projection.chunks.keys().copied().collect(),
            ),
        };
        let mut changed = Vec::new();
        for chunk in gone {
            if let Some(bound) = self.environment.chunks.remove(&chunk) {
                changed.push(chunk);
                removed.extend(bound.shapes.iter().map(|(_, _, collider)| *collider));
            }
        }
        // For a whole scene only: it makes room for just so many.
        if self.environment.chunks.is_empty() {
            self.world.colliders.reserve(stand.len());
        }
        let mut bound = Vec::with_capacity(stand.len());
        for chunk in stand {
            let collider = &projection.chunks[&chunk];
            let mut previous = self.environment.chunks.remove(&chunk);
            if let Some(bound) = previous.take_if(|bound| bound.collider.shares_shapes(collider)) {
                self.environment.chunks.insert(chunk, bound);
                continue;
            }
            changed.push(chunk);
            let reshaped = previous
                .as_mut()
                .is_some_and(|bound| self.reshape_cubes(projection, chunk, bound, collider));
            let shapes = bind_shapes(
                &mut self.world,
                previous.map_or_else(Vec::new, |bound| bound.shapes),
                collider.shared_shapes(),
                chunks_at,
                &mut self.still,
                &mut receipt,
                &mut removed,
            );
            if reshaped {
                receipt.inserted += 1;
                receipt.removed += 1;
            }
            let collider = collider.clone();
            bound.push((chunk, BoundChunk { collider, shapes }));
        }
        extend(&mut self.environment.chunks, bound);
        let mut boxes = self.environment.boxes.write().expect("the scene's boxes");
        boxes.follow(projection, &changed);
        drop(boxes);
        let mut ground = self.environment.ground.write().expect("the smooth ground");
        ground.follow(projection, &changed);
        drop(ground);
        let meshes = &projection.static_meshes;
        let meshes_are = (meshes.state(), meshes.shape_pose().translation);
        if std::mem::replace(&mut self.environment.meshes_are, meshes_are) != meshes_are {
            self.environment.static_meshes = bind_shapes(
                &mut self.world,
                std::mem::take(&mut self.environment.static_meshes),
                meshes.dynamics_shapes().map(|shape| (shape, Vector::ZERO)),
                meshes_are.1,
                &mut self.still,
                &mut receipt,
                &mut removed,
            );
        }
        for collider in removed {
            receipt.removed += 1;
            let touching = self
                .world
                .contact_pairs_with(collider)
                .flat_map(|pair| [pair.collider1, pair.collider2])
                .filter_map(|handle| self.world.colliders.get(handle)?.parent())
                .collect::<Vec<_>>();
            for body in touching {
                self.world.wake_up(body, true);
            }
            self.world.remove_collider(collider);
        }
        receipt.retained = self.environment.colliders - receipt.removed;
        self.environment.colliders = receipt.retained + receipt.inserted;
        receipt
    }

    /// Give the collider of a chunk's cubes those `after` has, where both have
    /// some and they differ. A chunk is metres wide and hundreds of pieces may
    /// sleep on it, so an edit wakes only those that lie at a cell it changed.
    /// Returns whether it did.
    fn reshape_cubes(
        &mut self,
        projection: &CollisionProjection,
        chunk: ChunkCoord,
        bound: &mut BoundChunk,
        after: &ChunkCollider,
    ) -> bool {
        /// How far from a body a cell still counts as where it lies, in cells.
        const NEAR: f64 = 0.5;
        let (Some(crate::ChunkCubes::Compound(old)), Some(crate::ChunkCubes::Compound(new))) =
            (&bound.collider.cubes, &after.cubes)
        else {
            return false;
        };
        let (old, new) = (SharedShape(old.clone()), SharedShape(new.clone()));
        if shape_key(&old) == shape_key(&new) {
            return false;
        }
        let part =
            (bound.shapes.iter_mut()).find(|(shape, _, _)| shape_key(shape) == shape_key(&old));
        let Some((shape, _, handle)) = part else {
            return false;
        };
        let handle = *handle;
        let grid = &projection.grid;
        let origin = grid.chunk_origin_voxel(chunk);
        let changed = CellRows::differing(grid, origin, &bound.collider.boxes, &after.boxes);
        let near = Vector::splat(NEAR * grid.voxel_size());
        let cell = |point: Vector| {
            let point = WorldPos::new(point.x, point.y, point.z);
            grid.world_to_voxel(point - projection.world_offset)
        };
        let lies_there = (self.world.contact_pairs_with(handle))
            .flat_map(|pair| [pair.collider1, pair.collider2])
            .filter_map(|side| {
                // What was removed since the last step is still in its pairs.
                let side = self.world.colliders.get(side)?;
                let bounds = side.compute_aabb();
                let (min, max) = (cell(bounds.mins - near), cell(bounds.maxs + near));
                let body = side.parent()?;
                changed.any_within(origin, min, max).then_some(body)
            })
            .collect::<Vec<_>>();
        for body in lies_there {
            self.world.wake_up(body, true);
        }
        *shape = new.clone();
        if let Some(collider) = self.world.colliders.get_mut(handle) {
            collider.set_shape_apart(new);
        }
        self.still.reshape(handle);
        true
    }

    /// Insert a body under an identity its caller allocated. Returns the
    /// documented rule it broke and went on past ([`admit_body`]).
    pub fn insert_body(
        &mut self,
        mut body: DynamicsBodyInput,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let perceived = admit_body(&mut body)?;
        let handle = self.insert(&body);
        self.bodies.insert(body.id, handle);
        self.shapes.insert(body.id, body.shape);
        self.come_to_float(body.id);
        Ok(perceived)
    }

    /// Put a body in the world with a collider for each shape it is made of.
    fn insert(&mut self, body: &DynamicsBodyInput) -> RigidBodyHandle {
        let mut rigid = rigid_builder(body);
        if let Some(properties) = body.mass_properties {
            rigid = rigid.additional_mass_properties(MassProperties::with_principal_inertia_frame(
                vector(properties.center_of_mass),
                body.mass,
                vector(properties.principal_inertia),
                rotation(properties.principal_inertia_local_frame),
            ));
        }
        let handle = self.world.insert_body(rigid);
        let volume = shape_volume(&body.shape);
        body.shape.each(Pose::IDENTITY, &mut |at, shape| {
            // Each has its part of a mass that is spread over them. Shapes
            // without a volume are points and segments, all alike.
            let mass = match body.mass_properties {
                Some(_) => 0.0,
                None if volume > 0.0 => body.mass * (shape_volume(shape) / volume),
                None => body.mass / body.shape.count() as f64,
            };
            let collider = ColliderBuilder::new(shape.shared()).position(at).mass(mass);
            self.world
                .insert_collider(contact_material(collider, body), Some(handle));
        });
        let inserted = &mut self.world.bodies[handle];
        // An explicit mass counts from the first step on otherwise.
        inserted.recompute_mass_properties_from_colliders(&self.world.colliders);
        self.still.change(handle);
        apply_sleep(inserted, body.sleep);
        self.sync_body_bvh(handle, true);
        handle
    }

    /// Record `handle` if it has linear velocity so pre-step velocity-expanded
    /// broadphase queries (`character_bodies`) observe it before Rapier
    /// registers it in `islands.active_bodies()`.
    #[inline]
    pub(crate) fn note_moving(&mut self, handle: RigidBodyHandle) {
        if self
            .world
            .bodies
            .get(handle)
            .is_some_and(|body| body.linvel().length_squared() > 0.0)
        {
            self.pending_active.push(handle);
        }
    }

    /// Propagate a body's current pose/shape AABB into Rapier's broad-phase BVH
    /// immediately so `cast_ray` stays exact between steps.
    pub(crate) fn sync_body_bvh(&mut self, handle: RigidBodyHandle, update_pos: bool) {
        let Some(body) = self.world.bodies.get(handle) else {
            return;
        };
        let pose = *body.position();
        let colliders: Vec<_> = body.colliders().to_vec();
        self.note_moving(handle);
        for ch in colliders {
            let Some(collider) = self.world.colliders.get_mut(ch) else {
                continue;
            };
            let place = pose
                * collider
                    .position_wrt_parent()
                    .copied()
                    .unwrap_or(Pose::IDENTITY);
            if update_pos {
                collider.set_position(place);
            }
            let aabb = collider.shape().compute_aabb(&place);
            self.world
                .broad_phase
                .set_aabb(&self.world.integration_parameters, ch, aabb);
        }
    }

    /// A body's mass, its centre and its inertia, in the body's space. A voxel
    /// body's are [`Self::voxel_body_mass`].
    pub fn body_mass(&self, id: DynamicsBodyId) -> Option<(f64, DynamicsMassProperties)> {
        let body = &self.world.bodies[*self.bodies.get(&id)?];
        let local = &body.mass_properties().local_mprops;
        let properties = DynamicsMassProperties {
            center_of_mass: local.local_com.to_array(),
            principal_inertia: local.principal_inertia().to_array(),
            principal_inertia_local_frame: local.principal_inertia_local_frame.to_array(),
        };
        Some((local.mass(), properties))
    }

    /// The volume a body fills.
    pub fn body_volume(&self, id: DynamicsBodyId) -> Option<f64> {
        Some(match self.voxels.get(&id) {
            Some(voxels) => voxels.volume(),
            None => shape_volume(self.shapes.get(&id)?),
        })
    }

    pub fn gravity(&self) -> [f64; 3] {
        self.world.gravity.to_array()
    }

    /// Remove a body and every rope and joint attached to it. Returns the
    /// removed rope identities.
    pub fn remove_body(&mut self, id: DynamicsBodyId) -> Vec<u64> {
        let Some(body) = self.bodies.remove(&id) else {
            return Vec::new();
        };
        self.joints.retain(|_, joint| !joint.attaches(id));
        self.detach_soft_bodies_from(body);
        self.shapes.remove(&id);
        if self.voxels.remove(&id).is_some_and(|v| v.surface.is_some()) {
            self.surface_body_count -= 1;
        }
        self.floating.remove(&id);
        self.hulls.remove(&id);
        self.blown.remove(&id);
        self.kinematic_targets.remove(&id);
        let attached = self.tethers_attached_to(id);
        for tether in &attached {
            if let Some(tether) = self.tethers.remove(tether) {
                tether.remove(&mut self.world);
            }
        }
        self.world.remove_body(body);
        self.still.remove(body);
        self.contacts
            .retain(|contact| contact.first != id && contact.second != Some(id));
        self.tether_readouts
            .retain(|readout| !attached.contains(&readout.id));
        attached
    }

    /// Replace a body's shape, mass and material in place; a voxel body
    /// becomes an ordinary one. Attached ropes
    /// stay attached; `body.translation` and `body.rotation` become its pose.
    /// A kinematic body stays kinematic, with any placement it was given.
    pub fn replace_body(
        &mut self,
        mut body: DynamicsBodyInput,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let Some(previous) = self.bodies.get(&body.id).copied() else {
            return Err(DynamicsError::UnknownBody { body: body.id });
        };
        let perceived = admit_body(&mut body)?;
        self.still.remove(previous);
        let kinematic = self.world.bodies[previous].is_kinematic();
        let attached = self
            .tethers_attached_to(body.id)
            .into_iter()
            .filter_map(|id| self.tethers.remove(&id))
            .map(|tether| tether.remove(&mut self.world))
            .collect::<Vec<_>>();
        let joints = self
            .joints
            .extract_if(.., |_, joint| joint.attaches(body.id))
            .map(|(_, joint)| joint.remove(&mut self.world))
            .collect::<Vec<_>>();
        let soft_attachments = self.detach_soft_bodies_from(previous);
        self.world.remove_body(previous);
        let handle = self.insert(&body);
        if kinematic {
            self.world.bodies[handle].set_body_type(RigidBodyType::KinematicPositionBased, true);
        }
        if self
            .voxels
            .remove(&body.id)
            .is_some_and(|v| v.surface.is_some())
        {
            self.surface_body_count -= 1;
        }
        self.bodies.insert(body.id, handle);
        if let Some(floating) = self.floating.get_mut(&body.id) {
            floating.held = None;
            floating.over = None;
        }
        self.reattach_soft_bodies(body.id, soft_attachments);
        self.shapes.insert(body.id, body.shape);
        for (joint, motor) in joints {
            let (first, second) = (self.bodies[&joint.first], self.bodies[&joint.second]);
            let mut inserted = SolverJoint::insert(joint, &mut self.world, first, second);
            inserted.set_motor(motor, &mut self.world, first, second)?;
            self.joints.insert(joint.id, inserted);
        }
        for (definition, was_taut) in attached {
            let tether = SolverTether::insert(definition, was_taut, &mut self.world, |id| {
                self.bodies.get(&id).copied()
            })?;
            self.tethers.insert(definition.id, tether);
        }
        Ok(perceived)
    }

    /// Teleport a body and set its velocity and sleep state. A non-zero
    /// rotation is normalized.
    pub fn set_body_motion(
        &mut self,
        id: DynamicsBodyId,
        translation: [f64; 3],
        rotation: [f64; 4],
        linear_velocity: [f64; 3],
        angular_velocity: [f64; 3],
        sleeping: bool,
    ) -> Result<(), DynamicsError> {
        let handle = self.handle(id)?;
        let rotation = match unit_rotation(rotation) {
            Some(rotation)
                if translation
                    .into_iter()
                    .chain(linear_velocity)
                    .chain(angular_velocity)
                    .all(f64::is_finite) =>
            {
                rotation
            }
            _ => return Err(DynamicsError::InvalidBody { body: id }),
        };
        self.still.change(handle);
        if let Some(floating) = self.floating.get_mut(&id) {
            floating.over = None;
        }
        let body = &mut self.world.bodies[handle];
        let locks = body.locked_axes();
        body.set_translation(vector(translation), false);
        body.set_rotation(self::rotation(rotation), false);
        body.set_linvel(
            mask_locked_axes(
                linear_velocity,
                [
                    locks.contains(LockedAxes::TRANSLATION_LOCKED_X),
                    locks.contains(LockedAxes::TRANSLATION_LOCKED_Y),
                    locks.contains(LockedAxes::TRANSLATION_LOCKED_Z),
                ],
            ),
            false,
        );
        body.set_angvel(
            mask_locked_axes(
                angular_velocity,
                [
                    locks.contains(LockedAxes::ROTATION_LOCKED_X),
                    locks.contains(LockedAxes::ROTATION_LOCKED_Y),
                    locks.contains(LockedAxes::ROTATION_LOCKED_Z),
                ],
            ),
            false,
        );
        if sleeping {
            body.sleep();
        } else {
            self.world.wake_up(handle, true);
        }
        self.sync_body_bvh(handle, true);
        Ok(())
    }

    /// The moving bodies that are not asleep, in no order.
    pub fn awake(&self) -> impl Iterator<Item = DynamicsBodyId> + '_ {
        self.world.islands.active_bodies().filter_map(|handle| {
            let body = &self.world.bodies[handle];
            dynamic_id(body.user_data).filter(|_| body.is_dynamic() && !body.is_sleeping())
        })
    }

    pub fn body(&self, id: DynamicsBodyId) -> Option<DynamicsBodyOutput> {
        let body = &self.world.bodies[*self.bodies.get(&id)?];
        Some(DynamicsBodyOutput {
            id,
            translation: body.translation().to_array(),
            rotation: body.rotation().to_array(),
            linear_velocity: body.linvel().to_array(),
            angular_velocity: body.angvel().to_array(),
            sleeping: body.is_sleeping(),
        })
    }

    /// A place in the world in a body's own frame.
    pub fn local_anchor(&self, id: DynamicsBodyId, point: WorldPos) -> Option<[f64; 3]> {
        let body = &self.world.bodies[*self.bodies.get(&id)?];
        let point = Vector::new(point.x, point.y, point.z);
        Some(body.position().inverse_transform_point(point).to_array())
    }

    /// Point, point velocity and impulse response of an enabled body at a
    /// body-local anchor. `None` for an absent or disabled body.
    pub fn observe_anchor(
        &self,
        id: DynamicsBodyId,
        local_anchor: [f64; 3],
    ) -> Option<DynamicsAnchorObservation> {
        let body = &self.world.bodies[*self.bodies.get(&id)?];
        if !body.is_enabled() {
            return None;
        }
        let mut properties = body.mass_properties().clone();
        properties.update_world_mass_properties(RigidBodyType::Dynamic, body.position());
        let point = body.position().transform_point(vector(local_anchor));
        let lever = point - properties.world_com;
        let point_velocity = body.linvel() + body.angvel().cross(lever);
        let response = [Vector::X, Vector::Y, Vector::Z].map(|impulse| {
            let angular = properties.effective_world_inv_inertia * lever.cross(impulse);
            (impulse * properties.effective_inv_mass + angular.cross(lever)).to_array()
        });
        Some(DynamicsAnchorObservation {
            point: point.to_array(),
            point_velocity: point_velocity.to_array(),
            center_of_mass: properties.world_com.to_array(),
            response,
        })
    }

    pub fn rope_solver(&self) -> DynamicsRopeSolverConfig {
        self.rope_solver
    }

    pub fn configure_rope_solver(
        &mut self,
        config: DynamicsRopeSolverConfig,
    ) -> Result<(), DynamicsError> {
        config.validate()?;
        self.rope_solver = config;
        Ok(())
    }

    pub fn tether_count(&self) -> usize {
        self.tethers.len()
    }

    pub fn tether(&self, id: u64) -> Option<DynamicsTether> {
        self.tethers.get(&id).map(|tether| tether.definition)
    }

    /// Create a rope, or edit one. An edit with the same endpoints keeps the
    /// current effective length and reels it toward the new target; different
    /// endpoints make a new attachment, which must be within reach.
    ///
    /// Returns the documented rule the rope broke and went on past
    /// ([`SolverTether::admit`]).
    pub fn set_tether(
        &mut self,
        mut definition: DynamicsTether,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        // The perceived rule is named by its code, as the rope's refusals are.
        let perceived = SolverTether::admit(&mut definition)?;
        if let Some(existing) = self.tethers.get_mut(&definition.id) {
            if existing.definition.first == definition.first
                && existing.definition.second == definition.second
            {
                existing.edit(&mut self.world, definition);
                return Ok(perceived);
            }
        }
        let bodies = &self.bodies;
        let resolve = |id: DynamicsBodyId| bodies.get(&id).copied();
        let distance = SolverTether::endpoint_distance(&definition, &self.world, resolve)?;
        if SolverTether::reach_exceeded(&definition, distance) {
            return Err(DynamicsTetherError::OutOfReach { id: definition.id }.into());
        }
        if let Some(previous) = self.tethers.remove(&definition.id) {
            previous.remove(&mut self.world);
        }
        let tether = SolverTether::insert(definition, false, &mut self.world, resolve)?;
        self.tethers.insert(definition.id, tether);
        self.tether_readouts
            .retain(|readout| readout.id != definition.id);
        Ok(perceived)
    }

    pub fn remove_tether(&mut self, id: u64) -> bool {
        self.tether_readouts.retain(|readout| readout.id != id);
        match self.tethers.remove(&id) {
            Some(tether) => {
                tether.remove(&mut self.world);
                true
            }
            None => false,
        }
    }

    pub fn joint_count(&self) -> usize {
        self.joints.len()
    }

    pub fn joint(&self, id: u64) -> Option<DynamicsJoint> {
        self.joints.get(&id).map(|joint| joint.definition)
    }

    /// Create a limited joint, or replace the one with its identity. The
    /// joint holds the bodies' current placement as their frames say; bodies
    /// that do not meet it are pulled together.
    ///
    /// Returns the documented rule the joint broke and went on past
    /// ([`SolverJoint::admit`]).
    pub fn set_joint(
        &mut self,
        mut definition: DynamicsJoint,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let perceived = SolverJoint::admit(&mut definition)?;
        let resolve = |body: DynamicsBodyId| {
            self.bodies
                .get(&body)
                .copied()
                .ok_or(DynamicsJointError::UnknownBody {
                    id: definition.id,
                    body,
                })
        };
        let (first, second) = (resolve(definition.first)?, resolve(definition.second)?);
        if let Some(previous) = self.joints.remove(&definition.id) {
            previous.remove(&mut self.world);
        }
        self.joints.insert(
            definition.id,
            SolverJoint::insert(definition, &mut self.world, first, second),
        );
        Ok(perceived.then_some("joint"))
    }

    /// Drive joint `id` with `motor`, or stop driving it with `None`.
    /// Replacing the joint with `set_joint` stops its motor.
    ///
    /// Returns the documented rule the motor broke and went on past.
    pub fn set_joint_motor(
        &mut self,
        id: u64,
        motor: Option<DynamicsJointMotor>,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let joint = self
            .joints
            .get_mut(&id)
            .ok_or(DynamicsJointError::Invalid { id })?;
        let (first, second) = (
            self.bodies[&joint.definition.first],
            self.bodies[&joint.definition.second],
        );
        let perceived = joint.set_motor(motor, &mut self.world, first, second)?;
        Ok(perceived.then_some("motor"))
    }

    pub fn joint_motor(&self, id: u64) -> Option<DynamicsJointMotor> {
        self.joints.get(&id)?.motor()
    }

    /// Move a body kinematically to `placement` over the next step, at an
    /// even pace through all of its substeps, or make it simulated again with
    /// `None`, keeping the velocity it moved with. A kinematic body given no
    /// placement for a step stays where it is. A voxel body with support left
    /// is fixed again when it is released.
    pub fn set_body_kinematic(
        &mut self,
        id: DynamicsBodyId,
        placement: Option<([f64; 3], [f64; 4])>,
    ) -> Result<(), DynamicsError> {
        let handle = self.handle(id)?;
        let body = &mut self.world.bodies[handle];
        match placement {
            Some((translation, rotation)) => {
                let rotation = unit_rotation(rotation)
                    .filter(|_| translation.into_iter().all(f64::is_finite))
                    .ok_or(DynamicsError::InvalidBody { body: id })?;
                if body.body_type() != RigidBodyType::KinematicPositionBased {
                    body.set_body_type(RigidBodyType::KinematicPositionBased, true);
                }
                self.kinematic_targets.insert(
                    id,
                    Pose::from_parts(vector(translation), self::rotation(rotation)),
                );
            }
            None => {
                let released = match self.voxels.get(&id) {
                    Some(voxels) => voxels.body_type(),
                    None => RigidBodyType::Dynamic,
                };
                body.set_body_type(released, true);
                self.kinematic_targets.remove(&id);
            }
        }
        self.note_moving(handle);
        Ok(())
    }

    pub fn body_is_kinematic(&self, id: DynamicsBodyId) -> bool {
        self.bodies
            .get(&id)
            .is_some_and(|handle| self.world.bodies[*handle].is_kinematic())
    }

    /// Solve joint `id` as finely as a ragdoll's links, until it is replaced.
    pub(crate) fn solve_as_ragdoll(&mut self, id: u64) {
        if let Some(joint) = self.joints.get_mut(&id) {
            joint.of_ragdoll = true;
        }
    }

    pub fn remove_joint(&mut self, id: u64) -> bool {
        match self.joints.remove(&id) {
            Some(joint) => {
                joint.remove(&mut self.world);
                true
            }
            None => false,
        }
    }

    /// Apply `impulse` at the world `point` of a body, waking it.
    pub fn apply_impulse_at_point(
        &mut self,
        id: DynamicsBodyId,
        point: [f64; 3],
        impulse: [f64; 3],
    ) -> Result<(), DynamicsError> {
        let handle = self.handle(id)?;
        if !point.into_iter().chain(impulse).all(f64::is_finite) {
            return Err(DynamicsError::InvalidAction { body: id });
        }
        let body = &mut self.world.bodies[handle];
        // One that is awake falls asleep by how it moves, or what presses on it
        // each step, as a character's weight does, would keep it up.
        let wake = body.is_sleeping();
        body.apply_impulse_at_point(vector(impulse), vector(point), wake);
        self.note_moving(handle);
        Ok(())
    }

    /// Move every body, kinematic placement and fixed rope anchor by `delta`,
    /// for a world-origin rebase. Velocities, contacts and rope state are
    /// unchanged.
    pub fn translate(&mut self, delta: [f64; 3]) {
        self.still.forget();
        let delta = vector(delta);
        let handles: Vec<_> = self.bodies.values().copied().collect();
        for handle in handles {
            let body = &mut self.world.bodies[handle];
            let translation = body.translation() + delta;
            body.set_translation(translation, false);
            self.sync_body_bvh(handle, true);
        }
        for target in self.kinematic_targets.values_mut() {
            target.translation += delta;
        }
        for tether in self.tethers.values_mut() {
            tether.translate(&mut self.world, delta);
        }
        for floating in self.floating.values_mut() {
            floating.over = None;
        }
        self.translate_soft_bodies(delta);
        (self.nested.write().expect("the nested bodies")).translate(delta);
        for readout in &mut self.tether_readouts {
            readout.first = (vector(readout.first) + delta).to_array();
            readout.second = (vector(readout.second) + delta).to_array();
        }
    }

    /// A body that is new to the world is in its water where all are.
    pub(crate) fn come_to_float(&mut self, id: DynamicsBodyId) {
        if self.all_float {
            self.floating.insert(id, Floating::default());
        }
    }

    /// Replace the world's flat water and the bodies all water acts on: every
    /// one that is dynamic, now or later, or only `bodies`. A body takes the
    /// first of: its own plane ([`Self::set_body_water`]), the first
    /// plane whose rectangle holds its centre, the moving water that comes
    /// after the planes ([`Self::set_moving_water`]). Out of them all, or
    /// above the surface, nothing acts on it.
    ///
    /// Returns the documented rule a plane broke and went on past
    /// ([`DynamicsWaterPlane::admit`]).
    pub fn set_water(
        &mut self,
        mut planes: Vec<DynamicsWaterPlane>,
        bodies: Option<&[DynamicsBodyId]>,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        let mut perceived = false;
        for (index, plane) in planes.iter_mut().enumerate() {
            perceived |= plane
                .admit()
                .map_err(|()| DynamicsError::InvalidWater { plane: index })?;
        }
        let mut floating = BTreeMap::new();
        let all: Vec<_> = match bodies {
            Some(bodies) => bodies.to_vec(),
            None => self.bodies.keys().copied().collect(),
        };
        for &body in &all {
            self.handle(body)?;
        }
        for body in all {
            let known = self.floating.remove(&body).unwrap_or_default();
            floating.insert(
                body,
                Floating {
                    readout: known.readout,
                    held: known.held,
                    ..Floating::default()
                },
            );
        }
        // Nothing carries those any longer that it does not act on now.
        for (id, dropped) in std::mem::take(&mut self.floating) {
            if let Some(held) = dropped.held {
                let handle = self.bodies[&id];
                held.push(&mut self.world.bodies[handle], -1.0, true);
            }
        }
        self.water = planes;
        self.floating = floating;
        self.all_float = bodies.is_none();
        Ok(perceived.then_some("water"))
    }

    /// Replace the water that moves while the solver steps, which
    /// [`Self::step_on`] is given to ask, by these in order. `first` goes
    /// before all else. `ahead` is water a body's own plane is taken from: a
    /// hull asks it cell by cell instead. `after` is where no plane is. The
    /// rates are the caller's, finite and not negative.
    pub fn set_moving_water(
        &mut self,
        first: &[DynamicsFluid],
        ahead: &[DynamicsFluid],
        after: &[DynamicsFluid],
    ) {
        self.moving = [first, ahead, after].concat();
        self.ahead = [first.len(), first.len() + ahead.len()];
    }

    /// Float a body by a hull instead of by its shape from the next step on,
    /// or by its shape again. The hull holds until replaced, in water or out.
    /// Returns the documented rule it broke and went on past.
    pub fn set_body_hull(
        &mut self,
        id: DynamicsBodyId,
        hull: Option<DynamicsHull>,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        self.handle(id)?;
        let Some(mut hull) = hull else {
            self.hulls.remove(&id);
            return Ok(None);
        };
        let perceived = hull
            .admit()
            .map_err(|()| DynamicsError::InvalidHull { body: id })?;
        self.hulls.insert(id, SolverHull::new(&hull));
        Ok(perceived.then_some("hull"))
    }

    /// The number of a body's hull cells and the water they displace when
    /// wholly under.
    pub fn body_hull(&self, id: DynamicsBodyId) -> Option<(usize, f64)> {
        self.hulls
            .get(&id)
            .map(|hull| (hull.cells(), hull.volume()))
    }

    /// Give a floating body its own plane for the following steps, wherever
    /// it moves (the water a field reports under it), or clear it. The
    /// plane is the caller's sample of water it admitted.
    pub fn set_body_water(
        &mut self,
        id: DynamicsBodyId,
        plane: Option<DynamicsWaterPlane>,
    ) -> Result<(), DynamicsError> {
        let floating = self
            .floating
            .get_mut(&id)
            .ok_or(DynamicsError::UnknownBody { body: id })?;
        floating.local = plane;
        Ok(())
    }

    /// Blow air past a body in every substep from the next step on, or stop.
    /// Returns the documented rule the wind broke and went on past
    /// ([`DynamicsWind::admit`]).
    pub fn set_body_wind(
        &mut self,
        id: DynamicsBodyId,
        wind: Option<DynamicsWind>,
    ) -> Result<DynamicsPerceived, DynamicsError> {
        self.handle(id)?;
        match wind {
            Some(mut wind) => {
                let perceived = wind
                    .admit()
                    .map_err(|()| DynamicsError::InvalidBody { body: id })?;
                self.blown.insert(id, wind);
                Ok(perceived.then_some("wind"))
            }
            None => {
                self.blown.remove(&id);
                Ok(None)
            }
        }
    }

    /// One substep of wind on every blown, simulated body: its drag at the
    /// body's centre, from the air's speed past it.
    fn apply_wind(&mut self, dt: f64) {
        for (id, wind) in &self.blown {
            let Some(&handle) = self.bodies.get(id) else {
                continue;
            };
            let face = match (self.shapes.get(id), self.voxels.get_mut(id)) {
                (Some(shape), _) => Face::of(shape),
                (None, Some(voxels)) => voxels.face(&self.world, handle),
                (None, None) => continue,
            };
            let body = &mut self.world.bodies[handle];
            if !body.is_dynamic() || !body.is_enabled() {
                continue;
            }
            let air = vector(wind.wind) - body.linvel();
            let force = face.force(*body.rotation(), air, wind.drag);
            if force != Vector::ZERO {
                body.apply_impulse(force * dt, true);
            }
        }
    }

    /// The bodies the water acts on.
    pub fn floating(&self) -> impl Iterator<Item = DynamicsBodyId> + '_ {
        self.floating.keys().copied()
    }

    /// What the water did to a floating body over the latest step.
    pub fn water_readout(&self, id: DynamicsBodyId) -> Option<DynamicsWaterReadout> {
        self.floating.get(&id).map(|floating| floating.readout)
    }

    /// One substep of water on every floating body: buoyancy at the submerged
    /// centroid, drag toward the current. What a body floats in is settled as
    /// the step begins. Both are forces for this substep, left in `forces` to
    /// take back after it. The solver spreads them over its small steps as it
    /// does gravity, so a body at rest is carried throughout and floats at its
    /// true draft. Adds to `sums`, one entry per floating body in order, with how
    /// often. Of those that sleep the ones whose `turn` it is are looked at.
    fn apply_water(
        &mut self,
        substep: Substep,
        turn: Option<u64>,
        waves: Option<&dyn DynamicsWaves>,
        sums: &mut [(DynamicsWaterReadout, u32)],
        forces: &mut Vec<(DynamicsBodyId, RigidBodyHandle, WaterLoad)>,
    ) {
        let gravity = self.world.gravity;
        let Substep {
            dt,
            since,
            into_call,
            step,
            ..
        } = substep;
        // Both are in the order of their ids.
        let mut bodies = self.bodies.iter();
        for (index, ((id, floating), sum)) in
            (self.floating.iter_mut().zip(sums.iter_mut())).enumerate()
        {
            let Some((_, &handle)) = bodies.find(|(body, _)| *body == id) else {
                break;
            };
            let asleep = self.world.bodies[handle].is_sleeping();
            let turns = turn == Some(index as u64 % LOOK_AGAIN_STEPS);
            if asleep && !turns {
                // Most of what is in a street sleeps, and what the water does to it
                // was said as it fell asleep. To touch it here again is what costs.
                continue;
            }
            let (sum, times) = sum;
            *times += 1;
            let held = floating.held.take();
            if let Some(held) = &held {
                held.push(&mut self.world.bodies[handle], -1.0, false);
            }
            let shape = self.shapes.get(id);
            let body = &self.world.bodies[handle];
            if !body.is_enabled() || (self.all_float && !body.is_dynamic()) {
                continue;
            }
            // A voxel body's own origin is a corner of its grid, and that of
            // a body made of several shapes is anywhere.
            let (pose, com) = substep.place(body);
            let centre = match shape {
                None | Some(DynamicsShape::Compound(_)) => com,
                Some(_) => pose.translation,
            };
            let hull = self.hulls.get_mut(id);
            let hulled = hull.is_some();
            // Moving water a body stands in, by its index: any at its centre.
            let stands = |mut among: std::ops::Range<usize>| {
                let waves = waves?;
                among.find(|&index| waves.decides(index, centre.to_array()))
            };
            let [first, ahead] = self.ahead;
            let moving = |index: usize| Water::Moving(index, self.moving[index]);
            if since == 0.0 {
                let cells = || hull.as_ref().and_then(|_| stands(first..ahead));
                floating.water = stands(0..first)
                    .or_else(cells)
                    .map(moving)
                    .or_else(|| floating.local.map(Water::Flat))
                    .or_else(|| {
                        let plane = self.water.iter().find(|plane| plane.holds(centre));
                        plane.copied().map(Water::Flat)
                    })
                    .or_else(|| stands(ahead..self.moving.len()).map(moving));
            }
            let load = 'load: {
                let Some(water) = floating.water else {
                    break 'load WaterLoad::default();
                };
                match (hull, water) {
                    (Some(hull), Water::Flat(plane)) => {
                        let level = LocalWater {
                            surface: WaterSurface::level(plane.surface),
                            speed: 0.0,
                            velocity: Vector::new(plane.current[0], 0.0, plane.current[1]),
                        };
                        hull.float(body, gravity, plane.density, substep, |_, _, _| Some(level))
                    }
                    (Some(hull), Water::Moving(index, fluid)) => {
                        let Some(waves) = waves else {
                            break 'load WaterLoad::default();
                        };
                        hull.float(
                            body,
                            gravity,
                            fluid.density,
                            substep,
                            |place, span, rest| {
                                let wave = waves.water(index, place.to_array(), span, rest)?;
                                Some(LocalWater::of(&wave, place))
                            },
                        )
                    }
                    (None, Water::Moving(index, fluid)) => {
                        let Some(waves) = waves else {
                            break 'load WaterLoad::default();
                        };
                        // What keeps to its place keeps to the water it found,
                        // and what hardly gets on to how it moves.
                        let plane_span = waves.plane_span(index);
                        let stays = floating.stays && !turns && plane_span > 0.0;
                        let ago = into_call - floating.read_at;
                        let gets_on = body.linvel().length() * ago;
                        let slow = !(floating.stays || asleep)
                            && ago < 1.5 * step
                            && gets_on < GETS_ON_WITHIN * plane_span;
                        let known = floating.over.is_some() && (stays || slow);
                        if since == 0.0 && (stays || !known) {
                            floating.read_at = into_call;
                        }
                        if since == 0.0 && !known {
                            let bounds = (body.colliders().iter())
                                .map(|&part| self.world.colliders[part].compute_aabb())
                                .reduce(|all, part| BoundingVolume::merged(&all, &part));
                            let reach = bounds.map_or(Vector::ZERO, |all| all.half_extents());
                            let rests = &mut floating.rests;
                            let span = 2.0 * reach.x.max(reach.z);
                            // Most of what drifts is chips, for which one place
                            // does. It may be in the ground, with water beside.
                            let plane = (span <= plane_span)
                                .then(|| waves.water(index, centre.to_array(), span, &mut rests[0]))
                                .flatten()
                                .map(|wave| LocalWater::of(&wave, centre));
                            floating.over = Some(plane.or_else(|| {
                                footing(centre, [reach.x, reach.z], |place, span, corner| {
                                    waves.water(index, place, span, &mut rests[corner])
                                })
                            }));
                        }
                        let Some(over) = floating.over.flatten() else {
                            break 'load WaterLoad::default();
                        };
                        let surface = over.after(into_call - floating.read_at);
                        let (part, volume) = match (shape, self.voxels.get_mut(id)) {
                            (Some(shape), _) => (
                                submerged_under(shape, pose.translation, pose.rotation, &surface),
                                shape_volume(shape),
                            ),
                            (None, Some(voxels)) => (
                                voxels.submerged(&self.world, handle, pose, &surface),
                                voxels.volume(),
                            ),
                            (None, None) => break 'load WaterLoad::default(),
                        };
                        afloat(
                            body,
                            com,
                            gravity,
                            (part, volume),
                            (surface, over.velocity),
                            fluid,
                            dt,
                        )
                    }
                    (None, Water::Flat(plane)) => {
                        let surface = WaterSurface::level(plane.surface);
                        let (part, volume) = match (shape, self.voxels.get_mut(id)) {
                            (Some(shape), _) => (
                                submerged_under(shape, pose.translation, pose.rotation, &surface),
                                shape_volume(shape),
                            ),
                            (None, Some(voxels)) => (
                                voxels.submerged(&self.world, handle, pose, &surface),
                                voxels.volume(),
                            ),
                            (None, None) => break 'load WaterLoad::default(),
                        };
                        let current = Vector::new(plane.current[0], 0.0, plane.current[1]);
                        let fluid = DynamicsFluid {
                            density: plane.density,
                            linear_drag: plane.linear_drag,
                            angular_drag: plane.angular_drag,
                        };
                        afloat(
                            body,
                            com,
                            gravity,
                            (part, volume),
                            (surface, current),
                            fluid,
                            dt,
                        )
                    }
                }
            };
            let body = &mut self.world.bodies[handle];
            if asleep {
                // It sleeps on for as long as the water carries it as it did.
                let same = held.map_or(load.fraction <= 0.0, |held| {
                    !held.differs(&load, body, gravity)
                });
                if same {
                    let held = held.unwrap_or_default();
                    held.push(body, 1.0, false);
                    held.add_to(sum);
                    floating.held = Some(held);
                    // It reads the water anew once it wakes.
                    floating.over = None;
                    continue;
                }
            }
            floating.readout.submerged_fraction = load.fraction;
            if load.fraction <= 0.0 {
                // What lies in the dry keeps to that there is no water.
                floating.strays(body.position());
                if asleep {
                    self.world.wake_up(handle, true);
                }
                continue;
            }
            load.add_to(sum);
            // One that lies still in the water may fall asleep there, however
            // the water holds it up. A ship never does.
            let moves = hulled || floating.strays(body.position());
            load.push(body, 1.0, asleep || moves);
            forces.push((*id, handle, load));
        }
    }

    /// [`Self::step_on`] without moving water.
    pub fn step(
        &mut self,
        step_seconds: f64,
        steps: u32,
        actions: &[DynamicsAction],
    ) -> Result<DynamicsStepReceipt, DynamicsError> {
        self.step_on(step_seconds, steps, actions, None)
    }

    /// Steps the world, floating bodies on the moving water `waves` answers
    /// for ([`Self::set_moving_water`]).
    pub fn step_on(
        &mut self,
        step_seconds: f64,
        steps: u32,
        actions: &[DynamicsAction],
        mut waves: Option<&mut dyn DynamicsWaves>,
    ) -> Result<DynamicsStepReceipt, DynamicsError> {
        if !step_seconds.is_finite() || step_seconds <= 0.0 {
            return Err(DynamicsError::InvalidStep {
                actual: step_seconds,
            });
        }
        let handles = actions
            .iter()
            .map(|action| {
                let handle = self.handle(action.body)?;
                if !action.is_finite() {
                    return Err(DynamicsError::InvalidAction { body: action.body });
                }
                Ok(handle)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut forced = Vec::new();
        for (action, handle) in actions.iter().zip(handles) {
            let body = &mut self.world.bodies[handle];
            body.apply_impulse(vector(action.impulse), action.wake);
            body.apply_torque_impulse(vector(action.torque_impulse), action.wake);
            if action.force != [0.0; 3] || action.torque != [0.0; 3] {
                body.add_force(vector(action.force), action.wake);
                body.add_torque(vector(action.torque), action.wake);
                forced.push((action.body, handle));
            }
            if action.wake {
                self.world.wake_up(handle, true);
            }
            self.note_moving(handle);
        }

        // Soft bodies take their own substeps. Ropes and limited joints need a
        // finer solve, which only what they hold and touch gets.
        let roped = !self.tethers.is_empty() || !self.joints.is_empty();
        let soft = !self.soft_bodies.is_empty();
        let subdivisions = if soft {
            self.soft_settings.substeps as usize
        } else {
            1
        };
        let dt = step_seconds / subdivisions as f64;
        self.world.integration_parameters = IntegrationParameters {
            dt,
            soft_bodies: self.soft_settings.rapier(),
            ..IntegrationParameters::default()
        };
        let held_steps = self.refine_held_bodies(subdivisions);
        #[cfg(not(target_family = "wasm"))]
        {
            let awake = self.world.islands.active_bodies().filter_map(|handle| {
                let body = &self.world.bodies[handle];
                let id = dynamic_id(body.user_data).filter(|_| body.is_dynamic())?;
                Some(self.voxels.get(&id).map_or(0, SolverVoxelBody::count))
            });
            let threads = crate::threads::step_on(awake);
            self.world.set_thread_pool(threads);
        }
        self.begin_soft_step();
        for tether in self.tethers.values_mut() {
            tether.begin_step();
        }
        let substeps = steps as usize * subdivisions;
        let mut water = vec![(DynamicsWaterReadout::default(), 0); self.floating.len()];
        let mut wet: Vec<(_, _, WaterLoad)> = Vec::new();
        // Kinematic bodies reach their targets at the end of the step, at the
        // step's velocity in every substep rather than all in the first.
        let moves = std::mem::take(&mut self.kinematic_targets)
            .into_iter()
            .filter_map(|(id, target)| {
                let handle = *self.bodies.get(&id)?;
                Some((handle, *self.world.bodies[handle].position(), target))
            })
            .collect::<Vec<_>>();
        for substep in 0..substeps {
            let along = (substep + 1) as f64 / substeps as f64;
            for (handle, start, target) in &moves {
                self.world.bodies[*handle].set_next_kinematic_position(start.lerp(target, along));
            }
            for tether in self.tethers.values_mut() {
                tether.reel(&mut self.world, dt);
            }
            if !self.floating.is_empty() {
                // The step this substep is of, and how far into it.
                let since = (substep % subdivisions) as f64 * dt;
                let reading = Substep {
                    dt,
                    since,
                    into_call: substep as f64 * dt,
                    step: step_seconds,
                    iterations: self.world.integration_parameters.num_solver_iterations,
                };
                if let Some(waves) = waves.as_mut().filter(|_| since == 0.0) {
                    waves.advance(substep as f64 * dt + reading.ahead(0));
                }
                let turn = (substep == 0).then_some(self.generation % LOOK_AGAIN_STEPS);
                self.apply_water(reading, turn, waves.as_deref(), &mut water, &mut wet);
            }
            if !self.blown.is_empty() {
                self.apply_wind(dt);
            }
            self.motions
                .write()
                .expect("the voxel bodies' motions")
                .follow(&self.world, |body| {
                    dynamic_id(body.user_data).is_some_and(|id| self.voxels.contains_key(&id))
                });
            (self.nested.write().expect("the nested bodies"))
                .follow(&self.world, self.voxels.keys().map(|id| self.bodies[id]));
            if soft {
                self.soft_substep(along);
                let tears = TearEvents::default();
                self.world.step_with_events(&self.wedged, &tears);
                self.reconcile_soft_tears(tears.take());
            } else {
                self.world.step_with_events(&self.wedged, &());
            }
            self.pending_active.clear();
            if !self.wedged.is_empty() {
                self.wedged
                    .look(&mut self.world, dt, &mut self.pending_active);
            }
            (self.nested.write().expect("the nested bodies")).start(&self.world);
            for (id, handle, load) in wet.drain(..) {
                if self.world.bodies[handle].is_sleeping() {
                    // So that it is carried in the step something wakes it in.
                    if let Some(floating) = self.floating.get_mut(&id) {
                        floating.held = Some(load);
                        floating.over = None;
                        continue;
                    }
                }
                load.push(&mut self.world.bodies[handle], -1.0, false);
            }
            self.look_again_at_swept();
            self.resist_rolling(dt);
            for tether in self.tethers.values_mut() {
                tether.accumulate(&self.world);
            }
        }
        for (floating, (sum, times)) in self.floating.values_mut().zip(water) {
            if times == 0 {
                continue;
            }
            let average = |value: [f64; 3]| value.map(|component| component / f64::from(times));
            let last = &mut floating.readout;
            last.buoyancy = average(sum.buoyancy);
            last.drag = average(sum.drag);
            last.torque = average(sum.torque);
            // Counted from where the next call begins.
            floating.read_at -= step_seconds * f64::from(steps);
        }
        // Rapier keeps user forces until reset; an action's force lasts one call.
        for (id, handle) in forced {
            let body = &mut self.world.bodies[handle];
            body.reset_forces(false);
            body.reset_torques(false);
            if let Some(held) = self.floating.get(&id).and_then(|floating| floating.held) {
                held.push(body, 1.0, false);
            }
        }

        if soft {
            self.end_soft_step();
        }
        self.read_contacts();
        self.tether_readouts = self
            .tethers
            .values_mut()
            .map(|tether| tether.readout(&self.world))
            .collect();
        self.generation += 1;
        Ok(DynamicsStepReceipt {
            generation: self.generation,
            body_count: self.bodies.len(),
            contact_count: self.contacts.len(),
            rope_link_count: self.tethers.len(),
            rope_substeps: if roped { self.rope_solver.substeps } else { 0 },
            rope_iterations: if roped {
                self.rope_solver.iterations
            } else {
                0
            },
            rope_solver_steps: if roped { held_steps } else { 0 },
        })
    }

    /// Have the bodies ropes and limited joints hold solved in
    /// [`DynamicsRopeSolverConfig`]'s small steps, ragdolls in their own
    /// [`crate::ragdoll::SMALL_STEPS`], over a step of `subdivisions`, and
    /// those they no longer hold in the world's.
    ///
    /// Rapier gives the extra steps to each group of bodies that joints and
    /// contacts connect, the most any of them asks for, so a rope costs
    /// nothing it does not touch (#12293). Returns the small steps that makes
    /// for a rope, a step.
    fn refine_held_bodies(&mut self, subdivisions: usize) -> usize {
        let DynamicsRopeSolverConfig {
            substeps,
            iterations,
        } = self.rope_solver;
        let own = self.world.integration_parameters.num_solver_iterations;
        let extra = |steps: usize| steps.div_ceil(subdivisions).max(own) - own;
        let (rope, ragdoll) = (
            extra(substeps * iterations),
            extra(crate::ragdoll::SMALL_STEPS),
        );
        let joints = self.joints.values().flat_map(|joint| {
            let extra = if joint.of_ragdoll { ragdoll } else { rope };
            [joint.definition.first, joint.definition.second]
                .map(|body| (self.bodies[&body], extra))
        });
        let ropes = self.tethers.values().flat_map(SolverTether::bodies);
        let mut held = joints
            .chain(ropes.map(|body| (body, rope)))
            .collect::<Vec<_>>();
        // Each body once, by the most it needs.
        held.sort_unstable_by_key(|(body, extra)| (body.into_raw_parts(), usize::MAX - extra));
        held.dedup_by_key(|(body, _)| *body);
        let released = std::mem::take(&mut self.held);
        let released = (released.iter())
            .filter(|body| {
                let place = |other: &RigidBodyHandle| other.into_raw_parts();
                (held.binary_search_by_key(&place(body), |(held, _)| place(held))).is_err()
            })
            .map(|&body| (body, 0));
        for (body, extra) in released.chain(held.iter().copied()) {
            let bodies = &mut self.world.bodies;
            // Writing a body has Rapier look at it again.
            let differs = |body: &RigidBody| body.additional_solver_iterations() != extra;
            if bodies.get(body).is_some_and(differs) {
                bodies[body].set_additional_solver_iterations(extra);
            }
        }
        self.held = held.into_iter().map(|(body, _)| body).collect();
        subdivisions * (own + rope)
    }

    #[cfg(test)]
    pub(crate) fn small_steps_of(&self, body: DynamicsBodyId) -> usize {
        let extra = self.world.bodies[self.bodies[&body]].additional_solver_iterations();
        self.world.integration_parameters.num_solver_iterations + extra
    }

    /// Have what the last step swept looked at in full in the next one.
    ///
    /// Rapier stops a fast body 5 mm short of what it would have gone through,
    /// and leaves the rest to the contact found there. But a pair without
    /// contacts is not looked at again until it has moved 20 mm, so a body that
    /// was 20 to 25 mm away went on through. A collider with any hook is always
    /// looked at, and this one does nothing to a solid collider.
    fn look_again_at_swept(&mut self) {
        for collider in self.swept.drain(..) {
            if let Some(collider) = self.world.colliders.get_mut(collider) {
                let others = collider.active_hooks() - ActiveHooks::FILTER_INTERSECTION_PAIR;
                collider.set_active_hooks(others);
            }
        }
        for handle in self.world.islands.active_bodies() {
            let body = &self.world.bodies[handle];
            if body.is_ccd_active() {
                self.swept.extend(body.colliders());
            }
        }
        for collider in &self.swept {
            if let Some(collider) = self.world.colliders.get_mut(*collider) {
                let others = collider.active_hooks();
                collider.set_active_hooks(others | ActiveHooks::FILTER_INTERSECTION_PAIR);
            }
        }
    }

    /// Rolling resistance, which Rapier has none of: a sphere, capsule or
    /// cylinder touching anything loses rolling speed (its spin about axes along the
    /// contact) at `ROLLING_RESISTANCE` times gravity, as on hard ground.
    /// Without it a capsule lying on its side keeps rolling on the solver's
    /// contact corrections and never sleeps (#10203).
    fn resist_rolling(&mut self, dt: f64) {
        let deceleration = ROLLING_RESISTANCE * self.world.gravity.length();
        if deceleration <= 0.0 {
            return;
        }
        let mut touching: BTreeMap<DynamicsBodyId, (Vector, f64)> = BTreeMap::new();
        for body in self.world.islands.active_bodies() {
            for &part in self.world.bodies[body].colliders() {
                let collider = &self.world.colliders[part];
                let round = rolling_radius(collider.shape());
                let (Some(id), Some(radius)) = (dynamic_id(collider.user_data), round) else {
                    continue;
                };
                for pair in (self.world.contact_pairs_with(part))
                    .filter(|pair| pair.has_any_active_contact())
                {
                    let manifolds = pair.solver_manifolds();
                    let Some(manifold) = (manifolds.iter())
                        .find(|manifold| !manifold.data.solver_contacts.is_empty())
                    else {
                        continue;
                    };
                    // Of several shapes of one body it rolls on the widest.
                    let found = (manifold.data.normal, radius);
                    let rolls_on = touching.entry(id).or_insert(found);
                    if radius > rolls_on.1 {
                        *rolls_on = found;
                    }
                }
            }
        }
        for (id, (normal, radius)) in touching {
            let Some(&handle) = self.bodies.get(&id) else {
                continue;
            };
            let body = &mut self.world.bodies[handle];
            if body.is_sleeping() {
                continue;
            }
            let Some(normal) = normal.try_normalize() else {
                continue;
            };
            let locks = body.locked_axes();
            let locked = [
                locks.contains(LockedAxes::ROTATION_LOCKED_X),
                locks.contains(LockedAxes::ROTATION_LOCKED_Y),
                locks.contains(LockedAxes::ROTATION_LOCKED_Z),
            ];
            let spin = body.angvel();
            let resisted = resisted_spin(spin, normal, deceleration * dt / radius, locked);
            if resisted != spin {
                body.set_angvel(resisted, false);
            }
        }
    }

    pub(crate) fn handle(&self, id: DynamicsBodyId) -> Result<RigidBodyHandle, DynamicsError> {
        self.bodies
            .get(&id)
            .copied()
            .ok_or(DynamicsError::UnknownBody { body: id })
    }

    fn tethers_attached_to(&self, id: DynamicsBodyId) -> Vec<u64> {
        self.tethers
            .values()
            .filter(|tether| {
                tether.definition.first.body() == Some(id)
                    || tether.definition.second.body() == Some(id)
            })
            .map(|tether| tether.definition.id)
            .collect()
    }
}

/// Rapier's builder has no sleep thresholds, so they go on the inserted body.
/// A default body is left untouched. Rapier lets a body sleep once its
/// farthest point moves slower than twice its threshold, so the threshold is
/// half the speed.
pub(crate) fn apply_sleep(body: &mut RigidBody, sleep: DynamicsSleep) {
    let activation = body.activation_mut();
    activation.normalized_linear_threshold = if sleep.linear_speed > 0.0 {
        sleep.linear_speed / 2.0
    } else {
        RigidBodyActivation::default_normalized_linear_threshold()
    };
    activation.time_until_sleep = if sleep.seconds > 0.0 {
        sleep.seconds
    } else {
        RigidBodyActivation::default_time_until_sleep()
    };
}

/// The rigid body `body` asks for, without its shape or mass.
pub(crate) fn rigid_builder(body: &DynamicsBodyInput) -> RigidBodyBuilder {
    RigidBodyBuilder::dynamic()
        .translation(vector(body.translation))
        .rotation(vector3(body.rotation))
        // A locked axis cannot carry initial velocity.
        .linvel(mask_locked_axes(
            body.linear_velocity,
            body.locked_translation_axes,
        ))
        .angvel(mask_locked_axes(
            body.angular_velocity,
            body.locked_rotation_axes,
        ))
        .enabled_translations(
            !body.locked_translation_axes[0],
            !body.locked_translation_axes[1],
            !body.locked_translation_axes[2],
        )
        .enabled_rotations(
            !body.locked_rotation_axes[0],
            !body.locked_rotation_axes[1],
            !body.locked_rotation_axes[2],
        )
        .linear_damping(body.linear_damping)
        .angular_damping(body.angular_damping)
        .gravity_scale(body.gravity_scale)
        .ccd_enabled(body.continuous_collision)
        .sleeping(body.sleeping)
        .enabled(body.enabled)
        .user_data(body_data(body.id))
}

/// What `body` says of its contacts, given to a collider of it.
pub(crate) fn contact_material(
    collider: ColliderBuilder,
    body: &DynamicsBodyInput,
) -> ColliderBuilder {
    collider
        .friction(body.friction)
        .restitution(body.restitution)
        .collision_groups(collision_groups(body.collision_groups, body.collision_mask))
        .user_data(body_data(body.id))
}

pub(crate) fn collision_groups(groups: u32, mask: u32) -> InteractionGroups {
    InteractionGroups::new(
        Group::from_bits_retain(groups),
        Group::from_bits_retain(mask),
        InteractionTestMode::And,
    )
}

/// The user data a body and its collider carry; `dynamic_id` reads it.
fn body_data(id: DynamicsBodyId) -> u128 {
    u128::from(id.0) + 1
}

/// Admits a trusted body. It refuses only what would put a NaN or infinity
/// into Rapier's state, which spreads through contact friction and joints to
/// the bodies it touches: a pose, velocity, mass, damping, gravity scale,
/// shape size or mass property that is not finite, and a zero rotation or
/// principal inertia frame (each normalizes to NaN). It normalizes a non-zero
/// rotation, and returns the first other documented rule the body breaks,
/// going on with a negative mass, damping, inertia, friction or restitution (or a NaN
/// friction or restitution) as zero, a negative shape size as its magnitude
/// (a zero size is a point or segment Rapier holds), and a principal inertia
/// frame normalized.
pub(crate) fn admit_body(body: &mut DynamicsBodyInput) -> Result<DynamicsPerceived, DynamicsError> {
    let refused = DynamicsError::InvalidBody { body: body.id };
    let finite = body
        .translation
        .into_iter()
        .chain(body.linear_velocity)
        .chain(body.angular_velocity)
        .chain([
            body.mass,
            body.linear_damping,
            body.angular_damping,
            body.gravity_scale,
        ])
        .all(f64::is_finite);
    let rotation = unit_rotation(body.rotation).ok_or(refused.clone())?;
    if !finite {
        return Err(refused);
    }
    let mass_frame = match body.mass_properties {
        Some(properties) => Some(
            unit_rotation(properties.principal_inertia_local_frame)
                .filter(|_| {
                    properties
                        .center_of_mass
                        .into_iter()
                        .chain(properties.principal_inertia)
                        .all(f64::is_finite)
                })
                .ok_or(refused.clone())?,
        ),
        None => None,
    };
    let shape = body.shape.admit().map_err(|()| refused)?;
    body.rotation = rotation;
    let perceived = shape
        || body.mass <= 0.0
        || body.linear_damping < 0.0
        || body.angular_damping < 0.0
        || !(body.friction.is_finite() && body.friction >= 0.0)
        || !(body.restitution.is_finite() && body.restitution >= 0.0)
        || body.mass_properties.is_some_and(|properties| {
            !properties
                .principal_inertia
                .into_iter()
                .all(|value| value > 0.0)
                || (norm_squared(properties.principal_inertia_local_frame) - 1.0).abs()
                    > MASS_PROPERTIES_FRAME_NORMALIZATION_TOLERANCE
        });
    body.mass = body.mass.max(0.0);
    // Rapier damps by `v / (1 + dt * damping)`: a negative damping can
    // divide by zero.
    body.linear_damping = body.linear_damping.max(0.0);
    body.angular_damping = body.angular_damping.max(0.0);
    body.friction = body.friction.max(0.0);
    body.restitution = body.restitution.max(0.0);
    if let (Some(properties), Some(frame)) = (body.mass_properties.as_mut(), mass_frame) {
        properties.principal_inertia = properties.principal_inertia.map(|value| value.max(0.0));
        properties.principal_inertia_local_frame = frame;
    }
    Ok(perceived.then_some("body"))
}

/// The documented rule a trusted request broke and went on past, named for
/// the warning its caller publishes; `None` when it broke none.
pub type DynamicsPerceived = Option<&'static str>;

/// The unit quaternion of a finite, non-zero one. Rapier and glam turn a
/// zero or non-finite rotation into NaN poses.
pub(crate) fn unit_rotation(value: [f64; 4]) -> Option<[f64; 4]> {
    let length = norm_squared(value).sqrt();
    (length.is_finite() && length > 0.0).then(|| value.map(|component| component / length))
}

fn norm_squared(value: [f64; 4]) -> f64 {
    value.into_iter().map(|value| value * value).sum()
}

/// `spin` with its rolling part (about axes along a contact of unit `normal`)
/// slowed by `loss` rad/s, and with the body's `locked` world rotation axes
/// kept still: on a sloped contact, slowing only the rolling part would
/// otherwise leave a component along a locked axis.
fn resisted_spin(spin: Vector, normal: Vector, loss: f64, locked: [bool; 3]) -> Vector {
    let about_normal = normal * spin.dot(normal);
    let rolling = spin - about_normal;
    let speed = rolling.length();
    if speed <= 0.0 {
        return spin;
    }
    let slowed = about_normal + rolling * ((speed - loss).max(0.0) / speed);
    mask_locked_axes(slowed.to_array(), locked)
}

pub(crate) fn mask_locked_axes(value: [f64; 3], locked_axes: [bool; 3]) -> Vector {
    Vector::new(
        if locked_axes[0] { 0.0 } else { value[0] },
        if locked_axes[1] { 0.0 } else { value[1] },
        if locked_axes[2] { 0.0 } else { value[2] },
    )
}

fn shape_key(shape: &SharedShape) -> usize {
    Arc::as_ptr(&shape.0).cast::<()>() as usize
}

/// A body the water acts on.
#[derive(Debug, Clone, Copy, Default)]
struct Floating {
    readout: DynamicsWaterReadout,
    /// Its own plane, ahead of the world's.
    local: Option<DynamicsWaterPlane>,
    /// Where the moving water at its footing was last found at rest.
    rests: [Option<[f64; 2]>; 4],
    /// What it floats in through this step, and the moving water at its
    /// footing as the step began, where that is known: none over dry ground.
    water: Option<Water>,
    over: Option<Option<LocalWater>>,
    /// Seconds into the call to step at which that was, less than 0 before it.
    read_at: f64,
    /// While it sleeps, what the water carries it with. It stays on the body.
    held: Option<WaterLoad>,
    /// Where it was as it last moved, and whether it has kept to that.
    place: Option<Pose>,
    stays: bool,
}

impl Floating {
    /// Whether a body at `pose` moves, however slowly.
    fn strays(&mut self, pose: &Pose) -> bool {
        let stays = self.place.is_some_and(|place| {
            let turned = (place.rotation.inverse() * pose.rotation).to_scaled_axis();
            (pose.translation - place.translation).length() < STAYS_WITHIN
                && turned.length() < STAYS_TURNED_WITHIN
        });
        if !stays {
            self.place = Some(*pose);
        }
        self.stays = stays;
        !stays
    }
}

/// A body in the water may fall asleep once it has stayed within this of one
/// place for as long as Rapier wants it still, in metres and radians. Rapier's
/// own speeds would stop one that still drifts, or comes to its draught slowly.
const STAYS_WITHIN: f64 = 0.002;
const STAYS_TURNED_WITHIN: f64 = 0.004;

/// What gets on by less than this share of one of the water's cells in a step
/// reads the water in every other step.
const GETS_ON_WITHIN: f64 = 0.125;

/// In every which call to step the water of a body that sleeps is looked at,
/// and where it says how it slopes that of one that keeps to its place.
const LOOK_AGAIN_STEPS: u64 = 8;

/// The water a body is in.
#[derive(Debug, Clone, Copy)]
enum Water {
    Flat(DynamicsWaterPlane),
    /// Moving water, by its index.
    Moving(usize, DynamicsFluid),
}

/// The torque that turned a body's spin by `change` in `dt` seconds, through
/// its inertia in its principal frame.
fn turning_torque(body: &RigidBody, change: Vector, dt: f64) -> Vector {
    let mass = &body.mass_properties().local_mprops;
    let frame = *body.rotation() * mass.principal_inertia_local_frame;
    frame * ((frame.inverse() * change) * mass.principal_inertia()) / dt
}

/// The load on a body that floats by its shape, with its centre of mass at
/// `com`: `part` of its `volume` under `surface`, in water moving at `flow`.
fn afloat(
    body: &RigidBody,
    com: Vector,
    gravity: Vector,
    (part, volume): (Submerged, f64),
    (surface, flow): (WaterSurface, Vector),
    fluid: DynamicsFluid,
    dt: f64,
) -> WaterLoad {
    let fraction = (part.volume / volume).min(1.0);
    if fraction <= 0.0 {
        return WaterLoad::default();
    }
    let buoyancy = surface.lift(gravity) * (fluid.density * part.volume);
    let lost = |rate: f64| (-rate * fraction * dt).exp() - 1.0;
    // Drag slows what the substep would end with but for it, so a body whose
    // weight and load the water carries has none.
    let falling = gravity * body.gravity_scale() + (buoyancy + body.user_force()) / body.mass();
    let past = body.linvel() + falling * dt - flow;
    let moment = (part.centroid - com).cross(buoyancy);
    WaterLoad {
        fraction,
        depth: surface.offset - surface.normal.dot(com),
        buoyancy,
        drag: past * (lost(fluid.linear_drag) * body.mass() / dt),
        torque: moment + turning_torque(body, body.angvel() * lost(fluid.angular_drag), dt),
    }
}

/// The plane of moving water under a small body at `centre` that reaches
/// `reach` along x and z, and how the water there moves: the best fit to the
/// water at the four Gauss points of the rectangle it covers. At a shore,
/// where some of them are dry, the water that is there, level.
fn footing(
    centre: Vector,
    reach: [f64; 2],
    mut water: impl FnMut([f64; 3], f64, usize) -> Option<DynamicsWave>,
) -> Option<LocalWater> {
    let across = reach.map(|reach| reach / 3.0_f64.sqrt());
    let span = 2.0 * reach[0].min(reach[1]);
    let side = |corner: usize, bit: usize| if corner & bit == 0 { -1.0 } else { 1.0 };
    let waves: [Option<DynamicsWave>; 4] = std::array::from_fn(|corner| {
        let place = [
            centre.x + side(corner, 1) * across[0],
            centre.y,
            centre.z + side(corner, 2) * across[1],
        ];
        water(place, span, corner)
    });
    let found = waves.iter().flatten().count();
    if found == 0 {
        return None;
    }
    let mean = |value: &dyn Fn(&DynamicsWave) -> f64| {
        waves.iter().flatten().map(value).sum::<f64>() / found as f64
    };
    let height = mean(&|wave| wave.surface);
    let speed = mean(&|wave| wave.surface_speed);
    let velocity = std::array::from_fn(|axis| mean(&|wave| wave.velocity[axis]));
    let slope = |bit: usize, across: f64| {
        if found < 4 || across <= 0.0 {
            return 0.0;
        }
        waves
            .iter()
            .flatten()
            .enumerate()
            .map(|(corner, wave)| side(corner, bit) * wave.surface)
            .sum::<f64>()
            / (4.0 * across)
    };
    let slope = [slope(1, across[0]), slope(2, across[1])];
    let point = Vector::new(centre.x, height, centre.z);
    Some(LocalWater {
        surface: WaterSurface::sloping(point, slope),
        speed,
        velocity: vector(velocity),
    })
}

pub(crate) fn vector(value: [f64; 3]) -> Vector {
    Vector::new(value[0], value[1], value[2])
}

fn vector3(value: [f64; 4]) -> Vector {
    let rotation = rotation(value);
    rotation.to_scaled_axis()
}

pub(crate) fn rotation(value: [f64; 4]) -> Rotation {
    Rotation::from_xyzw(value[0], value[1], value[2], value[3])
}

pub(crate) fn dynamic_id(user_data: u128) -> Option<DynamicsBodyId> {
    (user_data != 0 && soft_id(user_data).is_none()).then(|| DynamicsBodyId((user_data - 1) as u64))
}

/// The static colliders in the world, held so a rebind changes only what
/// differs. While it follows one projection, it asks only of the chunks that
/// changed since its own last bind.
#[derive(Default)]
struct Environment {
    chunks: BTreeMap<ChunkCoord, BoundChunk>,
    /// Of which state of a projection they are.
    chunks_state: State,
    /// Where every chunk's shapes sit.
    chunks_at: Vector,
    static_meshes: BoundShapes,
    /// Of which state those are, and where they sit.
    meshes_are: (State, Vector),
    /// How many colliders all of it is.
    colliders: usize,
    /// The chunks' boxes, for the solver's contacts with them.
    boxes: Arc<RwLock<SceneBoxes>>,
    /// Their reconstructed surfaces, for the same.
    ground: Arc<RwLock<SmoothGround>>,
}

/// A chunk's collider as it was bound, and the world's collider for each of
/// its shapes.
struct BoundChunk {
    collider: ChunkCollider,
    shapes: BoundShapes,
}

/// Shapes in the world, in the projection's order. Which collider goes first
/// decides which handles are used again, and so the order the solver works in:
/// it must not come from where the shapes are in memory.
type BoundShapes = Vec<(SharedShape, Vector, ColliderHandle)>;

/// The world's colliders for `shapes` at `at` (plus each shape's local offset):
/// those `previous` has, and new ones for the rest. Those left over go to
/// `removed`.
fn bind_shapes(
    world: &mut PhysicsWorld,
    previous: BoundShapes,
    shapes: impl Iterator<Item = (SharedShape, Vector)>,
    at: Vector,
    still: &mut StillContacts,
    receipt: &mut DynamicsEnvironmentReceipt,
    removed: &mut Vec<ColliderHandle>,
) -> BoundShapes {
    let mut held: BTreeMap<_, _> = previous
        .iter()
        .map(|(shape, _, collider)| (shape_key(shape), *collider))
        .collect();
    let mut seen = BTreeSet::new();
    let mut bound = BoundShapes::new();
    for (shape, offset) in shapes {
        let key = shape_key(&shape);
        if !seen.insert(key) {
            continue;
        }
        let collider = if let Some(collider) = held.remove(&key) {
            collider
        } else {
            receipt.inserted += 1;
            let collider = world.insert_collider(
                ColliderBuilder::new(shape.clone())
                    .translation(at + offset)
                    // Fixed terrain contributes no dynamic mass. Avoid
                    // walking every voxel child to derive its inertia.
                    .mass_properties(MassProperties::default())
                    .collision_groups(InteractionGroups::all())
                    .user_data(0),
                None,
            );
            still.place(collider);
            collider
        };
        bound.push((shape, offset, collider));
    }
    if place(world, &bound, at) {
        still.forget();
    }
    let left = previous
        .iter()
        .filter(|(shape, _, _)| held.contains_key(&shape_key(shape)));
    removed.extend(left.map(|(_, _, collider)| *collider));
    bound
}

/// Move the colliders of `shapes` that are elsewhere to `at` plus their local
/// offset. Returns whether any was.
fn place(world: &mut PhysicsWorld, shapes: &BoundShapes, at: Vector) -> bool {
    let mut moved = false;
    for (_, offset, handle) in shapes {
        let target = at + *offset;
        // Asked first: reaching for one to write marks it changed.
        let elsewhere = world
            .colliders
            .get(*handle)
            .is_some_and(|collider| collider.translation() != target);
        if elsewhere {
            moved = true;
            if let Some(collider) = world.colliders.get_mut(*handle) {
                collider.set_translation(target);
            }
        }
    }
    moved
}

impl ChunkCollider {
    /// Whether both hold the very same shapes.
    fn shares_shapes(&self, other: &Self) -> bool {
        let cubes = match (&self.cubes, &other.cubes) {
            (Some(own), Some(other)) => crate::ChunkCubes::ptr_eq(own, other),
            (own, other) => own.is_none() && other.is_none(),
        };
        cubes
            && match (&self.surface, &other.surface) {
                (Some(own), Some(other)) => Arc::ptr_eq(&own.parts, &other.parts),
                (own, other) => own.is_none() && other.is_none(),
            }
    }

    fn shared_shapes(&self) -> impl Iterator<Item = (SharedShape, Vector)> + '_ {
        self.cubes
            .iter()
            .map(crate::ChunkCubes::shared_shape)
            .chain(
                self.surfaces()
                    .iter()
                    .map(|part| (SharedShape(part.shape.clone()), Vector::ZERO)),
            )
    }
}

/// A capsule a test walks kinematically through hanging things.
#[cfg(test)]
pub(crate) mod walking {
    use super::*;

    /// Walking pace, metres per second.
    pub(crate) const WALK: f64 = 1.5;
    pub(crate) const RADIUS: f64 = 0.3;
    const TICK: f64 = 1.0 / 60.0;

    pub(crate) fn capsule(id: u64, at: [f64; 3], half_height: f64) -> DynamicsBodyInput {
        DynamicsBodyInput {
            id: DynamicsBodyId(id),
            translation: at,
            rotation: [0.0, 0.0, 0.0, 1.0],
            shape: DynamicsShape::CapsuleY {
                half_height,
                radius: RADIUS,
            },
            mass: 80.0,
            mass_properties: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [false; 3],
            locked_rotation_axes: [false; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 0.0,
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

    /// Walk body `id` from where it is along unit `direction` at
    /// [`WALK`] for `ticks` steps, placing it kinematically each step, and
    /// call `each` with the solver and its centre after every step. Returns
    /// its last placement.
    pub(crate) fn walk(
        solver: &mut DynamicsSolver,
        id: u64,
        direction: [f64; 3],
        ticks: usize,
        mut each: impl FnMut(&DynamicsSolver, [f64; 3]),
    ) -> [f64; 3] {
        let mut placement = solver.body(DynamicsBodyId(id)).unwrap().translation;
        for _ in 0..ticks {
            placement = [0, 1, 2].map(|axis| placement[axis] + direction[axis] * WALK * TICK);
            solver
                .set_body_kinematic(DynamicsBodyId(id), Some((placement, [0.0, 0.0, 0.0, 1.0])))
                .unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            let centre = solver.body(DynamicsBodyId(id)).unwrap().translation;
            each(solver, centre);
        }
        placement
    }

    /// Distance from `point` to the axis of an upright capsule at `centre`.
    pub(crate) fn to_axis(point: [f64; 3], centre: [f64; 3], half_height: f64) -> f64 {
        let y = point[1].clamp(centre[1] - half_height, centre[1] + half_height);
        ((point[0] - centre[0]).powi(2) + (point[1] - y).powi(2) + (point[2] - centre[2]).powi(2))
            .sqrt()
    }
}

#[cfg(test)]
mod tests {
    use core_space::{ChunkCoord, ChunkDims, GridId, LocalVoxelCoord, VoxelGridSpec};
    use core_voxel::VoxelValue;
    use svc_spatial::VoxelWorld;
    use svc_volume::VoxelChunk;

    use super::*;
    use crate::DynamicsTetherEndpoint;

    const TICK: f64 = 1.0 / 60.0;
    const GRAVITY: [f64; 3] = [0.0, -9.81, 0.0];

    fn body() -> DynamicsBodyInput {
        DynamicsBodyInput {
            id: DynamicsBodyId(1),
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            shape: DynamicsShape::Sphere { radius: 0.5 },
            mass: 1.0,
            mass_properties: None,
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            locked_translation_axes: [false; 3],
            locked_rotation_axes: [false; 3],
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 0.0,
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

    #[test]
    fn a_contact_says_where_and_how_fast_the_two_slide() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        let slab = DynamicsBodyInput {
            shape: DynamicsShape::Cuboid {
                half_extents: [20.0, 0.5, 20.0],
            },
            mass: 1e6,
            translation: [0.0, -0.5, 0.0],
            ..body()
        };
        let (sliding, ball) = (DynamicsBodyId(2), DynamicsBodyId(3));
        let block = DynamicsBodyInput {
            id: sliding,
            shape: DynamicsShape::Cuboid {
                half_extents: [0.25; 3],
            },
            translation: [2.0, 0.25, 0.0],
            linear_velocity: [3.0, 0.0, 0.0],
            gravity_scale: 1.0,
            ..body()
        };
        // Rolls without sliding: its lowest point stands still.
        let rolling = DynamicsBodyInput {
            id: ball,
            translation: [2.0, 0.5, 5.0],
            linear_velocity: [3.0, 0.0, 0.0],
            angular_velocity: [0.0, 0.0, -6.0],
            gravity_scale: 1.0,
            ..body()
        };
        for input in [slab, block, rolling] {
            solver.insert_body(input).unwrap();
        }
        for _ in 0..3 {
            solver.step(TICK, 1, &[]).unwrap();
        }
        let of = |id| {
            let mut contacts = solver.contacts().iter();
            let contact = contacts
                .find(|contact| contact.first == id || contact.second == Some(id))
                .unwrap();
            let speed = contact.slip.iter().map(|part| part * part).sum::<f64>();
            (contact.point, speed.sqrt(), contact.pace)
        };
        let ([x, y, _], slip, pace) = of(sliding);
        assert!(y.abs() < 0.05 && (x - 2.1).abs() < 0.3, "{x} {y}");
        assert!((slip - 2.8).abs() < 0.2, "{slip}");
        assert!((pace - 2.8).abs() < 0.2, "{pace}");
        let (_, slip, pace) = of(ball);
        assert!(slip < 0.2, "{slip}");
        assert!((pace - 3.0).abs() < 0.2, "{pace}");

        for contact in solver.contacts() {
            let of = |id: DynamicsBodyId| if id.0 == 1 { 1e6 } else { 1.0 };
            let second = contact.second.expect("all of these are bodies");
            assert_eq!(contact.masses, [of(contact.first), of(second)]);
        }
        assert_eq!(solver.body_volume(sliding), Some(0.125));
    }

    #[test]
    fn wind_pushes_a_plate_face_on_and_stops_when_cleared() {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let plate = DynamicsShape::Cuboid {
            half_extents: [0.5, 0.5, 0.01],
        };
        solver
            .insert_body(DynamicsBodyInput {
                shape: plate.clone(),
                ..body()
            })
            .unwrap();
        solver
            .insert_body(DynamicsBodyInput {
                id: DynamicsBodyId(2),
                translation: [5.0, 0.0, 0.0],
                // Edge-on to the wind.
                rotation: [
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
                shape: plate,
                ..body()
            })
            .unwrap();
        let wind = DynamicsWind {
            wind: [0.0, 0.0, 10.0],
            drag: 0.6,
        };
        for id in [1, 2] {
            solver
                .set_body_wind(DynamicsBodyId(id), Some(wind))
                .unwrap();
        }
        // A non-finite wind is refused and leaves the body's wind as it was.
        assert!(solver
            .set_body_wind(
                DynamicsBodyId(1),
                Some(DynamicsWind {
                    drag: f64::NAN,
                    ..wind
                })
            )
            .is_err());
        // A negative drag counts as zero (edge-on, body 2 feels none anyway).
        assert_eq!(
            solver.set_body_wind(DynamicsBodyId(2), Some(DynamicsWind { drag: -1.0, ..wind })),
            Ok(Some("wind"))
        );
        solver.step(TICK, 1, &[]).unwrap();
        // 0.6 × 1 m² × 10² on 1 kg for a tick.
        let face_on = solver.body(DynamicsBodyId(1)).unwrap().linear_velocity;
        assert!((face_on[2] - 60.0 * TICK).abs() < 0.02, "{face_on:?}");
        let edge_on = solver.body(DynamicsBodyId(2)).unwrap().linear_velocity;
        assert!(edge_on.iter().all(|v| v.abs() < 1e-9), "{edge_on:?}");
        // Moving with the air, it feels less.
        solver.step(TICK, 30, &[]).unwrap();
        let carried = solver.body(DynamicsBodyId(1)).unwrap().linear_velocity[2];
        assert!(carried < 10.0 && carried > 3.0, "{carried}");
        solver.set_body_wind(DynamicsBodyId(1), None).unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let coasting = solver.body(DynamicsBodyId(1)).unwrap().linear_velocity[2];
        assert!((coasting - carried).abs() < 1e-9);
    }

    /// A kinematic body reaches its placement by the end of a step at an
    /// even pace, stays put without one, is pushed by nothing and keeps the
    /// velocity it moved with when released.
    #[test]
    fn a_kinematic_body_moves_as_placed_and_nothing_pushes_it() {
        // Gravity acts on it, once it is simulated.
        let capsule = |half_height| DynamicsBodyInput {
            gravity_scale: 1.0,
            ..walking::capsule(1, [0.0; 3], half_height)
        };
        let mut solver = DynamicsSolver::new(GRAVITY);
        let walker = DynamicsBodyId(1);
        solver.insert_body(capsule(0.6)).unwrap();
        let identity = [0.0, 0.0, 0.0, 1.0];
        // Over three steps in one call: the velocity of its last substep is
        // the whole move over the whole time, so it moved at an even pace.
        solver
            .set_body_kinematic(walker, Some(([0.3, 0.0, 0.0], identity)))
            .unwrap();
        assert!(solver.body_is_kinematic(walker));
        solver.step(TICK, 3, &[]).unwrap();
        let moved = solver.body(walker).unwrap();
        assert!((moved.translation[0] - 0.3).abs() < 1e-12, "{moved:?}");
        assert!((moved.linear_velocity[0] - 0.3 / (3.0 * TICK)).abs() < 1e-9);
        // No new placement: it stays where it is, and gravity does not move it.
        solver.step(TICK, 1, &[]).unwrap();
        let still = solver.body(walker).unwrap();
        assert_eq!(still.translation, moved.translation);
        assert_eq!(still.linear_velocity, [0.0; 3]);

        // A heavy ball thrown at it bounces off; actions on it do nothing.
        solver
            .insert_body(DynamicsBodyInput {
                id: DynamicsBodyId(2),
                translation: [2.0, 0.0, 0.0],
                linear_velocity: [-6.0, 0.0, 0.0],
                mass: 500.0,
                ..body()
            })
            .unwrap();
        let shove = DynamicsAction {
            body: walker,
            force: [1000.0, 0.0, 0.0],
            torque: [0.0, 1000.0, 0.0],
            impulse: [100.0, 0.0, 0.0],
            torque_impulse: [0.0, 100.0, 0.0],
            wake: true,
        };
        for _ in 0..30 {
            solver.step(TICK, 1, &[shove]).unwrap();
        }
        let hit = solver.body(walker).unwrap();
        assert_eq!(hit.translation, still.translation);
        assert_eq!(hit.rotation, still.rotation);
        // The ball stopped against it rather than passing into it.
        let ball = solver.body(DynamicsBodyId(2)).unwrap();
        assert!(ball.translation[0] > 0.3 + 0.3 + 0.5 - 0.02, "{ball:?}");
        assert!(ball.linear_velocity[0] > -0.1, "{ball:?}");
        solver.remove_body(DynamicsBodyId(2));

        // A placement given before a rebase moves with the world.
        solver
            .set_body_kinematic(walker, Some(([0.4, 0.0, 0.0], identity)))
            .unwrap();
        solver.translate([10.0, 0.0, 0.0]);
        solver.step(TICK, 1, &[]).unwrap();
        let rebased = solver.body(walker).unwrap();
        assert!((rebased.translation[0] - 10.4).abs() < 1e-9, "{rebased:?}");
        assert!((rebased.linear_velocity[0] - 0.1 / TICK).abs() < 1e-6);

        // Replacing its shape keeps it kinematic, with its placement.
        solver
            .set_body_kinematic(walker, Some(([10.5, 0.0, 0.0], identity)))
            .unwrap();
        solver
            .replace_body(DynamicsBodyInput {
                translation: rebased.translation,
                ..capsule(0.8)
            })
            .unwrap();
        assert!(solver.body_is_kinematic(walker));
        solver.step(TICK, 1, &[]).unwrap();
        assert!((solver.body(walker).unwrap().translation[0] - 10.5).abs() < 1e-9);

        // A reset teleports it and it stays kinematic.
        solver
            .set_body_motion(
                walker,
                [20.0, 0.0, 0.0],
                identity,
                [0.0; 3],
                [0.0; 3],
                false,
            )
            .unwrap();
        assert!(solver.body_is_kinematic(walker));
        solver
            .set_body_kinematic(walker, Some(([20.1, 0.0, 0.0], identity)))
            .unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        assert!((solver.body(walker).unwrap().translation[0] - 20.1).abs() < 1e-9);

        // Released, it keeps the velocity it moved with and falls.
        solver.set_body_kinematic(walker, None).unwrap();
        assert!(!solver.body_is_kinematic(walker));
        solver.set_body_kinematic(walker, None).unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let released = solver.body(walker).unwrap();
        assert!(
            (released.linear_velocity[0] - 0.1 / TICK).abs() < 1e-6,
            "{released:?}"
        );
        assert!(released.linear_velocity[1] < 0.0, "{released:?}");
    }

    /// A kinematic capsule walking into a sleeping body wakes and pushes it.
    #[test]
    fn a_walking_kinematic_body_wakes_what_it_meets() {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        solver
            .insert_body(DynamicsBodyInput {
                translation: [1.0, 0.0, 0.0],
                sleeping: true,
                ..body()
            })
            .unwrap();
        solver
            .insert_body(walking::capsule(2, [-0.5, 0.0, 0.0], 0.6))
            .unwrap();
        assert!(solver.body(DynamicsBodyId(1)).unwrap().sleeping);
        walking::walk(&mut solver, 2, [1.0, 0.0, 0.0], 60, |_, _| ());
        let pushed = solver.body(DynamicsBodyId(1)).unwrap();
        assert!(!pushed.sleeping);
        assert!(pushed.translation[0] > 1.5, "{pushed:?}");
    }

    fn explicit_body() -> DynamicsBodyInput {
        let mut body = body();
        body.mass = 2.0;
        body.mass_properties = Some(DynamicsMassProperties {
            center_of_mass: [0.2, -0.1, 0.0],
            principal_inertia: [1.0, 2.0, 4.0],
            principal_inertia_local_frame: [0.0, 0.0, 0.0, 1.0],
        });
        body
    }

    fn tether() -> DynamicsTether {
        DynamicsTether {
            id: 7,
            first: DynamicsTetherEndpoint::Fixed([0.0; 3]),
            second: DynamicsTetherEndpoint::Body {
                body: DynamicsBodyId(1),
                local_anchor: [0.0; 3],
            },
            maximum_length: 3.0,
            target_length: 3.0,
            reel_speed: 0.25,
            contacts_enabled: true,
        }
    }

    fn solver(gravity: [f64; 3], bodies: &[DynamicsBodyInput]) -> DynamicsSolver {
        let mut solver = DynamicsSolver::new(gravity);
        for body in bodies {
            solver.insert_body(body.clone()).unwrap();
        }
        solver
    }

    fn output(solver: &DynamicsSolver, id: u64) -> DynamicsBodyOutput {
        solver.body(DynamicsBodyId(id)).unwrap()
    }

    fn spec() -> VoxelGridSpec {
        VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(8).unwrap()).unwrap()
    }

    /// A one-voxel-thick floor at y = -1..0 across each listed chunk column.
    fn floor_world(columns: &[i64]) -> VoxelWorld {
        let mut world = VoxelWorld::new(spec());
        for &column in columns {
            let mut chunk = VoxelChunk::from_spec(&spec());
            for x in 0..8 {
                for z in 0..8 {
                    chunk
                        .set(LocalVoxelCoord::new(x, 7, z), VoxelValue::solid_raw(1))
                        .unwrap();
                }
            }
            world.insert(ChunkCoord::new(column, -1, 0), chunk);
        }
        world
    }

    fn settle(solver: &mut DynamicsSolver, ticks: usize) {
        for _ in 0..ticks {
            solver.step(TICK, 1, &[]).unwrap();
        }
    }

    #[test]
    fn anchor_response_matches_off_center_impulse_with_rotated_inertia_and_locks() {
        for locked in [false, true] {
            let mut body = explicit_body();
            body.rotation = [0.0, 0.0, (0.3_f64).sin(), (0.3_f64).cos()];
            body.locked_translation_axes = [locked, false, false];
            body.locked_rotation_axes = [false, locked, false];
            let mut solver = solver([0.0; 3], &[body.clone()]);
            let anchor = solver.observe_anchor(body.id, [0.7, 0.4, -0.3]).unwrap();
            let lever = vector(anchor.point) - vector(anchor.center_of_mass);
            let impulse = Vector::new(0.2, -0.1, 0.3);
            let expected = vector(anchor.response[0]) * impulse.x
                + vector(anchor.response[1]) * impulse.y
                + vector(anchor.response[2]) * impulse.z;
            let mut action = DynamicsAction::impulse(body.id, impulse.to_array());
            action.torque_impulse = lever.cross(impulse).to_array();
            solver.step(TICK, 1, &[action]).unwrap();
            let after = output(&solver, 1);
            let actual =
                vector(after.linear_velocity) + vector(after.angular_velocity).cross(lever);
            assert!(
                (actual - expected).length() < 0.0001,
                "{actual:?} vs {expected:?}"
            );
        }
    }

    #[test]
    fn hanging_mass_keeps_one_catch_and_reports_its_weight() {
        let mut body = body();
        body.translation = [0.0, -3.0, 0.0];
        body.gravity_scale = 1.0;
        let mut solver = solver(GRAVITY, &[body]);
        solver.set_tether(tether()).unwrap();
        for tick in 0..60 {
            solver.step(TICK, 1, &[]).unwrap();
            let readout = solver.tether_readouts()[0];
            assert!(readout.taut);
            assert_eq!(readout.caught, tick == 0);
            assert!((readout.distance - 3.0).abs() < 0.001);
            assert!((readout.force_proxy - 9.81).abs() < 0.005, "{readout:?}");
        }
    }

    #[test]
    fn two_roped_bodies_exchange_momentum_deterministically() {
        let mut first = body();
        first.translation = [-1.5, 0.0, 0.0];
        first.linear_velocity = [-3.0, 0.0, 0.0];
        let mut second = first.clone();
        second.id = DynamicsBodyId(2);
        second.translation = [1.5, 0.0, 0.0];
        second.linear_velocity = [3.0, 0.0, 0.0];
        let mut rope = tether();
        rope.first = DynamicsTetherEndpoint::Body {
            body: first.id,
            local_anchor: [0.5, 0.0, 0.0],
        };
        rope.second = DynamicsTetherEndpoint::Body {
            body: second.id,
            local_anchor: [-0.5, 0.0, 0.0],
        };
        rope.maximum_length = 2.0;
        rope.target_length = 2.0;
        let run = || {
            let mut solver = solver([0.0; 3], &[first.clone(), second.clone()]);
            solver.set_tether(rope).unwrap();
            solver.step(TICK, 1, &[]).unwrap();
            (
                output(&solver, 1),
                output(&solver, 2),
                solver.tether_readouts()[0],
            )
        };
        let (a, b, readout) = run();
        assert_eq!((a, b, readout), run());
        assert!((a.linear_velocity[0] + b.linear_velocity[0]).abs() < 1e-9);
        assert!((readout.first[0] - a.translation[0] - 0.5).abs() < 1e-9);
        assert!(readout.distance < 2.01);
        assert!([a, b]
            .iter()
            .all(|body| body.linear_velocity[0].abs() < 0.01));
    }

    #[test]
    fn slack_catch_swing_and_release_do_not_create_energy() {
        let mut body = body();
        body.translation = [1.0, -1.0, 0.0];
        body.linear_velocity = [8.0, -15.0, 0.0];
        body.gravity_scale = 1.0;
        body.continuous_collision = true;
        let initial_energy =
            0.5 * vector(body.linear_velocity).length_squared() + 9.81 * body.translation[1];
        let mut solver = solver(GRAVITY, &[body]);
        solver.set_tether(tether()).unwrap();
        let mut caught = false;
        let mut crossed = false;
        for _ in 0..600 {
            solver.step(TICK, 1, &[]).unwrap();
            let after = output(&solver, 1);
            let energy =
                0.5 * vector(after.linear_velocity).length_squared() + 9.81 * after.translation[1];
            assert!(energy <= initial_energy + 0.01, "energy grew: {energy}");
            let readout = solver.tether_readouts()[0];
            assert!(readout.distance < 3.01);
            caught |= readout.caught;
            crossed |= after.translation[0] < -0.5;
        }
        assert!(caught && crossed);
        assert!(solver.remove_tether(7));
        let before = output(&solver, 1);
        solver.step(TICK, 1, &[]).unwrap();
        let released = output(&solver, 1);
        let expected = before.linear_velocity[1] - 9.81 * TICK;
        assert!((released.linear_velocity[1] - expected).abs() < 1e-9);
    }

    #[test]
    fn off_center_rope_rotates_body_and_unequal_masses_conserve_momentum() {
        let mut first = body();
        first.translation = [-1.0, 0.0, 0.0];
        first.linear_velocity = [-2.0, 0.0, 0.0];
        let mut second = first.clone();
        second.id = DynamicsBodyId(2);
        second.mass = 4.0;
        second.translation = [1.0, 0.0, 0.0];
        second.linear_velocity = [0.5, 0.0, 0.0];
        let mut rope = tether();
        rope.first = DynamicsTetherEndpoint::Body {
            body: first.id,
            local_anchor: [0.0, 0.5, 0.0],
        };
        rope.second = DynamicsTetherEndpoint::Body {
            body: second.id,
            local_anchor: [0.0, 0.5, 0.0],
        };
        rope.maximum_length = 2.0;
        rope.target_length = 2.0;
        let mut solver = solver([0.0; 3], &[first, second]);
        solver.set_tether(rope).unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let (a, b) = (output(&solver, 1), output(&solver, 2));
        let readout = solver.tether_readouts()[0];
        assert!(a.angular_velocity[2].abs() > 0.01);
        assert!((a.linear_velocity[0] + 4.0 * b.linear_velocity[0]).abs() < 1e-8);
        assert!(readout.distance < 2.001);
        let anchor = vector(a.translation) + rotation(a.rotation) * Vector::new(0.0, 0.5, 0.0);
        assert!((anchor - vector(readout.first)).length() < 1e-9);
    }

    #[test]
    fn reeling_moves_effective_length_at_the_rope_speed_and_edits_keep_it() {
        let mut body = body();
        body.translation = [0.0, -3.0, 0.0];
        let mut solver = solver([0.0; 3], &[body]);
        let mut rope = tether();
        rope.target_length = 1.0;
        solver.set_tether(rope).unwrap();
        solver.step(TICK, 1, &[]).unwrap();
        let reeled = 3.0 - 0.25 * TICK;
        assert!((solver.tether_readouts()[0].maximum_length - reeled).abs() < 1e-9);
        assert!(output(&solver, 1).linear_velocity[1] < 0.3);
        // Re-authoring the same attachment changes the target, not the length.
        rope.maximum_length = 3.0;
        rope.target_length = 2.0;
        solver.set_tether(rope).unwrap();
        let current = solver.tether(7).unwrap();
        assert!((current.maximum_length - reeled).abs() < 1e-9);
        assert_eq!(current.target_length, 2.0);
    }

    #[test]
    fn new_attachments_need_a_known_body_and_reach() {
        let mut solver = solver([0.0; 3], &[body()]);
        let mut rope = tether();
        rope.second = DynamicsTetherEndpoint::Body {
            body: DynamicsBodyId(99),
            local_anchor: [0.0; 3],
        };
        assert_eq!(
            solver.set_tether(rope),
            Err(DynamicsTetherError::InvalidAnchor { id: 7 }.into())
        );
        let mut rope = tether();
        rope.first = DynamicsTetherEndpoint::Fixed([10.0, 0.0, 0.0]);
        assert_eq!(
            solver.set_tether(rope),
            Err(DynamicsTetherError::OutOfReach { id: 7 }.into())
        );
        assert_eq!(solver.tether_count(), 0);
    }

    #[test]
    fn explicit_mass_properties_use_authored_total_once_and_preserve_asymmetry() {
        let mut solver = solver([0.0; 3], &[explicit_body()]);
        solver
            .step(
                TICK,
                1,
                &[DynamicsAction {
                    body: DynamicsBodyId(1),
                    force: [2.0, 0.0, 0.0],
                    torque: [0.0, 1.0, 0.0],
                    impulse: [0.0; 3],
                    torque_impulse: [0.0; 3],
                    wake: true,
                }],
            )
            .unwrap();
        let body = output(&solver, 1);
        // Force / authored total mass, not force / (collider mass + authored mass).
        assert!((body.linear_velocity[0] - (1.0 / 60.0)).abs() < 1.0e-6);
        // The Y principal inertia is 2, so unit torque gives half the angular
        // velocity of a unit inertia axis.
        assert!((body.angular_velocity[1] - (1.0 / 120.0)).abs() < 1.0e-6);
    }

    #[test]
    fn non_finite_mass_properties_and_actions_are_refused() {
        let mut solver = DynamicsSolver::new([0.0; 3]);
        let mut body = explicit_body();
        body.mass_properties.as_mut().unwrap().principal_inertia[0] = f64::NAN;
        assert_eq!(
            solver.insert_body(body),
            Err(DynamicsError::InvalidBody {
                body: DynamicsBodyId(1)
            })
        );
        assert_eq!(solver.insert_body(explicit_body()), Ok(None));
        let mut action = DynamicsAction::impulse(DynamicsBodyId(1), [1.0, 0.0, 0.0]);
        action.force[0] = f64::NAN;
        let good = DynamicsAction::impulse(DynamicsBodyId(1), [1.0, 0.0, 0.0]);
        assert_eq!(
            solver.step(TICK, 1, &[good, action]),
            Err(DynamicsError::InvalidAction {
                body: DynamicsBodyId(1)
            })
        );
        // Nothing from the refused call was applied.
        assert_eq!(output(&solver, 1).linear_velocity, [0.0; 3]);
        let unknown = DynamicsAction::impulse(DynamicsBodyId(9), [1.0, 0.0, 0.0]);
        assert_eq!(
            solver.step(TICK, 1, &[good, unknown]),
            Err(DynamicsError::UnknownBody {
                body: DynamicsBodyId(9)
            })
        );
        assert_eq!(output(&solver, 1).linear_velocity, [0.0; 3]);
    }

    #[test]
    fn a_body_outside_its_documented_ranges_is_held_clamped_and_perceived() {
        let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
        let mut body = explicit_body();
        body.mass = -2.0;
        body.linear_damping = -60.0;
        body.angular_damping = -60.0;
        body.friction = f64::NAN;
        body.restitution = -0.5;
        body.shape = DynamicsShape::Cuboid {
            half_extents: [-0.5, 0.5, 0.5],
        };
        let properties = body.mass_properties.as_mut().unwrap();
        properties.principal_inertia[0] = -1.0;
        properties.principal_inertia_local_frame = [0.0, 0.0, 0.0, 2.0];
        assert_eq!(solver.insert_body(body), Ok(Some("body")));
        for _ in 0..30 {
            solver.step(TICK, 1, &[]).unwrap();
        }
        let output = output(&solver, 1);
        assert!(output
            .translation
            .into_iter()
            .chain(output.linear_velocity)
            .chain(output.angular_velocity)
            .all(f64::is_finite));
    }

    #[test]
    fn a_negative_damping_is_taken_as_zero_and_perceived() {
        // At 60 Hz a damping of -60 would make Rapier's `1 / (1 + dt *
        // damping)` divide by zero.
        let mut solver = DynamicsSolver::new([0.0, 0.0, 0.0]);
        let mut body = explicit_body();
        body.linear_velocity = [1.0, 0.0, 0.0];
        body.angular_velocity = [0.0, 1.0, 0.0];
        body.linear_damping = -60.0;
        body.angular_damping = -60.0;
        assert_eq!(solver.insert_body(body), Ok(Some("body")));
        solver.step(TICK, 1, &[]).unwrap();
        let output = output(&solver, 1);
        assert!((output.linear_velocity[0] - 1.0).abs() < 1.0e-9);
        assert!(output
            .linear_velocity
            .into_iter()
            .chain(output.angular_velocity)
            .all(f64::is_finite));
    }

    #[test]
    fn a_non_zero_rotation_is_normalized_and_a_zero_one_refused() {
        let unit = |rotation: [f64; 4]| (norm_squared(rotation) - 1.0).abs() < 1.0e-12;
        let mut tilted = body();
        tilted.rotation = [0.0, 0.0, 0.0, 1.001];
        let mut solver = solver([0.0; 3], &[tilted]);
        let created = output(&solver, 1).rotation;
        assert!(unit(created), "{created:?}");
        assert_eq!(created, [0.0, 0.0, 0.0, 1.0]);

        let id = DynamicsBodyId(1);
        solver
            .set_body_motion(
                id,
                [0.0; 3],
                [0.0, 0.6, 0.0, 0.9],
                [0.0; 3],
                [0.0; 3],
                false,
            )
            .unwrap();
        let moved = output(&solver, 1).rotation;
        assert!(unit(moved), "{moved:?}");
        assert!(
            (moved[1] / moved[3] - 0.6 / 0.9).abs() < 1.0e-9,
            "{moved:?}"
        );

        // A zero or overflowing quaternion has no unit; Rapier would hold NaN.
        for rotation in [[0.0; 4], [0.0, 0.0, 0.0, f64::MAX]] {
            assert_eq!(
                solver.set_body_motion(id, [0.0; 3], rotation, [0.0; 3], [0.0; 3], false),
                Err(DynamicsError::InvalidBody { body: id })
            );
            let mut refused = body();
            refused.id = DynamicsBodyId(2);
            refused.rotation = rotation;
            assert_eq!(
                solver.insert_body(refused),
                Err(DynamicsError::InvalidBody {
                    body: DynamicsBodyId(2)
                })
            );
        }
        assert_eq!(output(&solver, 1).rotation, moved);
    }

    #[test]
    fn locked_axes_ignore_initial_velocity_and_influences() {
        let mut body = body();
        body.locked_translation_axes = [true; 3];
        body.locked_rotation_axes = [true; 3];
        body.linear_velocity = [1.0, 2.0, 3.0];
        body.angular_velocity = [1.0, 0.0, 0.0];
        let mut solver = solver(GRAVITY, &[body.clone()]);
        let mut action = DynamicsAction::impulse(body.id, [5.0; 3]);
        action.force = [5.0; 3];
        action.torque_impulse = [5.0; 3];
        solver.step(TICK, 1, &[action]).unwrap();
        let after = output(&solver, 1);
        assert_eq!(after.translation, [0.0; 3]);
        assert_eq!(after.linear_velocity, [0.0; 3]);
        assert_eq!(after.angular_velocity, [0.0; 3]);
    }

    #[test]
    fn an_action_force_lasts_for_its_own_call() {
        let mut solver = solver([0.0; 3], &[body()]);
        let mut push = DynamicsAction::impulse(DynamicsBodyId(1), [0.0; 3]);
        push.force = [6.0, 0.0, 0.0];
        solver.step(TICK, 2, &[push]).unwrap();
        let pushed = output(&solver, 1).linear_velocity[0];
        assert!((pushed - 6.0 * 2.0 * TICK).abs() < 1e-9);
        solver.step(TICK, 2, &[]).unwrap();
        assert!((output(&solver, 1).linear_velocity[0] - pushed).abs() < 1e-12);
    }

    /// A capsule dropped on its side onto the voxel floor comes to rest and
    /// sleeps (#10203). Lying exactly balanced, it either settles or, under
    /// parry 0.29's contacts, rolled on forever; most of these drops did.
    #[test]
    fn a_capsule_dropped_on_its_side_sleeps() {
        const DROPS: [(f64, f64); 8] = [
            (0.13, 0.0),
            (0.16, 0.002),
            (0.19, 0.004),
            (0.22, 0.0),
            (0.25, 0.006),
            (0.28, 0.002),
            (0.31, 0.008),
            (0.34, 0.004),
        ];
        for (height, tilt) in DROPS {
            let world = floor_world(&[0]);
            let mut solver = DynamicsSolver::new(GRAVITY);
            solver.bind_environment(&CollisionProjection::build(&world));
            let mut capsule = body();
            capsule.shape = DynamicsShape::CapsuleY {
                half_height: 0.3,
                radius: 0.12,
            };
            // Turned a quarter about z onto its side, after a small tip
            // about x.
            let side = std::f64::consts::FRAC_PI_4.sin();
            let (sin, cos) = (tilt * 0.5).sin_cos();
            capsule.rotation = [side * sin, side * sin, side * cos, side * cos];
            capsule.translation = [4.0, height, 4.0];
            capsule.gravity_scale = 1.0;
            solver.insert_body(capsule).unwrap();
            settle(&mut solver, 240);
            let rested = output(&solver, 1);
            assert!(
                rested.sleeping,
                "dropped from {height} m: still moving at {:?} rad/s",
                rested.angular_velocity
            );
        }
    }

    #[test]
    fn a_retained_stack_settles_sleeps_and_keeps_its_contacts() {
        let world = floor_world(&[0]);
        let mut solver = DynamicsSolver::new(GRAVITY);
        let receipt = solver.bind_environment(&CollisionProjection::build(&world));
        assert_eq!(receipt.inserted, 1);
        for level in 0..4 {
            let mut crate_body = body();
            crate_body.id = DynamicsBodyId(level + 1);
            crate_body.shape = DynamicsShape::Cuboid {
                half_extents: [0.4; 3],
            };
            crate_body.translation = [4.0, 0.41 + 0.82 * level as f64, 4.0];
            crate_body.gravity_scale = 1.0;
            solver.insert_body(crate_body).unwrap();
        }
        settle(&mut solver, 240);
        for level in 0..4 {
            let settled = output(&solver, level + 1);
            assert!(settled.sleeping, "crate {level} is still awake");
            assert!(
                (settled.translation[1] - (0.4 + 0.8 * level as f64)).abs() < 0.05,
                "crate {level} at {:?}",
                settled.translation
            );
        }
        // One floor contact and three stacked contacts.
        assert_eq!(solver.contacts().len(), 4);
        assert_eq!(
            solver
                .contacts()
                .iter()
                .filter(|contact| contact.second.is_none())
                .count(),
            1
        );
    }

    #[test]
    fn environment_rebind_changes_only_edited_chunks_and_wakes_what_they_held() {
        let mut world = floor_world(&[0, 1]);
        let mut projection = CollisionProjection::build(&world);
        let mut solver = DynamicsSolver::new(GRAVITY);
        assert_eq!(solver.bind_environment(&projection).inserted, 2);
        for (id, x) in [(1, 4.0), (2, 12.0)] {
            let mut ball = body();
            ball.id = DynamicsBodyId(id);
            ball.translation = [x, 0.5, 4.0];
            ball.gravity_scale = 1.0;
            solver.insert_body(ball).unwrap();
        }
        settle(&mut solver, 180);
        assert!(output(&solver, 1).sleeping && output(&solver, 2).sleeping);

        // Rebinding an unchanged projection leaves the world alone.
        let unchanged = solver.bind_environment(&projection.clone());
        assert_eq!(
            (unchanged.retained, unchanged.inserted, unchanged.removed),
            (2, 0, 0)
        );

        // Dig out the floor under the second ball.
        let coord = ChunkCoord::new(1, -1, 0);
        world.insert(coord, VoxelChunk::from_spec(&spec()));
        projection.reconcile(&world, &[coord]);
        let edited = solver.bind_environment(&projection);
        assert_eq!(
            (edited.retained, edited.inserted, edited.removed),
            (1, 0, 1)
        );
        settle(&mut solver, 30);
        assert!(output(&solver, 1).sleeping);
        assert!(output(&solver, 2).translation[1] < -0.5);
    }

    /// Worlds that follow a scene bind when they like, and go from one scene to
    /// another. Each ends with what a look at every chunk gives it.
    #[test]
    fn a_world_binds_what_changed_since_its_own_last_bind() {
        /// The chunks of the scene are in a square so wide.
        const WIDE: u64 = 4;
        const STONE: VoxelValue = VoxelValue::solid_raw(1);
        struct Rng(u64);
        impl Rng {
            fn below(&mut self, most: u64) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                (self.0 >> 32) % most
            }
        }
        let holds = |solver: &DynamicsSolver| {
            let environment = &solver.environment;
            assert_eq!(environment.colliders, solver.world.colliders.len());
            let boxes = |bound: &BoundChunk| bound.collider.boxes.to_vec();
            (environment.chunks.iter())
                .map(|(chunk, bound)| (*chunk, boxes(bound), bound.shapes.clone()))
                .map(|(chunk, boxes, shapes)| {
                    let handles = shapes.iter().map(|(_, _, handle)| handle.into_raw_parts());
                    (chunk, boxes, handles.collect::<Vec<_>>())
                })
                .collect::<Vec<_>>()
        };
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut asked_of_changes = 0;
        for _ in 0..20 {
            let world = VoxelWorld::new(spec());
            let mut scenes = vec![(CollisionProjection::build(&world), world)];
            // Each beside one that is given the same without its history.
            let new = || DynamicsSolver::new(GRAVITY);
            let mut worlds: Vec<_> = (0..3).map(|_| (new(), new(), 0)).collect();
            for _ in 0..120 {
                let place = rng.below(scenes.len() as u64) as usize;
                if rng.below(25) == 0 && scenes.len() < 3 {
                    let (projection, world) = &scenes[place];
                    let both = (projection.clone(), world.clone());
                    scenes.push(both);
                }
                let (projection, world) = &mut scenes[place];
                let mut edited = Vec::new();
                for _ in 0..rng.below(4) {
                    let [x, z] = [rng.below(WIDE) as i64, rng.below(WIDE) as i64];
                    let chunk = ChunkCoord::new(x, 0, z);
                    match rng.below(4) {
                        0 => drop(world.remove(chunk)),
                        _ => {
                            let new = || VoxelChunk::from_spec(&spec());
                            let mut cells = world.get(chunk).cloned().unwrap_or_else(new);
                            let at = [0; 3].map(|_| rng.below(4) as u32);
                            let at = LocalVoxelCoord::new(at[0], at[1], at[2]);
                            cells.set(at, STONE).unwrap();
                            world.insert(chunk, cells);
                        }
                    }
                    edited.push(chunk);
                }
                projection.reconcile(world, &edited);
                let (follows, compares, last) = &mut worlds[rng.below(3) as usize];
                if rng.below(20) == 0 {
                    *last = rng.below(scenes.len() as u64) as usize;
                }
                let projection = &scenes[*last].0;
                let whole = projection.chunk_subset(projection.collider_chunks());
                let known = projection.changes.after(follows.environment.chunks_state);
                asked_of_changes += usize::from(known.is_some());
                let receipt = follows.bind_environment(projection);
                assert_eq!(receipt, compares.bind_environment(&whole));
                assert_eq!(holds(follows), holds(compares));
                let again = follows.bind_environment(projection);
                assert_eq!((again.inserted, again.removed), (0, 0));
            }
        }
        assert!(asked_of_changes > 1200, "{asked_of_changes} of 2400");
    }

    /// Going back and forth between two levels makes room for them once.
    #[test]
    fn a_world_that_changes_its_scene_uses_the_same_room() {
        let levels =
            [&[0, 1, 2][..], &[5, 6]].map(|at| CollisionProjection::build(&floor_world(at)));
        let mut solver = DynamicsSolver::new(GRAVITY);
        let mut round = || {
            for level in &levels {
                solver.bind_environment(level);
                settle(&mut solver, 1);
            }
            solver
                .world
                .colliders
                .iter()
                .map(|(handle, _)| handle.into_raw_parts().0)
                .max()
        };
        let first = round();
        for _ in 0..10 {
            assert!(round() <= first);
        }
    }

    #[test]
    fn an_edit_wakes_only_what_lies_at_the_cells_it_changed() {
        let mut world = floor_world(&[0]);
        let mut projection = CollisionProjection::build(&world);
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&projection);
        // Crates on four cells each, about the corners of the chunk.
        let places = [[2.0, 2.0], [6.0, 2.0], [2.0, 6.0]];
        for (id, [x, z]) in (1..).zip(places) {
            let mut lies = body();
            lies.id = DynamicsBodyId(id);
            lies.shape = DynamicsShape::Cuboid {
                half_extents: [0.4; 3],
            };
            lies.translation = [x, 0.41, z];
            lies.gravity_scale = 1.0;
            solver.insert_body(lies).unwrap();
        }
        settle(&mut solver, 240);
        let sleeping = |solver: &DynamicsSolver| [1, 2, 3].map(|id| output(solver, id).sleeping);
        assert_eq!(sleeping(&solver), [true; 3]);
        let before = solver.contacts().to_vec();
        assert_eq!(before.len(), 3);

        let coord = ChunkCoord::new(0, -1, 0);
        let mut edit = |solver: &mut DynamicsSolver, cells: &[[u32; 3]], value| {
            let mut chunk = world.get(coord).unwrap().clone();
            for &[x, y, z] in cells {
                chunk.set(LocalVoxelCoord::new(x, y, z), value).unwrap();
            }
            world.insert(coord, chunk);
            projection.reconcile(&world, &[coord]);
            let receipt = solver.bind_environment(&projection);
            assert_eq!(
                (receipt.retained, receipt.inserted, receipt.removed),
                (0, 1, 1)
            );
        };
        // Dug where nothing lies: all sleep on, and press on it as they did.
        edit(&mut solver, &[[6, 7, 6]], VoxelValue::EMPTY);
        settle(&mut solver, 30);
        assert_eq!(sleeping(&solver), [true; 3]);
        assert_eq!(solver.contacts(), before);

        // Dug away under a side of one: that tips in, the others sleep on.
        edit(&mut solver, &[[1, 7, 1], [1, 7, 2]], VoxelValue::EMPTY);
        settle(&mut solver, 2);
        assert_eq!(sleeping(&solver), [false, true, true]);

        // Dug away under all of another.
        let under = [[5, 7, 1], [5, 7, 2], [6, 7, 1], [6, 7, 2]];
        edit(&mut solver, &under, VoxelValue::EMPTY);
        settle(&mut solver, 20);
        assert!(output(&solver, 2).translation[1] < 0.2);
        assert!(output(&solver, 3).sleeping);

        // Anywhere under the third once it is gone, before a step has seen that.
        solver.remove_body(DynamicsBodyId(3));
        edit(&mut solver, &[[1, 7, 5], [2, 7, 6]], VoxelValue::EMPTY);
        settle(&mut solver, 2);
    }

    #[test]
    fn a_rebased_environment_keeps_its_colliders_and_moves_them() {
        let world = floor_world(&[0, 1]);
        let mut projection = CollisionProjection::build(&world);
        let mut solver = DynamicsSolver::new(GRAVITY);
        assert_eq!(solver.bind_environment(&projection).inserted, 2);
        // The origin moves 370 km; the floor and a ball over it with it.
        let delta = [-370_000.0, 0.0, 16.0];
        let moved = core_space::WorldVec::new(delta[0], delta[1], delta[2]);
        projection
            .rebase(
                spec().with_origin(core_space::WorldPos::new(delta[0], delta[1], delta[2])),
                moved,
            )
            .unwrap();
        let rebound = solver.bind_environment(&projection);
        assert_eq!(
            (rebound.retained, rebound.inserted, rebound.removed),
            (2, 0, 0)
        );
        let mut ball = body();
        ball.translation = [12.0 + delta[0], 1.5, 4.0 + delta[2]];
        ball.gravity_scale = 1.0;
        solver.insert_body(ball.clone()).unwrap();
        settle(&mut solver, 180);
        let rest = output(&solver, ball.id.0).translation;
        assert!(output(&solver, ball.id.0).sleeping);
        assert!((rest[1] - 0.5).abs() < 0.05, "rests on the floor: {rest:?}");
    }

    /// A fast body stops at a thin one, held in place or loose, however near
    /// to it a step leaves it.
    #[test]
    fn fast_bodies_stop_at_thin_ones() {
        const TICK: f64 = 1.0 / 60.0;
        let thin = DynamicsBodyInput {
            id: DynamicsBodyId(2),
            translation: [0.0, 0.0, -0.0625],
            shape: DynamicsShape::Cuboid {
                half_extents: [2.0, 2.0, 0.0625],
            },
            mass: 1.0e6,
            ..body()
        };
        for held in [false, true] {
            for speed in [10.0, 40.0] {
                for half_millimetres in 0..60 {
                    let mut solver = DynamicsSolver::new([0.0; 3]);
                    solver.insert_body(thin.clone()).unwrap();
                    if held {
                        let place = Some((thin.translation, thin.rotation));
                        solver.set_body_kinematic(thin.id, place).unwrap();
                    }
                    let gap = 0.0005 * f64::from(half_millimetres);
                    let thrown = DynamicsBodyInput {
                        translation: [0.03, 0.02, 0.1 + speed * TICK + gap],
                        linear_velocity: [0.0, 0.0, -speed],
                        shape: DynamicsShape::Cuboid {
                            half_extents: [0.1; 3],
                        },
                        continuous_collision: true,
                        ..body()
                    };
                    solver.insert_body(thrown.clone()).unwrap();
                    solver.step(TICK, 6, &[]).unwrap();
                    let at = output(&solver, thrown.id.0).translation[2];
                    assert!(at > 0.0, "held {held}, {speed} m/s from {gap}: {at}");
                }
            }
        }
    }

    /// Static meshes get the same colliders whatever order their shapes were
    /// built in, and so wherever those are in memory.
    #[test]
    fn static_meshes_bind_the_same_wherever_their_shapes_are_in_memory() {
        use crate::{
            StaticMeshAssetId, StaticMeshColliderAsset, StaticMeshColliderInstance,
            StaticMeshInstanceId, StaticMeshTransform,
        };
        const MESHES: u64 = 64;
        let handles = |step: u64| {
            let asset = StaticMeshColliderAsset::new(
                StaticMeshAssetId(1),
                vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                vec![[0, 2, 1]],
            )
            .unwrap();
            let mut projection = CollisionProjection::build(&floor_world(&[]));
            projection
                .apply_static_mesh_residency([asset], [], [], [])
                .unwrap();
            let mut solver = DynamicsSolver::new(GRAVITY);
            let mut bound = Vec::new();
            for round in 0..3_u32 {
                // One at a time, in an order `step` decides.
                for index in 0..MESHES {
                    let id = index * step % MESHES;
                    if id % 3 == u64::from(round) {
                        continue;
                    }
                    let instance = StaticMeshColliderInstance {
                        id: StaticMeshInstanceId(id),
                        asset: StaticMeshAssetId(1),
                        transform: StaticMeshTransform {
                            translation: [id as f64, f64::from(round), 0.0],
                            ..StaticMeshTransform::IDENTITY
                        },
                    };
                    projection
                        .apply_static_mesh_residency([], [instance], [], [])
                        .unwrap();
                }
                solver.bind_environment(&projection);
                let meshes = &solver.environment.static_meshes;
                bound.push(
                    meshes
                        .iter()
                        .map(|(_, _, handle)| *handle)
                        .collect::<Vec<_>>(),
                );
            }
            bound
        };
        let first = handles(1);
        assert_eq!(first[2].len(), MESHES as usize);
        for step in [5, 27, 63] {
            assert_eq!(handles(step), first, "built in steps of {step}");
        }
    }

    #[test]
    fn removing_a_body_drops_its_ropes_and_replacing_one_keeps_them() {
        let mut first = body();
        first.translation = [0.0, -2.0, 0.0];
        let mut second = first.clone();
        second.id = DynamicsBodyId(2);
        second.translation = [0.0, -4.0, 0.0];
        let mut solver = solver([0.0; 3], &[first.clone(), second.clone()]);
        solver.set_tether(tether()).unwrap();
        let mut link = tether();
        link.id = 8;
        link.first = DynamicsTetherEndpoint::Body {
            body: first.id,
            local_anchor: [0.0; 3],
        };
        link.second = DynamicsTetherEndpoint::Body {
            body: second.id,
            local_anchor: [0.0; 3],
        };
        solver.set_tether(link).unwrap();

        let mut heavier = first.clone();
        heavier.mass = 5.0;
        heavier.shape = DynamicsShape::Cuboid {
            half_extents: [0.3; 3],
        };
        solver.replace_body(heavier).unwrap();
        assert_eq!(solver.tether_count(), 2);
        solver.step(TICK, 1, &[]).unwrap();
        assert_eq!(solver.tether_readouts().len(), 2);

        assert_eq!(solver.remove_body(first.id), vec![7, 8]);
        assert_eq!(solver.tether_count(), 0);
        assert!(solver.tether_readouts().is_empty());
        solver.step(TICK, 1, &[]).unwrap();
        assert!(solver.body(first.id).is_none());
        assert!(solver.body(second.id).is_some());
    }

    #[test]
    fn translate_moves_bodies_and_fixed_rope_anchors_together() {
        let mut body = body();
        body.translation = [0.0, -3.0, 0.0];
        body.gravity_scale = 1.0;
        let mut solver = solver(GRAVITY, &[body]);
        solver.set_tether(tether()).unwrap();
        settle(&mut solver, 10);
        let before = output(&solver, 1);
        solver.translate([-16.0, 0.0, 8.0]);
        let after = output(&solver, 1);
        assert_eq!(after.translation[0], before.translation[0] - 16.0);
        assert_eq!(after.translation[2], before.translation[2] + 8.0);
        assert_eq!(after.linear_velocity, before.linear_velocity);
        assert_eq!(
            solver.tether(7).unwrap().first,
            DynamicsTetherEndpoint::Fixed([-16.0, 0.0, 8.0])
        );
        solver.step(TICK, 1, &[]).unwrap();
        let readout = solver.tether_readouts()[0];
        assert!(readout.taut && !readout.caught);
        assert!((readout.distance - 3.0).abs() < 0.001);
    }

    #[test]
    fn a_sleeping_body_stays_asleep_until_woken() {
        let mut sleeper = body();
        sleeper.sleeping = true;
        sleeper.gravity_scale = 1.0;
        let mut solver = solver(GRAVITY, &[sleeper.clone()]);
        settle(&mut solver, 5);
        assert!(output(&solver, 1).sleeping);
        assert_eq!(output(&solver, 1).translation, [0.0; 3]);
        solver
            .step(
                TICK,
                1,
                &[DynamicsAction::impulse(sleeper.id, [0.0, 1.0, 0.0])],
            )
            .unwrap();
        assert!(!output(&solver, 1).sleeping);
    }

    /// A wall of 20 courses of 6 and 5 bricks of 23 kg by turns, on a floor at
    /// 0. Returns how many bricks there are; the first is at the bottom.
    fn build_wall(solver: &mut DynamicsSolver, sleeping: bool) -> u64 {
        solver.bind_environment(&CollisionProjection::build(&floor_world(&[0])));
        let mut id = 0;
        for level in 0..20 {
            for along in 0..6 - level % 2 {
                id += 1;
                let mut brick = body();
                brick.id = DynamicsBodyId(id);
                brick.mass = 23.0;
                brick.friction = 0.6;
                brick.shape = DynamicsShape::Cuboid {
                    half_extents: [0.15, 0.1, 0.1],
                };
                let bond = 0.15 * f64::from(level % 2);
                brick.translation = [
                    2.0 + 0.3 * f64::from(along) + bond,
                    0.1 + 0.2 * f64::from(level),
                    4.0,
                ];
                brick.gravity_scale = 1.0;
                brick.sleeping = sleeping;
                solver.insert_body(brick).unwrap();
            }
        }
        id
    }

    /// It was woken by its own contacts, and carried nothing for six steps: it
    /// fell 5 cm into the floor and was thrown out of it (#12442). What does
    /// not rest on what is touched sleeps on (#12818).
    #[test]
    fn a_wall_created_asleep_stands_until_it_is_touched_and_then_carries_itself() {
        let mut awake = DynamicsSolver::new(GRAVITY);
        build_wall(&mut awake, false);
        let mut solver = DynamicsSolver::new(GRAVITY);
        let bricks = build_wall(&mut solver, true);
        settle(&mut solver, 60);
        for id in 1..=bricks {
            assert!(output(&solver, id).sleeping, "brick {id} woke by itself");
        }
        assert_eq!(output(&solver, 1).translation[1], 0.1);

        // 4 cm/s for one brick in the middle, and then 9 m/s.
        let nudge = |speed| {
            let impulse = [0.0, 0.0, 23.0 * speed];
            DynamicsAction::impulse(DynamicsBodyId(bricks / 2), impulse)
        };
        solver.step(TICK, 1, &[nudge(0.04)]).unwrap();
        settle(&mut solver, 10);
        let woken = |solver: &DynamicsSolver| {
            (1..=bricks)
                .filter(|id| !output(solver, *id).sleeping)
                .count()
        };
        // What rests on it woke with it, and nothing below.
        for id in 1..bricks / 2 - 6 {
            assert!(output(&solver, id).sleeping, "brick {id} woke");
        }
        assert!(woken(&solver) > 20, "{} woke", woken(&solver));

        solver.step(TICK, 1, &[nudge(9.0)]).unwrap();
        for step in 0..30 {
            settle(&mut solver, 1);
            awake.step(TICK, 1, &[]).unwrap();
            let low = output(&solver, 1).translation[1];
            let its_low = output(&awake, 1).translation[1];
            assert!((low - its_low).abs() < 2e-3, "step {step}: {low} {its_low}");
        }
        assert!(woken(&solver) > 20, "{} woke", woken(&solver));
    }

    /// A touch wakes bodies when the step has found its contacts: for that step
    /// they fell freely (#12442).
    #[test]
    fn a_wall_carries_itself_in_the_step_a_touch_wakes_it() {
        for settled in [true, false] {
            let mut solver = DynamicsSolver::new(GRAVITY);
            let bricks = build_wall(&mut solver, !settled);
            settle(&mut solver, if settled { 400 } else { 1 });
            let mut ball = body();
            ball.id = DynamicsBodyId(1000);
            ball.shape = DynamicsShape::Sphere { radius: 0.1 };
            ball.mass = 10.0;
            ball.translation = [2.75, 2.0, 4.6];
            ball.linear_velocity = [0.0, 0.0, -6.0];
            solver.insert_body(ball).unwrap();
            let heights = |solver: &DynamicsSolver| -> Vec<(f64, bool)> {
                (1..=bricks)
                    .map(|id| output(solver, id))
                    .map(|brick| (brick.translation[1], brick.sleeping))
                    .collect()
            };
            let mut steps = 0;
            let before = loop {
                let before = heights(&solver);
                assert!(steps < 20, "the ball wakes the wall");
                settle(&mut solver, 1);
                steps += 1;
                if heights(&solver).iter().any(|brick| !brick.1) {
                    break before;
                }
            };
            assert!(steps > 1, "the wall slept until the ball came");
            // A step of falling freely is 2.7 mm. One that never settled gives
            // by nearly that where its load is new.
            let most = if settled { 1e-3 } else { 2.5e-3 };
            let after = heights(&solver);
            assert!(after.iter().filter(|brick| !brick.1).count() > 3);
            for (id, (before, after)) in before.iter().zip(&after).enumerate() {
                let sank = before.0 - after.0;
                assert!(sank < most, "brick {} sank {sank} m", id + 1);
            }
        }
    }

    /// A pile of crates on the floor, four by four and three high, each course
    /// half a crate further than the one below it.
    fn build_pile(solver: &mut DynamicsSolver) -> u64 {
        solver.bind_environment(&CollisionProjection::build(&floor_world(&[0])));
        let mut id = 0;
        for level in 0..3 {
            for place in 0..16 {
                id += 1;
                let mut crate_ = body();
                crate_.id = DynamicsBodyId(id);
                crate_.mass = 30.0;
                crate_.friction = 0.6;
                crate_.gravity_scale = 1.0;
                crate_.shape = DynamicsShape::Cuboid {
                    half_extents: [0.2; 3],
                };
                let bond = 0.2 * f64::from(level % 2);
                crate_.translation = [
                    2.0 + 0.41 * f64::from(place % 4) + bond,
                    0.2 + 0.4 * f64::from(level),
                    2.0 + 0.41 * f64::from(place / 4) + bond,
                ];
                solver.insert_body(crate_).unwrap();
            }
        }
        settle(solver, 240);
        assert!((1..=id).all(|id| output(solver, id).sleeping));
        id
    }

    /// One chip that rattles on a heap kept all of it awake (#12818).
    #[test]
    fn a_heap_sleeps_under_a_chip_that_rattles_on_it() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        let crates = build_pile(&mut solver);
        let mut chip = body();
        chip.id = DynamicsBodyId(1000);
        chip.mass = 0.2;
        chip.gravity_scale = 1.0;
        chip.shape = DynamicsShape::Cuboid {
            half_extents: [0.03; 3],
        };
        chip.translation = [2.6, 1.3, 2.6];
        solver.insert_body(chip.clone()).unwrap();
        for step in 0..300 {
            let toss = DynamicsAction::impulse(chip.id, [0.0, 0.3, 0.0]);
            let toss = if step % 20 == 0 { &[toss][..] } else { &[] };
            solver.step(TICK, 1, toss).unwrap();
            let awake = (1..=crates)
                .filter(|id| !output(&solver, *id).sleeping)
                .count();
            assert!(awake <= 4, "step {step}: {awake} crates awake");
        }
        assert!(!output(&solver, 1000).sleeping);
    }

    /// A crate under a sleeping one carried less than its load, and got all of
    /// it at once as that woke: a blow that broke things (#12818).
    #[test]
    fn what_lies_on_something_awake_stays_awake_and_what_stands_beside_it_sleeps() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&CollisionProjection::build(&floor_world(&[0])));
        let mut one = body();
        one.gravity_scale = 1.0;
        one.shape = DynamicsShape::Cuboid {
            half_extents: [0.5; 3],
        };
        // The first does not sleep. The second lies on it, the third beside it.
        for (id, translation) in [
            (1, [3.0, 0.5, 3.0]),
            (2, [2.8, 1.5, 3.0]),
            (3, [4.0, 0.5, 3.0]),
        ] {
            one.id = DynamicsBodyId(id);
            one.translation = translation;
            one.sleep.seconds = if id == 1 { 1000.0 } else { 0.0 };
            solver.insert_body(one.clone()).unwrap();
        }
        settle(&mut solver, 120);
        assert_eq!(
            [1, 2, 3].map(|id| output(&solver, id).sleeping),
            [false, false, true]
        );
        let load: f64 = (solver.contacts().iter())
            .filter(|contact| [contact.first.0, contact.second.map_or(0, |id| id.0)] == [1, 2])
            .map(|contact| contact.impulse_magnitude)
            .sum();
        assert!(
            (load - one.mass * 9.81 * TICK).abs() < 0.05 * load,
            "{load}"
        );
    }

    /// Pieces of a heap shift their loads as one of them sleeps, and woke each
    /// other in turn for half a minute.
    #[test]
    fn what_does_not_move_for_its_load_stops_waking_for_it() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&CollisionProjection::build(&floor_world(&[0])));
        let mut one = body();
        one.gravity_scale = 1.0;
        one.mass = 10.0;
        one.shape = DynamicsShape::Cuboid {
            half_extents: [0.5; 3],
        };
        // The second lies on the first, is pressed down on it now and then, and does not sleep.
        for (id, translation) in [(1, [3.0, 0.5, 3.0]), (2, [3.0, 1.5, 3.0])] {
            one.id = DynamicsBodyId(id);
            one.translation = translation;
            one.sleep.seconds = if id == 1 { 0.0 } else { 1000.0 };
            solver.insert_body(one.clone()).unwrap();
        }
        settle(&mut solver, 90);
        let (mut slept, mut wakes) = (true, 0);
        for turn in 0..16 {
            let push = [0.0, if turn % 2 == 0 { -400.0 } else { 0.0 }, 0.0];
            for _ in 0..90 {
                let push = DynamicsAction {
                    force: push,
                    ..DynamicsAction::impulse(one.id, [0.0; 3])
                };
                solver.step(TICK, 1, &[push]).unwrap();
                let sleeps = output(&solver, 1).sleeping;
                wakes += u32::from(slept && !sleeps);
                slept = sleeps;
            }
        }
        assert!(slept && (1..=4).contains(&wakes), "it woke {wakes} times");
    }

    /// What lies on something wakes when that is taken away, and falls.
    #[test]
    fn a_heap_falls_where_a_crate_is_taken_out_of_it() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        let crates = build_pile(&mut solver);
        // The four that carry the crate at a corner of the second course. The
        // corner opposite does not mind.
        for id in [1, 2, 5, 6] {
            solver.remove_body(DynamicsBodyId(id));
        }
        settle(&mut solver, 1);
        assert!(!output(&solver, 17).sleeping);
        settle(&mut solver, 40);
        assert!(output(&solver, 17).translation[1] < 0.25);
        assert!(output(&solver, 16).sleeping);
        settle(&mut solver, 300);
        assert!((7..=crates).all(|id| output(&solver, id).sleeping));
    }

    /// A shove at the floor's height moves all that stands on what it shoves,
    /// as it did when a heap woke as one.
    #[test]
    fn a_heavy_blow_wakes_all_it_can_move() {
        let mut solver = DynamicsSolver::new(GRAVITY);
        let crates = build_pile(&mut solver);
        let mut ram = body();
        ram.id = DynamicsBodyId(1000);
        ram.mass = 600.0;
        ram.shape = DynamicsShape::Cuboid {
            half_extents: [0.2, 0.5, 0.8],
        };
        ram.translation = [1.0, 0.55, 2.6];
        ram.linear_velocity = [5.0, 0.0, 0.0];
        solver.insert_body(ram).unwrap();
        settle(&mut solver, 12);
        let still: Vec<_> = (1..=crates)
            .filter(|id| output(&solver, *id).sleeping)
            .collect();
        assert!(still.is_empty(), "{still:?} sleep");
        settle(&mut solver, 60);
        for id in 1..=crates {
            let bond = if (id - 1) / 16 == 1 { 0.2 } else { 0.0 };
            let from = 2.0 + 0.41 * ((id - 1) % 4) as f64 + bond;
            let moved = output(&solver, id).translation[0] - from;
            assert!(moved > 0.1, "crate {id} moved {moved} m");
        }
    }

    #[test]
    fn a_body_created_asleep_wakes_when_its_floor_goes_or_an_awake_one_lies_on_it() {
        let mut world = floor_world(&[0]);
        let mut projection = CollisionProjection::build(&world);
        let mut on_floor = DynamicsSolver::new(GRAVITY);
        on_floor.bind_environment(&projection);
        let mut lower = body();
        lower.shape = DynamicsShape::Cuboid {
            half_extents: [0.4; 3],
        };
        lower.translation = [4.0, 0.4, 4.0];
        lower.gravity_scale = 1.0;
        lower.sleeping = true;
        on_floor.insert_body(lower.clone()).unwrap();
        settle(&mut on_floor, 10);
        assert!(output(&on_floor, 1).sleeping);

        let mut upper = lower.clone();
        upper.id = DynamicsBodyId(2);
        upper.translation[1] = 1.2;
        upper.sleeping = false;
        on_floor.insert_body(upper).unwrap();
        settle(&mut on_floor, 20);
        assert!(!output(&on_floor, 1).sleeping);
        settle(&mut on_floor, 240);
        assert!(output(&on_floor, 1).sleeping && output(&on_floor, 2).sleeping);
        assert!((output(&on_floor, 2).translation[1] - 1.2).abs() < 0.01);

        let mut dug = DynamicsSolver::new(GRAVITY);
        dug.bind_environment(&projection);
        dug.insert_body(lower).unwrap();
        settle(&mut dug, 10);
        assert!(output(&dug, 1).sleeping);
        let coord = ChunkCoord::new(0, -1, 0);
        world.insert(coord, VoxelChunk::from_spec(&spec()));
        projection.reconcile(&world, &[coord]);
        dug.bind_environment(&projection);
        settle(&mut dug, 30);
        assert!(output(&dug, 1).translation[1] < -0.5);
    }

    /// A small, dense capsule rolling on its side (a severed arm, #10203)
    /// comes to rest: without rolling resistance it crept on at a few cm/s
    /// under angular damping 3, and even 10.
    #[test]
    fn a_capsule_rolling_on_its_side_comes_to_rest() {
        // On voxel ground (a compound of boxes) and on a two-triangle mesh,
        // whose contacts the solver clusters.
        for voxel in [true, false] {
            let mut solver = DynamicsSolver::new(GRAVITY);
            if voxel {
                solver.bind_environment(&CollisionProjection::build(&floor_world(&[-1, 0])));
            } else {
                let corners = [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]]
                    .map(|[x, z]| Vector::new(x, 0.0, z));
                let floor =
                    ColliderBuilder::trimesh(corners.to_vec(), vec![[0, 2, 1], [0, 3, 2]]).unwrap();
                solver.world.insert_collider(floor, None);
            }
            rolls_to_rest(solver);
        }
    }

    fn rolls_to_rest(mut solver: DynamicsSolver) {
        let mut arm = body();
        arm.shape = DynamicsShape::CapsuleY {
            half_height: 0.22,
            radius: 0.07,
        };
        arm.mass = 4.0;
        arm.friction = 0.8;
        arm.restitution = 0.1;
        arm.linear_damping = 0.2;
        arm.angular_damping = 3.0;
        arm.gravity_scale = 1.0;
        arm.translation = [0.5, 1.5, 0.4];
        let side = std::f64::consts::FRAC_PI_4.sin();
        arm.rotation = [0.0, 0.0, side, side];
        arm.linear_velocity = [1.2, 1.0, -0.3];
        arm.angular_velocity = [0.0, 3.0, 2.0];
        solver.insert_body(arm).unwrap();
        settle(&mut solver, 240);
        let rested = output(&solver, 1);
        assert!(
            rested.sleeping,
            "still rolling at {:?} m/s",
            rested.linear_velocity
        );
    }

    /// A ball rolling across the floor slows steadily under rolling
    /// resistance and comes to rest, rather than rolling for ever.
    /// Rolling resistance keeps a body's locked rotation axes still
    /// (R10203-1): on a contact sloped across a locked axis, slowing only the
    /// rolling part of the spin would leave a component along that axis.
    #[test]
    fn rolling_resistance_keeps_locked_rotation_axes_still() {
        let normal = Vector::new(1.0, 1.0, 0.0).normalize();
        let loss = ROLLING_RESISTANCE * 9.81 * TICK / 0.5;
        let spin = Vector::new(0.0, 1.0, 0.0);
        let unlocked = resisted_spin(spin, normal, loss, [false; 3]);
        assert!(
            unlocked.x > 1e-3,
            "slowing alone turns about x: {unlocked:?}"
        );
        let resisted = resisted_spin(spin, normal, loss, [true, false, false]);
        assert_eq!(resisted.x, 0.0, "{resisted:?}");
        assert_eq!(resisted.z, 0.0, "{resisted:?}");
        assert!(
            resisted.y > 0.99 && resisted.y < 1.0,
            "the rolling slows: {resisted:?}"
        );

        // A sphere locked about x, spinning about y on a 45° slope.
        let mut solver = DynamicsSolver::new(GRAVITY);
        let slope = ColliderBuilder::cuboid(4.0, 0.5, 4.0).rotation(Vector::new(
            0.0,
            0.0,
            std::f64::consts::FRAC_PI_4,
        ));
        solver.world.insert_collider(slope, None);
        let mut ball = body();
        ball.shape = DynamicsShape::Sphere { radius: 0.5 };
        ball.gravity_scale = 1.0;
        ball.locked_rotation_axes = [true, false, false];
        let up = Vector::new(-1.0, 1.0, 0.0).normalize();
        ball.translation = (up * 1.0).to_array();
        ball.angular_velocity = [0.0, 1.0, 0.0];
        solver.insert_body(ball).unwrap();
        let mut touched = false;
        for _ in 0..60 {
            solver.step(TICK, 1, &[]).unwrap();
            touched |= !solver.contacts().is_empty();
            let spin = output(&solver, 1).angular_velocity;
            assert_eq!(spin[0], 0.0, "the locked x axis turned: {spin:?}");
        }
        assert!(touched, "the ball rests on the slope");
    }

    #[test]
    fn rolling_resistance_brings_a_rolling_ball_to_rest() {
        let world = floor_world(&[0, 1, 2, 3, 4, 5]);
        let mut solver = DynamicsSolver::new(GRAVITY);
        solver.bind_environment(&CollisionProjection::build(&world));
        let mut ball = body();
        ball.shape = DynamicsShape::Sphere { radius: 0.11 };
        ball.mass = 0.45;
        ball.gravity_scale = 1.0;
        ball.translation = [1.0, 0.11, 4.0];
        ball.linear_velocity = [2.0, 0.0, 0.0];
        ball.angular_velocity = [0.0, 0.0, -2.0 / 0.11];
        solver.insert_body(ball).unwrap();
        settle(&mut solver, 240);
        let rolling = output(&solver, 1).linear_velocity[0];
        assert!(
            rolling > 1.5 && rolling < 1.9,
            "after 4 s it rolls at {rolling} m/s"
        );
        settle(&mut solver, 60 * 40);
        let rested = output(&solver, 1);
        assert!(rested.sleeping, "{rested:?}");
        assert!(
            rested.translation[0] > 20.0 && rested.translation[0] < 45.0,
            "it rolled to {:?}",
            rested.translation
        );
    }
}
