mod anchor;
mod chain;
mod errors;
mod ragdoll;
mod severed;
mod soft_body;
use errors::{clear_receipt, refuse};

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
};

use core_math::Vec3;
use csharp_engine_abi::*;
use engine_spatial::{
    rigid_body_component_mass_properties, DynamicsAction, DynamicsBodyId, DynamicsBodyInput,
    DynamicsBodyOutput, DynamicsError, DynamicsMassProperties, DynamicsShape, DynamicsSleep,
    DynamicsSolver, DynamicsTether, DynamicsTetherEndpoint, DynamicsWaterPlane,
    VoxelCollisionScene,
};
use entity_state::{
    EntityTransform, Quat, RigidBodyComponent, RigidBodyInertiaPolicy, RigidBodyShape,
};

use crate::composition::{
    borrowed_slice, native_quat, native_quat_value, native_vec3, native_vec3_value,
    CsharpEngineServicesError, ABI_OK,
};
use crate::spatial::SpatialCollisionSource;
use runtime_diagnostics::RuntimeDiagnosticsSink;

/// Engine-owned Dynamics worlds. Each world keeps one live solver; C# holds
/// typed world and body handles, and a body handle is also its solver identity.
pub(crate) struct RuntimeDynamicsBridge {
    worlds: Handles<DynamicsWorld>,
    /// Each body's world. Ragdoll bones and severed parts take body handles
    /// too, which their owners keep.
    bodies: Handles<u64>,
    collision_source: SpatialCollisionSource,
    /// Backing for the latest borrowed step/read or world result. Returned
    /// pointers stay valid until the next call on this bridge.
    body_facts: Vec<NativeDynamicsBodyFact>,
    contacts: Vec<NativeDynamicsContact>,
    operation_diagnostics: crate::operation_diagnostics::OperationDiagnostics,
    ragdolls: Handles<ragdoll::Ragdoll>,
    /// Ragdoll joint identities, counting down so they stay clear of the
    /// product's own.
    next_internal_joint: u64,
    /// Backing for the latest borrowed ragdoll result.
    ragdoll_bones: Box<[NativeTransform]>,
    severed_parts: Handles<severed::SeveredPart>,
    soft_bodies: Handles<soft_body::SoftBody>,
    /// Backing for the latest borrowed soft-body particles result.
    soft_particles: Vec<NativeDynamicsSoftBodyParticle>,
    /// The sibling Animation bridge ragdolls pose (`bind_appearance`).
    appearance: Option<*mut crate::appearance::RuntimeAppearanceBridge>,
    /// The sibling WaterField bridge water field entries sample
    /// (`bind_water_fields`).
    water_fields: Option<*mut crate::water_field::RuntimeWaterFieldBridge>,
    /// What requests perceived and went on past.
    warnings: crate::diagnostics::RequestWarnings,
}

/// What the product's handles of one kind name. Handles count up from 1 and
/// none is given twice, so one already given that names nothing was
/// destroyed.
struct Handles<T> {
    kind: &'static str,
    next: u64,
    live: BTreeMap<u64, T>,
}

impl<T> Handles<T> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            next: 1,
            live: BTreeMap::new(),
        }
    }

    fn allocate(&mut self) -> u64 {
        let handle = self.next;
        self.next += 1;
        handle
    }

    /// Whether `handle` still names something; refuses one never given.
    fn lives(&self, handle: u64) -> Result<bool, CsharpEngineServicesError> {
        let live = self.live.contains_key(&handle);
        if live || (1..self.next).contains(&handle) {
            Ok(live)
        } else {
            Err(unknown(self.kind, handle))
        }
    }

    fn get(&self, handle: u64) -> Result<&T, CsharpEngineServicesError> {
        self.live
            .get(&handle)
            .ok_or_else(|| names_nothing(self.kind, self.next, handle))
    }

    fn get_mut(&mut self, handle: u64) -> Result<&mut T, CsharpEngineServicesError> {
        self.live
            .get_mut(&handle)
            .ok_or_else(|| names_nothing(self.kind, self.next, handle))
    }

    /// The live handles whose entry `keep` picks.
    fn of(&self, keep: impl Fn(&T) -> bool) -> Vec<u64> {
        self.live
            .iter()
            .filter(|(_, entry)| keep(entry))
            .map(|(handle, _)| *handle)
            .collect()
    }
}

struct DynamicsWorld {
    solver: DynamicsSolver,
    /// Publication identity of the Spatial scene last bound as the static
    /// environment. Holding the scene itself would force every voxel edit to
    /// copy it.
    bound_scene: Option<u64>,
    /// Authored shape, mass and material per body; pose and velocity live in
    /// the solver.
    bodies: BTreeMap<u64, RigidBodyComponent>,
    contacts: BTreeMap<u64, BodyContactSummary>,
    invalidated_tethers: BTreeSet<u64>,
    chains: BTreeMap<u64, chain::DynamicsChain>,
    invalidated_chains: BTreeSet<u64>,
    /// The product's water: flat planes, water fields sampled under each
    /// floating body as a step begins, and the bodies it acts on.
    water_planes: Vec<DynamicsWaterPlane>,
    water_fields: Vec<NativeDynamicsWaterFieldEntry>,
    floating: Vec<u64>,
}

#[derive(Clone, Copy, Default)]
struct BodyContactSummary {
    count: u32,
    latest: NativeDynamicsContactFact,
}

fn solver_error(code: &'static str) -> impl Fn(DynamicsError) -> CsharpEngineServicesError {
    move |error| CsharpEngineServicesError::new(code, error.code())
}

impl RuntimeDynamicsBridge {
    /// Every enabled body of every live world meeting `region`, as it is
    /// posed now ([`crate::collision_inspection`]).
    pub(crate) fn inspect_bodies(
        &self,
        region: crate::collision_inspection::Region,
        wires: &mut crate::collision_inspection::Wires,
    ) {
        use crate::collision_inspection::{turned_bounds, CollisionLineKind, CollisionSource};
        for (&world_id, world) in &self.worlds.live {
            for (&body, component) in &world.bodies {
                let Some(pose) = world.solver.body(DynamicsBodyId(body)) else {
                    continue;
                };
                if !component.enabled {
                    continue;
                }
                let (rotation, at) = (pose.rotation, pose.translation);
                let half = match component.shape {
                    RigidBodyShape::Sphere { radius } => [f64::from(radius); 3],
                    RigidBodyShape::Cuboid { half_extents } => {
                        [half_extents.x, half_extents.y, half_extents.z].map(f64::from)
                    }
                    RigidBodyShape::CapsuleY {
                        half_height,
                        radius,
                    } => {
                        let radius = f64::from(radius);
                        [radius, f64::from(half_height) + radius, radius]
                    }
                };
                let bounds = turned_bounds(rotation, half, at);
                if !region.meets(bounds.0, bounds.1) {
                    continue;
                }
                wires.primitive(
                    None,
                    CollisionSource::Body {
                        world: world_id,
                        body,
                    },
                    bounds,
                    CollisionLineKind::Body,
                    |pen| match component.shape {
                        RigidBodyShape::Sphere { radius } => {
                            pen.capsule(0.0, f64::from(radius), rotation, at)
                        }
                        RigidBodyShape::Cuboid { .. } => {
                            pen.oriented_box([0.0; 3], rotation, half, at)
                        }
                        RigidBodyShape::CapsuleY {
                            half_height,
                            radius,
                        } => pen.capsule(f64::from(half_height), f64::from(radius), rotation, at),
                    },
                );
            }
        }
    }
}

impl RuntimeDynamicsBridge {
    fn tether_endpoint(
        &self,
        world: u64,
        body: NativeDynamicsBodyHandle,
        local: NativeVec3,
    ) -> Result<DynamicsTetherEndpoint, CsharpEngineServicesError> {
        self.world_body(world, body.value, "CSHARP_DYNAMICS_TETHER")?;
        Ok(DynamicsTetherEndpoint::Body {
            body: DynamicsBodyId(body.value),
            local_anchor: vec3_f64(native_vec3_value(local)),
        })
    }

    fn set_tether(
        &mut self,
        world: u64,
        config: NativeDynamicsTetherConfig,
        first: DynamicsTetherEndpoint,
        second: DynamicsTetherEndpoint,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_world_mut(world)?;
        let perceived = world
            .solver
            .set_tether(DynamicsTether {
                id: config.id,
                first,
                second,
                maximum_length: f64::from(config.maximum_length),
                target_length: f64::from(config.target_length),
                reel_speed: f64::from(config.reel_speed),
                contacts_enabled: config.contacts_enabled,
            })
            .map_err(|error| CsharpEngineServicesError::new(error.code(), error.code()))?;
        world.invalidated_tethers.remove(&config.id);
        if let Some(code) = perceived {
            self.warnings.warn(code, || {
                "a Dynamics rope had a length at or below zero or both ends on one body; it went on with the length as zero".to_owned()
            });
        }
        Ok(())
    }

    fn set_fixed_tether(
        &mut self,
        request: NativeDynamicsFixedTetherRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let endpoint =
            self.tether_endpoint(request.world.value, request.body, request.local_anchor)?;
        self.set_tether(
            request.world.value,
            request.config,
            DynamicsTetherEndpoint::Fixed(vec3_f64(native_vec3_value(request.world_anchor))),
            endpoint,
        )
    }

    fn set_body_tether(
        &mut self,
        request: NativeDynamicsBodyTetherRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let first =
            self.tether_endpoint(request.world.value, request.first, request.first_anchor)?;
        let second =
            self.tether_endpoint(request.world.value, request.second, request.second_anchor)?;
        self.set_tether(request.world.value, request.config, first, second)
    }

    fn remove_tether(
        &mut self,
        request: NativeDynamicsTetherRequest,
    ) -> Result<NativeDynamicsTetherReleaseReceipt, CsharpEngineServicesError> {
        let world = self.active_world_mut(request.world.value)?;
        world.invalidated_tethers.remove(&request.id);
        Ok(NativeDynamicsTetherReleaseReceipt {
            released: world.solver.remove_tether(request.id),
        })
    }

    fn read_tether(
        &self,
        request: NativeDynamicsTetherRequest,
    ) -> Result<NativeDynamicsTetherReadout, CsharpEngineServicesError> {
        let world = self.active_world(request.world.value)?;
        let Some(definition) = world.solver.tether(request.id) else {
            return Ok(NativeDynamicsTetherReadout {
                invalidated: world.invalidated_tethers.contains(&request.id),
                ..Default::default()
            });
        };
        let mut result = NativeDynamicsTetherReadout {
            present: true,
            maximum_length: definition.maximum_length as f32,
            target_length: definition.target_length as f32,
            ..Default::default()
        };
        if let Some(readout) = world
            .solver
            .tether_readouts()
            .iter()
            .find(|readout| readout.id == request.id)
        {
            result.simulated = true;
            result.first = native_vec3(vec3_f32(readout.first));
            result.second = native_vec3(vec3_f32(readout.second));
            result.distance = readout.distance as f32;
            result.slack_distance = (result.maximum_length - result.distance).max(0.0);
            result.taut = readout.taut;
            result.caught = readout.caught;
            result.force_proxy = readout.force_proxy as f32;
        }
        Ok(result)
    }

    pub(crate) fn new(collision_source: SpatialCollisionSource) -> Self {
        Self {
            worlds: Handles::new("world"),
            bodies: Handles::new("body"),
            collision_source,
            body_facts: Vec::new(),
            contacts: Vec::new(),
            operation_diagnostics: Default::default(),
            ragdolls: Handles::new("ragdoll"),
            next_internal_joint: u64::MAX,
            ragdoll_bones: Box::new([]),
            severed_parts: Handles::new("severed part"),
            soft_bodies: Handles::new("soft body"),
            soft_particles: Vec::new(),
            appearance: None,
            water_fields: None,
            warnings: Default::default(),
        }
    }

