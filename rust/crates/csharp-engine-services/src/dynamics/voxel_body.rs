//! Voxel bodies in a Dynamics world. The VoxelBodies bridge owns their cells
//! and calls in here; nothing here calls back. A body whose Dynamics handle or
//! world the product disposed leaves its last pose in
//! `RuntimeDynamicsBridge::parted_voxel_bodies` for that bridge to take.

use std::sync::Arc;

use engine_spatial::{
    edited_voxel_body_surface, voxel_body_surface, DynamicsRayFilter, DynamicsVoxelBodyInput,
    DynamicsVoxelWeight, SurfaceMeshError, SurfaceMeshOptions, VoxelBodies, VoxelBody,
    VoxelBodyEdit,
};

use super::*;

const CODE: &str = "CSHARP_VOXEL_BODY";

pub(super) struct BoundVoxelBody {
    body: VoxelBodyId,
    /// The box about its solid cells, in its own frame, for the inspection of
    /// collision.
    center: [f64; 3],
    half: [f64; 3],
}

impl BoundVoxelBody {
    pub(super) fn id(&self) -> VoxelBodyId {
        self.body
    }

    fn new(id: VoxelBodyId, body: &VoxelBody) -> Self {
        let (min, max) = body.occupied().map_or_else(Default::default, |occupied| {
            (body.cell_min(occupied.min), body.cell_min(occupied.max))
        });
        Self {
            body: id,
            center: std::array::from_fn(|axis| 0.5 * (min[axis] + max[axis])),
            half: std::array::from_fn(|axis| 0.5 * (max[axis] - min[axis])),
        }
    }
}

fn not_meshed(error: SurfaceMeshError) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(CODE, format!("a voxel body was not meshed: {error}"))
}

/// The voxel bodies that were awake when the product last asked which rest, and
/// the newest there was. Handles count up.
#[derive(Default)]
pub(super) struct Stirring {
    newest: u64,
    awake: BTreeSet<u64>,
    /// Voxel body handles whose pose changed explicitly outside dynamic sleep
    /// transitions (kinematic steps, `reset`, `move_voxel_body`, kinematic
    /// release), drained once on the next `stirring_delta`.
    pub(super) moved: BTreeSet<u64>,
}

fn stirring_delta(
    was: &mut Stirring,
    bodies: &BTreeMap<u64, BoundVoxelBody>,
    solver: &engine_spatial::DynamicsSolver,
    include_new_awake: bool,
) -> Vec<(VoxelBodyId, bool)> {
    let awake: BTreeSet<u64> = solver
        .awake()
        .map(|body| body.0)
        .filter(|body| bodies.contains_key(body))
        .collect();
    let new = bodies.range(was.newest + 1..).map(|(body, _)| body);
    let moved = std::mem::take(&mut was.moved);
    let rest = was
        .awake
        .iter()
        .chain(new)
        .filter(|body| !awake.contains(body))
        .map(|body| (body, true));
    let stirred = awake
        .difference(&was.awake)
        .filter(|body| include_new_awake || **body <= was.newest)
        .map(|body| (body, false));
    let mut told: Vec<(VoxelBodyId, bool)> = rest
        .chain(stirred)
        .filter_map(|(body, rests)| Some((bodies.get(body)?.id(), rests)))
        .collect();
    for body in moved {
        if !awake.contains(&body) && !was.awake.contains(&body) && body <= was.newest {
            if let Some(bound) = bodies.get(&body) {
                told.push((bound.id(), true));
            }
        }
    }
    let newest = bodies.last_key_value().map_or(0, |(body, _)| *body);
    *was = Stirring {
        newest: was.newest.max(newest),
        awake,
        moved: BTreeSet::new(),
    };
    told
}

