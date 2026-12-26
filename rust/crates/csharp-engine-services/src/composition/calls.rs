use super::*;
use crate::tween::TweenTime;
use runtime_diagnostics::RuntimeUpdateAttribution;

/// A finished product call: its renderer work and any input mapping
/// replacement it selected. Every service already holds the call's changes.
pub struct CsharpEngineCall {
    input_mapping_replacement: Option<runtime_input::CompiledInputMappings>,
    output: CsharpEngineCallOutput,
}

impl EngineServiceSet {
    /// The lifecycle's gameplay time selection, which `GameplayTime.Read`
    /// answers and requests build on, at the lifecycle's fixed-step rate.
    pub fn set_gameplay_time(
        &mut self,
        fixed_step_hz: u32,
        effective: runtime_lifecycle::GameplayTime,
    ) {
        self.gameplay_time.set(fixed_step_hz, effective);
    }

    /// Lets sessions take a navigation grid that one of another service set
    /// derived over the same collision, and leave theirs for others.
    pub fn share_navigation_grids(&mut self, grids: Arc<crate::SharedNavigationGrids>) {
        self.spatial.shared_grids = Some(grids);
    }

    /// The gameplay time the last call selected, for the runtime to settle
    /// after `finish_call` whether or not finishing failed: a request the
    /// product saw succeed is kept, as every other call change is.
    pub fn take_gameplay_time_request(&mut self) -> Option<crate::GameplayTimeRequest> {
        self.gameplay_time.take_call()
    }

