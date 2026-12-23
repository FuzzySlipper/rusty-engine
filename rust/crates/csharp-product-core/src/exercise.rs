use super::*;
use runtime_input::{AxisValue, RuntimeDirectIntentClaim};

const STANDARD_REALTIME_EXERCISE_ADMISSION_NS: u64 = 16_666_667;

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    /// Runs provider-fixture assertions, not a general product health check.
    /// Requires fixture UI, voxel, input and fault/restart behavior;
    /// see docs/csharp-product-project.md#host-exercise-contract.
    /// Exercises the selected lifecycle mode plus its rejected neighbouring
    /// operation. Rejection happens before the NativeAOT product update, so its
    /// pending input and lifecycle counters remain unchanged.
    pub fn exercise_updates(&mut self) -> Result<(), CsharpProductRuntimeError> {
        self.start_for_exercise()?;
        self.exercise_fresh_attachments()?;
        let started_binding = input_binding(&self.lifecycle);
        self.exercise_ui_projection_binding(started_binding)?;
        self.input(ProductHostInputBatch::new(vec![key_press(
            started_binding,
            1,
        )]))
        .map_err(exercise_runtime_error)?;
        self.control(
            ProductHostControlOperation::Replace,
            dev_binding_from_input(started_binding),
        )
        .map_err(exercise_runtime_error)?;
        let replaced_binding = input_binding(&self.lifecycle);
        if replaced_binding.generation() != started_binding.generation()
            || replaced_binding.control_revision() == started_binding.control_revision()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_REPLACE",
                "control replacement changed simulation identity or did not advance revision",
            ));
        }
        if self.pending_inputs.len() != 1
            || self.pending_inputs[0].kind != NativeInputEventKind::Clear
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_CLEAR",
                "control replacement did not retain only its clear input",
            ));
        }
        if self
            .input(ProductHostInputBatch::new(vec![input_clear(
                started_binding,
                2,
            )]))
            .is_ok_and(|receipt| receipt.result().is_accepted())
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_STALE_INPUT",
                "stale input was admitted after a control revision",
            ));
        }
        self.exercise_ui_projection_binding(replaced_binding)?;
        self.input(ProductHostInputBatch::new(vec![key_press(
            replaced_binding,
            1,
        )]))
        .map_err(exercise_runtime_error)?;
        let binding_after_product_input = input_binding(&self.lifecycle);
        if binding_after_product_input != replaced_binding {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_PRODUCT_INPUT",
                "ordinary product input replaced the control binding",
            ));
        }
        self.control(
            ProductHostControlOperation::Release,
            dev_binding_from_input(replaced_binding),
        )
        .map_err(exercise_runtime_error)?;
        let released_binding = input_binding(&self.lifecycle);
        if released_binding.generation() != replaced_binding.generation()
            || released_binding.control_revision() == replaced_binding.control_revision()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_RELEASE",
                "control release changed simulation identity or did not advance revision",
            ));
        }
        if self
            .control(
                ProductHostControlOperation::Release,
                dev_binding_from_input(replaced_binding),
            )
            .is_ok()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_STALE_CONTROL",
                "stale control release was admitted after a control revision",
            ));
        }
        self.input(ProductHostInputBatch::new(vec![input_clear(
            released_binding,
            1,
        )]))
        .map_err(exercise_runtime_error)?;
        self.exercise_physical_mapping(released_binding)?;
        self.exercise_direct_intent(released_binding)?;
        self.exercise_realtime_admission()?;
        self.exercise_pause_resume()?;
        Ok(())
    }

    /// Measures the ordinary one-step update path through lifecycle admission,
    /// the generated C# callback, Engine service staging/commit, and output
    /// conversion. Steps are admitted manually, so no host clock enters the
    /// measurement. This is an explicit diagnostic probe, never runtime policy.
    pub fn performance_probe(
        &mut self,
        iterations: u32,
    ) -> Result<Vec<u128>, CsharpProductRuntimeError> {
        if self.lifecycle.state() == RuntimeState::Created {
            ProductHostRuntime::lifecycle(self, ProductHostLifecycleOperation::Start).map_err(
                |error| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_PERFORMANCE_RUNTIME",
                        format!("{}: {}", error.code(), error.diagnostic()),
                    )
                },
            )?;
        }
        for _ in 0..iterations.min(8) {
            self.admit_manual_step().map_err(|error| {
                CsharpProductRuntimeError::new(
                    "CSHARP_PERFORMANCE_RUNTIME",
                    format!("{}: {}", error.code(), error.diagnostic()),
                )
            })?;
        }
        let mut durations = Vec::with_capacity(iterations as usize);
        for _ in 0..iterations {
            let started = Instant::now();
            self.admit_manual_step().map_err(|error| {
                CsharpProductRuntimeError::new(
                    "CSHARP_PERFORMANCE_RUNTIME",
                    format!("{}: {}", error.code(), error.diagnostic()),
                )
            })?;
            durations.push(started.elapsed().as_nanos());
        }
        Ok(durations)
    }

    fn exercise_fresh_attachments(&mut self) -> Result<(), CsharpProductRuntimeError> {
        let before = self.readout();
        let (_, first_outputs) = self.connect().map_err(exercise_runtime_error)?.into_parts();
        assert_ui_projection_binding(&first_outputs, input_binding(&self.lifecycle))?;
        let first_voxel = complete_voxel_baseline(&first_outputs)?;

        let (_, second_outputs) = self.connect().map_err(exercise_runtime_error)?.into_parts();
        assert_ui_projection_binding(&second_outputs, input_binding(&self.lifecycle))?;
        let second_voxel = complete_voxel_baseline(&second_outputs)?;
        if second_voxel != first_voxel || self.readout() != before {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_ATTACH",
                "repeated browser attachment changed active runtime state or voxel baseline identity",
            ));
        }
        Ok(())
    }

    fn exercise_ui_projection_binding(
        &mut self,
        expected: RuntimeInputBinding,
    ) -> Result<(), CsharpProductRuntimeError> {
        let baseline = self
            .lifecycle
            .readout()
            .last_observed_time()
            .map(|value| value.nanoseconds())
            .unwrap_or(0);
        self.advance_realtime(CanonicalU64::new(baseline))
            .map_err(exercise_runtime_error)?;
        let receipt = self
            .advance_realtime(CanonicalU64::new(
                baseline
                    .checked_add(STANDARD_REALTIME_EXERCISE_ADMISSION_NS)
                    .ok_or_else(|| {
                        CsharpProductRuntimeError::new(
                            "CSHARP_EXERCISE_UI_BINDING",
                            "realtime UI projection observation overflowed",
                        )
                    })?,
            ))
            .map_err(exercise_runtime_error)?;
        let (_, outputs) = receipt.into_parts();
        assert_ui_projection_binding(&outputs, expected).map(|_| ())
    }

    fn exercise_pause_resume(&mut self) -> Result<(), CsharpProductRuntimeError> {
        let running_binding = self.binding();
        let (_, paused_outputs) = self
            .lifecycle_with_binding(ProductHostLifecycleOperation::Pause, Some(running_binding))
            .map_err(exercise_runtime_error)?
            .into_parts();
        if self.lifecycle.state() != RuntimeState::Paused {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_PAUSE",
                "pause did not leave the Rust lifecycle paused",
            ));
        }
        // The fixture's Pause publishes nothing; the current projection still
        // follows the paused binding, so the browser does not blank its UI.
        assert_ui_projection_binding(&paused_outputs, input_binding(&self.lifecycle))?;
        let paused_binding = self.binding();
        let paused_operation = self.advance_realtime(CanonicalU64::new(0));
        if paused_operation.is_ok() {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_PAUSE",
                "a paused lifecycle admitted realtime work",
            ));
        }
        self.lifecycle_with_binding(ProductHostLifecycleOperation::Resume, Some(paused_binding))
            .map_err(exercise_runtime_error)?;
        if self.lifecycle.state() != RuntimeState::Running {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_RESUME",
                "resume did not leave the Rust lifecycle running",
            ));
        }
        self.advance_realtime(CanonicalU64::new(0))
            .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(STANDARD_REALTIME_EXERCISE_ADMISSION_NS))
            .map_err(exercise_runtime_error)?;
        self.exercise_fault_restart()?;
        Ok(())
    }

    fn exercise_fault_restart(&mut self) -> Result<(), CsharpProductRuntimeError> {
        let before_fault = self.lifecycle.readout();
        let before_binding = input_binding(&self.lifecycle);
        let fault_sequence = self
            .input_lane
            .last_sequence()
            .and_then(|sequence| sequence.checked_add(1))
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_FAULT",
                    "fault input sequence overflowed",
                )
            })?;
        self.input(ProductHostInputBatch::new(vec![fault_key_press(
            before_binding,
            fault_sequence,
        )]))
        .map_err(exercise_runtime_error)?;
        let baseline = self
            .lifecycle
            .readout()
            .last_observed_time()
            .map(|value| value.nanoseconds())
            .unwrap_or(0);
        self.advance_realtime(CanonicalU64::new(
            baseline
                .checked_add(STANDARD_REALTIME_EXERCISE_ADMISSION_NS)
                .ok_or_else(|| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_EXERCISE_FAULT",
                        "fault exercise observation overflowed",
                    )
                })?,
        ))
        .map_err(exercise_runtime_error)?;
        let faulted = self.lifecycle.readout();
        if faulted.state() != RuntimeState::Faulted
            || faulted.fault() != Some(runtime_lifecycle::RuntimeFault::OwnerReported)
            || faulted.generation() != before_fault.generation()
            || faulted.admitted_simulation_steps()
                != before_fault
                    .admitted_simulation_steps()
                    .checked_add(1)
                    .ok_or_else(|| {
                        CsharpProductRuntimeError::new(
                            "CSHARP_EXERCISE_FAULT",
                            "fault exercise simulation counter overflowed",
                        )
                    })?
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_FAULT",
                "product fault result did not preserve the completed update counters and typed fault state",
            ));
        }
        if self
            .input(ProductHostInputBatch::new(vec![key_press(
                before_binding,
                1,
            )]))
            .is_ok()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_FAULT",
                "faulted lifecycle admitted input from its pre-fault binding",
            ));
        }

        let fault_binding = input_binding(&self.lifecycle);
        let restart = self
            .lifecycle_with_binding(
                ProductHostLifecycleOperation::Restart,
                Some(dev_binding_from_input(fault_binding)),
            )
            .map_err(exercise_runtime_error)?;
        let (_, outputs) = restart.into_parts();
        assert_ui_projection_binding(&outputs, input_binding(&self.lifecycle))?;
        let restarted = self.lifecycle.readout();
        if restarted.state() != RuntimeState::Running
            || restarted.generation().value() != before_fault.generation().value() + 1
            || restarted.admitted_simulation_steps() != 0
            || restarted.fault().is_some()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_RESTART",
                "restart did not create a fresh running generation",
            ));
        }
        if self
            .input(ProductHostInputBatch::new(vec![key_press(
                before_binding,
                1,
            )]))
            .is_ok_and(|receipt| receipt.result().is_accepted())
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_RESTART",
                "pre-restart input binding remained admitted after restart",
            ));
        }
        self.advance_realtime(CanonicalU64::new(0))
            .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(STANDARD_REALTIME_EXERCISE_ADMISSION_NS))
            .map_err(exercise_runtime_error)?;
        if self.lifecycle.readout().admitted_simulation_steps() == 0 {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_RESTART",
                "fresh restarted generation did not admit a product update",
            ));
        }
        Ok(())
    }

    fn exercise_physical_mapping(
        &mut self,
        current_binding: RuntimeInputBinding,
    ) -> Result<(), CsharpProductRuntimeError> {
        self.input(ProductHostInputBatch::new(vec![key_press(
            current_binding,
            2,
        )]))
        .map_err(exercise_runtime_error)?;
        let baseline = self
            .lifecycle
            .readout()
            .last_observed_time()
            .map(|value| value.nanoseconds())
            .unwrap_or(0);
        let realtime_observation = |multiplier: u64| {
            baseline
                .checked_add(STANDARD_REALTIME_EXERCISE_ADMISSION_NS * multiplier)
                .ok_or_else(|| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_EXERCISE_REALTIME",
                        "realtime exercise observation overflowed",
                    )
                })
        };
        self.advance_realtime(CanonicalU64::new(baseline))
            .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(realtime_observation(1)?))
            .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(realtime_observation(2)?))
            .map_err(exercise_runtime_error)?;
        self.input(ProductHostInputBatch::new(vec![key_release(
            current_binding,
            3,
        )]))
        .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(realtime_observation(3)?))
            .map_err(exercise_runtime_error)?;
        self.advance_realtime(CanonicalU64::new(realtime_observation(4)?))
            .map_err(exercise_runtime_error)?;
        Ok(())
    }

    fn exercise_direct_intent(
        &mut self,
        current_binding: RuntimeInputBinding,
    ) -> Result<(), CsharpProductRuntimeError> {
        let descriptor = self
            .direct_intents
            .iter()
            .find(|candidate| candidate.value_kind() == IntentValueKind::ProductPayload)
            .cloned()
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_INTENT_CONFIG",
                    "payload exercise requires one configured payload direct intent",
                )
            })?;
        let stale_revision = current_binding
            .control_revision()
            .value()
            .checked_sub(1)
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_STALE_DIRECT_INTENT",
                    "direct-intent exercise requires a prior control revision",
                )
            })?;
        let stale_binding = RuntimeInputBinding::new(
            current_binding.instance_id(),
            current_binding.generation(),
            runtime_lifecycle::RuntimeControlRevision::new(stale_revision),
        );
        let next_sequence = self
            .input_lane
            .last_sequence()
            .and_then(|sequence| sequence.checked_add(1))
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_DIRECT_INTENT",
                    "direct-intent exercise sequence overflowed",
                )
            })?;
        let stale = direct_intent(stale_binding, next_sequence, &descriptor)?;
        if self
            .input(ProductHostInputBatch::new(vec![stale]))
            .is_ok_and(|receipt| receipt.result().is_accepted())
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_STALE_DIRECT_INTENT",
                "stale direct intent was admitted after a control rebind",
            ));
        }
        let contract = descriptor.payload_contract().ok_or_else(|| {
            CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_DIRECT_INTENT",
                "configured payload direct intent has no payload contract",
            )
        })?;
        // A refused claim fences input, so each later claim uses the fresh
        // binding and its first sequence.
        let unmapped = payload_intent(current_binding, next_sequence, "runtime.unmapped", contract);
        let (current_binding, next_sequence) = self.exercise_refused_input(
            unmapped,
            "CSHARP_EXERCISE_UNMAPPED_DIRECT_INTENT",
            "unmapped payload direct intent was admitted",
        )?;
        let mismatched = payload_intent(
            current_binding,
            next_sequence,
            descriptor.id(),
            "runtime.wrong.contract",
        );
        let (current_binding, next_sequence) = self.exercise_refused_input(
            mismatched,
            "CSHARP_EXERCISE_MISMATCHED_DIRECT_INTENT",
            "payload direct intent with a mismatched contract was admitted",
        )?;
        let admitted = direct_intent(current_binding, next_sequence, &descriptor)?;
        self.input(ProductHostInputBatch::new(vec![admitted]))
            .map_err(exercise_runtime_error)?;
        // Direct claims deliberately remain in RuntimeInputLane until the
        // next admitted input snapshot. The generated fixture checks their
        // copied ProductInputEvent shape in that callback.
        let digital = self
            .direct_intents
            .iter()
            .find(|candidate| candidate.value_kind() == IntentValueKind::Digital)
            .cloned()
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_INTENT_CONFIG",
                    "digital exercise requires one configured direct intent",
                )
            })?;
        let admitted = direct_intent(
            current_binding,
            next_sequence.checked_add(1).ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_DIRECT_INTENT",
                    "direct-intent exercise sequence overflowed",
                )
            })?,
            &digital,
        )?;
        self.input(ProductHostInputBatch::new(vec![admitted]))
            .map_err(exercise_runtime_error)?;
        Ok(())
    }

    /// Submits input the lane must refuse and returns the fresh binding and
    /// first sequence that the refusal's control fence published.
    fn exercise_refused_input(
        &mut self,
        event: RuntimeInputEvent,
        code: &'static str,
        detail: &'static str,
    ) -> Result<(RuntimeInputBinding, u64), CsharpProductRuntimeError> {
        let refused = self
            .input(ProductHostInputBatch::new(vec![event]))
            .map_err(exercise_runtime_error)?;
        if refused.result().is_accepted()
            || refused.result().disposition() != ProductHostFaultDisposition::ResyncRequired
        {
            return Err(CsharpProductRuntimeError::new(code, detail));
        }
        Ok((
            input_binding(&self.lifecycle),
            self.next_input_sequence().get(),
        ))
    }

    fn exercise_realtime_admission(&mut self) -> Result<(), CsharpProductRuntimeError> {
        let admitted_before = self.lifecycle.readout().admitted_simulation_steps();
        let baseline = self
            .lifecycle
            .readout()
            .last_observed_time()
            .map(|value| value.nanoseconds())
            .unwrap_or(0);
        self.advance_realtime(CanonicalU64::new(baseline))
            .map_err(exercise_runtime_error)?;
        let observation = CanonicalU64::new(
            baseline
                .checked_add(STANDARD_REALTIME_EXERCISE_ADMISSION_NS)
                .ok_or_else(|| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_EXERCISE_REALTIME",
                        "realtime exercise observation overflowed",
                    )
                })?,
        );
        self.advance_realtime(observation)
            .map_err(exercise_runtime_error)?;
        if self.lifecycle.readout().admitted_simulation_steps()
            != admitted_before
                .checked_add(1)
                .expect("successful lifecycle admission cannot overflow")
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_ADMISSION",
                "one realtime step did not admit exactly one product update",
            ));
        }
        Ok(())
    }

    fn start_for_exercise(&mut self) -> Result<(), CsharpProductRuntimeError> {
        let outputs = self.action(
            self.api.start,
            ProductHostOperationKind::Start,
            |lifecycle| lifecycle.start(),
        )?;
        assert_ui_projection_binding(&outputs, input_binding(&self.lifecycle))?;
        self.rebind_input(InputClearReason::Restart)
    }
}

