use super::*;

impl RuntimeAppearanceState {
    fn unindex_light_parent(&mut self, handle: u64, fact: &RuntimeLightFact) {
        let Some(parent) = fact.parent_object_id else {
            return;
        };
        if let Some(lights) = self.parented_lights.get_mut(&parent) {
            lights.remove(&handle);
            if lights.is_empty() {
                self.parented_lights.remove(&parent);
            }
        }
    }
}

/// A product's light, with what it perceived and drew as given, for the
/// caller to warn of once the request is applied.
pub(crate) fn native_light_descriptor(
    descriptor: NativeLightDescriptor,
) -> Result<(LightDescriptor, Option<String>), CsharpEngineServicesError> {
    let shadow_intent = match descriptor.shadow_intent {
        NativeLightShadowIntent::Disabled => LightShadowIntent::Disabled,
        NativeLightShadowIntent::Requested => LightShadowIntent::Requested,
    };
    let color = native_vec3_array(descriptor.color);
    let position = native_vec3_array(descriptor.position);
    let direction = native_vec3_array(descriptor.direction);
    let range = descriptor.has_range.then_some(descriptor.range);
    let shadow = LightShadowSettings {
        resolution: descriptor.shadow_resolution,
        priority: descriptor.shadow_priority,
        soft: descriptor.shadow_soft,
        sky_centre: match descriptor.kind {
            NativeLightKind::Ambient => position,
            _ => [0.0; 3],
        },
    };
    let light = match descriptor.kind {
        NativeLightKind::Ambient => LightDescriptor::Ambient {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            range,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Hemisphere => LightDescriptor::Hemisphere {
            color,
            ground_color: native_vec3_array(descriptor.ground_color),
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
        },
        NativeLightKind::Directional => LightDescriptor::Directional {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            direction,
            range,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Point => LightDescriptor::Point {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            position,
            range,
            decay: descriptor.decay,
            shadow_intent,
            shadow,
        },
        NativeLightKind::Spot => LightDescriptor::Spot {
            color,
            intensity: descriptor.intensity,
            enabled: descriptor.enabled,
            position,
            direction,
            range,
            decay: descriptor.decay,
            outer_angle_radians: descriptor.outer_angle_radians,
            penumbra: descriptor.penumbra,
            shadow_intent,
            shadow,
        },
    };
    let perceived = light.validate().map_err(|error| {
        CsharpEngineServicesError::new(
            "CSHARP_LIGHT_DESCRIPTOR",
            format!("invalid light descriptor: {error:?}"),
        )
    })?;
    Ok((
        light,
        perceived.map(|perceived| format!("light is drawn as given: {perceived:?}")),
    ))
}

impl RuntimeAppearanceBridge {
    pub(super) fn create_light(
        &mut self,
        request: NativeLightRequest,
    ) -> Result<NativeLightHandle, CsharpEngineServicesError> {
        let (fact, perceived) = runtime_light_fact(request)?;
        let call = &mut self.call;
        if call.state.light_owners.contains_key(&fact.light_id) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a live light",
            ));
        }
        let handle = call.state.next_light;
        let next_light = handle + 1;
        set_light(call, None, handle, fact)?;
        call.state.next_light = next_light;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(NativeLightHandle { value: handle })
    }

    pub(super) fn update_light(
        &mut self,
        request: NativeLightUpdateRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let (replacement, perceived) = runtime_light_fact(request.replacement)?;
        let call = &mut self.call;
        if !call.state.lights.contains_key(&request.light.value) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_HANDLE",
                "light handle is not live",
            ));
        }
        if call
            .state
            .light_owners
            .get(&replacement.light_id)
            .is_some_and(|owner| *owner != request.light.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a different live light",
            ));
        }
        set_light(
            call,
            Some(request.light.value),
            request.light.value,
            replacement,
        )?;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(())
    }

    pub(super) fn replace_light(
        &mut self,
        request: NativeLightUpdateRequest,
    ) -> Result<NativeLightHandle, CsharpEngineServicesError> {
        let (replacement, perceived) = runtime_light_fact(request.replacement)?;
        let call = &mut self.call;
        if call
            .state
            .light_owners
            .get(&replacement.light_id)
            .is_some_and(|owner| *owner != request.light.value)
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_LIGHT_LOGICAL_ID",
                "logical light id is already owned by a live light",
            ));
        }
        let handle = call.state.next_light;
        let next_light = handle + 1;
        let previous = call
            .state
            .lights
            .contains_key(&request.light.value)
            .then_some(request.light.value);
        set_light(call, previous, handle, replacement)?;
        call.state.next_light = next_light;
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        Ok(NativeLightHandle { value: handle })
    }

    pub(super) fn destroy_light(
        &mut self,
        light: NativeLightHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let call = &mut self.call;
        if let Some(fact) = call.state.lights.get(&light.value) {
            let id = fact.light_id;
            if !call.state.pending_lights.contains(&light.value) {
                project_light_change(call, &[], &[id])?;
            }
            if let Some(fact) = call.state.lights.remove(&light.value) {
                call.state.unindex_light_parent(light.value, &fact);
            }
            call.state.light_owners.remove(&id);
            call.state.pending_lights.remove(&light.value);
        }
        // A successful replacement turns the prior generated owner into a
        // tombstone, so a later IDisposable release is ordinary teardown.
        Ok(())
    }

    pub(super) fn read_light(
        &mut self,
        light: NativeLightHandle,
    ) -> Result<NativeLightReadout, CsharpEngineServicesError> {
        let call = &self.call;
        let fact = call.state.lights.get(&light.value).ok_or_else(|| {
            CsharpEngineServicesError::new("CSHARP_LIGHT_HANDLE", "light handle is not live")
        })?;
        Ok(native_light_readout(fact))
    }
}