    pub fn begin_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, false);
    }

    /// Product construction is the only non-update callback that can select a
    /// complete initial physical map before the runtime input lane exists.
    pub fn begin_create_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, true);
    }

    pub fn begin_lifecycle_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, true);
    }

    /// Product shutdown. A shut-down product shows nothing, so the Engine
    /// retires its retained scene and sky first: the product then disposes
    /// what it showed in any order, however the run ended.
    pub fn begin_shutdown_call(&mut self, ui_binding: RuntimeUiRuntimeBinding) {
        self.begin_services(ui_binding, None, None, false);
        // Each only removes; a refusal would leave the product's own
        // disposal to report what is still in use.
        let _ = self.appearance.retire_snapshot();
        self.camera_view.retire_textures();
    }

    pub fn begin_update_call(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        facts: NativeProductUpdateFacts,
    ) {
        self.begin_update_call_with_clock(ui_binding, facts, TweenTime::of_update(&facts));
    }

    /// An update whose tweens also advance by `clock`'s owed world time.
    pub fn begin_update_call_with_clock(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        facts: NativeProductUpdateFacts,
        clock: TweenTime,
    ) {
        self.spatial.reset_update_attribution();
        self.voxel_scene_presentation.reset_update_attribution();
        self.begin_services(ui_binding, Some(facts), Some(clock), true);
    }

    /// An Engine call with no product callback that advances the tweens by
    /// `clock`, for a host observation that delivers no update; finish it
    /// with [`Self::finish_call`]. Their events wait for the next update.
    pub fn begin_tween_call(&mut self, ui_binding: RuntimeUiRuntimeBinding, clock: TweenTime) {
        self.begin_services(ui_binding, None, Some(clock), false);
    }

    /// Whether any tween plays ([`Self::begin_tween_call`]).
    pub fn tweens_playing(&self) -> bool {
        self.appearance.tweens_playing()
    }

    /// Returns one completed update sample after the C# callback has returned.
    /// Service durations are nested within `callback_duration_us`, not additive
    /// frame stages.
    pub fn complete_update_attribution(
        &self,
        callback_duration_us: u64,
    ) -> RuntimeUpdateAttribution {
        let spatial = self.spatial.update_attribution();
        let presentation = self.voxel_scene_presentation.update_attribution();
        RuntimeUpdateAttribution {
            callback_duration_us,
            post_callback_duration_us: 0,
            character_step_calls: spatial.character_step_calls,
            character_step_duration_us: spatial.character_step_duration_us,
            character_step_cast_count: spatial.character_step_cast_count,
            character_step_candidate_count: spatial.character_step_candidate_count,
            character_step_narrow_phase_count: spatial.character_step_narrow_phase_count,
            voxel_residency_calls: spatial.voxel_residency_calls,
            voxel_residency_duration_us: spatial.voxel_residency_duration_us,
            voxel_scene_presentation_calls: presentation.voxel_scene_presentation_calls,
            voxel_scene_presentation_duration_us: presentation.voxel_scene_presentation_duration_us,
        }
    }

    fn begin_services(
        &mut self,
        ui_binding: RuntimeUiRuntimeBinding,
        update: Option<NativeProductUpdateFacts>,
        tween_clock: Option<TweenTime>,
        accepts_input_replacement: bool,
    ) {
        if self.in_call {
            // A call that was never finished keeps its changes like any other.
            let _ = self.finish_call();
        }
        self.in_call = true;
        // Deferred residency rebuilds install before the product sees the
        // scene again (#10327).
        self.spatial.settle_deferred_residency();
        self.call_elapsed_seconds = update.map_or(0.0, |facts| {
            facts.fixed_delta_seconds * f64::from(facts.admitted_step_count)
        });
        self.appearance.set_presentation_clock(
            self.presentation_world.elapsed_seconds(),
            self.call_elapsed_seconds,
        );
        self.appearance.begin_call_with_update(update, tween_clock);
        self.input.begin_call(accepts_input_replacement);
        self.gameplay_time.begin_call();
        self.audio.begin_call();
        if let Some(facts) = update {
            self.audio
                .advance_elapsed(self.call_elapsed_seconds, facts.host_elapsed_seconds);
        }
        self.video.begin_call();
        self.render_output.begin_call();
        self.http.begin_call();
        self.host.begin_call();
        self.player_options.heard(self.audio.take_heard());
        self.player_options.begin_call();
        self.session.begin_call();
        self.camera_view.begin_call();
        self.renderer_settings.begin_call();
        self.ui.begin_call(ui_binding);
        self.voxel_scene_presentation.begin_call();
        self.heightfield.begin_call();
        self.vegetation.begin_call();
        self.voxel_place.begin_call(update);
        self.fire.begin_call(update);
        self.crowd.begin_call(update);
        self.blast.begin_call(update);
        self.impacts.begin_call(
            self.call_elapsed_seconds,
            update.map_or(0.0, |facts| facts.host_elapsed_seconds),
        );
        self.water_field.begin_call(update);
        self.voxel_bodies.begin_call();
        self.ocean.begin_call(
            self.presentation_world.elapsed_seconds(),
            self.call_elapsed_seconds,
        );
    }

    /// Ends a product call, successful or not. Every service keeps what the
    /// call did: there is no rollback. Returns the call's renderer work,
    /// applied to the presentation world. On an error the services still own
    /// the call's changes; only the remaining renderer work is lost, and the
    /// caller rebaselines renderers.
    pub fn finish_call(&mut self) -> Result<CsharpEngineCall, CsharpEngineServicesError> {
        if !std::mem::take(&mut self.in_call) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_PRODUCT_CALL",
                "no product call is open",
            ));
        }
        let input_mapping_replacement = self.input.take_call();
        self.appearance.settle_call();
        let output = self.settle_call();
        self.appearance.warn_missing_references();
        Ok(CsharpEngineCall {
            input_mapping_replacement,
            output: output?,
        })
    }

    fn settle_call(&mut self) -> Result<CsharpEngineCallOutput, CsharpEngineServicesError> {
        if let Some(error) = self.appearance.call.release_error.take() {
            return Err(error);
        }
        let mut environment = self.camera_view.environment_operations(
            &mut self.appearance.call,
            self.presentation_world.elapsed_seconds() + self.call_elapsed_seconds,
        )?;
        environment.extend(self.renderer_settings.selected.map(|settings| {
            render_model::RenderDiff::Environment(
                render_model::EnvironmentOp::SetRendererSettings { settings },
            )
        }));
        // A selection this call builds or drops the sessions' fields now; the
        // device's answer arrives with the next report.
        if let Some(settings) = self.renderer_settings.selected {
            let traced =
                settings.ambient_occlusion == render_model::AmbientOcclusionMode::DistanceField;
            self.fields_changed |= self.spatial.set_distance_fields(traced);
        }
        if std::mem::take(&mut self.fields_changed) {
            self.voxel_scene_presentation.refresh_all()?;
        }
        // Backdrop presentations measure from where the camera stands in
        // the backdrop, under the links resolved above.
        let render_scale = self.renderer_settings.render_scale();
        let viewer = self
            .camera_view
            .primary_camera()
            .and_then(|(camera, world)| {
                Some(crate::voxel_scene_presentation::PresentationViewer {
                    world,
                    backdrop: self.camera_view.backdrop_eye(camera, world),
                    sight: self.camera_view.primary_sight(render_scale)?,
                })
            });
        self.voxel_scene_presentation.set_smallest_cube(
            self.renderer_settings.smallest_cube(),
            self.renderer_settings.surface_relief(),
        )?;
        self.voxel_scene_presentation
            .settle_level_of_detail(viewer)?;
        // Heightfields and vegetation fields focused on a camera measure
        // from where it stands now, in the backdrop under its link for one
        // drawn there. Vegetation takes in what its workers placed and
        // hands them more.
        let camera_view = &self.camera_view;
        let eye = |camera, backdrop| {
            let world = camera_view.camera_position(camera)?;
            if backdrop {
                camera_view.backdrop_eye(camera, world)
            } else {
                Some(world)
            }
        };
        self.heightfield.settle(eye)?;
        self.vegetation.settle(eye)?;
        // Copies that collide stand in their sessions as their placements
        // land and their tiles come within reach.
        self.vegetation.settle_colliders(&mut self.spatial);
        // Crowds take the grids that changed and walk until the next call.
        self.crowd
            .settle(&self.spatial, &self.voxel_place, &self.fire);
        // The places ask the voxel bodies, and those the solver, what stands
        // still. A call that made no table has not told them where those are.
        self.voxel_place.bind_bodies(&mut self.voxel_bodies);
        self.voxel_bodies.bind_dynamics(&mut self.dynamics);
        // Blasts drive the smoke and water of their places and the fires there,
        // are heard, and take the time this call admitted.
        self.blast
            .settle(&mut self.voxel_place, &mut self.fire, &mut self.audio)?;
        // Fires give the places they burn in their heat and smoke, and take the
        // time this call admitted.
        self.fire
            .settle(&mut self.voxel_place, &mut self.voxel_bodies);
        // Places take the voxels that changed and the bodies that stand still,
        // and what flows in them the time this call admitted.
        self.voxel_place.settle(&mut self.water_field, &self.ocean);
        // Water fields take the time this call admitted and draw what their
        // workers last published.
        self.water_field.settle()?;
        // Voxel bodies draw as the call's edits and the solver left them, those
        // left to the Engine by how large the primary view sees them.
        let primary = self.camera_view.primary_camera();
        let sight = self.camera_view.primary_sight(render_scale);
        let relief = (sight.filter(|_| self.renderer_settings.surface_relief()))
            .map(|sight| sight.relief(1.0, self.renderer_settings.smallest_cube()));
        let seen = |(camera, [x, y, z]): (u64, [f64; 3])| {
            Some(render_projection::VoxelBodyEye {
                position: core_space::WorldPos::new(x, y, z),
                half_height: self.camera_view.half_height(camera)?,
                relief: relief.unwrap_or(0.0),
                orthographic: sight.is_some_and(|sight| sight.orthographic),
            })
        };
        self.voxel_bodies
            .settle_drawing(&crate::voxel_bodies::Surroundings {
                scene: primary.and_then(seen),
                backdrop: primary.and_then(|(camera, position)| {
                    seen((camera, self.camera_view.backdrop_eye(camera, position)?))
                }),
                volumes: self.renderer_settings.draws_volumes(),
                volume_shaders: self.renderer_settings.shades_volumes(),
            })?;
        // What touched in the call sounds where it did, as heard from the
        // primary view.
        let listener = primary.map(|(_, position)| position);
        self.impacts.settle(
            &mut self.dynamics,
            &self.voxel_bodies,
            &mut self.audio,
            listener,
        )?;
        // What the call's edits threw flies, and bounces off what is there now.
        let debris = self.debris.settle(
            self.call_elapsed_seconds,
            self.appearance.shifted(),
            &mut self.voxel_bodies,
            &mut self.spatial,
            &self.voxel_scene_presentation,
        );
        self.ocean.settle();
        environment.extend(self.ocean.take_drawing(&self.appearance));
        environment.extend(self.voxel_place.take_drawing());
        self.powder_smoke.settle(
            self.call_elapsed_seconds,
            self.presentation_world.environment().wind,
        );
        environment.extend(self.powder_smoke.take_drawing());
        let origins = self.spatial.collision_source();
        environment.extend(self.weather.settle(
            self.presentation_world.elapsed_seconds() + self.call_elapsed_seconds,
            primary.map(|(_, position)| position),
            |session| Some(origins.world_origin(session)?.cell()),
        )?);
        environment.extend(self.ground_marks.take_drawing());
        let mut output = self.take_raw_outputs(environment);
        // Water surfaces and voxel bodies drawn before this call are removed
        // ahead of its Graphics work, which may release a material they drew
        // with.
        let mut early = std::mem::take(&mut self.water_field.early);
        early.append(&mut self.voxel_place.early);
        let (mut gone, mut bodies) = self.voxel_bodies.take_drawing();
        early.append(&mut gone);
        if !early.is_empty() {
            output.appearance.insert(
                0,
                CsharpAppearanceCallOutput::Frame(render_model::RenderFrameDiff::from_ops(early)),
            );
        }
        if !debris.is_empty() {
            let meta = render_presentation::PresentationOpMeta::new(0);
            let ops = debris.into_iter();
            output
                .presentation
                .push(render_presentation::PresentationFrameDiff::from_ops(
                    ops.map(|op| render_presentation::PresentationOp::Debris { meta, op })
                        .collect(),
                ));
        }
        output.frames.append(&mut self.water_field.frames);
        output.frames.append(&mut self.voxel_place.frames);
        output.frames.append(&mut bodies);
        // Terrain, vegetation and water stage what they draw as the call
        // settles, a tile a worker placed among it in the call that takes
        // it in: a call that brings any of them something new to draw is a
        // preparation batch, as one whose Graphics work does is
        // (`appearance::push_extra_frame`).
        if output
            .frames
            .iter()
            .any(|frame| frame.ops.iter().any(crate::appearance::draws_anew))
        {
            self.appearance.call.join_preparation_batch();
        }
        for item in &mut output.appearance {
            match item {
                CsharpAppearanceCallOutput::Frame(frame) => {
                    *frame = self
                        .presentation_world
                        .apply(std::mem::take(frame))
                        .map_err(presentation_world_error)?;
                }
                CsharpAppearanceCallOutput::Presentation(frame) => {
                    self.presentation_world
                        .apply_presentation(frame)
                        .map_err(presentation_world_error)?;
                }
            }
        }
        for frame in &mut output.frames {
            *frame = self
                .presentation_world
                .apply(std::mem::take(frame))
                .map_err(presentation_world_error)?;
        }
        self.camera_view
            .warn_past_limits(self.presentation_world.environment());
        for frame in &output.presentation {
            self.presentation_world
                .apply_presentation(frame)
                .map_err(presentation_world_error)?;
        }
        // A call's outputs take effect at the time the call starts and its
        // poses are evaluated at its end, so playback the call starts is
        // anchored at its start here too.
        self.presentation_world
            .advance_elapsed(self.call_elapsed_seconds);
        // Every realizer draws the poses evaluated here, once, after the
        // call's other changes; output jobs below take them.
        let settled =
            crate::appearance::evaluate_poses(&mut self.appearance.call, &self.presentation_world);
        if !settled.poses.is_empty() {
            let poses = self
                .presentation_world
                .apply(settled.poses)
                .map_err(presentation_world_error)?;
            output.frames.push(poses);
        }
        self.appearance.ingest_animation_realization_feedback(
            false,
            0,
            settled.completions.into_iter().map(|completion| {
                crate::appearance::AnimationRealizationFact::NaturalCompletion {
                    object_id: completion.object_id,
                    generation: completion.generation,
                    clip: completion.clip,
                }
            }),
        );
        output.render_output = self.render_output.settle(
            &self.presentation_world,
            &self.camera_view,
            &self.appearance.call.state,
        );
        Ok(output)
    }
}

impl CsharpEngineCall {
    pub fn take_output(&mut self) -> CsharpEngineCallOutput {
        std::mem::take(&mut self.output)
    }

    pub fn take_input_mapping_replacement(
        &mut self,
    ) -> Option<runtime_input::CompiledInputMappings> {
        self.input_mapping_replacement.take()
    }
}

fn presentation_world_error(
    error: render_presentation::PresentationWorldError,
) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_PRESENTATION_WORLD", error.to_string())
}