pub(crate) fn input_clear(binding: RuntimeInputBinding, sequence: u64) -> RuntimeInputEvent {
    RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        sequence,
        standard_input_context(),
        RuntimeInputFact::Clear {
            reason: InputClearReason::FocusLoss,
        },
    ))
}

fn key_press(binding: RuntimeInputBinding, sequence: u64) -> RuntimeInputEvent {
    RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        sequence,
        standard_input_context(),
        RuntimeInputFact::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: runtime_input::PhysicalEdge::Pressed,
        },
    ))
}

fn fault_key_press(binding: RuntimeInputBinding, sequence: u64) -> RuntimeInputEvent {
    RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        sequence,
        standard_input_context(),
        RuntimeInputFact::Key {
            code: runtime_input_model::KeyboardControl::KeyF,
            edge: runtime_input::PhysicalEdge::Pressed,
        },
    ))
}

fn key_release(binding: RuntimeInputBinding, sequence: u64) -> RuntimeInputEvent {
    RuntimeInputEvent::Physical(RuntimeInputIngress::new(
        binding,
        sequence,
        standard_input_context(),
        RuntimeInputFact::Key {
            code: runtime_input_model::KeyboardControl::KeyW,
            edge: runtime_input::PhysicalEdge::Released,
        },
    ))
}