    /// Binds where requests warn of what they went on past.
    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink);
    }

    /// Warns once per code of a rule an applied request broke.
    fn warn(&mut self, code: &'static str, perceived: engine_spatial::DynamicsPerceived) {
        if let Some(what) = perceived {
            self.warnings.warn(code, || {
                format!("a Dynamics {what} request broke a documented rule; it went on as given or with the value clamped")
            });
        }
    }

    /// A body has no scale: a scaled transform is placed unscaled.
    fn warn_scale(&mut self, transform: &EntityTransform) {
        if transform.scale != Vec3::ONE {
            self.warnings.warn("CSHARP_DYNAMICS_TRANSFORM", || {
                "a Dynamics body transform had a scale; bodies have none, so it was placed unscaled"
                    .to_owned()
            });
        }
    }

    fn create_world(
        &mut self,
        config: NativeDynamicsWorldConfig,
    ) -> Result<NativeDynamicsWorldHandle, CsharpEngineServicesError> {
        let gravity = native_vec3_value(config.gravity);
        if !finite_vec3(gravity) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_DYNAMICS_WORLD",
                "gravity was not finite",
            ));
        }
        let value = self.worlds.allocate();
        self.worlds.live.insert(
            value,
            DynamicsWorld {
                solver: DynamicsSolver::new(vec3_f64(gravity)),
                bound_scene: None,
                bodies: BTreeMap::new(),
                contacts: BTreeMap::new(),
                invalidated_tethers: BTreeSet::new(),
                chains: BTreeMap::new(),
                invalidated_chains: BTreeSet::new(),
                water_planes: Vec::new(),
                water_fields: Vec::new(),
                floating: Vec::new(),
            },
        );
        Ok(NativeDynamicsWorldHandle { value })
    }

    fn destroy_world(
        &mut self,
        handle: NativeDynamicsWorldHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if !self.worlds.lives(handle.value)? {
            return Ok(());
        }
        for ragdoll in self.ragdolls.of(|ragdoll| ragdoll.world == handle.value) {
            self.release_ragdoll(ragdoll)?;
        }
        for part in self.severed_parts_of(handle.value) {
            self.release_severed_part(part)?;
        }
        for soft_body in self.soft_bodies_of(handle.value) {
            self.release_soft_body(soft_body);
        }
        if let Some(world) = self.worlds.live.remove(&handle.value) {
            for body in world.bodies.keys() {
                self.bodies.live.remove(body);
            }
        }
        Ok(())
    }

    /// Bind the Spatial session's current collision scene as the world's
    /// static environment. Only the chunks and mesh instances that changed
    /// since the last bind are replaced in the solver.
    fn bind_world_collision(
        &mut self,
        request: NativeDynamicsWorldCollisionBindingRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let identity = self
            .collision_source
            .cursor_identity(request.spatial_session)?;
        let scene = self.collision_source.scene(request.spatial_session)?;
        let world = self.active_world_mut(request.world.value)?;
        world.bind_scene(identity, &scene);
        Ok(())
    }

    fn rebase_world_origin(
        &mut self,
        request: NativeDynamicsRebaseWorldOriginRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let identity = self
            .collision_source
            .cursor_identity(request.spatial_session)?;
        let scene = self.collision_source.scene(request.spatial_session)?;
        let receipt = request.receipt;
        let delta = [
            receipt.origin_before_cell_x,
            receipt.origin_before_cell_y,
            receipt.origin_before_cell_z,
        ]
        .into_iter()
        .zip([
            receipt.origin_after_cell_x,
            receipt.origin_after_cell_y,
            receipt.origin_after_cell_z,
        ])
        .map(|(before, after)| (i128::from(before) - i128::from(after)) as f64);
        let delta = <[f64; 3]>::try_from(delta.collect::<Vec<_>>()).expect("three axes");
        let world = self.active_world_mut(request.world.value)?;
        world.solver.translate(delta);
        world.bind_scene(identity, &scene);
        Ok(())
    }

    fn create_body(
        &mut self,
        request: &NativeDynamicsCreateBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.create_body_with_config(request.world.value, cuboid_body_config(request.body)?)
    }

    fn create_sphere_body(
        &mut self,
        request: &NativeDynamicsCreateSphereBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.create_body_with_config(request.world.value, sphere_body_config(request.body)?)
    }

    fn create_cuboid_body(
        &mut self,
        request: &NativeDynamicsCreateCuboidBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.create_body_with_config(
            request.world.value,
            cuboid_body_properties_config(request.body)?,
        )
    }

    fn create_sphere_body_with_properties(
        &mut self,
        request: &NativeDynamicsCreateSphereBodyPropertiesRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.create_body_with_config(
            request.world.value,
            sphere_body_properties_config(request.body)?,
        )
    }

    fn create_capsule_body(
        &mut self,
        request: &NativeDynamicsCreateCapsuleBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.create_body_with_config(request.world.value, capsule_body_config(request.body)?)
    }

    fn create_body_with_config(
        &mut self,
        world_handle: u64,
        config: BodyConfig,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.active_world(world_handle)?;
        let handle = self.bodies.allocate();
        let world = self.active_world_mut(world_handle)?;
        let perceived = world
            .solver
            .insert_body(body_input(
                handle,
                config.transform,
                &config.body,
                config.sleep,
            ))
            .map_err(solver_error("CSHARP_DYNAMICS_BODY"))?;
        world.bodies.insert(handle, config.body);
        self.bodies.live.insert(handle, world_handle);
        self.warn("CSHARP_DYNAMICS_BODY", perceived);
        self.warn_scale(&config.transform);
        Ok(NativeDynamicsBodyHandle { value: handle })
    }

    fn destroy_body(
        &mut self,
        handle: NativeDynamicsBodyHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        if !self.bodies.lives(handle.value)? {
            return Ok(());
        }
        self.remove_body(self.active_body(handle.value)?, handle.value)
    }

    /// Remove a body, the ropes attached to it and any chain anchored on it.
    /// Product-authored ropes and chains it held report as invalidated.
    fn remove_body(
        &mut self,
        world_handle: u64,
        handle: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_world_mut(world_handle)?;
        let anchored = world
            .chains
            .iter()
            .filter(|(_, chain)| chain.anchor.body() == Some(DynamicsBodyId(handle)))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        let mut released = Vec::new();
        for id in anchored {
            let chain = world.chains.remove(&id).expect("listed chain");
            released.extend(world.remove_chain_bodies(&chain));
            world.invalidated_chains.insert(id);
        }
        let ropes = world.solver.remove_body(DynamicsBodyId(handle));
        world.invalidated_tethers.extend(ropes);
        world.bodies.remove(&handle);
        world.contacts.remove(&handle);
        released.push(handle);
        for handle in released {
            self.bodies.live.remove(&handle);
        }
        Ok(())
    }

    fn step(
        &mut self,
        request: &NativeDynamicsStepRequest,
    ) -> Result<NativeDynamicsStepReceipt, CsharpEngineServicesError> {
        let actions =
            unsafe { borrowed_slice(request.actions, request.actions_len, "dynamics actions") }?;
        let actions = Self::step_actions(actions);
        self.execute_step(
            request.world.value,
            request.step_seconds,
            request.steps,
            &actions,
        )
    }

    /// Performs one step and copies the listed bodies' facts, in the caller's
    /// order.
    fn step_and_read(
        &mut self,
        request: &NativeDynamicsStepAndReadRequest,
    ) -> Result<NativeDynamicsStepAndReadResult, CsharpEngineServicesError> {
        let actions = unsafe {
            borrowed_slice(
                request.actions,
                request.actions_len,
                "dynamics step/read actions",
            )
        }?;
        let bodies = unsafe {
            borrowed_slice(
                request.bodies,
                request.bodies_len,
                "dynamics step/read bodies",
            )
        }?;
        let actions = Self::step_actions(actions);
        for body in bodies {
            self.world_body(request.world.value, body.value, "CSHARP_DYNAMICS_BODY")?;
        }
        let receipt = self.execute_step(
            request.world.value,
            request.step_seconds,
            request.steps,
            &actions,
        )?;
        let world = self.worlds.get(request.world.value)?;
        self.body_facts.clear();
        self.body_facts
            .extend(bodies.iter().map(|body| NativeDynamicsBodyFact {
                body: NativeDynamicsBodyReference { value: body.value },
                readout: world.readout(body.value),
            }));
        Ok(NativeDynamicsStepAndReadResult {
            bodies: self.body_facts.as_ptr(),
            bodies_len: self.body_facts.len(),
            generation: receipt.generation,
            body_count: receipt.body_count,
            contact_count: receipt.contact_count,
        })
    }

    /// The solver's step refuses a body its world does not hold, whether it
    /// was released or belongs to another world.
    fn step_actions(actions: &[NativeDynamicsAction]) -> Vec<DynamicsAction> {
        actions
            .iter()
            .map(|action| DynamicsAction {
                body: DynamicsBodyId(action.body.value),
                force: vec3_f64(native_vec3_value(action.force)),
                torque: vec3_f64(native_vec3_value(action.torque)),
                impulse: vec3_f64(native_vec3_value(action.impulse)),
                torque_impulse: vec3_f64(native_vec3_value(action.torque_impulse)),
                wake: action.wake,
            })
            .collect()
    }

    pub(crate) fn bind_water_fields(
        &mut self,
        water_fields: &mut crate::water_field::RuntimeWaterFieldBridge,
    ) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.water_fields = Some(water_fields as *mut crate::water_field::RuntimeWaterFieldBridge);
    }

    fn water_fields(&self) -> Option<&crate::water_field::RuntimeWaterFieldBridge> {
        // SAFETY: bind_water_fields points at the sibling owner retained by
        // EngineServiceSet; it is only read during this synchronous call.
        self.water_fields.map(|bridge| unsafe { &*bridge })
    }

    fn set_water(
        &mut self,
        request: &NativeDynamicsWaterRequest,
    ) -> Result<NativeDynamicsWaterReceipt, CsharpEngineServicesError> {
        let refused =
            |message: &str| CsharpEngineServicesError::new("CSHARP_DYNAMICS_WATER", message);
        let planes =
            unsafe { borrowed_slice(request.planes, request.planes_len, "Dynamics water planes")? };
        let fields =
            unsafe { borrowed_slice(request.fields, request.fields_len, "Dynamics water fields")? };
        let bodies = unsafe {
            borrowed_slice(
                request.bodies,
                request.bodies_len,
                "Dynamics floating bodies",
            )?
        };
        for body in bodies {
            self.world_body(request.world.value, body.value, "CSHARP_DYNAMICS_WATER")?;
        }
        let water_fields = self.water_fields();
        // A field entry's density and drags become a plane under each body
        // it floats, every step: not finite, they would spread a NaN impulse;
        // negative, they count as zero.
        let mut negative_entry = false;
        let mut entries = Vec::with_capacity(fields.len());
        for entry in fields {
            if !water_fields.is_some_and(|bridge| bridge.lives(entry.field.value)) {
                return Err(refused(
                    "a Dynamics water field entry names a water field that does not live",
                ));
            }
            let values = [entry.density, entry.linear_drag, entry.angular_drag];
            if !values.iter().all(|value| value.is_finite()) {
                return Err(refused(
                    "a water field entry's density and drags are finite",
                ));
            }
            negative_entry |= values.iter().any(|value| *value < 0.0);
            entries.push(NativeDynamicsWaterFieldEntry {
                density: entry.density.max(0.0),
                linear_drag: entry.linear_drag.max(0.0),
                angular_drag: entry.angular_drag.max(0.0),
                ..*entry
            });
        }
        let planes: Vec<DynamicsWaterPlane> = planes
            .iter()
            .map(|plane| DynamicsWaterPlane {
                min: [f64::from(plane.min_x), f64::from(plane.min_z)],
                max: [f64::from(plane.max_x), f64::from(plane.max_z)],
                surface: f64::from(plane.surface),
                current: [f64::from(plane.current_x), f64::from(plane.current_z)],
                density: f64::from(plane.density),
                linear_drag: f64::from(plane.linear_drag),
                angular_drag: f64::from(plane.angular_drag),
            })
            .collect();
        let world = self.active_world_mut(request.world.value)?;
        let perceived = world
            .solver
            .set_water(
                planes.clone(),
                bodies.iter().map(|body| DynamicsBodyId(body.value)),
            )
            .map_err(|error| match error {
                DynamicsError::InvalidWater { plane } => {
                    refused(&format!("Dynamics water plane {plane} is not finite"))
                }
                other => solver_error("CSHARP_DYNAMICS_WATER")(other),
            })?;
        world.water_planes = planes;
        world.water_fields = entries;
        world.floating = bodies.iter().map(|body| body.value).collect();
        self.warn(
            "CSHARP_DYNAMICS_WATER",
            perceived.or(negative_entry.then_some("water field")),
        );
        Ok(NativeDynamicsWaterReceipt {
            planes: request.planes_len as u32,
            fields: request.fields_len as u32,
            bodies: request.bodies_len as u32,
        })
    }

    /// As a step begins, give each floating body over a water field's wet
    /// cells its own plane of the surface and current the field reports
    /// there; other floating bodies take the product's planes.
    fn sample_water_fields(&mut self, world_handle: u64) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_world(world_handle)?;
        if world.water_fields.is_empty() {
            return Ok(());
        }
        let Some(water_fields) = self.water_fields() else {
            return Ok(());
        };
        let mut local = Vec::new();
        for &body in &world.floating {
            let Some(output) = world.solver.body(DynamicsBodyId(body)) else {
                continue;
            };
            let [x, _, z] = output.translation;
            let sampled = world.water_fields.iter().find_map(|entry| {
                let sample = water_fields.sample_at(entry.field.value, x as f32, z as f32)?;
                sample.wet.then_some((entry, sample))
            });
            local.push((
                DynamicsBodyId(body),
                sampled.map(|(entry, sample)| DynamicsWaterPlane {
                    min: [x, z],
                    max: [x, z],
                    surface: f64::from(sample.surface),
                    current: [f64::from(sample.velocity_x), f64::from(sample.velocity_z)],
                    density: f64::from(entry.density),
                    linear_drag: f64::from(entry.linear_drag),
                    angular_drag: f64::from(entry.angular_drag),
                }),
            ));
        }
        let solver = &mut self.active_world_mut(world_handle)?.solver;
        for (body, plane) in local {
            solver
                .set_body_water(body, plane)
                .map_err(solver_error("CSHARP_DYNAMICS_WATER"))?;
        }
        Ok(())
    }

    fn execute_step(
        &mut self,
        world_handle: u64,
        step_seconds: f32,
        steps: u32,
        actions: &[DynamicsAction],
    ) -> Result<NativeDynamicsStepReceipt, CsharpEngineServicesError> {
        self.sample_water_fields(world_handle)?;
        self.release_orphaned_parts_of(world_handle)?;
        let seconds = f64::from(step_seconds) * f64::from(steps);
        self.drive_ragdolls_of(world_handle, seconds)?;
        self.drive_soft_bodies_of(world_handle, seconds)?;
        let world = self.active_world_mut(world_handle)?;
        let receipt = world
            .solver
            .step(f64::from(step_seconds), steps, actions)
            .map_err(solver_error("CSHARP_DYNAMICS_STEP"))?;
        world.contacts = contacts_by_body(world.solver.contacts());
        self.place_ragdolls_of(world_handle)?;
        self.place_severed_parts_of(world_handle)?;
        self.draw_soft_bodies_of(world_handle)?;
        let links = receipt.rope_link_count as u32;
        let substeps = receipt.rope_substeps as u32;
        let iterations = receipt.rope_iterations as u32;
        Ok(NativeDynamicsStepReceipt {
            rope_substeps: substeps,
            rope_iterations: iterations,
            rope_link_count: links,
            rope_solver_link_steps: steps * substeps * iterations * links,
            generation: receipt.generation,
            body_count: receipt.body_count as u32,
            contact_count: receipt.contact_count as u32,
        })
    }

    fn read(
        &mut self,
        request: NativeDynamicsReadRequest,
    ) -> Result<NativeDynamicsReadout, CsharpEngineServicesError> {
        let world = self.active_body(request.body.value)?;
        Ok(self.active_world(world)?.readout(request.body.value))
    }

    fn reset(
        &mut self,
        request: NativeDynamicsResetRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(request.body.value)?;
        let transform = checked_transform(request.transform);
        let world = self.active_world_mut(world)?;
        world
            .solver
            .set_body_motion(
                DynamicsBodyId(request.body.value),
                vec3_f64(transform.translation),
                quat_f64(transform.rotation),
                vec3_f64(native_vec3_value(request.linear_velocity)),
                vec3_f64(native_vec3_value(request.angular_velocity)),
                request.sleeping,
            )
            .map_err(solver_error("CSHARP_DYNAMICS_RESET"))?;
        self.warn_scale(&transform);
        Ok(())
    }

    /// Move a body kinematically to the request's placement over the next
    /// step. Its transform has unit scale, as in `reset`.
    fn move_body_kinematic(
        &mut self,
        request: NativeDynamicsBodyKinematicRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(request.body.value)?;
        let transform = checked_transform(request.transform);
        self.active_world_mut(world)?
            .solver
            .set_body_kinematic(
                DynamicsBodyId(request.body.value),
                Some((
                    vec3_f64(transform.translation),
                    quat_f64(transform.rotation),
                )),
            )
            .map_err(solver_error("CSHARP_DYNAMICS_KINEMATIC"))?;
        self.warn_scale(&transform);
        Ok(())
    }

    /// Make a body simulated again, keeping the velocity it moved with.
    fn release_body_kinematic(
        &mut self,
        body: NativeDynamicsBodyHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(body.value)?;
        self.active_world_mut(world)?
            .solver
            .set_body_kinematic(DynamicsBodyId(body.value), None)
            .map_err(solver_error("CSHARP_DYNAMICS_KINEMATIC"))
    }

    fn replace_body(
        &mut self,
        request: NativeDynamicsReplaceBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.replace_body_with_config(request.body, cuboid_body_config(request.replacement)?)
    }

    fn replace_cuboid_body(
        &mut self,
        request: NativeDynamicsReplaceCuboidBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.replace_body_with_config(
            request.body,
            cuboid_body_properties_config(request.replacement)?,
        )
    }

    fn replace_sphere_body(
        &mut self,
        request: NativeDynamicsReplaceSphereBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.replace_body_with_config(
            request.body,
            sphere_body_properties_config(request.replacement)?,
        )
    }

    fn replace_capsule_body(
        &mut self,
        request: NativeDynamicsReplaceCapsuleBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        self.replace_body_with_config(request.body, capsule_body_config(request.replacement)?)
    }

    /// Destroy a body and create its replacement under a new handle. Ropes
    /// attached to the old body are invalidated like any other destroy.
    fn replace_body_with_config(
        &mut self,
        body: NativeDynamicsBodyHandle,
        config: BodyConfig,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        let world = self.active_body(body.value)?;
        let replacement = self.create_body_with_config(world, config)?;
        self.remove_body(world, body.value)?;
        Ok(replacement)
    }

    fn update_body(
        &mut self,
        request: NativeDynamicsUpdateBodyRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_body(request.body.value)?;
        let world = self.active_world_mut(world)?;
        let handle = request.body.value;
        let shape = world.bodies[&handle].shape;
        let body = body_with_properties(shape, request.properties)?;
        let pose = world
            .solver
            .body(DynamicsBodyId(handle))
            .expect("admitted body");
        let mut input = body_input(
            handle,
            EntityTransform::IDENTITY,
            &body,
            sleep(request.properties.sleep),
        );
        input.translation = pose.translation;
        input.rotation = pose.rotation;
        let perceived = world
            .solver
            .replace_body(input)
            .map_err(solver_error("CSHARP_DYNAMICS_UPDATE"))?;
        world.bodies.insert(handle, body);
        world.contacts.remove(&handle);
        self.warn("CSHARP_DYNAMICS_UPDATE", perceived);
        Ok(())
    }

    fn read_world(
        &mut self,
        request: NativeDynamicsWorldReadRequest,
    ) -> Result<NativeDynamicsWorldResult, CsharpEngineServicesError> {
        let world = self.worlds.get(request.world.value)?;
        self.body_facts.clear();
        self.body_facts
            .extend(world.bodies.keys().map(|&body| NativeDynamicsBodyFact {
                body: NativeDynamicsBodyReference { value: body },
                readout: world.readout(body),
            }));
        self.contacts.clear();
        self.contacts.extend(
            world
                .solver
                .contacts()
                .iter()
                .map(|contact| NativeDynamicsContact {
                    environment: contact.second.is_none(),
                    first: NativeDynamicsBodyReference {
                        value: contact.first.0,
                    },
                    second: NativeDynamicsBodyReference {
                        value: contact.second.map_or(0, |body| body.0),
                    },
                    impulse: native_vec3(vec3_f32(contact.impulse)),
                    impulse_magnitude: contact.impulse_magnitude as f32,
                }),
        );
        Ok(NativeDynamicsWorldResult {
            bodies: self.body_facts.as_ptr(),
            bodies_len: self.body_facts.len(),
            contacts: self.contacts.as_ptr(),
            contacts_len: self.contacts.len(),
            generation: world.solver.generation(),
        })
    }

    fn active_world_mut(
        &mut self,
        handle: u64,
    ) -> Result<&mut DynamicsWorld, CsharpEngineServicesError> {
        self.worlds.get_mut(handle)
    }

    fn active_world(&self, handle: u64) -> Result<&DynamicsWorld, CsharpEngineServicesError> {
        self.worlds.get(handle)
    }

    /// The world owning a live body handle.
    fn active_body(&self, handle: u64) -> Result<u64, CsharpEngineServicesError> {
        self.bodies.get(handle).copied()
    }

    /// Require a live body in `world`.
    fn world_body(
        &self,
        world: u64,
        handle: u64,
        code: &'static str,
    ) -> Result<(), CsharpEngineServicesError> {
        if self.active_body(handle)? != world {
            return Err(CsharpEngineServicesError::new(
                code,
                "body belonged to another world",
            ));
        }
        Ok(())
    }
}