/// Projects changed lights. A refused change leaves the retained lights unchanged.
fn project_light_change(
    call: &mut RuntimeAppearanceCall,
    facts: &[RuntimeLightFact],
    removals: &[u64],
) -> Result<(), CsharpEngineServicesError> {
    let frame = call
        .state
        .projector
        .apply_lights(facts, removals)
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_LIGHT_PROJECTION", format!("{error:?}"))
        })?;
    push_extra_frame(call, frame);
    Ok(())
}

/// Makes `fact` the light under `handle`, replacing the live light under
/// `previous` (the same handle for an update). A light whose parent object is
/// not in the published scene waits, unprojected, for a snapshot that
/// publishes it; a refused change leaves the lights as they were.
fn set_light(
    call: &mut RuntimeAppearanceCall,
    previous: Option<u64>,
    handle: u64,
    fact: RuntimeLightFact,
) -> Result<(), CsharpEngineServicesError> {
    let state = &call.state;
    let ready = fact
        .parent_object_id
        .is_none_or(|parent| state.projector.object_handle(parent).is_some());
    // A shown previous light leaves the scene when the replacement waits or
    // takes another logical id; otherwise the replacement updates it.
    let removals: Vec<u64> = previous
        .filter(|previous| !state.pending_lights.contains(previous))
        .and_then(|previous| state.lights.get(&previous))
        .map(|shown| shown.light_id)
        .filter(|id| !ready || *id != fact.light_id)
        .into_iter()
        .collect();
    // The descriptor was validated on entry, so a waiting light cannot fail
    // the publish that shows it.
    let puts = if ready {
        std::slice::from_ref(&fact)
    } else {
        &[]
    };
    if !puts.is_empty() || !removals.is_empty() {
        project_light_change(call, puts, &removals)?;
    }
    let state = &mut call.state;
    if let Some(previous) = previous {
        if let Some(shown) = state.lights.remove(&previous) {
            state.light_owners.remove(&shown.light_id);
            state.unindex_light_parent(previous, &shown);
        }
        state.pending_lights.remove(&previous);
    }
    if !ready {
        state.pending_lights.insert(handle);
    }
    if let Some(parent) = fact.parent_object_id {
        state
            .parented_lights
            .entry(parent)
            .or_default()
            .insert(handle);
    }
    state.light_owners.insert(fact.light_id, handle);
    state.lights.insert(handle, fact);
    Ok(())
}

fn runtime_light_fact(
    request: NativeLightRequest,
) -> Result<(RuntimeLightFact, Option<String>), CsharpEngineServicesError> {
    let (light, perceived) = native_light_descriptor(request.descriptor)?;
    let fact = RuntimeLightFact {
        light_id: request.logical_id,
        parent_object_id: request
            .has_parent_object
            .then_some(request.parent_object_id),
        light,
    };
    Ok((fact, perceived))
}