impl RuntimeDynamicsBridge {
    /// Put a voxel body into a world where it stands, on the `surface` it is
    /// drawn with if it has one, its materials as heavy as `weights` say. Returns
    /// its body handle.
    pub(crate) fn bind_voxel_body(
        &mut self,
        world: u64,
        id: VoxelBodyId,
        body: &VoxelBody,
        surface: Option<&Arc<SurfaceMeshOptions>>,
        properties: &NativeVoxelBodyProperties,
        weights: &[DynamicsVoxelWeight],
    ) -> Result<u64, CsharpEngineServicesError> {
        self.active_world(world)?;
        let blocks = surface.map(|surface| voxel_body_surface(body, surface));
        let blocks = blocks.transpose().map_err(not_meshed)?;
        let handle = self.bodies.allocate();
        let bound = self.active_world_mut(world)?;
        let perceived = bound
            .solver
            .insert_weighed_voxel_body(voxel_body_input(handle, properties), body, weights)
            .map_err(solver_error(CODE))?;
        if let Some(blocks) = blocks {
            let id = DynamicsBodyId(handle);
            let shaped = bound.solver.set_voxel_body_surface(id, blocks);
            shaped.map_err(solver_error(CODE))?;
        }
        bound
            .voxel_bodies
            .insert(handle, BoundVoxelBody::new(id, body));
        self.bodies.live.insert(handle, world);
        self.warn(CODE, perceived);
        Ok(handle)
    }

    /// Where a voxel body's Dynamics body stands; `None` once that is gone.
    pub(crate) fn voxel_body_pose(&self, handle: u64) -> Option<VoxelBodyPose> {
        let world = self.bodies.live.get(&handle)?;
        self.worlds.live[world]
            .solver
            .voxel_body_pose(DynamicsBodyId(handle))
    }

    /// Whether the solver has a voxel body asleep, or no body at all.
    pub(crate) fn voxel_body_rests(&self, handle: u64) -> bool {
        let world = self.bodies.live.get(&handle);
        world.is_none_or(|world| self.worlds.live[world].body_output(handle).sleeping)
    }

    /// The voxel bodies of a world that came to rest, and those that were stirred,
    /// since this was last asked; the first time all that rest. Asking costs what
    /// is awake.
    pub(crate) fn voxel_bodies_rested(
        &mut self,
        world: u64,
    ) -> Result<Vec<(VoxelBodyId, bool)>, CsharpEngineServicesError> {
        let world = self.active_world_mut(world)?;
        Ok(stirring_delta(
            &mut world.stirring,
            &world.voxel_bodies,
            &world.solver,
            false,
        ))
    }

    /// As [`Self::voxel_bodies_rested`], across every live world using a
    /// separate cursor so `voxel_place` never steals events from product
    /// `read_rests` calls. Also reports newly added awake bodies as `false`.
    pub(crate) fn voxel_bodies_place_delta(&mut self) -> Vec<(VoxelBodyId, bool)> {
        let mut told = Vec::new();
        for world in self.worlds.live.values_mut() {
            told.extend(stirring_delta(
                &mut world.place_stirring,
                &world.voxel_bodies,
                &world.solver,
                true,
            ));
        }
        told.extend(
            self.parted_voxel_bodies
                .keys()
                .copied()
                .map(|id| (id, true)),
        );
        told
    }

    /// Where a voxel body stood when its Dynamics body went, told once.
    pub(crate) fn take_parted_voxel_body(&mut self, id: VoxelBodyId) -> Option<VoxelBodyPose> {
        self.parted_voxel_bodies.remove(&id)
    }

    /// Move a voxel body to `pose` with the velocity it has.
    pub(crate) fn move_voxel_body(
        &mut self,
        handle: u64,
        pose: VoxelBodyPose,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(handle)?;
        let world = self.active_world_mut(world)?;
        let moving = world.body_output(handle);
        let at = pose.translation;
        world
            .solver
            .set_body_motion(
                DynamicsBodyId(handle),
                [at.x, at.y, at.z],
                pose.rotation,
                moving.linear_velocity,
                moving.angular_velocity,
                false,
            )
            .map_err(solver_error(CODE))?;
        if world.voxel_bodies.contains_key(&handle) {
            world.place_stirring.moved.insert(handle);
        }
        Ok(())
    }

    pub(crate) fn set_voxel_body_properties(
        &mut self,
        handle: u64,
        properties: &NativeVoxelBodyProperties,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(handle)?;
        let perceived = self
            .active_world_mut(world)?
            .solver
            .set_voxel_body_properties(voxel_body_input(handle, properties))
            .map_err(solver_error(CODE))?;
        self.warn(CODE, perceived);
        Ok(())
    }

    /// How fast the matter of a body at a point of its own frame is moving.
    pub(crate) fn velocity_at(&self, handle: u64, local: [f64; 3]) -> [f64; 3] {
        let world = self.bodies.live.get(&handle);
        world
            .and_then(|world| {
                self.worlds.live[world]
                    .solver
                    .observe_anchor(DynamicsBodyId(handle), local)
            })
            .map_or([0.0; 3], |seen| seen.point_velocity)
    }