impl DynamicsWorld {
    fn bind_scene(&mut self, identity: u64, scene: &VoxelCollisionScene) {
        if self.bound_scene == Some(identity) {
            return;
        }
        scene.bind_dynamics_environment(&mut self.solver);
        self.bound_scene = Some(identity);
    }

    fn body_output(&self, handle: u64) -> DynamicsBodyOutput {
        self.solver
            .body(DynamicsBodyId(handle))
            .expect("a live body handle has a solver body")
    }

    fn readout(&self, handle: u64) -> NativeDynamicsReadout {
        let output = self.body_output(handle);
        let body = &self.bodies[&handle];
        let properties = rigid_body_component_mass_properties(*body);
        let policy = match body.inertia {
            RigidBodyInertiaPolicy::DeriveFromShapeAndMass => {
                NativeDynamicsMassPolicyKind::DeriveFromShapeAndMass
            }
            RigidBodyInertiaPolicy::Explicit { .. } => NativeDynamicsMassPolicyKind::Explicit,
        };
        let contact = self.contacts.get(&handle).copied().unwrap_or_default();
        NativeDynamicsReadout {
            transform: native_transform(output_transform(&output)),
            linear_velocity: native_vec3(vec3_f32(output.linear_velocity)),
            angular_velocity: native_vec3(vec3_f32(output.angular_velocity)),
            sleeping: output.sleeping,
            mass_properties: NativeMassProperties {
                available: properties.is_some(),
                mass: body.mass,
                principal_inertia: properties.map_or(NativeVec3::default(), |value| {
                    native_vec3(value.principal_inertia)
                }),
                policy,
                center_of_mass: properties.map_or(NativeVec3::default(), |value| {
                    native_vec3(value.center_of_mass)
                }),
                principal_inertia_local_frame: properties.map_or(NativeQuat::default(), |value| {
                    native_quat(value.principal_inertia_local_frame)
                }),
            },
            contact_count: contact.count,
            first_contact: contact.latest,
            water: self
                .solver
                .water_readout(DynamicsBodyId(handle))
                .map_or_else(NativeDynamicsWaterFact::default, |water| {
                    NativeDynamicsWaterFact {
                        floating: true,
                        submerged_fraction: water.submerged_fraction as f32,
                        buoyancy: native_vec3(vec3_f32(water.buoyancy)),
                        drag: native_vec3(vec3_f32(water.drag)),
                        torque: native_vec3(vec3_f32(water.torque)),
                    }
                }),
        }
    }
}

fn output_transform(output: &DynamicsBodyOutput) -> EntityTransform {
    EntityTransform {
        translation: vec3_f32(output.translation),
        rotation: Quat::new(
            output.rotation[0] as f32,
            output.rotation[1] as f32,
            output.rotation[2] as f32,
            output.rotation[3] as f32,
        ),
        scale: Vec3::ONE,
    }
}

fn body_input(
    id: u64,
    transform: EntityTransform,
    body: &RigidBodyComponent,
    sleep: DynamicsSleep,
) -> DynamicsBodyInput {
    DynamicsBodyInput {
        id: DynamicsBodyId(id),
        translation: vec3_f64(transform.translation),
        rotation: quat_f64(transform.rotation),
        shape: match body.shape {
            RigidBodyShape::Sphere { radius } => DynamicsShape::Sphere {
                radius: f64::from(radius),
            },
            RigidBodyShape::Cuboid { half_extents } => DynamicsShape::Cuboid {
                half_extents: vec3_f64(half_extents),
            },
            RigidBodyShape::CapsuleY {
                half_height,
                radius,
            } => DynamicsShape::CapsuleY {
                half_height: f64::from(half_height),
                radius: f64::from(radius),
            },
        },
        mass: f64::from(body.mass),
        mass_properties: match body.inertia {
            RigidBodyInertiaPolicy::DeriveFromShapeAndMass => None,
            RigidBodyInertiaPolicy::Explicit {
                center_of_mass,
                principal_inertia,
                principal_inertia_local_frame,
            } => Some(DynamicsMassProperties {
                center_of_mass: vec3_f64(center_of_mass),
                principal_inertia: vec3_f64(principal_inertia),
                principal_inertia_local_frame: quat_f64(principal_inertia_local_frame),
            }),
        },
        linear_velocity: vec3_f64(body.linear_velocity),
        angular_velocity: vec3_f64(body.angular_velocity),
        locked_translation_axes: body.locked_translation_axes,
        locked_rotation_axes: body.locked_rotation_axes,
        linear_damping: f64::from(body.linear_damping),
        angular_damping: f64::from(body.angular_damping),
        gravity_scale: f64::from(body.gravity_scale),
        friction: f64::from(body.friction),
        restitution: f64::from(body.restitution),
        collision_groups: body.collision_groups,
        collision_mask: body.collision_mask,
        enabled: body.enabled,
        sleeping: body.sleeping,
        continuous_collision: body.continuous_collision,
        sleep,
    }
}

fn vec3_f64(value: Vec3) -> [f64; 3] {
    [f64::from(value.x), f64::from(value.y), f64::from(value.z)]
}

fn vec3_f32(value: [f64; 3]) -> Vec3 {
    Vec3::new(value[0] as f32, value[1] as f32, value[2] as f32)
}

fn quat_f64(value: Quat) -> [f64; 4] {
    [
        f64::from(value.x),
        f64::from(value.y),
        f64::from(value.z),
        f64::from(value.w),
    ]
}

fn unknown(kind: &str, value: u64) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(
        "CSHARP_DYNAMICS_HANDLE",
        format!("unknown {kind} handle {value}"),
    )
}

/// Why `handle` names nothing: destroyed, or never given (`next` is).
fn names_nothing(kind: &str, next: u64, handle: u64) -> CsharpEngineServicesError {
    if !(1..next).contains(&handle) {
        return unknown(kind, handle);
    }
    CsharpEngineServicesError::new(
        "CSHARP_DYNAMICS_HANDLE",
        format!("{kind} handle was destroyed"),
    )
}

struct BodyConfig {
    transform: EntityTransform,
    body: RigidBodyComponent,
    sleep: DynamicsSleep,
}

fn cuboid_body_config(
    value: NativeDynamicsBodyConfig,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let transform = checked_transform(value.transform);
    let shape = RigidBodyShape::Cuboid {
        half_extents: native_vec3_value(value.half_extents),
    };
    body_config_with_properties(transform, shape, value.properties)
}

fn sphere_body_config(
    value: NativeDynamicsSphereBodyConfig,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let transform = checked_transform(value.transform);
    body_config(
        transform,
        RigidBodyShape::Sphere {
            radius: value.radius,
        },
        value.mass,
        value.mass_policy,
        value.axis_locks,
        value.gravity_scale,
    )
}

fn cuboid_body_properties_config(
    value: NativeDynamicsCuboidBodyConfig,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let transform = checked_transform(value.transform);
    body_config_with_properties(
        transform,
        RigidBodyShape::Cuboid {
            half_extents: native_vec3_value(value.half_extents),
        },
        value.properties,
    )
}

fn sphere_body_properties_config(
    value: NativeDynamicsSphereBodyPropertiesConfig,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let transform = checked_transform(value.transform);
    body_config_with_properties(
        transform,
        RigidBodyShape::Sphere {
            radius: value.radius,
        },
        value.properties,
    )
}

fn capsule_body_config(
    value: NativeDynamicsCapsuleBodyConfig,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let transform = checked_transform(value.transform);
    body_config_with_properties(
        transform,
        RigidBodyShape::CapsuleY {
            half_height: value.half_height,
            radius: value.radius,
        },
        value.properties,
    )
}

fn rigid_body_inertia_policy(
    value: NativeDynamicsMassPolicy,
) -> Result<RigidBodyInertiaPolicy, CsharpEngineServicesError> {
    Ok(match value.kind {
        NativeDynamicsMassPolicyKind::DeriveFromShapeAndMass => {
            RigidBodyInertiaPolicy::DeriveFromShapeAndMass
        }
        NativeDynamicsMassPolicyKind::Explicit => RigidBodyInertiaPolicy::Explicit {
            center_of_mass: native_vec3_value(value.explicit.center_of_mass),
            principal_inertia: native_vec3_value(value.explicit.principal_inertia),
            principal_inertia_local_frame: native_quat_value(
                value.explicit.principal_inertia_local_frame,
            ),
        },
    })
}

fn body_config(
    transform: EntityTransform,
    shape: RigidBodyShape,
    mass: f32,
    mass_policy: NativeDynamicsMassPolicy,
    axis_locks: NativeAxisLocks,
    gravity_scale: f32,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    let mut body = RigidBodyComponent::dynamic(shape, mass);
    body.inertia = rigid_body_inertia_policy(mass_policy)?;
    body.locked_translation_axes = [
        axis_locks.translation_x,
        axis_locks.translation_y,
        axis_locks.translation_z,
    ];
    body.locked_rotation_axes = [
        axis_locks.rotation_x,
        axis_locks.rotation_y,
        axis_locks.rotation_z,
    ];
    body.gravity_scale = gravity_scale;
    Ok(BodyConfig {
        transform,
        body,
        sleep: DynamicsSleep::default(),
    })
}

fn body_config_with_properties(
    transform: EntityTransform,
    shape: RigidBodyShape,
    properties: NativeDynamicsBodyProperties,
) -> Result<BodyConfig, CsharpEngineServicesError> {
    Ok(BodyConfig {
        transform,
        body: body_with_properties(shape, properties)?,
        sleep: sleep(properties.sleep),
    })
}

fn sleep(value: NativeDynamicsSleepThresholds) -> DynamicsSleep {
    DynamicsSleep {
        linear_speed: f64::from(value.linear_speed),
        seconds: f64::from(value.seconds),
    }
}

fn body_with_properties(
    shape: RigidBodyShape,
    properties: NativeDynamicsBodyProperties,
) -> Result<RigidBodyComponent, CsharpEngineServicesError> {
    let mut body = RigidBodyComponent::dynamic(shape, properties.mass);
    body.inertia = rigid_body_inertia_policy(properties.mass_policy)?;
    body.linear_velocity = native_vec3_value(properties.linear_velocity);
    body.angular_velocity = native_vec3_value(properties.angular_velocity);
    body.locked_translation_axes = [
        properties.axis_locks.translation_x,
        properties.axis_locks.translation_y,
        properties.axis_locks.translation_z,
    ];
    body.locked_rotation_axes = [
        properties.axis_locks.rotation_x,
        properties.axis_locks.rotation_y,
        properties.axis_locks.rotation_z,
    ];
    body.linear_damping = properties.linear_damping;
    body.angular_damping = properties.angular_damping;
    body.gravity_scale = properties.gravity_scale;
    body.friction = properties.friction;
    body.restitution = properties.restitution;
    body.collision_groups = properties.collision_groups;
    body.collision_mask = properties.collision_mask;
    body.enabled = properties.enabled;
    body.sleeping = properties.sleeping;
    body.continuous_collision = properties.continuous_collision;
    Ok(body)
}

