use super::*;

fn apply_gameplay_time(
    lifecycle: &mut RuntimeLifecycle,
    request: csharp_engine_services::GameplayTimeRequest,
) -> Result<runtime_lifecycle::GameplayTime, runtime_lifecycle::RuntimeLifecycleError> {
    match request {
        csharp_engine_services::GameplayTimeRequest::Rate(rate) => {
            lifecycle.select_gameplay_rate(rate)
        }
        csharp_engine_services::GameplayTimeRequest::Advance { steps, rate } => {
            lifecycle.begin_gameplay_advance(steps, rate)
        }
    }
}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    fn update(
        &mut self,
        facts: NativeProductUpdateFacts,
        tween_time: csharp_engine_services::TweenTime,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        let events: Vec<NativeInputEvent> = self
            .pending_inputs
            .iter()
            .map(NativeInputOwned::as_native)
            .collect();
        // Handed over once, whatever the callback does with them.
        let content_changes = std::mem::take(&mut self.content_changes);
        let content_changes = content_changes
            .iter()
            .map(|(path, byte_length)| NativeContentChange {
                path: NativeUtf8Slice {
                    bytes: path.as_ptr(),
                    len: path.len(),
                },
                byte_length: *byte_length,
            })
            .collect::<Vec<_>>();
        self.begin_recorded_call("update");
        self.outputs.report_audio(&mut self.services)?;
        self.outputs.report_frames(&mut self.services);
        self.services.take_in_recorded_reports();
        let seen = (self.outputs.watching(), self.presentation.layout());
        let (watching, layout) = runtime_replay::value("surface", seen);
        let (surface, anchors) = match layout {
            Some(layout) => (
                NativeCameraSurfaceReadout {
                    reported: true,
                    watching,
                    css_width: layout.css_width,
                    css_height: layout.css_height,
                    device_width: layout.css_width * layout.device_pixel_ratio,
                    device_height: layout.css_height * layout.device_pixel_ratio,
                    device_pixel_ratio: layout.device_pixel_ratio,
                    ui_scale: layout.ui_scale,
                    revision: layout.revision,
                },
                layout.anchors,
            ),
            None => (
                NativeCameraSurfaceReadout {
                    watching,
                    ..Default::default()
                },
                Default::default(),
            ),
        };
        self.services.ingest_camera_surface(surface, anchors);
        // From before the call begins: beginning installs deferred residency
        // rebuilds, which the update's residency time counts.
        let callback_started = Instant::now();
        self.services
            .begin_update_call_with_clock(ui_binding(&self.lifecycle), facts, tween_time);
        let callback_result = call_update(
            &self.api,
            self.handle,
            NativeProductUpdateArgs {
                facts,
                events: events.as_ptr(),
                event_count: events.len(),
                content_changes: content_changes.as_ptr(),
                content_change_count: content_changes.len(),
            },
        );
        let callback_duration_us = callback_started
            .elapsed()
            .as_micros()
            .min(u128::from(u64::MAX)) as u64;
        self.pending_update_attribution = Some(ProductHostUpdateAttribution::from(
            self.services
                .complete_update_attribution(callback_duration_us),
        ));
        let post_callback_started = Instant::now();
        let update_binding = self.binding();
        if let Some(attribution) = &mut self.pending_update_attribution {
            attribution.runtime = Some(update_binding);
            attribution.simulation_step = CanonicalU64::new(facts.simulation_step);
            attribution.admitted_step_count =
                CanonicalU64::new(u64::from(facts.admitted_step_count));
        }
        // The callback consumed its input whatever happened inside it.
        self.pending_inputs.clear();
        let finished = self.finish_product_call(callback_result.as_ref().err().cloned());
        self.settle_gameplay_time();
        if !events.is_empty() {
            let step = self.lifecycle.readout().admitted_simulation_steps();
            self.outputs.record_input_step(step);
        }
        let mut outputs = finished.outputs;
        let input_mapping_replacement = finished.input_mapping_replacement;
        if let Some(failure) = finished.failure {
            self.fault_after_call(
                "update",
                Some(&failure),
                input_mapping_replacement,
                &mut outputs,
            )?;
        } else if matches!(callback_result, Ok(NativeProductUpdateResult::ReportFault)) {
            self.fault_after_call("update", None, input_mapping_replacement, &mut outputs)?;
        } else if let Some(replacement) = input_mapping_replacement {
            self.settle_input_mapping_replacement(replacement)?;
            outputs = self.rebind_outputs_in_place(outputs)?;
        }
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        if let Some(attribution) = &mut self.pending_update_attribution {
            attribution.post_callback_duration_us = CanonicalU64::new(
                post_callback_started
                    .elapsed()
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64,
            );
        }
        Ok(outputs)
    }

    /// Admits one fixed step and its product update without a host clock
    /// observation, for probes and tests that step deterministically.
    pub(crate) fn admit_manual_step(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        let admission = self
            .lifecycle
            .admit_manual_step()
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        let outputs = match self.update_admitted(None, admission, 0) {
            Ok(outputs) => outputs,
            Err(error) => {
                return self.resync_operation(ProductHostOperationKind::AdvanceRealtime, error);
            }
        };
        match self.receipt(ProductHostOperationKind::AdvanceRealtime, outputs) {
            Ok(receipt) => Ok(receipt),
            Err(error) => self
                .resync_operation_runtime_error(ProductHostOperationKind::AdvanceRealtime, error),
        }
    }

    pub(crate) fn update_admitted(
        &mut self,
        observed_host_time_nanoseconds: Option<u64>,
        admission: runtime_lifecycle::SimulationAdmission,
        dropped_step_count: u128,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        // Realtime catch-up remains one product update per host
        // observation. Correlate that update with the last lifecycle-admitted
        // step while Runtime Input retains all ingress and held state once.
        let step = admission
            .step_at(admission.step_count().saturating_sub(1))
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_INPUT_ADMISSION",
                    "lifecycle admission did not expose its admitted step",
                )
            })?;
        let (_, envelopes) = self
            .input_lane
            .snapshot_for_step(&self.lifecycle, step.phases().input_snapshot())
            .map_err(input_error)?;
        let context = self.input_lane.context().clone();
        let mapped = envelopes
            .iter()
            .map(|envelope| native_intent_event(envelope, &context))
            .collect::<Vec<_>>();
        self.pending_inputs.extend(mapped);
        let host_elapsed = self.take_host_elapsed(observed_host_time_nanoseconds);
        let tween_time = self.take_tween_time(observed_host_time_nanoseconds);
        let facts = update_facts(
            &self.lifecycle,
            observed_host_time_nanoseconds,
            (admission.first_step().value(), admission.step_count()),
            dropped_step_count,
            host_elapsed,
        )?;
        self.update(facts, tween_time)
    }

    /// The host time a realtime update reports; an update without a host
    /// observation (an inspection step) reports none and leaves it.
    fn take_host_elapsed(&mut self, observed_host_time_nanoseconds: Option<u64>) -> f64 {
        if observed_host_time_nanoseconds.is_none() {
            return 0.0;
        }
        std::mem::take(&mut self.host_elapsed_ns) as f64 / 1e9
    }

    /// What the Engine's tweens advance by beyond admitted steps: the host
    /// time since they last advanced, and the world time owed toward the
    /// next step, so world tweens move between steps and still hold and slow
    /// with gameplay time. An inspection step owes and observes nothing new.
    fn take_tween_time(
        &mut self,
        observed_host_time_nanoseconds: Option<u64>,
    ) -> csharp_engine_services::TweenTime {
        if observed_host_time_nanoseconds.is_none() {
            return csharp_engine_services::TweenTime {
                owed_world_seconds: None,
                host_seconds: 0.0,
            };
        }
        // The remainder is in `nanoseconds * hertz`: a whole step is 1e9.
        let owed_steps = f64::from(self.lifecycle.readout().scaled_remainder()) / 1e9;
        csharp_engine_services::TweenTime {
            owed_world_seconds: Some(
                owed_steps / f64::from(self.lifecycle.configuration().fixed_step_hz()),
            ),
            host_seconds: std::mem::take(&mut self.tween_host_ns) as f64 / 1e9,
        }
    }

    /// A host observation that admits no step and delivers no update (a
    /// product that never selected gameplay time) still advances the
    /// Engine's tweens and shows them, without calling the product.
    pub(crate) fn present_tweens(
        &mut self,
        observed_host_time_nanoseconds: u64,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        if !self.services.tweens_playing() {
            return Ok(Vec::new());
        }
        let tween_time = self.take_tween_time(Some(observed_host_time_nanoseconds));
        self.play_tweens(tween_time)
    }

    /// One Engine-only tween call: advance by `tween_time` and show the
    /// result, without calling the product.
    pub(crate) fn play_tweens(
        &mut self,
        tween_time: csharp_engine_services::TweenTime,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        self.begin_recorded_call("tweens");
        self.services
            .begin_tween_call(ui_binding(&self.lifecycle), tween_time);
        let finished = self.finish_product_call(None);
        match finished.failure {
            Some(failure) => Err(failure),
            None => Ok(finished.outputs),
        }
    }

    /// The update a product that selected gameplay time receives for a host
    /// observation that admitted no step: its input and a chance to present
    /// and choose, with no world time.
    pub(crate) fn update_without_step(
        &mut self,
        observed_host_time_nanoseconds: Option<u64>,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError> {
        // The same input owner and snapshot as a step: edges and deltas are
        // consumed once, here, and held state is reported again.
        let (_, envelopes) = self
            .input_lane
            .snapshot_without_step(&self.lifecycle)
            .map_err(input_error)?;
        let context = self.input_lane.context().clone();
        let mapped = envelopes
            .iter()
            .map(|envelope| native_intent_event(envelope, &context))
            .collect::<Vec<_>>();
        self.pending_inputs.extend(mapped);
        let next_step = self.lifecycle.readout().admitted_simulation_steps();
        let host_elapsed = self.take_host_elapsed(observed_host_time_nanoseconds);
        let tween_time = self.take_tween_time(observed_host_time_nanoseconds);
        let facts = update_facts(
            &self.lifecycle,
            observed_host_time_nanoseconds,
            (next_step, 0),
            0,
            host_elapsed,
        )?;
        self.update(facts, tween_time)
    }

    /// Hands the direct UI claims a paused runtime admitted to the product in
    /// one call. Simulation stays paused: no step, time or Update is
    /// admitted. A product failure faults the runtime as any callback does;
    /// the second value says whether it did.
    pub(crate) fn deliver_paused_intents(
        &mut self,
        intents: Vec<RuntimeIntentEnvelope>,
    ) -> Result<(Vec<RuntimePublication>, bool), CsharpProductRuntimeError> {
        if intents.is_empty() {
            return Ok((Vec::new(), false));
        }
        let context = self.input_lane.context().clone();
        let owned = intents
            .iter()
            .map(|envelope| native_intent_event(envelope, &context))
            .collect::<Vec<_>>();
        let events = owned
            .iter()
            .map(NativeInputOwned::as_native)
            .collect::<Vec<_>>();
        self.begin_recorded_call("paused intents");
        self.services.begin_call(ui_binding(&self.lifecycle));
        let callback_result = call_paused_intents(&self.api, self.handle, &events);
        let finished = self.finish_product_call(callback_result.err());
        self.settle_gameplay_time();
        let mut outputs = finished.outputs;
        let Some(failure) = finished.failure else {
            return Ok((outputs, false));
        };
        self.fault_after_call(
            "paused_intents",
            Some(&failure),
            finished.input_mapping_replacement,
            &mut outputs,
        )?;
        Ok((outputs, true))
    }

    /// Applies the gameplay time the last call selected to the lifecycle and
    /// tells the service what is now in force. It applies from the next host
    /// observation: steps the current update already admitted are delivered.
    pub(crate) fn settle_gameplay_time(&mut self) {
        if let Some(request) = self.staged_gameplay_time.take() {
            if let Err(error) = apply_gameplay_time(&mut self.lifecycle, request) {
                let error = self.lifecycle_runtime_error(error);
                self.publish_diagnostic(&error);
            }
        }
        self.services.set_gameplay_time(
            self.lifecycle.configuration().fixed_step_hz(),
            self.lifecycle.gameplay_time(),
        );
        self.follow_world_time();
    }

    /// Whether host time becomes world time now: the runtime runs, playtest
    /// inspection does not hold it, and the product's gameplay time is not
    /// held.
    fn world_time_moves(&self) -> bool {
        self.lifecycle.state() == RuntimeState::Running
            && self.playtest_time == playtest::TimeMode::Realtime
            && !self.lifecycle.gameplay_time().held()
    }

    /// Device audio follows the clocks Engine cursors advance on: nothing
    /// plays while the runtime admits no host time (it does not run, or
    /// playtest inspection owns time); `World` buses also hold while gameplay
    /// time does and play at its rate; `Host` buses play on. Shutdown ends
    /// every voice.
    pub(crate) fn follow_world_time(&mut self) {
        self.follow_simulation_with_frames();
        let time = WorldTime {
            suspended: self.lifecycle.state() != RuntimeState::Running
                || self.playtest_time != playtest::TimeMode::Realtime,
            held: self.lifecycle.gameplay_time().held(),
            rate: csharp_engine_services::gameplay_rate_value(
                self.lifecycle.gameplay_time().rate(),
            ),
        };
        match self.lifecycle.state() {
            RuntimeState::Shutdown => self.outputs.silence_audio(),
            _ => self.outputs.follow_world_audio(time, &self.services),
        }
    }

    /// Tells the renderer the step it shows and whether world time is held,
    /// which its frame and capture readouts report.
    pub(crate) fn follow_simulation_with_frames(&self) {
        self.outputs.follow_simulation(self.frame_simulation());
    }

    /// The step the committed world shows and how frames run on from it.
    pub fn frame_simulation(&self) -> Simulation {
        let held = !self.world_time_moves();
        Simulation {
            held,
            step: self.lifecycle.readout().admitted_simulation_steps(),
            lead: if held { None } else { self.presentation_lead() },
        }
    }

    /// How presentation time runs on past the committed world until the
    /// next call: from the world time admission owed at the latest
    /// observation, at the gameplay rate.
    fn presentation_lead(&self) -> Option<PresentationLead> {
        let observed_ns = self.presented_observation_ns?;
        let observed = HostMonotonicTime::from_nanoseconds(observed_ns);
        let owed_steps = self.lifecycle.owed_steps_at(observed)?;
        let step_seconds = 1.0 / f64::from(self.lifecycle.configuration().fixed_step_hz());
        Some(PresentationLead {
            owed_seconds: owed_steps * step_seconds,
            rate: csharp_engine_services::gameplay_rate_value(
                self.lifecycle.gameplay_time().rate(),
            ),
            step_seconds,
            observed_ns,
        })
    }
}

