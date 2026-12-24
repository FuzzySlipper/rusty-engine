use super::*;
use render_presentation::{
    GhostPlateAnchorPolicy, GhostPlateCaptureLighting, GhostPlateCaptureLightingMode,
    GhostPlateCaptureSettings, GhostPlateConfig, GhostPlateDescriptor, GhostPlateHandle,
    GhostPlateMapping, GhostPlatePatch, GhostPlatePlacement, GhostPlateShellMode,
};

/// Latest bounded renderer realization snapshot for one opaque ghost owner.
/// It is observation only: product callbacks continue to own all ghost policy.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct GhostPlateRealizationFact {
    pub handle: u64,
    pub source_matches: bool,
    pub current_sector: u32,
    pub local_angular_offset_degrees: Option<f32>,
    pub limitation_mask: NativeGhostPlateLimitationMask,
    pub preparation_cpu_milliseconds: Option<f64>,
    pub capture_cpu_submission_milliseconds: Option<f64>,
    pub retained_sector_count: u32,
    pub retained_mesh_count: u32,
    pub retained_material_count: u32,
    pub retained_borrowed_texture_count: u32,
}

#[derive(Clone)]
pub(super) struct RuntimeGhostPlatePresentation {
    pub(super) source_object_id: u64,
    placement: GhostPlatePlacement,
    capture: GhostPlateCaptureSettings,
    config: GhostPlateConfig,
}

impl RuntimeAppearanceBridge {
    /// Replaces the renderer-owned latest ghost snapshot for the active
    /// runtime binding. This is deliberately not a command or event queue.
    pub(crate) fn ingest_ghost_plate_realization(
        &mut self,
        replace_owner: bool,
        facts: impl IntoIterator<Item = GhostPlateRealizationFact>,
    ) {
        // Every admitted report is a complete latest snapshot. `replace_owner`
        // remains the explicit binding-reset marker at the host boundary, but
        // an ordinary empty renderer snapshot must also clear disposed plates.
        let _ = replace_owner;
        self.ghost_plate_realization.clear();
        for fact in facts {
            self.ghost_plate_realization.insert(fact.handle, fact);
        }
    }