fn contacts_by_body(
    contacts: &[engine_spatial::DynamicsContact],
) -> BTreeMap<u64, BodyContactSummary> {
    let mut summary = BTreeMap::new();
    for contact in contacts {
        let impulse = vec3_f32(contact.impulse);
        let magnitude = contact.impulse_magnitude as f32;
        record_contact(
            &mut summary,
            contact.first.0,
            contact.second.is_none(),
            impulse,
            magnitude,
        );
        if let Some(second) = contact.second {
            record_contact(
                &mut summary,
                second.0,
                false,
                Vec3::new(-impulse.x, -impulse.y, -impulse.z),
                magnitude,
            );
        }
    }
    summary
}

fn record_contact(
    contacts: &mut BTreeMap<u64, BodyContactSummary>,
    body: u64,
    environment: bool,
    impulse: Vec3,
    impulse_magnitude: f32,
) {
    let entry = contacts.entry(body).or_default();
    if entry.count == 0 {
        entry.latest = NativeDynamicsContactFact {
            present: true,
            environment,
            impulse: native_vec3(impulse),
            impulse_magnitude,
        };
    }
    entry.count = entry.count.saturating_add(1);
}

/// A body's pose. Bodies have no scale, so a scaled transform is placed
/// unscaled (its scale is kept here only to warn of it); the solver refuses a
/// non-finite pose or a zero rotation, and takes any other rotation
/// normalized.
fn checked_transform(value: NativeTransform) -> EntityTransform {
    let rotation = native_quat_value(value.rotation);
    let length = rotation.norm_squared().sqrt();
    EntityTransform {
        translation: native_vec3_value(value.translation),
        rotation: if length.is_finite() && length > 0.0 {
            Quat::new(
                rotation.x / length,
                rotation.y / length,
                rotation.z / length,
                rotation.w / length,
            )
        } else {
            rotation
        },
        scale: native_vec3_value(value.scale),
    }
}

fn finite_vec3(value: Vec3) -> bool {
    value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
}

fn native_transform(value: EntityTransform) -> NativeTransform {
    NativeTransform {
        translation: native_vec3(value.translation),
        rotation: native_quat(value.rotation),
        scale: native_vec3(value.scale),
    }
}

