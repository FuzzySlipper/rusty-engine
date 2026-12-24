use engine_spatial::{CharacterDynamics, DynamicsAnchorObservation, DynamicsRayFilter};

use super::*;

pub(crate) fn native_anchor_observation(
    body: NativeDynamicsBodyReference,
    local_anchor: NativeVec3,
    value: DynamicsAnchorObservation,
) -> NativeDynamicsAnchorObservation {
    let [response_x, response_y, response_z] =
        value.response.map(|along| native_vec3(vec3_f32(along)));
    NativeDynamicsAnchorObservation {
        valid: true,
        body,
        local_anchor,
        point: native_vec3(vec3_f32(value.point)),
        point_velocity: native_vec3(vec3_f32(value.point_velocity)),
        center_of_mass: native_vec3(vec3_f32(value.center_of_mass)),
        response_x,
        response_y,
        response_z,
    }
}

impl RuntimeDynamicsBridge {
    pub(super) fn observe_anchor(
        &mut self,
        request: NativeDynamicsObserveAnchorRequest,
    ) -> Result<NativeDynamicsAnchorObservation, CsharpEngineServicesError> {
        self.world_body(
            request.world.value,
            request.body.value,
            "CSHARP_DYNAMICS_ANCHOR",
        )?;
        // A read returned to the product: a local anchor that is not finite
        // reads as points that are not, with one warning.
        let local = native_vec3_value(request.local_anchor);
        if !finite_vec3(local) {
            self.warnings.warn("CSHARP_DYNAMICS_ANCHOR", || {
                "a Dynamics anchor observation had a local anchor that is not finite; it read as given".to_owned()
            });
        }
        let body = NativeDynamicsBodyReference {
            value: request.body.value,
        };
        let observation = self
            .active_world(request.world.value)?
            .solver
            .observe_anchor(DynamicsBodyId(request.body.value), vec3_f64(local));
        Ok(observation.map_or_else(
            || NativeDynamicsAnchorObservation {
                body,
                local_anchor: request.local_anchor,
                ..Default::default()
            },
            |observation| native_anchor_observation(body, request.local_anchor, observation),
        ))
    }

    /// The bodies a character step asked for.
    pub(crate) fn character_dynamics(
        &self,
        request: &NativeCharacterDynamics,
    ) -> Result<CharacterDynamics<'_>, CsharpEngineServicesError> {
        Ok(CharacterDynamics {
            solver: &self.active_world(request.world.value)?.solver,
            filter: DynamicsRayFilter {
                collision_mask: request.collision_mask,
                ignore: (request.ignore.value != 0).then_some(DynamicsBodyId(request.ignore.value)),
            },
            solid_mass: f64::from(request.solid_mass),
        })
    }

    /// Step with the product's actions plus each reaction as an impulse at its
    /// observed anchor point.
    pub(super) fn step_with_reactions(
        &mut self,
        request: &NativeDynamicsStepWithReactionsRequest,
    ) -> Result<NativeDynamicsStepReceipt, CsharpEngineServicesError> {
        let actions =
            unsafe { borrowed_slice(request.actions, request.actions_len, "dynamics actions") }?;
        let reactions = unsafe {
            borrowed_slice(request.reactions, request.reactions_len, "anchor reactions")
        }?;
        let mut actions = Self::step_actions(actions);
        self.add_reactions(request.world.value, reactions, &mut actions)?;
        self.execute_step(
            request.world.value,
            request.step_seconds,
            request.steps,
            &actions,
        )
    }

    pub(super) fn add_reactions(
        &self,
        world: u64,
        reactions: &[NativeDynamicsAnchorReaction],
        actions: &mut Vec<DynamicsAction>,
    ) -> Result<(), CsharpEngineServicesError> {
        let solver = &self.active_world(world)?.solver;
        for reaction in reactions.iter().filter(|reaction| reaction.present) {
            // One that is awake falls asleep by how it moves, or a character
            // that stands on it would keep it up.
            let id = DynamicsBodyId(reaction.anchor.body.value);
            let asleep = solver.body(id).is_some_and(|body| body.sleeping);
            let impulse = native_vec3_value(reaction.impulse);
            let lever = native_vec3_value(reaction.anchor.point)
                - native_vec3_value(reaction.anchor.center_of_mass);
            actions.push(DynamicsAction {
                body: id,
                force: [0.0; 3],
                torque: [0.0; 3],
                impulse: vec3_f64(impulse),
                torque_impulse: vec3_f64(lever.cross(impulse)),
                wake: asleep,
            });
        }
        Ok(())
    }
}

pub(super) unsafe extern "C" fn observe_anchor(
    context: *mut c_void,
    request: NativeDynamicsObserveAnchorRequest,
    output: *mut NativeDynamicsAnchorObservation,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeDynamicsBridge| bridge.observe_anchor(request),
    )
}
pub(super) unsafe extern "C" fn step_with_reactions(
    context: *mut c_void,
    request: *const NativeDynamicsStepWithReactionsRequest,
    output: *mut NativeDynamicsStepReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        operation_error,
        |bridge: &mut RuntimeDynamicsBridge| bridge.step_with_reactions(&*request),
    )
}