    pub(crate) fn presentation_create_ghost_plate(
        &mut self,
        request: NativeCreateGhostPlatePresentationRequest,
    ) -> Result<NativeGhostPlatePresentationHandle, CsharpEngineServicesError> {
        let presentation = RuntimeGhostPlatePresentation {
            source_object_id: request.source_object_id,
            placement: native_ghost_plate_placement(request.placement)?,
            capture: native_ghost_plate_capture(request.capture),
            config: native_ghost_plate_config(request.config),
        };
        let handle = {
            let call = &mut self.call;
            let value = call.state.next_ghost_plate;
            call.state.next_ghost_plate = value + 1;
            value
        };
        let source = self.ghost_plate_source(&presentation)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Create {
                handle: GhostPlateHandle::new(handle),
                descriptor: ghost_plate_descriptor(&presentation, source),
            },
        )?;
        self.call.state.ghost_plates.insert(handle, presentation);
        self.warn_ghost_plate_perceived(perceived);
        Ok(NativeGhostPlatePresentationHandle { value: handle })
    }

    pub(crate) fn presentation_update_ghost_plate(
        &mut self,
        request: NativeUpdateGhostPlatePresentationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.presentation.value;
        let mut next = self.ghost_plate(handle)?;
        next.placement = native_ghost_plate_placement(request.placement)?;
        next.config = native_ghost_plate_config(request.config);
        // The renderer applies this patch as one retained replacement,
        // recapturing when the sector count changes.
        let source = self.ghost_plate_source(&next)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Update {
                handle: GhostPlateHandle::new(handle),
                patch: GhostPlatePatch {
                    placement: Some(next.placement.clone()),
                    config: Some(next.config.clone()),
                },
            },
        )?;
        self.call.state.ghost_plates.insert(handle, next);
        self.warn_ghost_plate_perceived(perceived);
        Ok(())
    }

    pub(crate) fn presentation_recapture_ghost_plate(
        &mut self,
        request: NativeRecaptureGhostPlatePresentationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = request.presentation.value;
        let mut next = self.ghost_plate(handle)?;
        next.capture = native_ghost_plate_capture(request.capture);
        let source = self.ghost_plate_source(&next)?;
        let perceived = self.stage_ghost_plate(
            handle,
            Some(source),
            GhostPlateProjectionOp::Recapture {
                handle: GhostPlateHandle::new(handle),
                capture: Some(next.capture.clone()),
                captured_scene: None,
            },
        )?;
        self.call.state.ghost_plates.insert(handle, next);
        self.warn_ghost_plate_perceived(perceived);
        Ok(())
    }

    pub(crate) fn presentation_read_ghost_plate(
        &self,
        presentation: NativeGhostPlatePresentationHandle,
    ) -> Result<NativeGhostPlatePresentationReadout, CsharpEngineServicesError> {
        let call = &self.call;
        let ghost = call
            .state
            .ghost_plates
            .get(&presentation.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_HANDLE",
                    "ghost plate presentation is not live",
                )
            })?;
        let source_present = call
            .state
            .projector
            .object_handle(ghost.source_object_id)
            .is_some();
        let observed = self.ghost_plate_realization.get(&presentation.value);
        Ok(NativeGhostPlatePresentationReadout {
            source_object_id: ghost.source_object_id,
            source_present,
            has_renderer_observation: observed.is_some(),
            source_matches: observed.is_some_and(|fact| fact.source_matches),
            current_sector: observed.map_or(0, |fact| fact.current_sector),
            has_local_angular_offset: observed
                .and_then(|fact| fact.local_angular_offset_degrees)
                .is_some(),
            local_angular_offset_degrees: observed
                .and_then(|fact| fact.local_angular_offset_degrees)
                .unwrap_or_default(),
            limitation_mask: observed.map_or(NativeGhostPlateLimitationMask::None, |fact| {
                fact.limitation_mask
            }),
            has_preparation_cpu_milliseconds: observed
                .and_then(|fact| fact.preparation_cpu_milliseconds)
                .is_some(),
            preparation_cpu_milliseconds: observed
                .and_then(|fact| fact.preparation_cpu_milliseconds)
                .unwrap_or_default(),
            has_capture_cpu_submission_milliseconds: observed
                .and_then(|fact| fact.capture_cpu_submission_milliseconds)
                .is_some(),
            capture_cpu_submission_milliseconds: observed
                .and_then(|fact| fact.capture_cpu_submission_milliseconds)
                .unwrap_or_default(),
            retained_sector_count: observed.map_or(u32::from(ghost.config.sector_count), |fact| {
                fact.retained_sector_count
            }),
            retained_mesh_count: observed.map_or(0, |fact| fact.retained_mesh_count),
            retained_material_count: observed.map_or(0, |fact| fact.retained_material_count),
            retained_borrowed_texture_count: observed
                .map_or(0, |fact| fact.retained_borrowed_texture_count),
            capture: native_ghost_plate_capture_readout(&ghost.capture),
            config: native_ghost_plate_config_readout(&ghost.config),
        })
    }

    pub(crate) fn presentation_destroy_ghost_plate(
        &mut self,
        presentation: NativeGhostPlatePresentationHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let handle = presentation.value;
        if self.call.state.retired_ghost_plates.remove(&handle) {
            return Ok(());
        }
        self.ghost_plate(handle)?;
        // Destroying reads no source: a plate goes whether or not its
        // source is still drawn.
        self.stage_ghost_plate(
            handle,
            None,
            GhostPlateProjectionOp::Destroy {
                handle: GhostPlateHandle::new(handle),
            },
        )?;
        self.call.state.ghost_plates.remove(&handle);
        self.ghost_plate_realization.remove(&handle);
        Ok(())
    }

    fn ghost_plate(
        &self,
        handle: u64,
    ) -> Result<RuntimeGhostPlatePresentation, CsharpEngineServicesError> {
        self.call
            .state
            .ghost_plates
            .get(&handle)
            .cloned()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_HANDLE",
                    "ghost plate presentation is not live",
                )
            })
    }

    fn warn_ghost_plate_perceived(&mut self, perceived: Option<&'static str>) {
        if let Some(perceived) = perceived {
            self.request_warnings.warn("CSHARP_GHOST_PLATE", || {
                format!("ghost plate is drawn as given: {perceived}")
            });
        }
    }

    fn ghost_plate_source(
        &self,
        presentation: &RuntimeGhostPlatePresentation,
    ) -> Result<RenderHandle, CsharpEngineServicesError> {
        self.call
            .state
            .projector
            .object_handle(presentation.source_object_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_GHOST_PLATE_SOURCE",
                    "ghost plate source object must be present in the current Appearance snapshot",
                )
            })
    }

    /// Projects and stages a plate op against its source (`ghost_plate_source`),
    /// returning what the projector perceived for the caller to warn of once
    /// it has applied the request.
    fn stage_ghost_plate(
        &mut self,
        handle: u64,
        source: Option<RenderHandle>,
        op: GhostPlateProjectionOp,
    ) -> Result<Option<&'static str>, CsharpEngineServicesError> {
        let result = {
            let call = &mut self.call;
            let targets: BTreeSet<RenderHandle> = source.into_iter().collect();
            call.state
                .ghost_plate_projector
                .project(&targets, PresentationOpMeta::new(0), op)
        };
        match result {
            Ok((projected, perceived)) => {
                let mut frame = PresentationFrameDiff::new();
                frame.ops.push(projected);
                push_presentation_frame(&mut self.call, frame);
                Ok(perceived)
            }
            Err(diagnostic) => Err(CsharpEngineServicesError::new(
                "CSHARP_GHOST_PLATE",
                format!("ghost plate {handle} was rejected: {}", diagnostic.message),
            )),
        }
    }
}