unsafe extern "C" fn create_world(
    context: *mut c_void,
    config: NativeDynamicsWorldConfig,
    handle: *mut NativeDynamicsWorldHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() };
    match bridge.create_world(config) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn destroy_world(
    context: *mut c_void,
    handle: NativeDynamicsWorldHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.destroy_world(handle) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn create_body(
    context: *mut c_void,
    request: *const NativeDynamicsCreateBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.create_body(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn create_sphere_body(
    context: *mut c_void,
    request: *const NativeDynamicsCreateSphereBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
        .create_sphere_body(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn create_cuboid_body(
    context: *mut c_void,
    request: *const NativeDynamicsCreateCuboidBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
        .create_cuboid_body(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn create_sphere_body_with_properties(
    context: *mut c_void,
    request: *const NativeDynamicsCreateSphereBodyPropertiesRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
        .create_sphere_body_with_properties(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn create_capsule_body(
    context: *mut c_void,
    request: *const NativeDynamicsCreateCapsuleBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
        .create_capsule_body(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn bind_world_collision(
    context: *mut c_void,
    request: NativeDynamicsWorldCollisionBindingRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.bind_world_collision(request) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn rebase_world_origin(
    context: *mut c_void,
    request: NativeDynamicsRebaseWorldOriginRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.rebase_world_origin(request) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn destroy_body(
    context: *mut c_void,
    handle: NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.destroy_body(handle) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn step(
    context: *mut c_void,
    request: *const NativeDynamicsStepRequest,
    receipt: *mut NativeDynamicsStepReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.step(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn step_and_read(
    context: *mut c_void,
    request: *const NativeDynamicsStepAndReadRequest,
    result: *mut NativeDynamicsStepAndReadResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
        .step_and_read(unsafe { &*request })
    {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn read(
    context: *mut c_void,
    request: NativeDynamicsReadRequest,
    readout: *mut NativeDynamicsReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.read(request) {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn reset(
    context: *mut c_void,
    request: NativeDynamicsResetRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.reset(request) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn move_body_kinematic(
    context: *mut c_void,
    request: NativeDynamicsBodyKinematicRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.move_body_kinematic(request) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn release_body_kinematic(
    context: *mut c_void,
    body: NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.release_body_kinematic(body) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn update_body(
    context: *mut c_void,
    request: NativeDynamicsUpdateBodyRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.update_body(request) {
        Ok(()) => ABI_OK,
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn read_world(
    context: *mut c_void,
    request: NativeDynamicsWorldReadRequest,
    readout: *mut NativeDynamicsWorldResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || readout.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.read_world(request) {
        Ok(value) => {
            unsafe { *readout = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn replace_body(
    context: *mut c_void,
    request: NativeDynamicsReplaceBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.replace_body(request) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn replace_cuboid_body(
    context: *mut c_void,
    request: NativeDynamicsReplaceCuboidBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.replace_cuboid_body(request) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn replace_sphere_body(
    context: *mut c_void,
    request: NativeDynamicsReplaceSphereBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.replace_sphere_body(request) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn replace_capsule_body(
    context: *mut c_void,
    request: NativeDynamicsReplaceCapsuleBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || handle.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.replace_capsule_body(request) {
        Ok(value) => {
            unsafe { *handle = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

pub(crate) fn api(bridge: &mut RuntimeDynamicsBridge) -> NativeDynamicsApi {
    NativeDynamicsApi {
        context: (bridge as *mut RuntimeDynamicsBridge).cast(),
        observe_anchor: anchor::observe_anchor,
        step_with_reactions: anchor::step_with_reactions,
        configure_ropes: chain::configure_ropes,
        set_chain_length: chain::set_chain_length,
        create_fixed_chain: chain::create_fixed_chain,
        create_body_chain: chain::create_body_chain,
        read_chain: chain::read_chain,
        read_chain_point: chain::read_chain_point,
        remove_chain: chain::remove_chain,
        set_fixed_tether,
        set_body_tether,
        remove_tether,
        read_tether,
        set_joint: ragdoll::set_joint,
        remove_joint: ragdoll::remove_joint,
        create_ragdoll: ragdoll::create_ragdoll,
        destroy_ragdoll: ragdoll::destroy_ragdoll,
        set_ragdoll_blend: ragdoll::set_ragdoll_blend,
        set_ragdoll_wind: ragdoll::set_ragdoll_wind,
        set_ragdoll_drive: ragdoll::set_ragdoll_drive,
        apply_ragdoll_impulse: ragdoll::apply_ragdoll_impulse,
        apply_point_impulse: ragdoll::apply_point_impulse,
        read_ragdoll: ragdoll::read_ragdoll,
        create_severed_part: severed::create_severed_part,
        destroy_severed_part: severed::destroy_severed_part,
        read_severed_part: severed::read_severed_part,
        create_world,
        destroy_world,
        create_body,
        create_sphere_body,
        create_cuboid_body,
        create_sphere_body_with_properties,
        create_capsule_body,
        bind_world_collision,
        rebase_world_origin,
        destroy_body,
        step,
        step_and_read,
        read,
        reset,
        move_body_kinematic,
        release_body_kinematic,
        update_body,
        read_world,
        replace_body,
        replace_cuboid_body,
        replace_sphere_body,
        replace_capsule_body,
        set_water,
        create_soft_body: soft_body::create_soft_body,
        destroy_soft_body: soft_body::destroy_soft_body,
        configure_soft_bodies: soft_body::configure_soft_bodies,
        update_soft_body_material: soft_body::update_soft_body_material,
        set_soft_body_pins: soft_body::set_soft_body_pins,
        set_soft_body_targets: soft_body::set_soft_body_targets,
        set_soft_body_body_attachments: soft_body::set_soft_body_body_attachments,
        set_soft_body_joint_attachments: soft_body::set_soft_body_joint_attachments,
        set_soft_body_forces: soft_body::set_soft_body_forces,
        apply_soft_body_velocity_change: soft_body::apply_soft_body_velocity_change,
        apply_soft_body_radial_velocity_change: soft_body::apply_soft_body_radial_velocity_change,
        read_soft_body: soft_body::read_soft_body,
        read_soft_body_particles: soft_body::read_soft_body_particles,
        create_soft_body_appearance: soft_body::create_soft_body_appearance,
        destroy_soft_body_appearance: soft_body::destroy_soft_body_appearance,
    }
}

unsafe extern "C" fn set_water(
    context: *mut c_void,
    request: *const NativeDynamicsWaterRequest,
    receipt: *mut NativeDynamicsWaterReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(operation_error);
    if context.is_null() || request.is_null() || receipt.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.set_water(unsafe { &*request }) {
        Ok(value) => {
            unsafe { *receipt = value };
            ABI_OK
        }
        Err(error) => refuse(context, &error, operation_error),
    }
}

unsafe extern "C" fn set_fixed_tether(
    context: *mut c_void,
    request: NativeDynamicsFixedTetherRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.set_fixed_tether(request) {
        Ok(()) => ABI_OK,
        Err(error) => {
            unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
                .operation_diagnostics
                .retain(&error, receipt);
            0
        }
    }
}
unsafe extern "C" fn set_body_tether(
    context: *mut c_void,
    request: NativeDynamicsBodyTetherRequest,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.set_body_tether(request) {
        Ok(()) => ABI_OK,
        Err(error) => {
            unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
                .operation_diagnostics
                .retain(&error, receipt);
            0
        }
    }
}
unsafe extern "C" fn remove_tether(
    context: *mut c_void,
    request: NativeDynamicsTetherRequest,
    result: *mut NativeDynamicsTetherReleaseReceipt,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || result.is_null() {
        return 0;
    }
    match unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }.remove_tether(request) {
        Ok(value) => {
            unsafe { *result = value };
            ABI_OK
        }
        Err(error) => {
            unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
                .operation_diagnostics
                .retain(&error, receipt);
            0
        }
    }
}
unsafe extern "C" fn read_tether(
    context: *mut c_void,
    request: NativeDynamicsTetherRequest,
    output: *mut NativeDynamicsTetherReadout,
    receipt: *mut NativeOperationErrorReceipt,
) -> i32 {
    if receipt.is_null() {
        return 0;
    }
    unsafe { *receipt = std::mem::zeroed() };
    if context.is_null() || output.is_null() {
        return 0;
    }
    match unsafe { &*context.cast::<RuntimeDynamicsBridge>() }.read_tether(request) {
        Ok(value) => {
            unsafe {
                *output = value;
            }
            ABI_OK
        }
        Err(error) => {
            unsafe { &mut *context.cast::<RuntimeDynamicsBridge>() }
                .operation_diagnostics
                .retain(&error, receipt);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use core_ids::EntityId;
    use entity_state::{EntityDefinition, EntityState};

    use super::*;

    const ONE_SIXTIETH_SECOND: f32 = 1.0 / 60.0;

    fn transform(translation: NativeVec3) -> NativeTransform {
        NativeTransform {
            translation,
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        }
    }

    fn body_config(translation: NativeVec3) -> NativeDynamicsBodyConfig {
        NativeDynamicsBodyConfig {
            transform: transform(translation),
            half_extents: NativeVec3 {
                x: 0.5,
                y: 0.5,
                z: 0.5,
            },
            properties: NativeDynamicsBodyProperties {
                mass: 2.0,
                mass_policy: NativeDynamicsMassPolicy::default(),
                linear_velocity: NativeVec3::default(),
                angular_velocity: NativeVec3::default(),
                axis_locks: NativeAxisLocks::default(),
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
                sleep: NativeDynamicsSleepThresholds::default(),
            },
        }
    }

    fn chain_config(id: u64, bead_count: u32) -> NativeDynamicsChainConfig {
        let mut properties = body_config(NativeVec3::default()).properties;
        properties.mass = 1.0;
        properties.gravity_scale = 1.0;
        properties.continuous_collision = true;
        NativeDynamicsChainConfig {
            id,
            bead_count,
            link_length: 0.5,
            radius: 0.15,
            properties,
        }
    }

    /// A heightfield collider is static collision, so a body lands on it.
    #[test]
    fn a_body_lands_on_a_heightfield_collider() {
        let mut spatial = crate::spatial::RuntimeSpatialBridge::new();
        let api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        let mut collider = NativeHeightfieldColliderHandle::default();
        let mut requests = NativeHeightfieldRequestsResult {
            requests: std::ptr::null(),
            requests_len: 0,
        };
        const GROUND: f32 = 1.5;
        let heights = vec![GROUND; 11 * 11];
        let tiles = unsafe {
            (api.create_session)(
                api.context,
                NativeSpatialSessionConfig {
                    collision_voxel_size: 1.0,
                    collision_chunk_size: 8,
                    voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                },
                &mut session,
                std::ptr::null_mut(),
            );
            (api.create_heightfield_collider)(
                api.context,
                NativeHeightfieldColliderCreateRequest {
                    session,
                    tile_cells: 8,
                    cell_size: 1.0,
                    reach: 6.0,
                    anchor: Default::default(),
                },
                &mut collider,
                std::ptr::null_mut(),
            );
            let focus = [NativeHeightfieldColliderFocus { x: 0.0, z: 0.0 }];
            (api.set_heightfield_collider_focuses)(
                api.context,
                &NativeHeightfieldColliderFocusRequest {
                    collider,
                    focuses: focus.as_ptr(),
                    focuses_len: focus.len(),
                },
                std::ptr::null_mut(),
            );
            (api.read_heightfield_collider_requests)(
                api.context,
                NativeHeightfieldColliderRequestsRequest {
                    collider,
                    max_requests: 0,
                },
                &mut requests,
                std::ptr::null_mut(),
            );
            std::slice::from_raw_parts(requests.requests, requests.requests_len).to_vec()
        };
        assert!(!tiles.is_empty());
        for tile in tiles {
            let mut receipt = NativeHeightfieldCommitReceipt::default();
            unsafe {
                (api.commit_heightfield_collider_tile)(
                    api.context,
                    &NativeHeightfieldColliderTileCommit {
                        collider,
                        x: tile.x,
                        z: tile.z,
                        revision: tile.revision,
                        heights: heights.as_ptr(),
                        heights_len: heights.len(),
                    },
                    &mut receipt,
                    std::ptr::null_mut(),
                );
            }
            assert!(receipt.accepted);
        }
        spatial.edit_scene(session, |_| ()).unwrap();

        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        bridge
            .bind_world_collision(NativeDynamicsWorldCollisionBindingRequest {
                world,
                spatial_session: session,
            })
            .unwrap();
        let mut falling = body_config(NativeVec3 {
            x: 0.5,
            y: 4.0,
            z: 0.5,
        });
        falling.properties.gravity_scale = 1.0;
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: falling,
            })
            .unwrap();
        for _ in 0..180 {
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap();
        }
        let landed = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(
            landed.transform.translation.y > GROUND
                && landed.transform.translation.y < GROUND + 1.5
                && landed.contact_count > 0,
            "{landed:?}"
        );
    }

    #[test]
    fn chain_creation_removal_and_anchor_invalidation() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3::default()),
            })
            .unwrap();
        let request = NativeDynamicsBodyChainRequest {
            world,
            body,
            local_anchor: NativeVec3::default(),
            end: NativeVec3 {
                x: 2.0,
                y: 0.0,
                z: 0.0,
            },
            config: chain_config(8, 4),
        };
        let mut invalid = request;
        invalid.config.bead_count = 0;
        assert!(bridge.create_body_chain(invalid).is_err());
        invalid = request;
        invalid.config.properties.mass = f32::NAN;
        assert!(bridge.create_body_chain(invalid).is_err());
        // A NaN end gives the first bead a NaN position, which body
        // admission refuses.
        invalid = request;
        invalid.end.x = f32::NAN;
        assert_eq!(
            bridge.create_body_chain(invalid).unwrap_err().code(),
            "CSHARP_DYNAMICS_BODY"
        );
        // A refused chain leaves no beads behind.
        assert_eq!(bridge.active_world(world.value).unwrap().bodies.len(), 1);
        assert_eq!(
            bridge
                .active_world(world.value)
                .unwrap()
                .solver
                .tether_count(),
            0
        );
        bridge.create_body_chain(request).unwrap();
        assert!(bridge.create_body_chain(request).is_err());
        let query = NativeDynamicsChainRequest { world, id: 8 };
        assert_eq!(bridge.read_chain(query).unwrap().point_count, 5);
        assert_eq!(bridge.active_world(world.value).unwrap().bodies.len(), 5);
        let point = bridge
            .read_chain_point(NativeDynamicsChainPointRequest {
                world,
                id: 8,
                index: 4,
            })
            .unwrap();
        assert!(point.present);
        assert_eq!(point.position.x, 2.0);
        bridge.destroy_body(body).unwrap();
        assert!(bridge.read_chain(query).unwrap().invalidated);
        assert_eq!(bridge.active_world(world.value).unwrap().bodies.len(), 0);
        assert_eq!(
            bridge
                .active_world(world.value)
                .unwrap()
                .solver
                .tether_count(),
            0
        );
        bridge.remove_chain(query).unwrap();
        assert!(!bridge.read_chain(query).unwrap().invalidated);
        bridge
            .create_fixed_chain(NativeDynamicsFixedChainRequest {
                world,
                anchor: NativeVec3::default(),
                end: request.end,
                config: request.config,
            })
            .unwrap();
        let receipt = bridge.remove_chain(query).unwrap();
        assert!(receipt.released);
        assert_eq!(receipt.removed_bodies, 4);
        assert!(!bridge.remove_chain(query).unwrap().released);
        assert_eq!(bridge.active_world(world.value).unwrap().bodies.len(), 0);
    }

    #[test]
    fn overstretched_chain_lays_out_within_reach_and_settles_finite() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        // Four 0.5 m links toward an end 5 m away.
        bridge
            .create_fixed_chain(NativeDynamicsFixedChainRequest {
                world,
                anchor: NativeVec3::default(),
                end: NativeVec3 {
                    x: 5.0,
                    y: 0.0,
                    z: 0.0,
                },
                config: chain_config(8, 4),
            })
            .unwrap();
        let points = |bridge: &RuntimeDynamicsBridge| {
            (0..5)
                .map(|index| {
                    let point = bridge
                        .read_chain_point(NativeDynamicsChainPointRequest {
                            world,
                            id: 8,
                            index,
                        })
                        .unwrap();
                    assert!(point.present);
                    native_vec3_value(point.position)
                })
                .collect::<Vec<_>>()
        };
        let links_within = |points: &[Vec3], tolerance: f32| {
            points.windows(2).all(|pair| {
                let length = (pair[1] - pair[0]).length();
                length.is_finite() && length <= 0.5 + tolerance
            })
        };
        let laid_out = points(&bridge);
        assert!(links_within(&laid_out, 1e-4), "{laid_out:?}");
        assert!((laid_out[4].x - 2.0).abs() < 1e-4, "{laid_out:?}");

        let step = NativeDynamicsStepRequest {
            world,
            step_seconds: ONE_SIXTIETH_SECOND,
            steps: 1,
            actions: std::ptr::null(),
            actions_len: 0,
        };
        // It swings down under the anchor with every link within its length.
        let mut lowest = f32::INFINITY;
        for _ in 0..240 {
            bridge.step(&step).unwrap();
            let swung = points(&bridge);
            assert!(links_within(&swung, 0.01), "{swung:?}");
            lowest = lowest.min(swung[4].y);
        }
        assert!(lowest < -1.5, "{lowest}");
    }

    #[test]
    fn locked_axis_velocity_and_empty_collision_groups_admit_with_mass_properties() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let mut floor = body_config(NativeVec3::default());
        floor.properties.axis_locks = NativeAxisLocks {
            translation_x: true,
            translation_y: true,
            translation_z: true,
            rotation_x: true,
            rotation_y: true,
            rotation_z: true,
        };
        let floor = bridge
            .create_body(&NativeDynamicsCreateBodyRequest { world, body: floor })
            .unwrap();
        // Collides with nothing, so it falls through the floor.
        let mut ghost = body_config(NativeVec3 {
            x: 0.0,
            y: 2.0,
            z: 0.0,
        });
        ghost.properties.collision_groups = 0;
        ghost.properties.gravity_scale = 1.0;
        let ghost = bridge
            .create_body(&NativeDynamicsCreateBodyRequest { world, body: ghost })
            .unwrap();
        // Its Y velocity is on a locked axis, so only X moves it.
        let mut slider = body_config(NativeVec3 {
            x: 5.0,
            y: 0.0,
            z: 0.0,
        });
        slider.properties.axis_locks.translation_y = true;
        slider.properties.linear_velocity = NativeVec3 {
            x: 1.0,
            y: 3.0,
            z: 0.0,
        };
        let slider = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: slider,
            })
            .unwrap();
        for _ in 0..60 {
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap();
        }
        let mut read = |body| bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        let (floor, ghost, slider) = (read(floor), read(ghost), read(slider));
        assert!(ghost.transform.translation.y < -1.0, "{ghost:?}");
        assert_eq!((ghost.contact_count, floor.contact_count), (0, 0));
        assert_eq!(slider.transform.translation.y, 0.0);
        assert_eq!(slider.linear_velocity.y, 0.0);
        assert!(
            (slider.transform.translation.x - 6.0).abs() < 1.0e-3,
            "{slider:?}"
        );
        assert!(ghost.mass_properties.available && slider.mass_properties.available);
    }

    #[test]
    fn short_chain_collides_with_terrain_and_repeats_exactly() {
        let run = || {
            let spatial = crate::spatial::RuntimeSpatialBridge::new();
            let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
            let world = bridge
                .create_world(NativeDynamicsWorldConfig {
                    gravity: NativeVec3 {
                        x: 0.0,
                        y: -9.81,
                        z: 0.0,
                    },
                })
                .unwrap();
            let ground = (-6..7).flat_map(|x| (-2..3).map(move |z| [x, -1, z]));
            bridge.active_world_mut(world.value).unwrap().bind_scene(
                u64::MAX,
                &VoxelCollisionScene::from_solid_voxels(1.0, 8, ground).unwrap(),
            );
            bridge
                .create_fixed_chain(NativeDynamicsFixedChainRequest {
                    world,
                    anchor: NativeVec3 {
                        x: 0.0,
                        y: 2.0,
                        z: 0.0,
                    },
                    end: NativeVec3 {
                        x: 4.0,
                        y: 2.0,
                        z: 0.0,
                    },
                    config: chain_config(1, 8),
                })
                .unwrap();
            let mut touched_ground = false;
            for _ in 0..300 {
                bridge
                    .step(&NativeDynamicsStepRequest {
                        world,
                        step_seconds: ONE_SIXTIETH_SECOND,
                        steps: 1,
                        actions: std::ptr::null(),
                        actions_len: 0,
                    })
                    .unwrap();
                touched_ground |= bridge
                    .active_world(world.value)
                    .unwrap()
                    .solver
                    .contacts()
                    .iter()
                    .any(|contact| contact.second.is_none());
                for index in 1..=8 {
                    let point = bridge
                        .read_chain_point(NativeDynamicsChainPointRequest {
                            world,
                            id: 1,
                            index,
                        })
                        .unwrap();
                    assert!(
                        point.position.y >= 0.13,
                        "bead passed through terrain: {}",
                        point.position.y
                    );
                }
            }
            assert!(touched_ground);
            assert!(
                bridge
                    .read_chain(NativeDynamicsChainRequest { world, id: 1 })
                    .unwrap()
                    .simulated
            );
            (0..=8)
                .map(|index| {
                    let point = bridge
                        .read_chain_point(NativeDynamicsChainPointRequest {
                            world,
                            id: 1,
                            index,
                        })
                        .unwrap()
                        .position;
                    [point.x, point.y, point.z]
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    /// A capsule a product moves kinematically at walking pace through a
    /// hanging chain pushes the beads aside without passing into them, ends
    /// where it was placed, and the chain settles back once it has gone.
    #[test]
    fn a_kinematic_capsule_walks_through_a_hanging_chain() {
        const WALK: f32 = 1.5;
        // The chain's damping, which a product tunes: it settles in seconds.
        const DAMPING: f32 = 2.0;
        const SETTLE: usize = 480;
        const CAPSULE_HALF_HEIGHT: f32 = 0.6;
        const CAPSULE_RADIUS: f32 = 0.3;
        const BEAD_RADIUS: f32 = 0.15;
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let ground = (-4..5).flat_map(|x| (-2..3).map(move |z| [x, -1, z]));
        bridge.active_world_mut(world.value).unwrap().bind_scene(
            u64::MAX,
            &VoxelCollisionScene::from_solid_voxels(1.0, 8, ground).unwrap(),
        );
        let mut chain = chain_config(1, 5);
        chain.radius = BEAD_RADIUS;
        chain.properties.linear_damping = DAMPING;
        chain.properties.angular_damping = DAMPING;
        bridge
            .create_fixed_chain(NativeDynamicsFixedChainRequest {
                world,
                anchor: NativeVec3 {
                    x: 0.0,
                    y: 3.0,
                    z: 0.0,
                },
                end: NativeVec3 {
                    x: 0.0,
                    y: 0.5,
                    z: 0.0,
                },
                config: chain,
            })
            .unwrap();
        let step = |bridge: &mut RuntimeDynamicsBridge| {
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap();
        };
        let beads = |bridge: &RuntimeDynamicsBridge| {
            (1..=5)
                .map(|index| {
                    bridge
                        .read_chain_point(NativeDynamicsChainPointRequest {
                            world,
                            id: 1,
                            index,
                        })
                        .unwrap()
                        .position
                })
                .collect::<Vec<_>>()
        };
        for _ in 0..120 {
            step(&mut bridge);
        }
        let rest = beads(&bridge);

        let start = NativeVec3 {
            x: -1.5,
            y: 1.5,
            z: 0.0,
        };
        let mut capsule = body_config(start).properties;
        capsule.mass = 80.0;
        let capsule = bridge
            .create_capsule_body(&NativeDynamicsCreateCapsuleBodyRequest {
                world,
                body: NativeDynamicsCapsuleBodyConfig {
                    transform: transform(start),
                    half_height: CAPSULE_HALF_HEIGHT,
                    radius: CAPSULE_RADIUS,
                    properties: capsule,
                },
            })
            .unwrap();
        // Distance from a bead centre to the capsule's axis.
        let to_axis = |bead: NativeVec3, centre: NativeVec3| {
            let y = bead.y.clamp(
                centre.y - CAPSULE_HALF_HEIGHT,
                centre.y + CAPSULE_HALF_HEIGHT,
            );
            ((bead.x - centre.x).powi(2) + (bead.y - y).powi(2) + (bead.z - centre.z).powi(2))
                .sqrt()
        };
        let mut placement = start;
        let (mut closest, mut widest, mut touched) = (f32::MAX, 0.0_f32, false);
        let ticks = 120;
        for _ in 0..ticks {
            placement.x += WALK / 60.0;
            bridge
                .move_body_kinematic(NativeDynamicsBodyKinematicRequest {
                    body: capsule,
                    transform: transform(placement),
                })
                .unwrap();
            step(&mut bridge);
            let read = bridge
                .read_world(NativeDynamicsWorldReadRequest { world })
                .unwrap();
            let contacts = unsafe { std::slice::from_raw_parts(read.contacts, read.contacts_len) };
            touched |= contacts.iter().any(|contact| {
                !contact.environment
                    && (contact.first.value == capsule.value
                        || contact.second.value == capsule.value)
            });
            let centre = bridge
                .read(NativeDynamicsReadRequest { body: capsule })
                .unwrap()
                .transform
                .translation;
            for (bead, rest) in beads(&bridge).into_iter().zip(&rest) {
                closest = closest.min(to_axis(bead, centre));
                widest = widest.max(((bead.x - rest.x).powi(2) + (bead.z - rest.z).powi(2)).sqrt());
            }
        }
        let passed = bridge
            .read(NativeDynamicsReadRequest { body: capsule })
            .unwrap();
        assert!(touched, "the capsule never met the chain");
        assert!(
            closest > CAPSULE_RADIUS + BEAD_RADIUS - 0.05,
            "a bead came within {closest} m of the capsule's axis"
        );
        assert!(widest > 0.3, "the chain swung only {widest} m aside");
        // Nothing pushed it: it is exactly where it was last placed, moving
        // at the pace it was moved.
        let at = passed.transform.translation;
        assert!(
            (at.x - placement.x).abs() < 1e-4
                && (at.y - placement.y).abs() < 1e-4
                && at.z.abs() < 1e-4,
            "{at:?}"
        );
        assert!((passed.linear_velocity.x - WALK).abs() < 1e-2, "{passed:?}");

        // Released, it keeps walking away; the chain settles back.
        bridge.release_body_kinematic(capsule).unwrap();
        let mut last = Vec::new();
        for tick in 0..SETTLE {
            step(&mut bridge);
            if tick == 0 {
                let walking = bridge
                    .read(NativeDynamicsReadRequest { body: capsule })
                    .unwrap();
                assert!(
                    (walking.linear_velocity.x - WALK).abs() < 0.05,
                    "{walking:?}"
                );
            }
            last = beads(&bridge);
        }
        let back = last
            .iter()
            .zip(&rest)
            .map(|(bead, rest)| {
                ((bead.x - rest.x).powi(2) + (bead.y - rest.y).powi(2) + (bead.z - rest.z).powi(2))
                    .sqrt()
            })
            .fold(0.0_f32, f32::max);
        // It comes to rest where it hung.
        assert!(back < 0.05, "the chain is still {back} m from rest");

        bridge.destroy_body(capsule).unwrap();
        assert!(bridge
            .move_body_kinematic(NativeDynamicsBodyKinematicRequest {
                body: capsule,
                transform: transform(placement),
            })
            .is_err());
        assert!(bridge.release_body_kinematic(capsule).is_err());
    }

    /// Thresholds a loose item might use: it may sleep below 0.5 m/s once it
    /// has stayed there for a tenth of a second.
    const QUICK_SLEEP: NativeDynamicsSleepThresholds = NativeDynamicsSleepThresholds {
        linear_speed: 0.5,
        seconds: 0.1,
    };

    /// A world with gravity over a voxel floor whose top is at y = 0.
    fn floored_world() -> (RuntimeDynamicsBridge, NativeDynamicsWorldHandle) {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let floor = (-4..5).flat_map(|x| (-2..3).map(move |z| [x, -1, z]));
        bridge.active_world_mut(world.value).unwrap().bind_scene(
            u64::MAX,
            &VoxelCollisionScene::from_solid_voxels(1.0, 8, floor).unwrap(),
        );
        (bridge, world)
    }

    /// A 0.5 m box held 1 m above the floor at `x`.
    fn dropped_box(
        bridge: &mut RuntimeDynamicsBridge,
        world: NativeDynamicsWorldHandle,
        x: f32,
        sleep: NativeDynamicsSleepThresholds,
    ) -> NativeDynamicsBodyHandle {
        let mut config = body_config(NativeVec3 { x, y: 1.0, z: 0.0 });
        config.half_extents = NativeVec3 {
            x: 0.25,
            y: 0.25,
            z: 0.25,
        };
        config.properties.gravity_scale = 1.0;
        config.properties.sleep = sleep;
        bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap()
    }

    fn step_with(
        bridge: &mut RuntimeDynamicsBridge,
        world: NativeDynamicsWorldHandle,
        actions: &[NativeDynamicsAction],
    ) {
        bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: actions.as_ptr(),
                actions_len: actions.len(),
            })
            .unwrap();
    }

    fn sleeping(bridge: &mut RuntimeDynamicsBridge, body: NativeDynamicsBodyHandle) -> bool {
        bridge
            .read(NativeDynamicsReadRequest { body })
            .unwrap()
            .sleeping
    }

    /// Steps until each body first reads asleep, returning those steps.
    fn steps_until_asleep(
        bridge: &mut RuntimeDynamicsBridge,
        world: NativeDynamicsWorldHandle,
        bodies: &[NativeDynamicsBodyHandle],
    ) -> Vec<usize> {
        const LIMIT: usize = 600;
        let mut asleep = vec![None; bodies.len()];
        for step in 1..=LIMIT {
            step_with(bridge, world, &[]);
            for (index, &body) in bodies.iter().enumerate() {
                if asleep[index].is_none() && sleeping(bridge, body) {
                    asleep[index] = Some(step);
                }
            }
            if asleep.iter().all(Option::is_some) {
                break;
            }
        }
        asleep
            .into_iter()
            .map(|step| step.expect("a box never slept"))
            .collect()
    }

    /// Two identical boxes dropped side by side: the one with raised sleep
    /// thresholds sleeps first, and the other still sleeps by the defaults.
    #[test]
    fn raised_sleep_thresholds_put_a_dropped_box_to_sleep_first() {
        let (mut bridge, world) = floored_world();
        let quick = dropped_box(&mut bridge, world, -1.0, QUICK_SLEEP);
        let default = dropped_box(
            &mut bridge,
            world,
            1.0,
            NativeDynamicsSleepThresholds::default(),
        );
        let asleep = steps_until_asleep(&mut bridge, world, &[quick, default]);
        // The default needs half a second of stillness, 30 steps.
        assert!(asleep[0] + 20 < asleep[1], "{asleep:?}");
        for body in [quick, default] {
            let rest = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
            assert!(
                (rest.transform.translation.y - 0.25).abs() < 0.02,
                "{rest:?}"
            );
        }
    }

    /// `UpdateBody` gives a falling body new thresholds where it is, and it
    /// sleeps by them.
    #[test]
    fn update_body_gives_a_live_body_new_sleep_thresholds() {
        let (mut bridge, world) = floored_world();
        let updated = dropped_box(
            &mut bridge,
            world,
            -1.0,
            NativeDynamicsSleepThresholds::default(),
        );
        let default = dropped_box(
            &mut bridge,
            world,
            1.0,
            NativeDynamicsSleepThresholds::default(),
        );
        for _ in 0..10 {
            step_with(&mut bridge, world, &[]);
        }
        let falling = bridge
            .read(NativeDynamicsReadRequest { body: updated })
            .unwrap();
        let mut properties = body_config(NativeVec3::default()).properties;
        properties.gravity_scale = 1.0;
        properties.linear_velocity = falling.linear_velocity;
        properties.sleep = QUICK_SLEEP;
        bridge
            .update_body(NativeDynamicsUpdateBodyRequest {
                body: updated,
                properties,
            })
            .unwrap();
        let moved = bridge
            .read(NativeDynamicsReadRequest { body: updated })
            .unwrap();
        assert_eq!(
            moved.transform.translation.y,
            falling.transform.translation.y
        );
        let asleep = steps_until_asleep(&mut bridge, world, &[updated, default]);
        assert!(asleep[0] + 20 < asleep[1], "{asleep:?}");
    }

    /// A body asleep by raised thresholds still wakes when an impulse
    /// reaches it and when a kinematic body walks into it.
    #[test]
    fn a_quick_sleeping_body_wakes_for_an_impulse_and_a_kinematic_push() {
        const WALK: f32 = 1.5;
        let (mut bridge, world) = floored_world();
        let item = dropped_box(&mut bridge, world, 0.0, QUICK_SLEEP);
        steps_until_asleep(&mut bridge, world, &[item]);
        let rest = bridge
            .read(NativeDynamicsReadRequest { body: item })
            .unwrap();

        let shove = NativeDynamicsAction {
            body: item,
            force: NativeVec3::default(),
            torque: NativeVec3::default(),
            impulse: NativeVec3 {
                x: 2.0,
                y: 0.0,
                z: 0.0,
            },
            torque_impulse: NativeVec3::default(),
            wake: true,
        };
        step_with(&mut bridge, world, &[shove]);
        let struck = bridge
            .read(NativeDynamicsReadRequest { body: item })
            .unwrap();
        assert!(
            !struck.sleeping && struck.linear_velocity.x > 0.5,
            "{struck:?}"
        );
        steps_until_asleep(&mut bridge, world, &[item]);
        let shoved = bridge
            .read(NativeDynamicsReadRequest { body: item })
            .unwrap();
        assert!(
            shoved.transform.translation.x > rest.transform.translation.x + 0.05,
            "{shoved:?}"
        );

        // A capsule walks along +x into the sleeping box and pushes it on.
        let start = NativeVec3 {
            x: shoved.transform.translation.x - 1.5,
            y: 0.9,
            z: 0.0,
        };
        let mut capsule = body_config(start).properties;
        capsule.mass = 80.0;
        let capsule = bridge
            .create_capsule_body(&NativeDynamicsCreateCapsuleBodyRequest {
                world,
                body: NativeDynamicsCapsuleBodyConfig {
                    transform: transform(start),
                    half_height: 0.6,
                    radius: 0.3,
                    properties: capsule,
                },
            })
            .unwrap();
        let mut placement = start;
        let mut woke = false;
        for _ in 0..90 {
            placement.x += WALK / 60.0;
            bridge
                .move_body_kinematic(NativeDynamicsBodyKinematicRequest {
                    body: capsule,
                    transform: transform(placement),
                })
                .unwrap();
            step_with(&mut bridge, world, &[]);
            woke |= !sleeping(&mut bridge, item);
        }
        let pushed = bridge
            .read(NativeDynamicsReadRequest { body: item })
            .unwrap();
        assert!(woke, "the walking capsule never woke the box");
        // Pushed ahead of the capsule, not passed into.
        assert!(
            pushed.transform.translation.x > placement.x + 0.3 + 0.25 - 0.05,
            "box at {:?}, capsule at {placement:?}",
            pushed.transform.translation
        );
    }

    #[test]
    fn chain_length_controls_reel_the_links() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        bridge
            .create_fixed_chain(NativeDynamicsFixedChainRequest {
                world,
                anchor: NativeVec3::default(),
                end: NativeVec3 {
                    x: 0.0,
                    y: -0.5,
                    z: 0.0,
                },
                config: chain_config(0, 1),
            })
            .unwrap();
        let control = NativeDynamicsChainLengthRequest {
            world,
            id: 0,
            target_length: 0.25,
            reel_speed: 0.25,
        };
        assert!(bridge
            .set_chain_length(NativeDynamicsChainLengthRequest {
                reel_speed: -1.0,
                ..control
            })
            .is_err());
        bridge.set_chain_length(control).unwrap();
        bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            })
            .unwrap();
        let query = NativeDynamicsChainRequest { world, id: 0 };
        let shortened = bridge.read_chain(query).unwrap();
        assert!((shortened.effective_length - (0.5 - 0.25 * ONE_SIXTIETH_SECOND)).abs() < 1e-6);
        assert_eq!(shortened.target_length, 0.25);
        bridge
            .set_chain_length(NativeDynamicsChainLengthRequest {
                target_length: 0.75,
                ..control
            })
            .unwrap();
        bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            })
            .unwrap();
        assert!((bridge.read_chain(query).unwrap().effective_length - 0.5).abs() < 1e-6);
    }

    #[test]
    fn chain_suppresses_adjacent_contacts_and_respects_self_collision_groups() {
        for self_collision in [true, false] {
            let spatial = crate::spatial::RuntimeSpatialBridge::new();
            let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
            let world = bridge
                .create_world(NativeDynamicsWorldConfig {
                    gravity: NativeVec3::default(),
                })
                .unwrap();
            let mut config = chain_config(1, 3);
            config.properties.collision_groups = 1;
            config.properties.collision_mask = if self_collision { u32::MAX } else { !1 };
            bridge
                .create_fixed_chain(NativeDynamicsFixedChainRequest {
                    world,
                    anchor: NativeVec3::default(),
                    end: NativeVec3 {
                        x: 0.03,
                        y: 0.0,
                        z: 0.0,
                    },
                    config,
                })
                .unwrap();
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap();
            let state = bridge.active_world(world.value).unwrap();
            let beads = state.chains[&1]
                .bodies
                .iter()
                .map(|bead| DynamicsBodyId(*bead))
                .collect::<Vec<_>>();
            for contact in state.solver.contacts() {
                assert_ne!((contact.first, contact.second), (beads[0], Some(beads[1])));
                assert_ne!((contact.first, contact.second), (beads[1], Some(beads[2])));
            }
            assert_eq!(
                state
                    .solver
                    .contacts()
                    .iter()
                    .any(|contact| contact.first == beads[0] && contact.second == Some(beads[2])),
                self_collision
            );
        }
    }

    #[test]
    fn anchor_observation_resolves_angular_velocity_and_reactions_apply_at_the_point() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let mut config = body_config(NativeVec3 {
            x: 3.0,
            y: 0.0,
            z: 0.0,
        });
        config.properties.linear_velocity.x = 1.0;
        config.properties.angular_velocity.z = 2.0;
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        let anchor = bridge
            .observe_anchor(NativeDynamicsObserveAnchorRequest {
                world,
                body,
                local_anchor: NativeVec3 {
                    x: 0.0,
                    y: 1.0,
                    z: 0.0,
                },
            })
            .unwrap();
        assert!(anchor.valid);
        assert_eq!(anchor.point.x, 3.0);
        assert_eq!(anchor.point.y, 1.0);
        assert_eq!(anchor.point_velocity.x, -1.0);
        let reaction = NativeDynamicsAnchorReaction {
            present: true,
            anchor,
            impulse: NativeVec3 {
                x: 2.0,
                y: 0.0,
                z: 0.0,
            },
        };
        let request = NativeDynamicsStepWithReactionsRequest {
            world,
            step_seconds: ONE_SIXTIETH_SECOND,
            steps: 1,
            actions: std::ptr::null(),
            actions_len: 0,
            reactions: &reaction,
            reactions_len: 1,
        };
        bridge.step_with_reactions(&request).unwrap();
        let after = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!((after.linear_velocity.x - 2.0).abs() < 1e-5);
        assert!((after.angular_velocity.z + 4.0).abs() < 1e-4);
        // A reaction is an ordinary impulse: repeating it applies it again.
        bridge.step_with_reactions(&request).unwrap();
        let again = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!((again.linear_velocity.x - 3.0).abs() < 1e-5);
        bridge.destroy_body(body).unwrap();
        assert!(bridge.step_with_reactions(&request).is_err());
    }

    #[test]
    fn character_reaction_and_dynamic_body_exchange_equal_and_opposite_momentum() {
        use engine_spatial::{
            CharacterControllerCommand, CharacterControllerConfig, CharacterControllerService,
            CharacterTetherRequest,
        };
        use entity_state::CharacterMotionComponent;
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let mut config = body_config(NativeVec3::default());
        config.properties.mass = 80.0;
        config.properties.linear_velocity.x = 1.0;
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        let anchor = bridge
            .observe_anchor(NativeDynamicsObserveAnchorRequest {
                world,
                body,
                local_anchor: NativeVec3::default(),
            })
            .unwrap();
        let mut motion = CharacterMotionComponent::at_rest(-3.0);
        motion.external_velocity = Vec3::new(0.0, -10.0, 0.0);
        let entity = EntityId::new(1);
        let mut entities =
            EntityState::from_definitions([EntityDefinition::new(entity, "character")
                .with_transform(Vec3::new(0.0, -3.0, 0.0))
                .with_character_motion(motion)])
            .unwrap();
        let mut controller = CharacterControllerConfig::default();
        controller.vertical.gravity = 0.0;
        controller.external_motion.external_decay_per_second = 0.0;
        controller.external_motion.authored_mass = 80.0;
        controller.external_motion.maximum_dynamic_impulse = 80.0;
        let tether = CharacterTetherRequest {
            anchor_id: anchor.body.value,
            anchor_point: native_vec3_value(anchor.point),
            anchor_velocity: native_vec3_value(anchor.point_velocity),
            anchor_response: [
                native_vec3_value(anchor.response_x),
                native_vec3_value(anchor.response_y),
                native_vec3_value(anchor.response_z),
            ],
            ..CharacterTetherRequest::fixed(1, Vec3::ZERO, 3.0)
        };
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
        let receipt = CharacterControllerService::default()
            .step(
                &mut entities,
                &scene,
                entity,
                &controller,
                CharacterControllerCommand {
                    tether: Some(tether),
                    ..CharacterControllerCommand::idle(ONE_SIXTIETH_SECOND, 1)
                },
            )
            .unwrap();
        let reaction = NativeDynamicsAnchorReaction {
            present: true,
            anchor,
            impulse: native_vec3(receipt.tether.reaction_impulse),
        };
        bridge
            .step_with_reactions(&NativeDynamicsStepWithReactionsRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
                reactions: &reaction,
                reactions_len: 1,
            })
            .unwrap();
        let body_after = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        let character_delta = (receipt.motion_after.controlled_velocity
            + receipt.motion_after.external_velocity
            - motion.external_velocity)
            * 80.0;
        let body_delta =
            (native_vec3_value(body_after.linear_velocity) - Vec3::new(1.0, 0.0, 0.0)) * 80.0;
        assert!((character_delta + body_delta).length() < 0.001);
        assert!(receipt.tether.saturated && receipt.tether.unresolved);
    }

    #[test]
    fn light_dynamic_anchor_does_not_create_catch_energy() {
        use engine_spatial::{
            CharacterControllerCommand, CharacterControllerConfig, CharacterControllerService,
            CharacterTetherRequest,
        };
        use entity_state::CharacterMotionComponent;
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let mut config = body_config(NativeVec3::default());
        config.properties.mass = 2.0;
        config.properties.continuous_collision = true;
        config.properties.linear_velocity.x = 1.0;
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        let mut motion = CharacterMotionComponent::at_rest(-3.0);
        motion.external_velocity = Vec3::new(0.0, -10.0, 0.0);
        let entity = EntityId::new(1);
        let mut entities =
            EntityState::from_definitions([EntityDefinition::new(entity, "character")
                .with_transform(Vec3::new(0.0, -3.0, 0.0))
                .with_character_motion(motion)])
            .unwrap();
        let mut controller = CharacterControllerConfig::default();
        controller.vertical.gravity = 0.0;
        controller.external_motion.external_decay_per_second = 0.0;
        controller.external_motion.authored_mass = 80.0;
        controller.external_motion.maximum_dynamic_impulse = 500.0;
        let mut service = CharacterControllerService::default();
        for tick in 1..=240 {
            let anchor = bridge
                .observe_anchor(NativeDynamicsObserveAnchorRequest {
                    world,
                    body,
                    local_anchor: NativeVec3::default(),
                })
                .unwrap();
            let tether = CharacterTetherRequest {
                anchor_id: anchor.body.value,
                anchor_point: native_vec3_value(anchor.point),
                anchor_velocity: native_vec3_value(anchor.point_velocity),
                anchor_response: [
                    native_vec3_value(anchor.response_x),
                    native_vec3_value(anchor.response_y),
                    native_vec3_value(anchor.response_z),
                ],
                ..CharacterTetherRequest::fixed(1, Vec3::ZERO, 3.0)
            };
            let scene = VoxelCollisionScene::from_solid_voxels(1.0, 8, []).unwrap();
            let receipt = service
                .step(
                    &mut entities,
                    &scene,
                    entity,
                    &controller,
                    CharacterControllerCommand {
                        tether: Some(tether),
                        ..CharacterControllerCommand::idle(ONE_SIXTIETH_SECOND, tick)
                    },
                )
                .unwrap();
            let reaction = NativeDynamicsAnchorReaction {
                present: true,
                anchor,
                impulse: native_vec3(receipt.tether.reaction_impulse),
            };
            bridge
                .step_with_reactions(&NativeDynamicsStepWithReactionsRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                    reactions: &reaction,
                    reactions_len: 1,
                })
                .unwrap();
            let body_after = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
            let character_velocity =
                receipt.motion_after.controlled_velocity + receipt.motion_after.external_velocity;
            let energy = 0.5 * 80.0 * character_velocity.length_squared()
                + native_vec3_value(body_after.linear_velocity).length_squared();
            assert!(energy <= 4001.01, "catch created energy: {energy}");
            let momentum =
                character_velocity * 80.0 + native_vec3_value(body_after.linear_velocity) * 2.0;
            assert!((momentum - Vec3::new(2.0, -800.0, 0.0)).length() < 0.02);
        }
    }

    #[test]
    fn tether_bridge_steps_and_invalidates_when_anchor_is_destroyed() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3 {
                    x: 0.0,
                    y: -9.81,
                    z: 0.0,
                },
            })
            .unwrap();
        let mut config = body_config(NativeVec3 {
            x: 0.0,
            y: -3.0,
            z: 0.0,
        });
        config.properties.gravity_scale = 1.0;
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        bridge
            .set_fixed_tether(NativeDynamicsFixedTetherRequest {
                world,
                body,
                local_anchor: NativeVec3::default(),
                world_anchor: NativeVec3::default(),
                config: NativeDynamicsTetherConfig {
                    id: 7,
                    maximum_length: 3.0,
                    target_length: 3.0,
                    reel_speed: 0.25,
                    contacts_enabled: true,
                },
            })
            .unwrap();
        let query = NativeDynamicsTetherRequest { world, id: 7 };
        assert!(!bridge.read_tether(query).unwrap().simulated);
        bridge
            .execute_step(world.value, ONE_SIXTIETH_SECOND, 1, &[])
            .unwrap();
        let readout = bridge.read_tether(query).unwrap();
        assert!(readout.present && readout.simulated && readout.caught && !readout.invalidated);
        assert!((readout.force_proxy - 19.62).abs() < 0.01);
        bridge.destroy_body(body).unwrap();
        let invalid = bridge.read_tether(query).unwrap();
        assert!(!invalid.present && invalid.invalidated);
        bridge
            .execute_step(world.value, ONE_SIXTIETH_SECOND, 1, &[])
            .unwrap();
        bridge.remove_tether(query).unwrap();
        assert!(!bridge.read_tether(query).unwrap().invalidated);
    }

    #[test]
    fn fast_bodies_step_without_a_motion_cap_and_shapes_share_validation() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let mut config = body_config(NativeVec3::default());
        config.properties.linear_velocity.x = 120.0; // Two units per step.
        let step = NativeDynamicsStepRequest {
            world,
            step_seconds: ONE_SIXTIETH_SECOND,
            steps: 1,
            actions: std::ptr::null(),
            actions_len: 0,
        };
        for continuous in [false, true] {
            config.properties.continuous_collision = continuous;
            let body = bridge
                .create_body(&NativeDynamicsCreateBodyRequest {
                    world,
                    body: config,
                })
                .unwrap();
            bridge.step(&step).unwrap();
            let moved = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
            assert!((moved.transform.translation.x - 2.0).abs() < 1e-4);
            bridge.destroy_body(body).unwrap();
        }

        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        config.properties.mass = f32::NAN;
        let generic_error = bridge
            .replace_body(NativeDynamicsReplaceBodyRequest {
                body,
                replacement: config,
            })
            .unwrap_err();
        let shape_error = bridge
            .create_cuboid_body(&NativeDynamicsCreateCuboidBodyRequest {
                world,
                body: NativeDynamicsCuboidBodyConfig {
                    transform: config.transform,
                    half_extents: config.half_extents,
                    properties: config.properties,
                },
            })
            .unwrap_err();
        assert_eq!(generic_error.code(), shape_error.code());
        assert_eq!(generic_error.to_string(), shape_error.to_string());
        // A refused replacement leaves the original body in place.
        assert!(bridge.read(NativeDynamicsReadRequest { body }).is_ok());
    }

    #[test]
    fn body_transforms_normalize_rotations_and_place_a_scaled_body_unscaled_with_a_warning() {
        let sink = runtime_diagnostics::RuntimeDiagnosticsSink::new(Default::default())
            .expect("diagnostics sink");
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        bridge.bind_diagnostics_sink(sink.clone());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let rotation = |x, y, z, w| NativeQuat { x, y, z, w };
        let norm = |value: NativeQuat| {
            (value.x * value.x + value.y * value.y + value.z * value.z + value.w * value.w).sqrt()
        };
        let mut config = body_config(NativeVec3::default());
        config.transform.rotation = rotation(0.0, 0.0, 0.0, 1.001);
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: config,
            })
            .unwrap();
        let read = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!((norm(read.transform.rotation) - 1.0).abs() < 1e-6);

        let reset = |rotation, translation| NativeDynamicsResetRequest {
            body,
            transform: NativeTransform {
                rotation,
                ..transform(translation)
            },
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
            sleeping: false,
        };
        bridge
            .reset(reset(rotation(0.0, 0.0, 0.0, 1.001), NativeVec3::default()))
            .unwrap();
        let read = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!((norm(read.transform.rotation) - 1.0).abs() < 1e-6);
        let half_turn = rotation(0.0, 2.0, 0.0, 0.0);
        bridge
            .reset(reset(half_turn, NativeVec3::default()))
            .unwrap();
        let turned = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!((turned.transform.rotation.y.abs() - 1.0).abs() < 1e-6);

        // A zero or non-finite pose never reaches the solver.
        for (rotation, x) in [
            (rotation(0.0, 0.0, 0.0, 0.0), 0.0),
            (rotation(f32::NAN, 0.0, 0.0, 1.0), 0.0),
            (rotation(0.0, 0.0, 0.0, f32::INFINITY), 0.0),
            (rotation(0.0, 0.0, 0.0, 1.0), f32::NAN),
        ] {
            let translation = NativeVec3 { x, y: 0.0, z: 0.0 };
            assert!(bridge.reset(reset(rotation, translation)).is_err());
            let mut refused = config;
            refused.transform = NativeTransform {
                rotation,
                ..transform(translation)
            };
            assert!(bridge
                .create_body(&NativeDynamicsCreateBodyRequest {
                    world,
                    body: refused,
                })
                .is_err());
        }
        let after = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert_eq!(
            (after.transform.translation.x, after.transform.rotation.y),
            (turned.transform.translation.x, turned.transform.rotation.y)
        );

        let replaced = bridge
            .replace_body(NativeDynamicsReplaceBodyRequest {
                body,
                replacement: config,
            })
            .unwrap();
        let read = bridge
            .read(NativeDynamicsReadRequest { body: replaced })
            .unwrap();
        assert!((norm(read.transform.rotation) - 1.0).abs() < 1e-6);

        // Bodies have no scale: a scaled one is placed unscaled. A negative
        // friction is taken as zero. Each warns once, after it is applied.
        assert!(sink.snapshot().events.is_empty());
        config.transform.scale.x = 2.0;
        config.properties.friction = -1.0;
        for _ in 0..2 {
            bridge
                .create_body(&NativeDynamicsCreateBodyRequest {
                    world,
                    body: config,
                })
                .unwrap();
        }
        let codes = sink
            .snapshot()
            .events
            .iter()
            .map(|event| event.code().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["CSHARP_DYNAMICS_BODY", "CSHARP_DYNAMICS_TRANSFORM"]);
    }

    #[test]
    fn an_impulse_at_a_point_off_centre_pushes_and_spins_a_body() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                }),
            })
            .unwrap();
        // Struck along +X above its centre: it moves along +X and turns
        // about -Z.
        let request = NativeDynamicsPointImpulseRequest {
            body,
            point: NativeVec3 {
                x: 0.0,
                y: 2.5,
                z: 0.0,
            },
            impulse: NativeVec3 {
                x: 1.0,
                y: 0.0,
                z: 0.0,
            },
        };
        let mut receipt: NativeOperationErrorReceipt = unsafe { std::mem::zeroed() };
        let context = (&mut bridge as *mut RuntimeDynamicsBridge).cast();
        assert_eq!(
            unsafe { ragdoll::apply_point_impulse(context, request, &mut receipt) },
            ABI_OK
        );
        let struck = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(
            struck.linear_velocity.x > 0.0,
            "{:?}",
            struck.linear_velocity
        );
        assert!(
            struck.angular_velocity.z < 0.0,
            "{:?}",
            struck.angular_velocity
        );
        bridge.destroy_body(body).unwrap();
        assert!(bridge.apply_point_impulse(request).is_err());
    }

    #[test]
    fn bridge_steps_resets_replaces_and_disposes_in_either_order() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                }),
            })
            .unwrap();
        let initial = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(initial.mass_properties.principal_inertia.x > 0.0);
        let actions = [NativeDynamicsAction {
            body,
            force: NativeVec3 {
                x: 2.0,
                y: 0.0,
                z: 0.0,
            },
            torque: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            impulse: NativeVec3::default(),
            torque_impulse: NativeVec3::default(),
            wake: true,
        }];
        bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: actions.as_ptr(),
                actions_len: actions.len(),
            })
            .unwrap();
        let driven = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(driven.linear_velocity.x > 0.0 && driven.angular_velocity.z > 0.0);
        bridge
            .reset(NativeDynamicsResetRequest {
                body,
                transform: transform(NativeVec3 {
                    x: 3.0,
                    y: 2.0,
                    z: 0.0,
                }),
                linear_velocity: NativeVec3::default(),
                angular_velocity: NativeVec3::default(),
                sleeping: false,
            })
            .unwrap();
        assert_eq!(
            bridge
                .read(NativeDynamicsReadRequest { body })
                .unwrap()
                .transform
                .translation
                .x,
            3.0
        );
        let replacement = bridge
            .replace_body(NativeDynamicsReplaceBodyRequest {
                body,
                replacement: body_config(NativeVec3::default()),
            })
            .unwrap();
        assert!(bridge.read(NativeDynamicsReadRequest { body }).is_err());
        bridge.destroy_body(body).unwrap();
        bridge.destroy_body(replacement).unwrap();
        bridge.destroy_world(world).unwrap();

        let parent_first_world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let parent_first_body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world: parent_first_world,
                body: body_config(NativeVec3::default()),
            })
            .unwrap();
        bridge.destroy_world(parent_first_world).unwrap();
        bridge.destroy_body(parent_first_body).unwrap();
    }

    /// Nothing is kept of what was destroyed: its handle, below the next one
    /// given, says so.
    #[test]
    fn destroyed_worlds_and_bodies_leave_nothing_behind_and_still_refuse() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let config = NativeDynamicsWorldConfig {
            gravity: NativeVec3::default(),
        };
        let mut last = None;
        for _ in 0..8 {
            let world = bridge.create_world(config).unwrap();
            let bodies = [0; 16].map(|_| {
                bridge
                    .create_body(&NativeDynamicsCreateBodyRequest {
                        world,
                        body: body_config(NativeVec3::default()),
                    })
                    .unwrap()
            });
            // Half go on their own, half with their world.
            for body in &bodies[..8] {
                bridge.destroy_body(*body).unwrap();
            }
            bridge.destroy_world(world).unwrap();
            last = Some((world, bodies));
        }
        assert!(bridge.worlds.live.is_empty() && bridge.bodies.live.is_empty());
        let (world, bodies) = last.unwrap();
        for body in [bodies[0], bodies[15]] {
            let refused = bridge.read(NativeDynamicsReadRequest { body }).unwrap_err();
            assert!(refused.to_string().contains("body handle was destroyed"));
            bridge.destroy_body(body).unwrap();
        }
        let refused = bridge.active_world(world.value).err().unwrap();
        assert!(refused.to_string().contains("world handle was destroyed"));
        // A handle never given is a mistake, not a destroyed one.
        for value in [0, world.value + 1] {
            let refused = bridge
                .destroy_world(NativeDynamicsWorldHandle { value })
                .unwrap_err();
            assert!(refused.to_string().contains("unknown world handle"));
        }
    }

    /// Copies one borrowed world result, as the generated managed caller does.
    fn world_facts(
        bridge: &mut RuntimeDynamicsBridge,
        world: NativeDynamicsWorldHandle,
    ) -> (u64, Vec<NativeDynamicsBodyFact>, Vec<NativeDynamicsContact>) {
        let result = bridge
            .read_world(NativeDynamicsWorldReadRequest { world })
            .unwrap();
        (
            result.generation,
            borrowed_copy(result.bodies, result.bodies_len),
            borrowed_copy(result.contacts, result.contacts_len),
        )
    }

    fn borrowed_copy<T: Copy>(pointer: *const T, len: usize) -> Vec<T> {
        match len {
            0 => Vec::new(),
            len => unsafe { std::slice::from_raw_parts(pointer, len) }.to_vec(),
        }
    }

    #[test]
    fn step_and_read_returns_ordered_borrowed_result_that_the_next_call_replaces() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let first = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3::default()),
            })
            .unwrap();
        let second = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3 {
                    x: 2.0,
                    y: 0.0,
                    z: 0.0,
                }),
            })
            .unwrap();
        let actions = [NativeDynamicsAction {
            body: first,
            force: NativeVec3 {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            torque: NativeVec3::default(),
            impulse: NativeVec3::default(),
            torque_impulse: NativeVec3::default(),
            wake: true,
        }];
        let step = |bridge: &mut RuntimeDynamicsBridge,
                    actions: &[NativeDynamicsAction],
                    bodies: &[NativeDynamicsBodyHandle]| {
            let result = bridge
                .step_and_read(&NativeDynamicsStepAndReadRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: actions.as_ptr(),
                    actions_len: actions.len(),
                    bodies: bodies.as_ptr(),
                    bodies_len: bodies.len(),
                })
                .unwrap();
            (
                result.generation,
                borrowed_copy(result.bodies, result.bodies_len),
            )
        };

        let (ordinary_generation, ordinary) = step(&mut bridge, &actions, &[second, first]);
        assert_eq!(ordinary.len(), 2);
        assert_eq!(ordinary[0].body.value, second.value);
        assert_eq!(ordinary[1].body.value, first.value);
        assert!(ordinary[1].readout.linear_velocity.x > 0.0);

        // An empty selection still steps exactly once.
        let (empty_generation, empty) = step(&mut bridge, &[], &[]);
        assert!(empty.is_empty());
        assert_eq!(empty_generation, ordinary_generation + 1);

        // A larger selection grows the bridge buffer inside the one call; the
        // step is not repeated to fit the result.
        let many = [first, second, first, second, first, second, first, second];
        let (grown_generation, grown) = step(&mut bridge, &[], &many);
        assert_eq!(grown_generation, empty_generation + 1);
        assert_eq!(grown.len(), many.len());
        for (fact, body) in grown.iter().zip(many) {
            assert_eq!(fact.body.value, body.value);
        }
        assert_eq!(bridge.body_facts.len(), many.len());
    }

    #[test]
    fn bridge_exposes_full_dynamic_shape_properties_replacement_and_bounded_world_readouts() {
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let properties = NativeDynamicsBodyProperties {
            mass: 4.0,
            mass_policy: NativeDynamicsMassPolicy::default(),
            linear_velocity: NativeVec3::default(),
            angular_velocity: NativeVec3::default(),
            axis_locks: NativeAxisLocks {
                translation_x: true,
                translation_y: false,
                translation_z: false,
                rotation_x: false,
                rotation_y: true,
                rotation_z: false,
            },
            linear_damping: 0.2,
            angular_damping: 0.3,
            gravity_scale: 0.5,
            friction: 0.8,
            restitution: 0.4,
            collision_groups: 2,
            collision_mask: 4,
            enabled: true,
            sleeping: false,
            continuous_collision: true,
            sleep: Default::default(),
        };
        let generic = NativeDynamicsBodyConfig {
            properties,
            ..body_config(NativeVec3::default())
        };
        let shape_specific = NativeDynamicsCuboidBodyConfig {
            transform: generic.transform,
            half_extents: generic.half_extents,
            properties,
        };
        assert_eq!(
            cuboid_body_config(generic).unwrap().body,
            cuboid_body_properties_config(shape_specific).unwrap().body,
        );
        let cuboid = bridge
            .create_cuboid_body(&NativeDynamicsCreateCuboidBodyRequest {
                world,
                body: NativeDynamicsCuboidBodyConfig {
                    transform: transform(NativeVec3::default()),
                    half_extents: NativeVec3 {
                        x: 0.25,
                        y: 0.5,
                        z: 0.75,
                    },
                    properties,
                },
            })
            .unwrap();
        let (_, bodies, _) = world_facts(&mut bridge, world);
        assert_eq!(bodies.len(), 1);
        assert!(
            bodies[0].body.value == cuboid.value && bodies[0].readout.mass_properties.available
        );
        bridge
            .update_body(NativeDynamicsUpdateBodyRequest {
                body: cuboid,
                properties: NativeDynamicsBodyProperties {
                    sleeping: true,
                    ..properties
                },
            })
            .unwrap();
        assert!(
            bridge
                .read(NativeDynamicsReadRequest { body: cuboid })
                .unwrap()
                .sleeping
        );
        let capsule = bridge
            .create_capsule_body(&NativeDynamicsCreateCapsuleBodyRequest {
                world,
                body: NativeDynamicsCapsuleBodyConfig {
                    transform: transform(NativeVec3 {
                        x: 2.0,
                        y: 0.0,
                        z: 0.0,
                    }),
                    half_height: 0.75,
                    radius: 0.25,
                    properties,
                },
            })
            .unwrap();
        assert!(
            !bridge
                .read(NativeDynamicsReadRequest { body: capsule })
                .unwrap()
                .mass_properties
                .available
        );
        let sphere = bridge
            .replace_sphere_body(NativeDynamicsReplaceSphereBodyRequest {
                body: cuboid,
                replacement: NativeDynamicsSphereBodyPropertiesConfig {
                    transform: transform(NativeVec3::default()),
                    radius: 0.5,
                    properties,
                },
            })
            .unwrap();
        assert!(bridge
            .read(NativeDynamicsReadRequest { body: cuboid })
            .is_err());
        assert!(
            bridge
                .read(NativeDynamicsReadRequest { body: sphere })
                .unwrap()
                .mass_properties
                .available
        );
        bridge.destroy_body(cuboid).unwrap();
        bridge.destroy_body(sphere).unwrap();
        bridge.destroy_body(capsule).unwrap();
        bridge.destroy_world(world).unwrap();
    }

    #[test]
    fn bind_world_collision_uses_the_spatial_scene() {
        let mut spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let spatial_api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let vertices = [
            NativeVec3 {
                x: -10.0,
                y: 0.0,
                z: -10.0,
            },
            NativeVec3 {
                x: 10.0,
                y: 0.0,
                z: -10.0,
            },
            NativeVec3 {
                x: 10.0,
                y: 0.0,
                z: 10.0,
            },
            NativeVec3 {
                x: -10.0,
                y: 0.0,
                z: 10.0,
            },
        ];
        let assets = [NativeStaticMeshAsset {
            id: 1,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            first_triangle: 0,
            triangle_count: 2,
        }];
        let triangles = [
            NativeTriangle { a: 0, b: 1, c: 2 },
            NativeTriangle { a: 0, b: 2, c: 3 },
        ];
        let instances = [NativeStaticMeshInstance {
            id: 1,
            asset: 1,
            transform: transform(NativeVec3::default()),
        }];
        let request = NativeCollisionReplaceRequest {
            session,
            assets: assets.as_ptr(),
            assets_len: assets.len(),
            vertices: vertices.as_ptr(),
            vertices_len: vertices.len(),
            triangles: triangles.as_ptr(),
            triangles_len: triangles.len(),
            instances: instances.as_ptr(),
            instances_len: instances.len(),
        };
        let mut replace = NativeCollisionReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (spatial_api.replace_collision)(
                    spatial_api.context,
                    &request,
                    &mut replace,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(replace.instance_count, 1);

        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3 {
                    x: 0.0,
                    y: 0.4,
                    z: 0.0,
                }),
            })
            .unwrap();
        assert_eq!(
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap()
                .contact_count,
            0
        );

        bridge
            .bind_world_collision(NativeDynamicsWorldCollisionBindingRequest {
                world,
                spatial_session: session,
            })
            .unwrap();
        let contact = bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            })
            .unwrap();
        assert!(contact.contact_count > 0);
        let indexed = world_facts(&mut bridge, world).2[0];
        assert!(
            indexed.environment && indexed.first.value == body.value && indexed.second.value == 0
        );

        let readout = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(bridge
            .bind_world_collision(NativeDynamicsWorldCollisionBindingRequest {
                world,
                spatial_session: NativeSpatialSessionHandle { value: u64::MAX },
            })
            .is_err());
        let after_rejected_bind = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert_eq!(
            [
                after_rejected_bind.transform.translation.x,
                after_rejected_bind.transform.translation.y,
                after_rejected_bind.transform.translation.z,
                after_rejected_bind.linear_velocity.x,
                after_rejected_bind.linear_velocity.y,
                after_rejected_bind.linear_velocity.z,
            ],
            [
                readout.transform.translation.x,
                readout.transform.translation.y,
                readout.transform.translation.z,
                readout.linear_velocity.x,
                readout.linear_velocity.y,
                readout.linear_velocity.z,
            ]
        );
        assert!(
            bridge
                .step(&NativeDynamicsStepRequest {
                    world,
                    step_seconds: ONE_SIXTIETH_SECOND,
                    steps: 1,
                    actions: std::ptr::null(),
                    actions_len: 0,
                })
                .unwrap()
                .contact_count
                > 0
        );
    }

    #[test]
    fn rebase_world_origin_moves_bodies_ropes_and_environment_together() {
        let mut spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let spatial_api = crate::spatial::api(&mut spatial);
        let world_origin_api = crate::world_origin::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let vertices = [
            NativeVec3 {
                x: -10.0,
                y: 0.0,
                z: -10.0,
            },
            NativeVec3 {
                x: 10.0,
                y: 0.0,
                z: -10.0,
            },
            NativeVec3 {
                x: 10.0,
                y: 0.0,
                z: 10.0,
            },
            NativeVec3 {
                x: -10.0,
                y: 0.0,
                z: 10.0,
            },
        ];
        let assets = [NativeStaticMeshAsset {
            id: 1,
            mesh_resource: NativeMeshResourceReference { value: 0 },
            first_vertex: 0,
            vertex_count: vertices.len() as u32,
            first_triangle: 0,
            triangle_count: 2,
        }];
        let triangles = [
            NativeTriangle { a: 0, b: 1, c: 2 },
            NativeTriangle { a: 0, b: 2, c: 3 },
        ];
        let instances = [NativeStaticMeshInstance {
            id: 1,
            asset: 1,
            transform: transform(NativeVec3::default()),
        }];
        let mut collision = NativeCollisionReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (spatial_api.replace_collision)(
                    spatial_api.context,
                    &NativeCollisionReplaceRequest {
                        session,
                        assets: assets.as_ptr(),
                        assets_len: assets.len(),
                        vertices: vertices.as_ptr(),
                        vertices_len: vertices.len(),
                        triangles: triangles.as_ptr(),
                        triangles_len: triangles.len(),
                        instances: instances.as_ptr(),
                        instances_len: instances.len(),
                    },
                    &mut collision,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: NativeVec3::default(),
            })
            .unwrap();
        let body = bridge
            .create_body(&NativeDynamicsCreateBodyRequest {
                world,
                body: body_config(NativeVec3 {
                    x: 0.0,
                    y: 0.4,
                    z: 0.0,
                }),
            })
            .unwrap();
        bridge
            .bind_world_collision(NativeDynamicsWorldCollisionBindingRequest {
                world,
                spatial_session: session,
            })
            .unwrap();
        let step = bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            })
            .unwrap();
        assert!(step.contact_count > 0);
        bridge
            .set_fixed_tether(NativeDynamicsFixedTetherRequest {
                world,
                body,
                local_anchor: NativeVec3::default(),
                world_anchor: NativeVec3 {
                    x: 0.0,
                    y: 2.0,
                    z: 0.0,
                },
                config: NativeDynamicsTetherConfig {
                    id: 71,
                    maximum_length: 3.0,
                    target_length: 3.0,
                    reel_speed: 0.0,
                    contacts_enabled: false,
                },
            })
            .unwrap();

        let prepare = NativeWorldOriginPrepareRequest {
            session,
            target_cell_x: 5,
            target_cell_y: 0,
            target_cell_z: 0,
            entities: std::ptr::null(),
            entities_len: 0,
            exclude_outside_envelope: false,
        };
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        assert_eq!(
            unsafe {
                (world_origin_api.prepare)(
                    world_origin_api.context,
                    &prepare,
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut receipt = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (world_origin_api.commit)(
                    world_origin_api.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let (before_generation, _, before_contacts) = world_facts(&mut bridge, world);
        let before_body = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        let before_contact = before_contacts[0];
        bridge
            .rebase_world_origin(NativeDynamicsRebaseWorldOriginRequest {
                world,
                spatial_session: session,
                receipt,
            })
            .unwrap();
        let rebased_tether = bridge
            .active_world(world.value)
            .unwrap()
            .solver
            .tether(71)
            .unwrap();
        assert_eq!(
            rebased_tether.first,
            DynamicsTetherEndpoint::Fixed([-5.0, 2.0, 0.0])
        );
        assert_eq!(rebased_tether.maximum_length, 3.0);
        assert_eq!(
            rebased_tether.second,
            DynamicsTetherEndpoint::Body {
                body: DynamicsBodyId(body.value),
                local_anchor: [0.0; 3]
            }
        );
        let (after_generation, _, after_contacts) = world_facts(&mut bridge, world);
        let after_body = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        let after_contact = after_contacts[0];
        assert_eq!(after_generation, before_generation);
        assert_eq!(
            after_body.transform.translation.x,
            before_body.transform.translation.x - 5.0
        );
        assert_eq!(
            after_body.transform.translation.y,
            before_body.transform.translation.y
        );
        assert_eq!(
            after_body.transform.rotation.w,
            before_body.transform.rotation.w
        );
        assert_eq!(after_body.linear_velocity.x, before_body.linear_velocity.x);
        assert_eq!(
            after_body.angular_velocity.y,
            before_body.angular_velocity.y
        );
        assert_eq!(after_body.sleeping, before_body.sleeping);
        assert!(after_contact.environment);
        assert_eq!(after_contact.first.value, before_contact.first.value);
        assert_eq!(
            after_contact.impulse_magnitude,
            before_contact.impulse_magnitude
        );

        // The rebased floor is still under the body.
        let step = bridge
            .step(&NativeDynamicsStepRequest {
                world,
                step_seconds: ONE_SIXTIETH_SECOND,
                steps: 1,
                actions: std::ptr::null(),
                actions_len: 0,
            })
            .unwrap();
        assert!(step.contact_count > 0);
        let stepped = bridge.read(NativeDynamicsReadRequest { body }).unwrap();
        assert!(
            (stepped.transform.translation.x - after_body.transform.translation.x).abs() < 0.01
        );
        assert!(bridge
            .rebase_world_origin(NativeDynamicsRebaseWorldOriginRequest {
                world,
                spatial_session: NativeSpatialSessionHandle { value: u64::MAX },
                receipt,
            })
            .is_err());
    }
}