fn direct_intent(
    binding: RuntimeInputBinding,
    sequence: u64,
    descriptor: &DirectInputIntentDescriptor,
) -> Result<RuntimeInputEvent, CsharpProductRuntimeError> {
    let value = match descriptor.value_kind() {
        IntentValueKind::Digital => RuntimeIntentValue::Digital { active: true },
        IntentValueKind::Axis => RuntimeIntentValue::Axis {
            value: AxisValue::new(0.5).expect("fixed direct-intent exercise axis"),
        },
        IntentValueKind::ProductPayload => RuntimeIntentValue::ProductPayload {
            payload: runtime_input::RuntimeProductPayload::new(
                descriptor.payload_contract().ok_or_else(|| {
                    CsharpProductRuntimeError::new(
                        "CSHARP_EXERCISE_DIRECT_INTENT",
                        "configured payload direct intent has no payload contract",
                    )
                })?,
                serde_json::json!({ "exercise": true }),
            ),
        },
    };
    Ok(RuntimeInputEvent::DirectIntent(
        RuntimeDirectIntentClaim::new(
            binding,
            sequence,
            standard_input_context(),
            descriptor.id(),
            value,
        ),
    ))
}

pub(crate) fn payload_intent(
    binding: RuntimeInputBinding,
    sequence: u64,
    intent: &str,
    contract: &str,
) -> RuntimeInputEvent {
    RuntimeInputEvent::DirectIntent(RuntimeDirectIntentClaim::new(
        binding,
        sequence,
        standard_input_context(),
        intent,
        RuntimeIntentValue::ProductPayload {
            payload: runtime_input::RuntimeProductPayload::new(
                contract,
                serde_json::json!({ "exercise": true }),
            ),
        },
    ))
}