pub(super) fn native_light_readout(fact: &RuntimeLightFact) -> NativeLightReadout {
    let (
        kind,
        color,
        intensity,
        enabled,
        position,
        direction,
        range,
        decay,
        outer_angle_radians,
        penumbra,
        shadow_intent,
        ground_color,
    ) = match &fact.light {
        LightDescriptor::Ambient {
            color,
            intensity,
            enabled,
            range,
            shadow_intent,
            shadow,
        } => (
            NativeLightKind::Ambient,
            *color,
            *intensity,
            *enabled,
            shadow.sky_centre,
            [0.0; 3],
            *range,
            0.0,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Hemisphere {
            color,
            ground_color,
            intensity,
            enabled,
        } => (
            NativeLightKind::Hemisphere,
            *color,
            *intensity,
            *enabled,
            [0.0; 3],
            [0.0; 3],
            None,
            0.0,
            0.0,
            0.0,
            LightShadowIntent::Disabled,
            *ground_color,
        ),
        LightDescriptor::Directional {
            color,
            intensity,
            enabled,
            direction,
            range,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Directional,
            *color,
            *intensity,
            *enabled,
            [0.0; 3],
            *direction,
            *range,
            0.0,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Point {
            color,
            intensity,
            enabled,
            position,
            range,
            decay,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Point,
            *color,
            *intensity,
            *enabled,
            *position,
            [0.0; 3],
            *range,
            *decay,
            0.0,
            0.0,
            *shadow_intent,
            [0.0; 3],
        ),
        LightDescriptor::Spot {
            color,
            intensity,
            enabled,
            position,
            direction,
            range,
            decay,
            outer_angle_radians,
            penumbra,
            shadow_intent,
            ..
        } => (
            NativeLightKind::Spot,
            *color,
            *intensity,
            *enabled,
            *position,
            *direction,
            *range,
            *decay,
            *outer_angle_radians,
            *penumbra,
            *shadow_intent,
            [0.0; 3],
        ),
    };
    let shadow = fact.light.shadow_settings();
    NativeLightReadout {
        logical_id: fact.light_id,
        has_parent_object: fact.parent_object_id.is_some(),
        parent_object_id: fact.parent_object_id.unwrap_or_default(),
        descriptor: NativeLightDescriptor {
            kind,
            color: NativeVec3 {
                x: color[0],
                y: color[1],
                z: color[2],
            },
            intensity,
            enabled,
            position: NativeVec3 {
                x: position[0],
                y: position[1],
                z: position[2],
            },
            direction: NativeVec3 {
                x: direction[0],
                y: direction[1],
                z: direction[2],
            },
            has_range: range.is_some(),
            range: range.unwrap_or_default(),
            decay,
            outer_angle_radians,
            penumbra,
            shadow_intent: match shadow_intent {
                LightShadowIntent::Disabled => NativeLightShadowIntent::Disabled,
                LightShadowIntent::Requested => NativeLightShadowIntent::Requested,
            },
            shadow_resolution: shadow.resolution,
            shadow_priority: shadow.priority,
            shadow_soft: shadow.soft,
            ground_color: NativeVec3 {
                x: ground_color[0],
                y: ground_color[1],
                z: ground_color[2],
            },
        },
    }
}

pub(crate) unsafe extern "C" fn create_light(
    context: *mut c_void,
    request: NativeLightRequest,
    result: *mut NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.create_light(request),
    )
}

pub(crate) unsafe extern "C" fn update_light(
    context: *mut c_void,
    request: NativeLightUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.update_light(request),
    )
}

pub(crate) unsafe extern "C" fn replace_light(
    context: *mut c_void,
    request: NativeLightUpdateRequest,
    result: *mut NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.replace_light(request),
    )
}

pub(crate) unsafe extern "C" fn destroy_light(
    context: *mut c_void,
    light: NativeLightHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.destroy_light(light),
    )
}

pub(crate) unsafe extern "C" fn read_light(
    context: *mut c_void,
    light: NativeLightHandle,
    result: *mut NativeLightReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| bridge.read_light(light),
    )
}