    /// Carry out an edit that `bodies` committed. Returns the body handles of
    /// its children, in order. A body that lost its last cell is removed, as
    /// disposing it would. `surfaces` are how those with a surface are drawn.
    pub(crate) fn edit_voxel_body(
        &mut self,
        handle: u64,
        edit: &VoxelBodyEdit,
        bodies: &VoxelBodies,
        surfaces: &BTreeMap<VoxelBodyId, Arc<SurfaceMeshOptions>>,
    ) -> Result<Vec<u64>, CsharpEngineServicesError> {
        let world_handle = self.active_body(handle)?;
        let children: Vec<u64> = edit
            .children
            .iter()
            .map(|_| self.bodies.allocate())
            .collect();
        let identities: Vec<_> = children.iter().copied().map(DynamicsBodyId).collect();
        let world = self.active_world_mut(world_handle)?;
        let ropes = world
            .solver
            .edit_voxel_body(DynamicsBodyId(handle), edit, &identities)
            .map_err(solver_error(CODE))?;
        world.invalidated_tethers.extend(ropes);
        let named = edit.children.iter().map(|child| child.id);
        for (handle, id) in children
            .iter()
            .copied()
            .zip(named)
            .chain([(handle, edit.body)])
        {
            if let Some(body) = bodies.get(id) {
                if let Some(surface) = surfaces.get(&id) {
                    let blocks = if id == edit.body {
                        edited_voxel_body_surface(body, edit, surface)
                    } else {
                        voxel_body_surface(body, surface)
                    };
                    let shaped = world.solver.set_voxel_body_surface(
                        DynamicsBodyId(handle),
                        blocks.map_err(not_meshed)?,
                    );
                    shaped.map_err(solver_error(CODE))?;
                }
                world
                    .voxel_bodies
                    .insert(handle, BoundVoxelBody::new(id, body));
            }
        }
        for &child in &children {
            self.bodies.live.insert(child, world_handle);
        }
        if edit.after.is_none() {
            self.remove_body(world_handle, handle)?;
        }
        Ok(children)
    }

    /// Take a voxel body that is itself going out of its world.
    pub(crate) fn release_voxel_body(
        &mut self,
        handle: u64,
        id: VoxelBodyId,
    ) -> Result<(), CsharpEngineServicesError> {
        if let Some(&world) = self.bodies.live.get(&handle) {
            self.remove_body(world, handle)?;
        }
        self.parted_voxel_bodies.remove(&id);
        Ok(())
    }

    pub(crate) fn push_voxel_body(
        &mut self,
        handle: u64,
        impulse: &NativeVoxelBodyImpulse,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(handle)?;
        self.active_world_mut(world)?
            .solver
            .apply_impulse_at_point(
                DynamicsBodyId(handle),
                vec3_f64(native_vec3_value(impulse.point)),
                vec3_f64(native_vec3_value(impulse.impulse)),
            )
            .map_err(solver_error(CODE))
    }

    /// Give a voxel body so many metres per second more as `velocity` says for
    /// its centre of mass.
    pub(crate) fn throw_voxel_body(
        &mut self,
        handle: u64,
        velocity: impl FnOnce(core_space::WorldPos) -> Option<[f64; 3]>,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(handle)?;
        let solver = &mut self.active_world_mut(world)?.solver;
        let body = DynamicsBodyId(handle);
        let Some(((mass, of), pose)) =
            (solver.voxel_body_mass(body)).zip(solver.voxel_body_pose(body))
        else {
            return Ok(());
        };
        let center = pose.to_world(of.center_of_mass);
        let Some(velocity) = velocity(center) else {
            return Ok(());
        };
        let at = [center.x, center.y, center.z];
        solver
            .apply_impulse_at_point(body, at, velocity.map(|part| part * mass))
            .map_err(solver_error(CODE))
    }

