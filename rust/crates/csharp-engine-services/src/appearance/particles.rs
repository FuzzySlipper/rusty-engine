use super::*;
use render_presentation::{
    DebrisProjectionOp, ParticleAnchor, ParticleBlendMode, ParticleCollisionDescriptor,
    ParticleCollisionLimitBehavior, ParticleCollisionVolume, ParticleEmissionAdmissionOutcome,
    ParticleEmitterDescriptor, ParticleEmitterPatch, ParticleFacing, ParticleMotion, ParticlePlace,
    ParticleProjectionDiagnosticCode, ParticleShape, ParticleSizeMode, ParticleSpriteRef,
    ParticleVisual,
};

impl RuntimeAppearanceBridge {
    pub(crate) fn presentation_emit_particles(
        &mut self,
        signal_id: NativeUtf8Slice,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<NativePresentationParticleEmissionReceipt, CsharpEngineServicesError> {
        let signal_id =
            unsafe { borrowed_utf8(signal_id.bytes, signal_id.len, "particle signal id")? }
                .to_owned();
        let descriptor = self.presentation_particle_descriptor(request)?;
        let result = {
            let state = &mut self.call.state;
            state.particle_projector.project_optional_emit(
                &state.render_resources,
                PresentationOpMeta::new(0),
                signal_id,
                descriptor,
            )
        };
        match result {
            Ok((admission, projected)) => {
                if let Some(projected) = projected {
                    let mut frame = PresentationFrameDiff::new();
                    frame.ops.push(projected);
                    push_presentation_frame(&mut self.call, frame);
                }
                self.warn_particle_perceived(admission.perceived);
                let outcome = match admission.outcome {
                    ParticleEmissionAdmissionOutcome::Admitted => {
                        NativePresentationParticleEmissionOutcome::Admitted
                    }
                    ParticleEmissionAdmissionOutcome::Dropped => {
                        self.report_particle_recoverable(
                            "CSHARP_PARTICLE_EMISSION_DROPPED",
                            "optional particle emission was dropped because the retained particle budget is exhausted or its maximum is 0",
                        );
                        NativePresentationParticleEmissionOutcome::Dropped
                    }
                    ParticleEmissionAdmissionOutcome::Clamped => {
                        self.report_particle_recoverable(
                            "CSHARP_PARTICLE_EMISSION_CLAMPED",
                            "optional particle emission was clamped to its maximum particles or the remaining retained particle budget",
                        );
                        NativePresentationParticleEmissionOutcome::Clamped
                    }
                };
                Ok(NativePresentationParticleEmissionReceipt {
                    outcome,
                    requested_particles: admission.requested_particles,
                    admitted_particles: admission.admitted_particles,
                    reserved_particles: admission.reserved_particles,
                    max_reserved_particles: admission.max_reserved_particles,
                })
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    DiagnosticDomain::Particle,
                    native_particle_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    0,
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    diagnostic.message,
                ))
            }
        }
    }

    fn warn_particle_perceived(&mut self, perceived: Option<&'static str>) {
        if let Some(perceived) = perceived {
            self.request_warnings
                .warn("CSHARP_PRESENTATION_PARTICLE", || {
                    format!("particle emitter is drawn as given: {perceived}")
                });
        }
    }

    pub(super) fn report_particle_recoverable(
        &mut self,
        code: &'static str,
        message: &'static str,
    ) {
        if let Some(sink) = self.diagnostics_sink.as_ref() {
            crate::diagnostics::publish_recoverable_once(
                sink,
                &mut self.reported_recoverable_codes,
                "presentation",
                code,
                message,
            );
        }
    }

    pub(crate) fn presentation_create_emitter(
        &mut self,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<NativePresentationEmitterHandle, CsharpEngineServicesError> {
        if request.logical_id == 0 {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_PARTICLE",
                "particle emitter logical id must be nonzero",
            ));
        }
        let descriptor = self.presentation_particle_descriptor(request)?;
        let handle = ParticleEmitterHandle::new(request.logical_id);
        self.stage_particle(ParticleProjectionOp::Create { handle, descriptor })?;
        self.call.state.emitters.insert(handle.raw(), handle);
        self.call.state.set_held(
            Holder::Emitter,
            handle.raw(),
            matches!(request.visual, NativePresentationParticleVisual::Billboard)
                .then_some(request.sprite.value)
                .into_iter()
                .collect(),
        );
        Ok(NativePresentationEmitterHandle {
            value: request.logical_id,
        })
    }

    pub(crate) fn presentation_update_emitter(
        &mut self,
        owner: NativePresentationEmitterHandle,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<(), CsharpEngineServicesError> {
        let descriptor = self.presentation_particle_descriptor(request)?;
        let handle = self
            .call
            .state
            .emitters
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    "emitter owner is not live",
                )
            })?;
        if request.logical_id != owner.value {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRESENTATION_PARTICLE",
                "full particle update must retain its logical id",
            ));
        }
        let patch = ParticleEmitterPatch {
            anchor: Some(descriptor.anchor),
            visual: Some(descriptor.visual),
            sprite: None,
            size_mode: Some(descriptor.size_mode),
            blend: Some(descriptor.blend),
            softness_metres: Some(descriptor.softness_metres),
            lit: Some(descriptor.lit),
            rate_per_second: Some(descriptor.rate_per_second),
            burst_count: Some(descriptor.burst_count),
            lifetime_seconds: Some(descriptor.lifetime_seconds),
            velocity_min: Some(descriptor.velocity_min),
            velocity_max: Some(descriptor.velocity_max),
            acceleration: Some(descriptor.acceleration),
            size_curve: Some(descriptor.size_curve),
            color_curve: Some(descriptor.color_curve),
            flipbook_frames_per_second: Some(descriptor.flipbook_frames_per_second),
            max_particles: Some(descriptor.max_particles),
            visible: Some(descriptor.visible),
            collision: Some(descriptor.collision),
            motion: Some(descriptor.motion),
        };
        self.stage_particle(ParticleProjectionOp::Update { handle, patch })?;
        self.call.state.set_held(
            Holder::Emitter,
            owner.value,
            matches!(request.visual, NativePresentationParticleVisual::Billboard)
                .then_some(request.sprite.value)
                .into_iter()
                .collect(),
        );
        Ok(())
    }

    pub(crate) fn presentation_destroy_emitter(
        &mut self,
        owner: NativePresentationEmitterHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = self
            .call
            .state
            .emitters
            .get(&owner.value)
            .copied()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    "emitter owner is not live",
                )
            })?;
        self.stage_particle(ParticleProjectionOp::Destroy { handle })?;
        self.call.state.emitters.remove(&owner.value);
        self.call.state.release_held(Holder::Emitter, owner.value);
        Ok(())
    }

    pub(crate) fn presentation_shift_particles(
        &mut self,
        offset: NativeVec3,
    ) -> Result<(), CsharpEngineServicesError> {
        let offset = native_vec3_array(offset);
        for (shifted, by) in self.call.shifted.iter_mut().zip(offset) {
            *shifted += f64::from(by);
        }
        self.stage_particle(ParticleProjectionOp::Shift { offset })?;
        let op = PresentationOp::Debris {
            meta: PresentationOpMeta::new(0),
            op: DebrisProjectionOp::Shift { offset },
        };
        push_presentation_frame(&mut self.call, PresentationFrameDiff::from_ops(vec![op]));
        Ok(())
    }

    pub(crate) fn presentation_set_particle_places(
        &mut self,
        request: &NativePresentationParticlePlacesRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let places =
            unsafe { borrowed_slice(request.places, request.places_len, "particle places")? };
        self.stage_particle(ParticleProjectionOp::SetPlaces {
            list: request.list,
            places: (places.iter())
                .map(|place| ParticlePlace {
                    position: native_vec3_array(place.position),
                    half_width: place.half_width,
                    weight: place.weight,
                    scale: place.scale,
                    wind: [place.wind.x, place.wind.y],
                })
                .collect(),
        })
    }

    fn presentation_particle_descriptor(
        &self,
        request: &NativePresentationParticleDescriptor,
    ) -> Result<ParticleEmitterDescriptor, CsharpEngineServicesError> {
        let shape = |shape| ParticleVisual::Shape { shape };
        let visual = match request.visual {
            NativePresentationParticleVisual::Billboard => ParticleVisual::Billboard {
                sprite: ParticleSpriteRef {
                    asset: self.presentation_texture_ref(request.sprite)?.asset,
                    identity: self.presentation_texture_ref(request.sprite)?.identity,
                    frame_count: request.sprite_frame_count,
                },
            },
            NativePresentationParticleVisual::Cube => ParticleVisual::Cube,
            NativePresentationParticleVisual::Puff => shape(ParticleShape::Puff),
            NativePresentationParticleVisual::Glow => shape(ParticleShape::Glow),
            NativePresentationParticleVisual::Flash => shape(ParticleShape::Flash),
            NativePresentationParticleVisual::Leaf => shape(ParticleShape::Leaf),
            NativePresentationParticleVisual::Flame => shape(ParticleShape::Flame),
        };
        let size_curve = unsafe {
            borrowed_slice(
                request.size_curve,
                request.size_curve_len,
                "particle size curve",
            )?
        }
        .iter()
        .map(|key| render_presentation::ParticleScalarKey {
            age: key.age,
            value: key.value,
        })
        .collect();
        let color_curve = unsafe {
            borrowed_slice(
                request.color_curve,
                request.color_curve_len,
                "particle color curve",
            )?
        }
        .iter()
        .map(|key| render_presentation::ParticleColorKey {
            age: key.age,
            color: native_color(key.color),
        })
        .collect();
        let collision = (request.has_collision || request.meets_world)
            .then(|| {
                let volumes = if request.has_collision {
                    unsafe {
                        borrowed_slice(
                            request.collision_volumes,
                            request.collision_volumes_len,
                            "particle collision volumes",
                        )?
                    }
                } else {
                    &[]
                }
                .iter()
                .map(|volume| match volume.kind {
                    NativePresentationParticleCollisionVolumeKind::Plane => {
                        ParticleCollisionVolume::Plane {
                            normal: native_vec3_array(volume.normal),
                            offset: volume.offset,
                        }
                    }
                    NativePresentationParticleCollisionVolumeKind::Aabb => {
                        ParticleCollisionVolume::Aabb {
                            minimum: native_vec3_array(volume.minimum),
                            maximum: native_vec3_array(volume.maximum),
                        }
                    }
                })
                .collect();
                Ok(ParticleCollisionDescriptor {
                    radius: request.collision.radius,
                    restitution: request.collision.restitution,
                    friction: request.collision.friction,
                    maximum_impacts: request.collision.maximum_impacts,
                    sleep_speed: request.collision.sleep_speed,
                    limit_behavior: match request.collision.limit_behavior {
                        NativePresentationParticleCollisionLimitBehavior::Sleep => {
                            ParticleCollisionLimitBehavior::Sleep
                        }
                        NativePresentationParticleCollisionLimitBehavior::Kill => {
                            ParticleCollisionLimitBehavior::Kill
                        }
                    },
                    volumes,
                    world: request.meets_world,
                })
            })
            .transpose()?;
        Ok(ParticleEmitterDescriptor {
            anchor: match request.places {
                0 => native_presentation_particle_anchor(request.anchor),
                list => ParticleAnchor::Places {
                    list,
                    offset: native_vec3_array(request.anchor.offset),
                    scaled: request.scaled_by_places,
                },
            },
            visual,
            size_mode: match request.size_mode {
                NativePresentationParticleSizeMode::Screen => ParticleSizeMode::Screen,
                NativePresentationParticleSizeMode::World => ParticleSizeMode::World,
            },
            blend: match request.blend {
                NativePresentationParticleBlendMode::Alpha => ParticleBlendMode::Alpha,
                NativePresentationParticleBlendMode::Additive => ParticleBlendMode::Additive,
            },
            softness_metres: request.softness_metres,
            lit: request.lit,
            rate_per_second: request.rate_per_second,
            burst_count: request.burst_count,
            lifetime_seconds: [request.lifetime_min_seconds, request.lifetime_max_seconds],
            velocity_min: native_vec3_array(request.velocity_min),
            velocity_max: native_vec3_array(request.velocity_max),
            acceleration: native_vec3_array(request.acceleration),
            size_curve,
            color_curve,
            flipbook_frames_per_second: request.flipbook_frames_per_second,
            seed: request.seed,
            max_particles: request.max_particles,
            visible: request.visible,
            // Spawn-relative collision is the world's; backdrop particles
            // take none.
            collision: collision.filter(|_| !request.backdrop),
            motion: particle_motion(&request.motion),
            backdrop: request.backdrop,
        })
    }

    fn stage_particle(
        &mut self,
        op: ParticleProjectionOp,
    ) -> Result<(), CsharpEngineServicesError> {
        let logical_id = particle_operation_handle(&op).map_or(0, ParticleEmitterHandle::raw);
        let result = {
            let state = &mut self.call.state;
            state.particle_projector.project(
                &state.render_resources,
                PresentationOpMeta::new(0),
                op,
            )
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(&mut self.call, frame);
                self.warn_particle_perceived(perceived);
                Ok(())
            }
            Err(diagnostic) => {
                self.record_presentation_diagnostic(
                    DiagnosticDomain::Particle,
                    native_particle_diagnostic_code(diagnostic.code),
                    diagnostic.sequence,
                    diagnostic
                        .handle
                        .map_or(logical_id, ParticleEmitterHandle::raw),
                );
                Err(CsharpEngineServicesError::new(
                    "CSHARP_PRESENTATION_PARTICLE",
                    diagnostic.message,
                ))
            }
        }
    }
}