fn native_ghost_plate_placement(
    value: NativeGhostPlatePlacement,
) -> Result<GhostPlatePlacement, CsharpEngineServicesError> {
    Ok(GhostPlatePlacement {
        transform: product_transform(value.transform, "CSHARP_GHOST_PLATE_TRANSFORM")?,
        width: value.width,
        height: value.height,
    })
}

fn native_ghost_plate_capture(value: NativeGhostPlateCaptureSettings) -> GhostPlateCaptureSettings {
    GhostPlateCaptureSettings {
        resolution: value.resolution,
        azimuth_degrees: value.azimuth_degrees,
        elevation_degrees: value.elevation_degrees,
        near: value.near,
        far: value.far,
        field_of_view_degrees: value.field_of_view_degrees,
        lighting: GhostPlateCaptureLighting {
            mode: match value.lighting.mode {
                NativeGhostPlateCaptureLightingMode::Scene => GhostPlateCaptureLightingMode::Scene,
                NativeGhostPlateCaptureLightingMode::Isolated => {
                    GhostPlateCaptureLightingMode::Isolated
                }
            },
            ambient_color: native_vec3_array(value.lighting.ambient_color),
            ambient_intensity: value.lighting.ambient_intensity,
            key_direction: native_vec3_array(value.lighting.key_direction),
            key_color: native_vec3_array(value.lighting.key_color),
            key_intensity: value.lighting.key_intensity,
            fill_direction: native_vec3_array(value.lighting.fill_direction),
            fill_color: native_vec3_array(value.lighting.fill_color),
            fill_intensity: value.lighting.fill_intensity,
        },
    }
}

fn native_ghost_plate_config(value: NativeGhostPlateConfig) -> GhostPlateConfig {
    GhostPlateConfig {
        depth_retention: value.depth_retention,
        anchor_policy: match value.anchor_policy {
            NativeGhostPlateAnchorPolicy::BoundsCenter => GhostPlateAnchorPolicy::BoundsCenter,
            NativeGhostPlateAnchorPolicy::BoundsNormalized => {
                GhostPlateAnchorPolicy::BoundsNormalized
            }
        },
        anchor_value: value.anchor_value,
        plate_mapping: match value.plate_mapping {
            NativeGhostPlateMapping::PlateLocked => GhostPlateMapping::PlateLocked,
            NativeGhostPlateMapping::ProjectiveSurface => GhostPlateMapping::ProjectiveSurface,
        },
        shell_mode: match value.shell_mode {
            NativeGhostPlateShellMode::WholeMesh => GhostPlateShellMode::WholeMesh,
            NativeGhostPlateShellMode::StrictSource => GhostPlateShellMode::StrictSource,
            NativeGhostPlateShellMode::RepairedSource => GhostPlateShellMode::RepairedSource,
        },
        shell_depth_epsilon: value.shell_depth_epsilon,
        sector_count: value.sector_count,
        sector_hysteresis_degrees: value.sector_hysteresis_degrees,
    }
}