    fn cast_ray(
        &self,
        request: &NativeDynamicsRayCastRequest,
    ) -> Result<NativeDynamicsRayHit, CsharpEngineServicesError> {
        let world = self.active_world(request.world.value)?;
        let filter = DynamicsRayFilter {
            collision_mask: request.collision_mask,
            ignore: Some(request.ignore.value)
                .filter(|&body| body != 0)
                .map(DynamicsBodyId),
        };
        let Some(hit) = world.solver.cast_ray(
            vec3_f64(native_vec3_value(request.origin)),
            vec3_f64(native_vec3_value(request.direction)),
            f64::from(request.distance),
            filter,
        ) else {
            return Ok(NativeDynamicsRayHit::default());
        };
        let mut result = NativeDynamicsRayHit {
            hit: true,
            body: NativeDynamicsBodyReference { value: hit.body.0 },
            distance: hit.distance as f32,
            point: native_vec3(vec3_f32(hit.point)),
            normal: native_vec3(vec3_f32(hit.normal)),
            ..Default::default()
        };
        if let (Some(voxel), Some(bound)) = (hit.voxel, world.voxel_bodies.get(&hit.body.0)) {
            result.voxel_body.value = bound.body.0;
            result.cell = NativeVoxelBodyCell {
                x: voxel.cell.x,
                y: voxel.cell.y,
                z: voxel.cell.z,
            };
            result.local_point = native_vec3(vec3_f32(voxel.local_point));
        }
        Ok(result)
    }
}

impl DynamicsWorld {
    /// The voxel body behind a handle and where it stands now.
    pub(super) fn voxel_body_stands(&self, handle: u64) -> Option<(VoxelBodyId, VoxelBodyPose)> {
        let body = self.voxel_bodies.get(&handle)?.body;
        Some((body, self.solver.voxel_body_pose(DynamicsBodyId(handle))?))
    }

    pub(super) fn voxel_body_mass(&self, handle: u64) -> NativeMassProperties {
        let Some((mass, properties)) = self.solver.voxel_body_mass(DynamicsBodyId(handle)) else {
            return NativeMassProperties::default();
        };
        let [x, y, z, w] = properties
            .principal_inertia_local_frame
            .map(|part| part as f32);
        NativeMassProperties {
            available: true,
            mass: mass as f32,
            principal_inertia: native_vec3(vec3_f32(properties.principal_inertia)),
            policy: NativeDynamicsMassPolicyKind::DeriveFromShapeAndMass,
            center_of_mass: native_vec3(vec3_f32(properties.center_of_mass)),
            principal_inertia_local_frame: NativeQuat { x, y, z, w },
        }
    }

    /// A box about each voxel body's cells that meets `region`.
    pub(super) fn inspect_voxel_bodies(
        &self,
        world: u64,
        region: crate::collision_inspection::Region,
        wires: &mut crate::collision_inspection::Wires,
    ) {
        use crate::collision_inspection::{turned_bounds, CollisionLineKind, CollisionSource};
        for (&body, bound) in &self.voxel_bodies {
            let Some((_, pose)) = self.voxel_body_stands(body) else {
                continue;
            };
            let center = pose.to_world(bound.center);
            let center = [center.x, center.y, center.z];
            let bounds = turned_bounds(pose.rotation, bound.half, center);
            if region.meets(bounds.0, bounds.1) {
                wires.primitive(
                    None,
                    CollisionSource::Body { world, body },
                    bounds,
                    CollisionLineKind::Body,
                    |pen| pen.oriented_box([0.0; 3], pose.rotation, bound.half, center),
                );
            }
        }
    }
}

fn voxel_body_input(handle: u64, value: &NativeVoxelBodyProperties) -> DynamicsVoxelBodyInput {
    let locks = value.axis_locks;
    DynamicsVoxelBodyInput {
        id: DynamicsBodyId(handle),
        density: f64::from(value.density),
        linear_velocity: vec3_f64(native_vec3_value(value.linear_velocity)),
        angular_velocity: vec3_f64(native_vec3_value(value.angular_velocity)),
        locked_translation_axes: [
            locks.translation_x,
            locks.translation_y,
            locks.translation_z,
        ],
        locked_rotation_axes: [locks.rotation_x, locks.rotation_y, locks.rotation_z],
        linear_damping: f64::from(value.linear_damping),
        angular_damping: f64::from(value.angular_damping),
        gravity_scale: f64::from(value.gravity_scale),
        friction: f64::from(value.friction),
        restitution: f64::from(value.restitution),
        collision_groups: value.collision_groups,
        collision_mask: value.collision_mask,
        enabled: value.enabled,
        sleeping: value.sleeping,
        continuous_collision: value.continuous_collision,
        sleep: sleep(value.sleep),
    }
}

pub(super) unsafe extern "C" fn cast_ray(
    context: *mut c_void,
    request: *const NativeDynamicsRayCastRequest,
    result: *mut NativeDynamicsRayHit,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeDynamicsBridge| bridge.cast_ray(&*request),
    )
}