fn particle_motion(motion: &NativePresentationParticleMotion) -> ParticleMotion {
    ParticleMotion {
        spawn_half_extents: native_vec3_array(motion.spawn_half_extents),
        spawn_ball: motion.spawn_ball,
        cone_direction: native_vec3_array(motion.cone_direction),
        cone_degrees: motion.cone_degrees,
        cone_speed: [motion.cone_speed_min, motion.cone_speed_max],
        anchor_velocity: motion.anchor_velocity,
        drag: motion.drag,
        wind: motion.wind,
        turbulence: motion.turbulence,
        turbulence_metres: motion.turbulence_metres,
        facing: match motion.facing {
            NativePresentationParticleFacing::Eye => ParticleFacing::Eye,
            NativePresentationParticleFacing::Velocity => ParticleFacing::Velocity,
            NativePresentationParticleFacing::World => ParticleFacing::World,
        },
        stretch_seconds: motion.stretch_seconds,
        spin_degrees_per_second: [
            motion.spin_min_degrees_per_second,
            motion.spin_max_degrees_per_second,
        ],
        turned: motion.turned,
        size_spread: motion.size_spread,
        shade_spread: motion.shade_spread,
        any_frame: motion.any_frame,
    }
}

fn native_presentation_particle_anchor(value: NativePresentationAnchor) -> ParticleAnchor {
    match value.kind {
        NativePresentationAnchorKind::World => ParticleAnchor::World {
            position: native_vec3_array(value.position),
        },
        NativePresentationAnchorKind::EntityAttached => ParticleAnchor::EntityAttached {
            entity: value.entity,
            offset: native_vec3_array(value.offset),
        },
    }
}