fn update_facts(
    lifecycle: &RuntimeLifecycle,
    observed_host_time_nanoseconds: Option<u64>,
    (simulation_step, admitted_step_count): (u64, u32),
    dropped_step_count: u128,
    host_elapsed_seconds: f64,
) -> Result<NativeProductUpdateFacts, CsharpProductRuntimeError> {
    let readout = lifecycle.readout();
    let gameplay = lifecycle.gameplay_time();
    let fixed_step_hz = lifecycle.configuration().fixed_step_hz();
    let dropped_step_count = u64::try_from(dropped_step_count).map_err(|_| {
        CsharpProductRuntimeError::new(
            "CSHARP_LIFECYCLE_FACTS",
            "realtime dropped-step facts exceed the NativeAOT wire range",
        )
    })?;
    Ok(NativeProductUpdateFacts {
        lifecycle_state: native_lifecycle_state(readout.state()),
        generation: readout.generation().value(),
        control_revision: readout.control_revision().value(),
        observed_host_time_nanoseconds: observed_host_time_nanoseconds.unwrap_or_default(),
        simulation_step,
        fixed_step_hz,
        admitted_step_count,
        dropped_step_count,
        fixed_delta_seconds: 1.0 / f64::from(fixed_step_hz),
        gameplay_time_selected: gameplay.selected(),
        gameplay_rate: csharp_engine_services::gameplay_rate_value(gameplay.rate()),
        gameplay_advance_remaining_steps: gameplay.advance_remaining_steps(),
        host_elapsed_seconds,
    })
}
