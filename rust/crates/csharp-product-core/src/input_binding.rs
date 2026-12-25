use super::*;
use runtime_ui::RuntimeUiRuntimeBinding;

/// Which of the page's claims on earlier control revisions still reach the
/// product: those from `since` on, each once.
pub(crate) struct CarriedPageClaims {
    pub(crate) since: RuntimeInputBinding,
    /// The last carried claim's control revision and sequence; a page sends
    /// each binding's claims in sequence order.
    pub(crate) through: Option<(runtime_lifecycle::RuntimeControlRevision, u64)>,
}

pub(crate) struct InputClaim {
    pub(crate) label: String,
    pub(crate) lease: std::time::Duration,
    /// The host time of the first observation since input last renewed it.
    pub(crate) renewed: Option<u64>,
}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    pub fn binding(&self) -> ProductHostRuntimeBinding {
        dev_binding(self.lifecycle.readout())
    }

    pub(crate) fn next_input_sequence(&self) -> CanonicalU64 {
        CanonicalU64::new(
            self.input_lane
                .last_sequence()
                .map_or(0, |sequence| sequence.saturating_add(1)),
        )
    }

    pub(crate) fn require_control_binding(
        &self,
        operation: ProductHostLifecycleOperation,
        binding: Option<ProductHostRuntimeBinding>,
    ) -> Result<(), ProductHostRuntimeError> {
        if operation == ProductHostLifecycleOperation::Start
            && self.lifecycle.state() == RuntimeState::Created
            && binding.is_none_or(|value| value == self.binding())
        {
            return Ok(());
        }
        // Pausing sends no input. Whoever took or gave back input meanwhile,
        // as the desktop window does when Escape ends a pointer lock and
        // opens a menu at once, moved the control revision and not the game.
        if matches!(
            operation,
            ProductHostLifecycleOperation::Pause
                | ProductHostLifecycleOperation::PauseForMenu
                | ProductHostLifecycleOperation::Resume
        ) && binding.is_some_and(|value| {
            let now = self.binding();
            value.instance_id == now.instance_id && value.generation == now.generation
        }) {
            return Ok(());
        }
        self.require_current_control_binding(binding)
    }

    /// The binding publication, carrying any harness's input claim.
    pub(crate) fn binding_output(&self) -> RuntimePublication {
        RuntimePublication::held_binding(
            input_binding(&self.lifecycle),
            self.next_input_sequence().get(),
            self.input_claim.as_ref().map(|claim| claim.label.clone()),
            self.window_input,
        )
    }

    /// Ends a harness's claim whose lease passed without input by the host
    /// time `observed`: a fresh binding clears what it held and hands input
    /// back to the page.
    pub(crate) fn expire_input_claim(
        &mut self,
        observed: u64,
    ) -> Result<Vec<RuntimePublication>, ProductHostRuntimeError> {
        let Some(claim) = &mut self.input_claim else {
            return Ok(Vec::new());
        };
        let renewed = *claim.renewed.get_or_insert(observed);
        if u128::from(observed.saturating_sub(renewed)) < claim.lease.as_nanos() {
            return Ok(Vec::new());
        }
        self.input_claim = None;
        self.lifecycle
            .change_control(RuntimeControlOperation::Release)
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
            .map_err(|error| self.runtime_error(error))?;
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        self.rebind_in_place(Vec::new())
    }

    pub(crate) fn require_current_control_binding(
        &self,
        binding: Option<ProductHostRuntimeBinding>,
    ) -> Result<(), ProductHostRuntimeError> {
        if binding == Some(self.binding()) {
            return Ok(());
        }
        Err(ProductHostRuntimeError::new_not_applied(
            "CSHARP_CONTROL_BINDING",
            "lifecycle control does not name the current runtime binding",
        ))
    }

    /// Rebind input for a transition that replaces the browser's world (a
    /// new generation or a complete baseline): the replacement renderer
    /// starts fresh realization owners, so Rust forgets their facts too.
    pub(crate) fn rebind_input(
        &mut self,
        reason: InputClearReason,
    ) -> Result<(), CsharpProductRuntimeError> {
        self.rebind_input_in_place(reason)?;
        self.rebaseline_audio();
        self.rebaseline_frames();
        self.follow_world_time();
        self.services.reset_animation_realization_owner();
        Ok(())
    }

    /// Rebind input as the product starts. The renderer goes on with what
    /// Create and Start handed it: another one would only make the same
    /// pipelines and take the same world in again. Sound begins here, with
    /// what Create left playing.
    pub(crate) fn rebind_input_at_start(&mut self) -> Result<(), CsharpProductRuntimeError> {
        self.rebind_input_in_place(InputClearReason::Restart)?;
        self.rebaseline_audio();
        self.follow_world_time();
        Ok(())
    }

    fn rebaseline_audio(&mut self) {
        self.services.reset_audio_realization_owner();
        self.outputs.rebaseline_audio(&self.services);
    }

    /// Rebind input for a same-incarnation control fence. The browser keeps
    /// its renderer, retained media and realization owners across it, so the
    /// realized facts stay valid here as well.
    pub(crate) fn rebind_input_in_place(
        &mut self,
        reason: InputClearReason,
    ) -> Result<(), CsharpProductRuntimeError> {
        let binding = input_binding(&self.lifecycle);
        self.input_lane
            .rebind(binding, standard_input_context(), reason)
            .map_err(input_error)?;
        self.carried_page_claims = None;
        self.pending_inputs.clear();
        self.pending_inputs.push(clear_input_owned(binding, reason));
        Ok(())
    }

    /// Admits the page's direct claims that a window route change made
    /// stale, or that the page sends while the window holds input, as the
    /// current binding's. Everything else in the batch is left to the usual
    /// path, which drops these claims as stale or the window's.
    pub(crate) fn carry_page_claims(
        &mut self,
        events: &[RuntimeInputEvent],
    ) -> Result<(), runtime_input::RuntimeInputError> {
        let current = input_binding(&self.lifecycle);
        let Some(carried) = &mut self.carried_page_claims else {
            return Ok(());
        };
        for event in events {
            let RuntimeInputEvent::DirectIntent(claim) = event else {
                continue;
            };
            let runtime = claim.runtime();
            let position = (runtime.control_revision(), claim.sequence());
            if runtime.instance_id() != carried.since.instance_id()
                || runtime.generation() != carried.since.generation()
                || runtime.control_revision() < carried.since.control_revision()
                || (runtime == current && !self.window_input)
                || carried.through.is_some_and(|through| position <= through)
            {
                continue;
            }
            self.input_lane.carry_direct_intent(claim)?;
            carried.through = Some(position);
        }
        // Once the page sends on the current binding while it holds input,
        // nothing older follows.
        if !self.window_input && events.iter().any(|event| event.runtime() == current) {
            self.carried_page_claims = None;
        }
        Ok(())
    }

    /// Replaces the control revision and rebinds input in place: held and
    /// pending input is cleared, the product's next update starts with one
    /// clear, and the page adopts the published binding.
    pub(crate) fn fence_input(
        &mut self,
    ) -> Result<Vec<RuntimePublication>, ProductHostRuntimeError> {
        self.lifecycle
            .change_control(RuntimeControlOperation::Replace)
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
            .map_err(|error| self.runtime_error(error))?;
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        self.rebind_in_place(Vec::new())
    }

    pub(crate) fn fence_refused_input(
        &mut self,
        count: usize,
        error: &runtime_input::RuntimeInputError,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        let code = input_error_code(error);
        let diagnostic = format!(
            "input batch was refused ({error}); the runtime input binding was resynchronized"
        );
        let _ = self.diagnostics.publish(
            ProductHostLogEvent::new(
                ProductHostLogSeverity::Warning,
                ProductHostLogDisposition::ResyncRequired,
                "csharp-runtime",
                code,
                diagnostic.clone(),
            )
            .with_runtime(self.binding()),
        );
        let mut outputs = self.take_pending_recovery_outputs();
        outputs.extend(self.fence_input()?);
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostInputResult::lane_resynchronized(code, count, diagnostic),
            outputs,
        ))
    }

    /// Settles a C#-staged mapping set only after the product callback and all
    /// other staged Engine output have committed. The existing control fence
    /// makes any browser batch carrying the old binding stale and gives the
    /// product one explicit clear before fresh physical edges are admitted.
    pub(crate) fn settle_input_mapping_replacement(
        &mut self,
        replacement: CompiledInputMappings,
    ) -> Result<(), CsharpProductRuntimeError> {
        self.input_lane
            .replace_physical_mappings(replacement)
            .map_err(input_error)?;
        self.lifecycle
            .change_control(RuntimeControlOperation::Replace)
            .map_err(lifecycle_error)?;
        self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
    }
}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    pub(crate) fn admit_input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        // Input under a claim is the harness's: it keeps the lease alive.
        if let Some(claim) = &mut self.input_claim {
            claim.renewed = None;
        }
        // A page keeps sending input while the product is paused (a menu's
        // clears, say). It is admitted for the page's cursor; physical input
        // is dropped, and resume rebinds input, so Update never sees the
        // paused interval. Direct UI claims reach the product once, now.
        let paused = self.lifecycle.state() == RuntimeState::Paused;
        if !paused && self.lifecycle.state() != RuntimeState::Running {
            return Err(ProductHostRuntimeError::new_not_applied(
                "CSHARP_INPUT_STATE",
                "input is admitted only while the standard runtime is running or paused",
            ));
        }
        // A batch the lane refuses (a product's undeclared intent, a gap, a
        // foreign binding) leaves its cursor at the failing event, and its
        // releases never reach the product. Nothing from it is forwarded: the
        // control fence clears held input on both sides and gives the page a
        // fresh binding, and its in-flight batches drop as stale.
        let receipt = match self.input_lane.ingest_batch(batch.events()) {
            Ok(receipt) => receipt,
            Err(error) => return self.fence_refused_input(batch.events().len(), &error),
        };
        // A safe drop is a batch a fence made stale or a replay behind the
        // cursor: expected, and answered in the receipt, so it is recorded as
        // information. (The sink raises any rejected-recoverable event to a
        // warning.)
        if receipt.dropped_count() > 0 {
            let _ = self.diagnostics.publish(
                ProductHostLogEvent::new(
                    ProductHostLogSeverity::Info,
                    ProductHostLogDisposition::Accepted,
                    "csharp-runtime",
                    "CSHARP_INPUT_STALE_DROPPED",
                    format!(
                        "dropped {} stale or duplicate input event(s); the current input cursor remains authoritative",
                        receipt.dropped_count()
                    ),
                )
                .with_runtime(self.binding()),
            );
        }
        // No mapped intent or held key from the paused interval is kept for
        // a later step.
        let paused_intents = if paused {
            self.input_lane.take_paused_direct_intents()
        } else {
            Vec::new()
        };
        let native = if paused {
            Vec::new()
        } else {
            receipt
                .accepted_indices()
                .iter()
                .filter(|index| matches!(batch.events()[**index], RuntimeInputEvent::Physical(_)))
                .map(|index| native_event(&batch.events()[*index]))
                .collect::<Vec<_>>()
        };
        self.pending_inputs.extend(native);
        let (outputs, faulted) = self
            .deliver_paused_intents(paused_intents)
            .map_err(|error| self.runtime_error(error))?;
        // A product failure rebinds input, so the lane's cursor is current.
        let next_input_sequence = receipt
            .next_sequence()
            .filter(|_| !faulted)
            .map(CanonicalU64::new)
            .unwrap_or_else(|| self.next_input_sequence());
        let result = ProductHostInputResult::with_progress(
            receipt.submitted_count(),
            receipt.accepted_count(),
            receipt.dropped_count(),
            receipt.accepted_through().map(CanonicalU64::new),
            receipt.consumed_through().map(CanonicalU64::new),
            next_input_sequence,
            self.readout(),
        );
        Ok(ProductHostRuntimeReceipt::new(result, outputs))
    }
}

pub(crate) fn dev_binding(readout: RuntimeLifecycleReadout) -> ProductHostRuntimeBinding {
    ProductHostRuntimeBinding {
        instance_id: CanonicalU64::new(readout.instance_id().value()),
        generation: CanonicalU64::new(readout.generation().value()),
        control_revision: CanonicalU64::new(readout.control_revision().value()),
    }
}

pub(crate) fn input_binding(lifecycle: &RuntimeLifecycle) -> RuntimeInputBinding {
    let readout = lifecycle.readout();
    RuntimeInputBinding::new(
        readout.instance_id(),
        readout.generation(),
        readout.control_revision(),
    )
}

pub(crate) fn ui_binding(lifecycle: &RuntimeLifecycle) -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::from(lifecycle)
}

pub(crate) fn dev_binding_from_input(binding: RuntimeInputBinding) -> ProductHostRuntimeBinding {
    ProductHostRuntimeBinding {
        instance_id: CanonicalU64::new(binding.instance_id().value()),
        generation: CanonicalU64::new(binding.generation().value()),
        control_revision: CanonicalU64::new(binding.control_revision().value()),
    }
}