fn particle_operation_handle(operation: &ParticleProjectionOp) -> Option<ParticleEmitterHandle> {
    match operation {
        ParticleProjectionOp::Emit { .. }
        | ParticleProjectionOp::SetPlaces { .. }
        | ParticleProjectionOp::Shift { .. } => None,
        ParticleProjectionOp::Create { handle, .. }
        | ParticleProjectionOp::Update { handle, .. }
        | ParticleProjectionOp::Destroy { handle } => Some(*handle),
    }
}

fn native_particle_diagnostic_code(
    value: ParticleProjectionDiagnosticCode,
) -> NativePresentationDiagnosticCode {
    match value {
        ParticleProjectionDiagnosticCode::InvalidDescriptor => {
            NativePresentationDiagnosticCode::InvalidDescriptor
        }
        ParticleProjectionDiagnosticCode::AssetMissing => {
            NativePresentationDiagnosticCode::AssetMissing
        }
        ParticleProjectionDiagnosticCode::AssetKindMismatch => {
            NativePresentationDiagnosticCode::AssetKindMismatch
        }
        ParticleProjectionDiagnosticCode::DuplicateSignal => {
            NativePresentationDiagnosticCode::DuplicateSignal
        }
        ParticleProjectionDiagnosticCode::UnknownHandle => {
            NativePresentationDiagnosticCode::UnknownHandle
        }
        ParticleProjectionDiagnosticCode::AnchorMissing => {
            NativePresentationDiagnosticCode::AnchorMissing
        }
        ParticleProjectionDiagnosticCode::BudgetExceeded => {
            NativePresentationDiagnosticCode::BudgetExceeded
        }
        ParticleProjectionDiagnosticCode::UnavailableHost => {
            NativePresentationDiagnosticCode::UnavailableHost
        }
        ParticleProjectionDiagnosticCode::SpriteLoadFailed => {
            NativePresentationDiagnosticCode::IconOrSpriteLoadFailed
        }
        ParticleProjectionDiagnosticCode::HostFailure => {
            NativePresentationDiagnosticCode::HostFailure
        }
    }
}