fn exercise_runtime_error(error: ProductHostRuntimeError) -> CsharpProductRuntimeError {
    CsharpProductRuntimeError::new(
        "CSHARP_EXERCISE",
        format!("{}: {}", error.code(), error.diagnostic()),
    )
}

fn assert_ui_projection_binding(
    outputs: &[RuntimePublication],
    expected: RuntimeInputBinding,
) -> Result<usize, CsharpProductRuntimeError> {
    let mut count = 0;
    for output in outputs {
        let RuntimePublication::UiProjection(envelope) = output else {
            continue;
        };
        count += 1;
        let runtime = envelope.runtime();
        if runtime.instance_id() != expected.instance_id()
            || runtime.generation() != expected.generation()
            || runtime.control_revision() != expected.control_revision()
        {
            return Err(CsharpProductRuntimeError::new(
                "CSHARP_EXERCISE_UI_BINDING",
                "UI projection runtime identity did not match the admitted runtime binding",
            ));
        }
    }
    if count != 0 {
        Ok(count)
    } else {
        Err(CsharpProductRuntimeError::new(
            "CSHARP_EXERCISE_UI_BINDING",
            "admitted product update did not publish a UI projection",
        ))
    }
}

pub(crate) fn complete_voxel_baseline(
    outputs: &[RuntimePublication],
) -> Result<serde_json::Value, CsharpProductRuntimeError> {
    const REQUIRED: [&str; 3] = ["defineMaterial", "create", "replaceMeshPayload"];
    let mut observed_frames = Vec::new();
    for output in outputs {
        let RuntimePublication::Frame(frame) = output else {
            continue;
        };
        let frame = serde_json::to_value(frame).map_err(|error| {
            CsharpProductRuntimeError::new("CSHARP_EXERCISE_ATTACH", error.to_string())
        })?;
        let operations = frame
            .get("ops")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                CsharpProductRuntimeError::new(
                    "CSHARP_EXERCISE_ATTACH",
                    "fresh voxel attachment frame did not expose typed operations",
                )
            })?;
        let observed: std::collections::BTreeSet<_> = operations
            .iter()
            .filter_map(|operation| operation.as_object()?.keys().next())
            .map(String::as_str)
            .collect();
        let missing: Vec<_> = REQUIRED
            .iter()
            .copied()
            .filter(|required| !observed.contains(required))
            .collect();
        if missing.is_empty() {
            return Ok(frame);
        }
        observed_frames.push(format!(
            "frame {}: observed [{}], missing [{}]",
            observed_frames.len() + 1,
            observed.into_iter().collect::<Vec<_>>().join(", "),
            missing.join(", ")
        ));
    }
    Err(CsharpProductRuntimeError::new(
        "CSHARP_EXERCISE_ATTACH",
        format!(
            "fresh browser attachment did not publish a complete retained voxel baseline; {}; \
             --exercise requires defineMaterial, create and replaceMeshPayload in one frame. \
             This is an Engine fixture check, not a general product health check. \
             The fixture commits a nonempty Voxel scene with a retained VoxelScenePresentation \
             projection before attachment; product metadata alone does not create it. \
             Products without voxel content should launch without --exercise. See docs/csharp-product-project.md#host-exercise-contract",
            if observed_frames.is_empty() {
                "no frame publications observed; missing [defineMaterial, create, replaceMeshPayload]".to_owned()
            } else {
                observed_frames.join("; ")
            }
        ),
    ))
}