fn ghost_plate_descriptor(
    presentation: &RuntimeGhostPlatePresentation,
    source: RenderHandle,
) -> GhostPlateDescriptor {
    GhostPlateDescriptor {
        source,
        captured_scene: None,
        placement: presentation.placement.clone(),
        capture: presentation.capture.clone(),
        config: presentation.config.clone(),
    }
}

fn native_ghost_plate_capture_readout(
    value: &GhostPlateCaptureSettings,
) -> NativeGhostPlateCaptureSettings {
    NativeGhostPlateCaptureSettings {
        resolution: value.resolution,
        azimuth_degrees: value.azimuth_degrees,
        elevation_degrees: value.elevation_degrees,
        near: value.near,
        far: value.far,
        field_of_view_degrees: value.field_of_view_degrees,
        lighting: NativeGhostPlateCaptureLighting {
            mode: match value.lighting.mode {
                GhostPlateCaptureLightingMode::Scene => NativeGhostPlateCaptureLightingMode::Scene,
                GhostPlateCaptureLightingMode::Isolated => {
                    NativeGhostPlateCaptureLightingMode::Isolated
                }
            },
            ambient_color: NativeVec3 {
                x: value.lighting.ambient_color[0],
                y: value.lighting.ambient_color[1],
                z: value.lighting.ambient_color[2],
            },
            ambient_intensity: value.lighting.ambient_intensity,
            key_direction: NativeVec3 {
                x: value.lighting.key_direction[0],
                y: value.lighting.key_direction[1],
                z: value.lighting.key_direction[2],
            },
            key_color: NativeVec3 {
                x: value.lighting.key_color[0],
                y: value.lighting.key_color[1],
                z: value.lighting.key_color[2],
            },
            key_intensity: value.lighting.key_intensity,
            fill_direction: NativeVec3 {
                x: value.lighting.fill_direction[0],
                y: value.lighting.fill_direction[1],
                z: value.lighting.fill_direction[2],
            },
            fill_color: NativeVec3 {
                x: value.lighting.fill_color[0],
                y: value.lighting.fill_color[1],
                z: value.lighting.fill_color[2],
            },
            fill_intensity: value.lighting.fill_intensity,
        },
    }
}

fn native_ghost_plate_config_readout(value: &GhostPlateConfig) -> NativeGhostPlateConfig {
    NativeGhostPlateConfig {
        depth_retention: value.depth_retention,
        anchor_policy: match value.anchor_policy {
            GhostPlateAnchorPolicy::BoundsCenter => NativeGhostPlateAnchorPolicy::BoundsCenter,
            GhostPlateAnchorPolicy::BoundsNormalized => {
                NativeGhostPlateAnchorPolicy::BoundsNormalized
            }
        },
        anchor_value: value.anchor_value,
        plate_mapping: match value.plate_mapping {
            GhostPlateMapping::PlateLocked => NativeGhostPlateMapping::PlateLocked,
            GhostPlateMapping::ProjectiveSurface => NativeGhostPlateMapping::ProjectiveSurface,
        },
        shell_mode: match value.shell_mode {
            GhostPlateShellMode::WholeMesh => NativeGhostPlateShellMode::WholeMesh,
            GhostPlateShellMode::StrictSource => NativeGhostPlateShellMode::StrictSource,
            GhostPlateShellMode::RepairedSource => NativeGhostPlateShellMode::RepairedSource,
        },
        shell_depth_epsilon: value.shell_depth_epsilon,
        sector_count: value.sector_count,
        sector_hysteresis_degrees: value.sector_hysteresis_degrees,
    }
}
