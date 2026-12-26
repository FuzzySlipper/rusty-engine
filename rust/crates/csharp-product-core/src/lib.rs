//! Deliberately permissive loader for one trusted C# product.
//!
//! This is the Engine's direct product runtime, not a hostile plugin boundary or
//! compatibility protocol. The product is first-party trusted code. This adapter
//! owns the fixed C ABI, copying borrowed/owned buffers, and deterministic library
//! lifetime; the C# product owns its application state and orchestration.

pub mod audio;
mod baselines;
mod bind;
mod config;
mod content;
mod content_source_debug;
mod debris_debug;
mod debug;
mod error;
mod exercise;
mod input_binding;
pub mod manifest;
mod native_input;
mod options_debug;
mod outputs;
mod playtest;
mod product_calls;
mod scene_debug;
mod session;
#[cfg(test)]
mod tests;
mod updates;
mod video_options;

pub use csharp_engine_abi::*;
pub use outputs::{DeviceNews, PresentationLead, RuntimeOutputs, Simulation, WorldTime};
pub use product_container::ProductSource;
pub use video_options::{native_settings_readout, startup_settings, Display, VideoOptions};

pub use baselines::service_outputs;
pub use bind::{
    product_from_bind, product_from_bind_with, product_host_runtime_identity, LoadedProductApi,
    LoadedProductHost, ProductHostRuntimeIdentity,
};
pub use config::{CsharpProductRuntimeConfig, PresentationCadence};
pub use content::CsharpProductContent;
pub use debug::pretty_json;
pub use error::CsharpProductRuntimeError;
pub use session::{ReplayRate, SessionRuntime};

use csharp_engine_services::EngineServiceSet;
use product_host_contracts::{
    runtime_fault_disposition, CanonicalU64, ProductHostControlOperation, ProductHostDebugResult,
    ProductHostFaultDisposition, ProductHostInputBatch, ProductHostInputResult,
    ProductHostLifecycleOperation, ProductHostLog, ProductHostLogDisposition, ProductHostLogEvent,
    ProductHostLogSeverity, ProductHostOperationKind, ProductHostOperationResult,
    ProductHostRuntime, ProductHostRuntimeBinding, ProductHostRuntimeError,
    ProductHostRuntimeFault, ProductHostRuntimeReadout, ProductHostRuntimeReceipt,
    ProductHostRuntimeScheduleState, ProductHostRuntimeState, ProductHostUpdateAttribution,
    RuntimePublication,
};
use render_presentation::SceneCall;
use runtime_input::{
    self as runtime_input_model, CompiledInputMappings, DirectInputIntentDescriptor, InputAxis,
    InputClearReason, InputContext, InputEdge, IntentValueKind, RuntimeInputBinding,
    RuntimeInputEvent, RuntimeInputFact, RuntimeInputIngress, RuntimeInputLane,
    RuntimeInputMapping, RuntimeInputTrigger, RuntimeIntentEnvelope, RuntimeIntentValue,
};
use runtime_lifecycle::{
    HostMonotonicTime, RuntimeControlOperation, RuntimeInstanceId, RuntimeLifecycle,
    RuntimeLifecycleConfig, RuntimeLifecycleReadout, RuntimeState,
};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    ptr,
    sync::Arc,
    time::Instant,
};

use baselines::{call_outputs, digest, is_empty_frame};
use config::prepare_persistence_root;
use content::ContentFile;
use error::{input_error, input_error_code, lifecycle_error, lifecycle_runtime_error};
use input_binding::{
    dev_binding, dev_binding_from_input, input_binding, ui_binding, CarriedPageClaims, InputClaim,
};
use native_input::{
    clear_input_owned, native_event, native_input_mapping, native_input_value_kind,
    native_intent_event, standard_input_context, NativeInputOwned,
};
use product_calls::{
    call_action, call_create, call_debug, call_describe_debug, call_paused_intents, call_update,
    checked_status, fault_line, observe_product_runtime, operation_name, take_in_work,
};

const STANDARD_REALTIME_HZ: u32 = 60;
const STANDARD_MAX_CATCH_UP_STEPS: u32 = 4;

/// A finished product call: what it published, any input mapping it
/// selected, and the product exception or Engine error that ended it.
struct FinishedProductCall {
    outputs: Vec<RuntimePublication>,
    input_mapping_replacement: Option<runtime_input::CompiledInputMappings>,
    failure: Option<CsharpProductRuntimeError>,
}

/// A loaded product and the Engine state its callbacks work on, for as long as
/// it is loaded. A C# call borrows its values; what it answers is copied out
/// before the call commits.
pub struct CsharpProductRuntime<O: RuntimeOutputs = ()> {
    playtest_time: playtest::TimeMode,
    api: LoadedProductApi,
    handle: *mut c_void,
    lifecycle: RuntimeLifecycle,
    input_lane: RuntimeInputLane,
    direct_intents: Vec<DirectInputIntentDescriptor>,
    /// Native input held until the next product update consumes all of it,
    /// however many batches arrived since the last one.
    pending_inputs: Vec<NativeInputOwned>,
    /// What a failed debug command published. Its call answers only with the
    /// error, so the next scheduled receipt carries these.
    pending_recovery_outputs: Vec<RuntimePublication>,
    services: Box<EngineServiceSet>,
    /// The content `Create` received. The product's `ProductContent` reads
    /// these bytes in place rather than copying them, so they stay until the
    /// product is gone (fields drop after `Drop` destroys it).
    _create_content: Vec<ContentFile>,
    /// The Product and content root whose bundle inventory `reload_content`
    /// and loose files `reload_content_files` re-admit.
    content_source: ProductSource,
    content_root: String,
    /// Loose content files re-admitted since the last update, by path, with
    /// their new length; the next update hands them over.
    content_changes: BTreeMap<String, u64>,
    initial_output: Option<Vec<RuntimePublication>>,
    renderer_metrics_visible: bool,
    shutdown_called: bool,
    diagnostics: ProductHostLog,
    pending_update_attribution: Option<ProductHostUpdateAttribution>,
    /// The gameplay time the last product call selected, settled onto the
    /// lifecycle once that call's own transition (if any) has applied.
    staged_gameplay_time: Option<csharp_engine_services::GameplayTimeRequest>,
    /// Unscaled host time observed since the last realtime update, which the
    /// next one reports as `host_elapsed_seconds`.
    host_elapsed_ns: u64,
    /// Unscaled host time observed since the Engine's tweens last advanced,
    /// in an update or in a tween call of their own.
    tween_host_ns: u64,
    /// The last realtime observation, and how much host time after it
    /// presentations between observations have already shown.
    tween_observed_ns: Option<u64>,
    tween_presented_ns: u64,
    /// The host time the latest call observed: a realtime advance's, or a
    /// presentation's between advances. Frames run presentation time on
    /// from what admission owed the world then.
    presented_observation_ns: Option<u64>,
    presentation_cadence: PresentationCadence,
    /// The host's renderer and audio outputs.
    outputs: O,
    /// How the page presents the product: its surface, UI scale and
    /// anchored rects. The renderer follows the anchors as they arrive.
    presentation: Arc<product_host_contracts::ProductHostPresentation>,
    /// A harness holding input (`control/claim`), until it releases or its
    /// lease passes without input.
    input_claim: Option<InputClaim>,
    /// The last pause was for the game's menu.
    paused_for_menu: bool,
    /// The desktop window delivers gameplay input instead of the page
    /// (`route_window_input`).
    window_input: bool,
    /// While it does, it reads the controller too; otherwise the page's
    /// controller facts still count.
    window_controller: bool,
    /// The page's direct claims a window route change made stale, until the
    /// page sends on the current binding while it holds input.
    carried_page_claims: Option<CarriedPageClaims>,
}

// The product host serializes every call with one mutex. The native handle
// has no ambient access from Rust and is destroyed before the retained product
// host is released (or the NativeAOT mapping is retained for process exit).
// That argues for the product's handle and tables only: a host's outputs
// (`RuntimeOutputs`) and what keeps the product callable
// (`LoadedProductHost`) are `Send` on their own account.
unsafe impl<O: RuntimeOutputs> Send for CsharpProductRuntime<O> {}

impl<O: RuntimeOutputs> CsharpProductRuntime<O> {
    /// Creates a product from admitted content with outputs that need
    /// nothing to start.
    pub fn load_admitted_with(
        content: CsharpProductContent,
        config: CsharpProductRuntimeConfig,
        load_api: impl FnOnce() -> Result<LoadedProductApi, CsharpProductRuntimeError>,
    ) -> Result<Self, CsharpProductRuntimeError>
    where
        O: Default,
    {
        Self::load_admitted_with_outputs(content, config, |_, _| Ok(O::default()), load_api)
    }

    /// Creates a product from admitted content. `start_outputs` opens the
    /// host's outputs, given the persistence root and where the page reports
    /// its presentation; `load_api` binds the product.
    pub fn load_admitted_with_outputs(
        content: CsharpProductContent,
        config: CsharpProductRuntimeConfig,
        start_outputs: impl FnOnce(
            Option<&Path>,
            &Arc<product_host_contracts::ProductHostPresentation>,
        ) -> Result<O, CsharpProductRuntimeError>,
        load_api: impl FnOnce() -> Result<LoadedProductApi, CsharpProductRuntimeError>,
    ) -> Result<Self, CsharpProductRuntimeError> {
        // Compiled before any output starts, so a mapping error ends the
        // launch before the GPU or audio device opens.
        let mut input_mappings = CompiledInputMappings::standard(
            config.direct_intents.clone(),
            config.physical_mappings.clone(),
        )
        .map_err(input_error)?;
        let persistence_root = prepare_persistence_root(config.persistence_root.as_deref())?;
        let presentation = product_host_contracts::ProductHostPresentation::new();
        let mut outputs = start_outputs(persistence_root.as_deref(), &presentation)?;
        let lifecycle = RuntimeLifecycle::new(config.runtime_instance_id, config.lifecycle);
        let initial_binding = input_binding(&lifecycle);
        let input_context = standard_input_context().as_str().as_bytes().to_vec();
        let native_input_descriptors: Vec<NativeInputDescriptor> = config
            .direct_intents
            .iter()
            .map(|descriptor| {
                let payload_contract = descriptor
                    .payload_contract()
                    .map_or(ptr::null(), |value| value.as_bytes().as_ptr());
                let payload_contract_len = descriptor.payload_contract().map_or(0, str::len);
                NativeInputDescriptor {
                    id: descriptor.id().as_bytes().as_ptr(),
                    id_len: descriptor.id().len(),
                    value_kind: native_input_value_kind(descriptor.value_kind()),
                    payload_contract,
                    payload_contract_len,
                }
            })
            .collect();
        let mut native_mapping_chords = Vec::with_capacity(config.physical_mappings.len());
        let native_physical_mappings: Vec<NativeInputMapping> = config
            .physical_mappings
            .iter()
            .map(|mapping| native_input_mapping(mapping, &mut native_mapping_chords))
            .collect();
        let native_input = NativeInputConfiguration {
            binding: NativeInputBinding {
                instance_id: initial_binding.instance_id().value(),
                generation: initial_binding.generation().value(),
                control_revision: initial_binding.control_revision().value(),
            },
            cursor_mode: config.input_cursor_mode,
            context: input_context.as_ptr(),
            context_len: input_context.len(),
            direct_intents: native_input_descriptors.as_ptr(),
            direct_intents_len: native_input_descriptors.len(),
            physical_mappings: native_physical_mappings.as_ptr(),
            physical_mappings_len: native_physical_mappings.len(),
        };
        let api = load_api()?;
        let CsharpProductContent {
            source: content_source,
            root: content_root,
            files: content,
            appearance_catalog,
            bundles,
        } = content;
        let path = |file: &ContentFile| {
            std::str::from_utf8(&file.path)
                .expect("collected product paths are UTF-8")
                .to_owned()
        };
        let mut content_resources = csharp_engine_services::StagedContent::default();
        for file in &content {
            content_resources.insert(path(file), file.bytes.clone(), file.sha256);
        }
        // The generated ABI stores raw context pointers. Boxing the whole
        // service set keeps every callback context at one stable address for
        // the complete lifetime of the product.
        let mut services = Box::new(EngineServiceSet::with_direct_intents(
            appearance_catalog,
            content_resources,
            persistence_root,
            config.diagnostics.handle(),
            config.direct_intents.clone(),
        )?);
        services.bind_content_bundles(bundles);
        if let Some(directory) = &config.installed_content {
            services.bind_installed_content(directory.clone());
        }
        services.bind_product_tools(config.product_tools.clone());
        if let (Some(source), ProductSource::Directory(staged)) =
            (&config.content_source, &content_source)
        {
            services.bind_content_source(csharp_engine_services::ContentSource::new(Some(
                csharp_engine_services::ContentSourceRoots {
                    source: source.clone(),
                    staged: staged.join(&content_root),
                },
            )));
        }
        runtime_replay::begin_call("create", 0);
        outputs.attach(&mut services);
        services.take_in_recorded_reports();
        let native_content: Vec<NativeContentFile> = content
            .iter()
            .map(|file| NativeContentFile {
                path: file.path.as_ptr(),
                path_len: file.path.len(),
                bytes: file.bytes.as_ptr(),
                bytes_len: file.bytes.len(),
            })
            .collect();
        let args = NativeProductCreateArgs {
            content: native_content.as_ptr(),
            content_len: native_content.len(),
            input: native_input,
            engine: services.api(),
            take_in_work: runtime_replay::is_held().then_some(take_in_work),
        };
        let mut handle = ptr::null_mut();
        services.set_gameplay_time(
            lifecycle.configuration().fixed_step_hz(),
            lifecycle.gameplay_time(),
        );
        services.begin_create_call(ui_binding(&lifecycle));
        let created = call_create(&api, &args, &mut handle).and_then(|()| {
            if handle.is_null() {
                return Err(CsharpProductRuntimeError::new(
                    "CSHARP_CREATE_HANDLE",
                    "rusty_product_create succeeded but returned a null product handle",
                ));
            }
            let mut call = services.finish_call()?;
            // Convert once and retain the owned create output for the first Start.
            let initial_output = call_outputs(&outputs, call.take_output())?;
            digest(&initial_output);
            Ok((
                initial_output,
                call.take_input_mapping_replacement(),
                services.take_gameplay_time_request(),
            ))
        });
        runtime_replay::end_call();
        let (initial_output, initial_input_mapping_replacement, initial_gameplay_time) =
            match created {
                Ok(created) => created,
                Err(error) => {
                    let _ = services.finish_call();
                    if !handle.is_null() {
                        // SAFETY: a failing create may still have returned an owned
                        // handle; releasing it is part of the fixed ownership ABI.
                        unsafe { (api.destroy)(handle) };
                    }
                    return Err(error);
                }
            };
        let mut initial_output = initial_output;
        // Retained voices from create reach the device in the Start
        // baseline; the device does not play before Start.
        outputs.take_played_audio(&mut initial_output);
        // The renderer shows the created world before Start publishes it.
        if outputs.draws() {
            let simulation = Simulation {
                held: true,
                step: lifecycle.readout().admitted_simulation_steps(),
                lead: None,
            };
            let call = outputs::take_scene_call(&services, &mut initial_output, simulation);
            outputs.realize_frames(&services, call);
        }
        let initial_output = Some(initial_output);
        observe_product_runtime(&api, handle, lifecycle.readout());
        if let Some(replacement) = initial_input_mapping_replacement {
            input_mappings = replacement;
        }
        let input_lane =
            RuntimeInputLane::new(input_mappings, initial_binding, standard_input_context());
        Ok(Self {
            playtest_time: playtest::TimeMode::Realtime,
            api,
            handle,
            lifecycle,
            input_lane,
            direct_intents: config.direct_intents,
            pending_inputs: Vec::new(),
            content_changes: BTreeMap::new(),
            pending_recovery_outputs: Vec::new(),
            services,
            _create_content: content,
            content_source,
            content_root,
            initial_output,
            renderer_metrics_visible: false,
            shutdown_called: false,
            diagnostics: config.diagnostics,
            pending_update_attribution: None,
            staged_gameplay_time: initial_gameplay_time,
            host_elapsed_ns: 0,
            tween_host_ns: 0,
            tween_observed_ns: None,
            presented_observation_ns: None,
            tween_presented_ns: 0,
            presentation_cadence: config.presentation_cadence,
            outputs,
            presentation,
            input_claim: None,
            paused_for_menu: false,
            window_input: false,
            window_controller: false,
            carried_page_claims: None,
        })
    }

    /// The one standard realtime host configuration.
    pub fn standard_realtime_config() -> RuntimeLifecycleConfig {
        RuntimeLifecycleConfig::new(STANDARD_REALTIME_HZ, STANDARD_MAX_CATCH_UP_STEPS)
            .expect("fixed standard realtime configuration")
    }

    /// A product call begins, before anything it takes in.
    fn begin_recorded_call(&self, kind: &str) {
        let step = self.lifecycle.readout().admitted_simulation_steps();
        runtime_replay::begin_call(kind, step);
    }

    /// Finishes the product call. Engine services keep everything the call
    /// did; nothing is rolled back. The failure is the product's exception,
    /// or an Engine error while settling the call's renderer work.
    fn finish_product_call(
        &mut self,
        callback_error: Option<CsharpProductRuntimeError>,
    ) -> FinishedProductCall {
        if let Some(error) = &callback_error {
            runtime_replay::publish("failure", &error.code());
        }
        let mut finished = FinishedProductCall {
            outputs: Vec::new(),
            input_mapping_replacement: None,
            failure: callback_error,
        };
        let call = self.services.finish_call();
        // Kept even when finishing failed: the product's request succeeded.
        if let Some(request) = self.services.take_gameplay_time_request() {
            self.staged_gameplay_time = Some(request);
        }
        match call {
            Ok(mut call) => {
                finished.input_mapping_replacement = call.take_input_mapping_replacement();
                match call_outputs(&self.outputs, call.take_output()) {
                    Ok(mut outputs) => {
                        digest(&outputs);
                        self.outputs.realize_audio(&self.services, &mut outputs);
                        if self.outputs.draws() {
                            let simulation = self.frame_simulation();
                            let call =
                                outputs::take_scene_call(&self.services, &mut outputs, simulation);
                            self.outputs.realize_frames(&self.services, call);
                        }
                        outputs.retain(|output| !is_empty_frame(output));
                        finished.outputs = outputs;
                    }
                    Err(error) => {
                        finished.failure.get_or_insert(error);
                        self.rebaseline_frames();
                    }
                }
            }
            Err(error) => {
                finished.failure.get_or_insert(error.into());
                self.rebaseline_frames();
            }
        }
        self.follow_simulation_with_frames();
        runtime_replay::end_call();
        finished
    }

    /// Stops simulation after a product exception, an Engine failure while
    /// finishing its call, or a product-reported fault. The product stays
    /// loaded for inspection; Resume continues it and Restart resets it.
    /// Renderers get a fresh baseline, since a failure may have lost some of
    /// the call's renderer work.
    fn fault_after_call(
        &mut self,
        operation: &str,
        failure: Option<&CsharpProductRuntimeError>,
        input_mapping_replacement: Option<runtime_input::CompiledInputMappings>,
        outputs: &mut Vec<RuntimePublication>,
    ) -> Result<(), CsharpProductRuntimeError> {
        if let Some(failure) = failure {
            // The diagnostics log keeps the full record; the process stream
            // names the fault so it is visible without one.
            eprintln!("{}", fault_line(operation, failure));
            let _ = self.diagnostics.publish(
                ProductHostLogEvent::new(
                    ProductHostLogSeverity::Error,
                    ProductHostLogDisposition::Degraded,
                    "csharp-runtime",
                    failure.code(),
                    format!(
                        "{}\nSimulation is paused with the product loaded; resume or restart to continue.",
                        failure.detail()
                    ),
                )
                .with_runtime(self.binding()),
            );
        }
        if let Some(replacement) = input_mapping_replacement {
            self.input_lane
                .replace_physical_mappings(replacement)
                .map_err(input_error)?;
        }
        if matches!(
            self.lifecycle.state(),
            RuntimeState::Running | RuntimeState::Paused
        ) {
            self.lifecycle
                .report_fault(runtime_lifecycle::RuntimeFault::OwnerReported)
                .map_err(lifecycle_error)?;
            self.rebind_input(InputClearReason::ControlRevisionChange)?;
        }
        // The browser clears UI when the binding changes, so each stream's
        // latest projection follows the fault binding, as in an in-place rebind.
        outputs.retain(|output| !matches!(output, RuntimePublication::UiProjection(_)));
        outputs.push(self.binding_output());
        outputs.extend(
            self.services
                .snapshot_ui_projections(ui_binding(&self.lifecycle))
                .into_iter()
                .map(RuntimePublication::UiProjection),
        );
        outputs.push(self.complete_baseline_output());
        Ok(())
    }

    fn action<F, T>(
        &mut self,
        action: NativeProductAction,
        operation: ProductHostOperationKind,
        transition: F,
    ) -> Result<Vec<RuntimePublication>, CsharpProductRuntimeError>
    where
        F: FnOnce(&mut RuntimeLifecycle) -> Result<T, runtime_lifecycle::RuntimeLifecycleError>,
    {
        let call_binding = ui_binding(&self.lifecycle);
        self.begin_recorded_call(operation_name(operation));
        if matches!(
            operation,
            ProductHostOperationKind::Start
                | ProductHostOperationKind::Pause
                | ProductHostOperationKind::Resume
                | ProductHostOperationKind::Restart
        ) {
            self.services.begin_lifecycle_call(call_binding);
        } else if matches!(operation, ProductHostOperationKind::Shutdown) {
            self.services.begin_shutdown_call(call_binding);
        } else {
            self.services.begin_call(call_binding);
        }
        let callback_result = call_action(&self.api, action, self.handle, operation);
        let finished = self.finish_product_call(callback_result.err());
        let mut call_outputs = finished.outputs;
        // The product's own lifecycle callback ran (or threw); the transition
        // still applies, so a failure lands in the lifecycle's new state.
        transition(&mut self.lifecycle).map_err(lifecycle_error)?;
        // After the transition, so that a Restart callback chooses the new
        // generation's gameplay time.
        self.settle_gameplay_time();
        self.follow_world_time();
        if let Some(failure) = finished.failure {
            self.fault_after_call(
                operation_name(operation),
                Some(&failure),
                finished.input_mapping_replacement,
                &mut call_outputs,
            )?;
            observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
            return Ok(call_outputs);
        }
        let binding = ui_binding(&self.lifecycle);
        let mut outputs = if matches!(operation, ProductHostOperationKind::Start) {
            self.initial_output.take().unwrap_or_default()
        } else {
            Vec::new()
        };
        outputs.extend(call_outputs);
        if binding != call_binding {
            // The browser clears UI when the binding changes. Each stream's
            // current projection follows the new binding, whether or not the
            // lifecycle callback published one, as in the other rebinds.
            outputs.retain(|output| !matches!(output, RuntimePublication::UiProjection(_)));
            outputs.extend(
                self.services
                    .snapshot_ui_projections(binding)
                    .into_iter()
                    .map(RuntimePublication::UiProjection),
            );
        }
        if let Some(replacement) = finished.input_mapping_replacement {
            self.input_lane
                .replace_physical_mappings(replacement)
                .map_err(input_error)?;
        }
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        Ok(outputs)
    }

    /// The host's outputs.
    pub fn outputs(&self) -> &O {
        &self.outputs
    }

    pub fn outputs_mut(&mut self) -> &mut O {
        &mut self.outputs
    }

    /// The Engine services the product calls.
    pub fn services(&self) -> &EngineServiceSet {
        &self.services
    }

    fn receipt(
        &mut self,
        operation: ProductHostOperationKind,
        outputs: Vec<RuntimePublication>,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        let mut all_outputs = self.take_pending_recovery_outputs();
        all_outputs.extend(outputs);
        let readout = self.readout();
        let result =
            ProductHostOperationResult::accepted(operation, self.next_input_sequence(), readout);
        Ok(ProductHostRuntimeReceipt::new(result, all_outputs))
    }

    fn take_pending_recovery_outputs(&mut self) -> Vec<RuntimePublication> {
        std::mem::take(&mut self.pending_recovery_outputs)
    }

    /// A lifecycle admission advances Rust-owned counters before the product
    /// callback is entered. Once the following update path fails, neither the
    /// callback's product state nor the retained Engine service state can be
    /// assumed to be replay-safe. Return a current receipt instead of making
    /// the host retry an operation which may already have been consumed.
    fn resync_operation(
        &mut self,
        operation: ProductHostOperationKind,
        error: CsharpProductRuntimeError,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        let error = ProductHostRuntimeError::new(error.code(), error.detail().to_owned());
        self.resync_operation_runtime_error(operation, error)
    }

    fn resync_operation_runtime_error(
        &mut self,
        operation: ProductHostOperationKind,
        error: ProductHostRuntimeError,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        // The admitted update has crossed the callback boundary or consumed
        // its input snapshot. Do not leave those borrowed native events queued
        // for a later caller to replay after this resync receipt.
        self.pending_inputs.clear();
        self.publish_diagnostic_as(&error, ProductHostFaultDisposition::ResyncRequired);
        let result = ProductHostOperationResult::resync_required(
            operation,
            self.next_input_sequence(),
            self.readout(),
            self.lifecycle
                .readout()
                .admitted_simulation_steps()
                .checked_sub(1)
                .map(CanonicalU64::new),
            error.code().to_owned(),
            error.diagnostic().to_owned(),
        );
        Ok(ProductHostRuntimeReceipt::new(
            result,
            self.take_pending_recovery_outputs(),
        ))
    }

    fn readout(&self) -> ProductHostRuntimeReadout {
        dev_readout(self.lifecycle.readout()).with_paused_for_menu(
            self.paused_for_menu && self.lifecycle.state() == RuntimeState::Paused,
        )
    }

    fn runtime_error(&self, error: CsharpProductRuntimeError) -> ProductHostRuntimeError {
        let runtime_error = ProductHostRuntimeError::new(error.code(), error.detail().to_owned());
        self.publish_diagnostic(&runtime_error);
        runtime_error
    }

    fn lifecycle_runtime_error(
        &self,
        error: runtime_lifecycle::RuntimeLifecycleError,
    ) -> ProductHostRuntimeError {
        let runtime_error = lifecycle_runtime_error(error);
        self.publish_diagnostic(&runtime_error);
        runtime_error
    }

    fn publish_diagnostic(&self, error: &ProductHostRuntimeError) {
        self.publish_diagnostic_as(error, runtime_fault_disposition(error));
    }

    fn publish_diagnostic_as(
        &self,
        error: &ProductHostRuntimeError,
        disposition: ProductHostFaultDisposition,
    ) {
        let message = if error.diagnostic().is_empty() {
            "runtime operation failed"
        } else {
            error.diagnostic()
        };
        let _ = self.diagnostics.publish(
            ProductHostLogEvent::new(
                ProductHostLogSeverity::Error,
                match disposition {
                    ProductHostFaultDisposition::Accepted => ProductHostLogDisposition::Accepted,
                    ProductHostFaultDisposition::RejectedRecoverable => {
                        ProductHostLogDisposition::RejectedRecoverable
                    }
                    ProductHostFaultDisposition::Degraded => ProductHostLogDisposition::Degraded,
                    ProductHostFaultDisposition::ResyncRequired => {
                        ProductHostLogDisposition::ResyncRequired
                    }
                    ProductHostFaultDisposition::Terminal => ProductHostLogDisposition::Terminal,
                },
                "csharp-runtime",
                error.code(),
                message,
            )
            .with_runtime(self.binding()),
        );
    }

    /// Checks restart's lifecycle state without advancing any Engine-owned
    /// counter. The product callback must not run for an impossible host
    /// transition, because the Rust lifecycle remains the authority that
    /// decides whether a new generation can be admitted.
    fn require_restart_state(&self) -> Result<(), ProductHostRuntimeError> {
        if matches!(
            self.lifecycle.state(),
            RuntimeState::Running | RuntimeState::Paused | RuntimeState::Faulted
        ) {
            return Ok(());
        }
        Err(ProductHostRuntimeError::new_not_applied(
            "CSHARP_LIFECYCLE_ADMISSION",
            format!(
                "restart is not admitted from lifecycle state {:?}",
                self.lifecycle.state()
            ),
        ))
    }

    /// Two pages, a page and a tool or a quick player can ask for the same
    /// pause twice. That is an answer for the asker, no fault of the runtime,
    /// and the product's own callback does not run for it.
    fn require_state(
        &self,
        operation: ProductHostOperationKind,
        admitted: &[RuntimeState],
    ) -> Result<(), ProductHostRuntimeError> {
        let state = self.lifecycle.state();
        if admitted.contains(&state) {
            return Ok(());
        }
        Err(ProductHostRuntimeError::new_not_applied(
            "CSHARP_LIFECYCLE_WRONG_STATE",
            format!(
                "{} is not admitted from lifecycle state {state:?}",
                operation_name(operation)
            ),
        ))
    }

    /// The images and fonts the product granted its UI, which the host serves to the page.
    pub fn ui_files(&self) -> product_host_contracts::ProductHostUiFiles {
        let files = self.services.ui_files();
        Arc::new(move |id| files.get(id).map(|file| (file.content_type, file.bytes)))
    }

    /// Where the page reports how it presents the product.
    pub fn presentation(&self) -> Arc<product_host_contracts::ProductHostPresentation> {
        Arc::clone(&self.presentation)
    }
}

impl<O: RuntimeOutputs> ProductHostRuntime for CsharpProductRuntime<O> {
    /// Re-admits the staged bundle inventory so the next `OpenBundle` sees
    /// edited, added and deleted bundle files. Open bundles keep their
    /// inventory and the bytes they already read. Loose content reloads by
    /// file (`reload_content_files`).
    fn reload_content(&mut self) -> Result<(), ProductHostRuntimeError> {
        let bundles = csharp_engine_services::ProductContentBundles::admit(
            &self.content_source,
            &self.content_root,
        )
        .map_err(|error| ProductHostRuntimeError::new("CSHARP_CONTENT_BUNDLES", error))?;
        self.services.bind_content_bundles(bundles);
        Ok(())
    }

    /// Re-admits the named loose files from the staged content root, each
    /// with the SHA-256 the restage wrote in the content index: opens by
    /// path read the new bytes, open references keep theirs, and the next
    /// update carries each path and new length. Every file is read before
    /// any is swapped, so a failed read leaves the old ones in place.
    fn reload_content_files(&mut self, paths: &[String]) -> Result<(), ProductHostRuntimeError> {
        let failed = |error: product_container::Error| {
            ProductHostRuntimeError::new(error.code(), error.to_string())
        };
        let stated: BTreeMap<String, String> =
            product_container::ContentIndex::read(&self.content_source, &self.content_root)
                .map_err(failed)?
                .map(|index| {
                    index
                        .files
                        .into_iter()
                        .map(|file| (file.path, file.sha256))
                        .collect()
                })
                .unwrap_or_default();
        let mut changed = csharp_engine_services::StagedContent::default();
        for path in paths {
            let bytes = self
                .content_source
                .content(&product_container::join(&self.content_root, path))
                .map_err(failed)?;
            let sha256 = stated
                .get(path)
                .and_then(|digest| product_container::hex_digest(digest));
            changed.insert(path.clone(), bytes, sha256);
        }
        for (path, length) in self.services.reload_content_files(changed) {
            self.content_changes.insert(path, length);
        }
        Ok(())
    }

    fn take_update_attribution(&mut self) -> Option<ProductHostUpdateAttribution> {
        self.pending_update_attribution.take()
    }

    fn serve_outputs(&mut self) {
        self.follow_renderer_device();
    }

    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState {
        match self.lifecycle.state() {
            RuntimeState::Created => ProductHostRuntimeScheduleState::Created,
            // Held, unless reloaded content waits: the next observation then
            // hands it to the product in an update that admits no step.
            RuntimeState::Running
                if self.playtest_time != playtest::TimeMode::Realtime
                    && self.content_changes.is_empty() =>
            {
                ProductHostRuntimeScheduleState::Held
            }
            RuntimeState::Running => ProductHostRuntimeScheduleState::Running,
            RuntimeState::Paused => ProductHostRuntimeScheduleState::Paused,
            RuntimeState::Faulted => ProductHostRuntimeScheduleState::Faulted,
            RuntimeState::Shutdown => ProductHostRuntimeScheduleState::Shutdown,
        }
    }

    fn realtime_schedule_interval(&self) -> std::time::Duration {
        let config = self.lifecycle.configuration();
        // The host cadence is derived from the admitted lifecycle setting. The
        // standard 60 Hz value belongs only to standard_realtime_config(); it
        // is not a second scheduler policy here. Round up so an observation
        // deadline never precedes the exact fixed-step boundary.
        std::time::Duration::from_nanos(
            1_000_000_000_u64.div_ceil(u64::from(config.fixed_step_hz())),
        )
    }

    fn connect(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        if self.lifecycle.state() == RuntimeState::Created {
            return self.lifecycle_with_binding(ProductHostLifecycleOperation::Start, None);
        }
        if self.lifecycle.state() == RuntimeState::Shutdown {
            return Err(ProductHostRuntimeError::new_not_applied(
                "CSHARP_CONNECT_STATE",
                "a shutdown runtime cannot accept a browser connection",
            ));
        }
        self.receipt(
            ProductHostOperationKind::Connect,
            self.tag_complete_baseline(Vec::new())?,
        )
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.lifecycle_with_binding(operation, Some(self.binding()))
    }

    fn lifecycle_with_binding(
        &mut self,
        operation: ProductHostLifecycleOperation,
        binding: Option<ProductHostRuntimeBinding>,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.require_control_binding(operation, binding)?;
        match operation {
            ProductHostLifecycleOperation::Start => {
                let outputs = self
                    .action(
                        self.api.start,
                        ProductHostOperationKind::Start,
                        |lifecycle| lifecycle.start(),
                    )
                    .map_err(|error| self.runtime_error(error))?;
                self.rebind_input_at_start()
                    .map_err(|error| self.runtime_error(error))?;
                self.receipt(
                    ProductHostOperationKind::Start,
                    self.tag_complete_baseline(outputs)?,
                )
            }
            ProductHostLifecycleOperation::Pause | ProductHostLifecycleOperation::PauseForMenu => {
                self.require_state(ProductHostOperationKind::Pause, &[RuntimeState::Running])?;
                self.paused_for_menu = operation == ProductHostLifecycleOperation::PauseForMenu;
                let outputs = self
                    .action(
                        self.api.pause,
                        ProductHostOperationKind::Pause,
                        |lifecycle| lifecycle.pause(),
                    )
                    .map_err(|error| self.runtime_error(error))?;
                self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
                    .map_err(|error| self.runtime_error(error))?;
                self.receipt(
                    ProductHostOperationKind::Pause,
                    self.rebind_in_place(outputs)?,
                )
            }
            ProductHostLifecycleOperation::Resume => {
                self.require_state(
                    ProductHostOperationKind::Resume,
                    &[RuntimeState::Paused, RuntimeState::Faulted],
                )?;
                let outputs = self
                    .action(
                        self.api.resume,
                        ProductHostOperationKind::Resume,
                        |lifecycle| lifecycle.resume(),
                    )
                    .map_err(|error| self.runtime_error(error))?;
                self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
                    .map_err(|error| self.runtime_error(error))?;
                self.receipt(
                    ProductHostOperationKind::Resume,
                    self.rebind_in_place(outputs)?,
                )
            }
            ProductHostLifecycleOperation::Restart => {
                // Keep the callback-first ordering used by the other product
                // lifecycle actions, but validate the Rust-owned state before
                // entering C#. A callback failure therefore leaves the
                // authoritative lifecycle binding and generation untouched.
                self.require_restart_state()?;
                let outputs = self
                    .action(
                        self.api.restart,
                        ProductHostOperationKind::Restart,
                        |lifecycle| lifecycle.restart(),
                    )
                    .map_err(|error| self.runtime_error(error))?;
                self.rebind_input(InputClearReason::Restart)
                    .map_err(|error| self.runtime_error(error))?;
                self.receipt(
                    ProductHostOperationKind::Restart,
                    self.tag_complete_baseline(outputs)?,
                )
            }
            ProductHostLifecycleOperation::ReportFault => {
                // Fault reporting is a host control, not a reentrant product
                // callback. RuntimeLifecycle preserves its counters while
                // advancing the control revision and recording the typed
                // owner fault.
                self.lifecycle
                    .report_fault(runtime_lifecycle::RuntimeFault::OwnerReported)
                    .map_err(|error| self.lifecycle_runtime_error(error))?;
                self.rebind_input(InputClearReason::ControlRevisionChange)
                    .map_err(|error| self.runtime_error(error))?;
                observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
                self.receipt(
                    ProductHostOperationKind::ReportFault,
                    self.tag_complete_baseline(Vec::new())?,
                )
            }
            ProductHostLifecycleOperation::Shutdown => {
                let outputs = self
                    .action(
                        self.api.shutdown,
                        ProductHostOperationKind::Shutdown,
                        |lifecycle| lifecycle.shutdown(),
                    )
                    .map_err(|error| self.runtime_error(error))?;
                self.input_lane.dispose();
                self.pending_inputs.clear();
                // Once the callback transaction and Rust lifecycle transition
                // have both committed, Drop must not replay Shutdown merely
                // because serializing the host receipt later fails.
                self.shutdown_called = true;
                self.receipt(
                    ProductHostOperationKind::Shutdown,
                    self.tag_complete_baseline(outputs)?,
                )
            }
        }
    }

    fn control(
        &mut self,
        operation: ProductHostControlOperation,
        binding: ProductHostRuntimeBinding,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.require_current_control_binding(Some(binding))?;
        let lifecycle_operation = match operation {
            ProductHostControlOperation::Replace => RuntimeControlOperation::Replace,
            ProductHostControlOperation::Release => {
                // Release ends a harness's claim; the page takes input back.
                self.input_claim = None;
                RuntimeControlOperation::Release
            }
        };
        self.lifecycle
            .change_control(lifecycle_operation)
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
            .map_err(|error| self.runtime_error(error))?;
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        self.receipt(
            operation.operation_kind(),
            self.rebind_in_place(Vec::new())?,
        )
    }

    fn claim_control(
        &mut self,
        binding: ProductHostRuntimeBinding,
        label: String,
        lease: std::time::Duration,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.require_current_control_binding(Some(binding))?;
        self.lifecycle
            .change_control(RuntimeControlOperation::Replace)
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        // The harness takes input from the window too.
        self.window_input = false;
        self.input_claim = Some(InputClaim {
            label,
            lease,
            renewed: None,
        });
        self.rebind_input_in_place(InputClearReason::ControlRevisionChange)
            .map_err(|error| self.runtime_error(error))?;
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        self.receipt(
            ProductHostOperationKind::ClaimControl,
            self.rebind_in_place(Vec::new())?,
        )
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        // While the desktop window holds the keyboard and mouse and reads no
        // controller, the page still does. Its controller facts on the
        // current binding join the window's in mailbox order; the rest of its
        // batch, and anything from before the window took input, is stale.
        // A window that reads the controller leaves the page nothing.
        if matches!(
            self.lifecycle.state(),
            RuntimeState::Running | RuntimeState::Paused
        ) {
            if let Err(error) = self.carry_page_claims(batch.events()) {
                return self.fence_refused_input(batch.events().len(), &error);
            }
        }
        if self.window_input && self.window_controller {
            return self.window_input(Vec::new());
        }
        if self.window_input {
            let binding = input_binding(&self.lifecycle);
            let facts = batch
                .events()
                .iter()
                .filter_map(|event| match event {
                    RuntimeInputEvent::Physical(ingress)
                        if ingress.runtime() == binding
                            && matches!(
                                ingress.fact(),
                                RuntimeInputFact::ControllerAxis { .. }
                                    | RuntimeInputFact::ControllerButton { .. }
                                    | RuntimeInputFact::ControllerButtonValue { .. }
                            ) =>
                    {
                        Some(ingress.fact().clone())
                    }
                    _ => None,
                })
                .collect();
            return self.window_input(facts);
        }
        self.admit_input(batch)
    }

    /// Advances the input binding fence after the host dropped input it
    /// could not admit (a full mailbox, a malformed batch). Rebinding clears
    /// held and pending state and gives the next update an explicit clear
    /// event on a fresh control revision.
    fn recover_input_overflow(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        // The window's route commands may be among what was dropped, so the
        // page takes input back; the window's later facts are dropped.
        self.window_input = false;
        let outputs = self.fence_input()?;
        self.receipt(ProductHostOperationKind::ReplaceControl, outputs)
    }

    fn route_window_input(
        &mut self,
        routed: bool,
        controller: bool,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        let (operation, control) = if routed {
            (
                ProductHostOperationKind::ReplaceControl,
                RuntimeControlOperation::Replace,
            )
        } else {
            (
                ProductHostOperationKind::ReleaseControl,
                RuntimeControlOperation::Release,
            )
        };
        // Nothing changes hands while a harness holds input, before the
        // product runs, or when the window already has what it asks for.
        let state = self.lifecycle.state();
        if routed == self.window_input
            || (routed && self.input_claim.is_some())
            || !matches!(state, RuntimeState::Running | RuntimeState::Paused)
        {
            return self.receipt(operation, Vec::new());
        }
        self.window_input = routed;
        self.window_controller = routed && controller;
        let page = input_binding(&self.lifecycle);
        self.lifecycle
            .change_control(control)
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        // Only physical input changes hands. The page's claims admitted
        // before the change, and those it makes on the old binding until it
        // adopts the new one (a pause claimed as the lock is lost), still
        // reach the product once.
        let binding = input_binding(&self.lifecycle);
        let reason = InputClearReason::ControlRevisionChange;
        self.input_lane
            .rebind_keeping_direct_intents(binding, standard_input_context(), reason)
            .map_err(|error| self.runtime_error(input_error(error)))?;
        self.pending_inputs.clear();
        self.pending_inputs.push(clear_input_owned(binding, reason));
        self.carried_page_claims.get_or_insert(CarriedPageClaims {
            since: page,
            through: None,
        });
        observe_product_runtime(&self.api, self.handle, self.lifecycle.readout());
        let outputs = self.rebind_in_place(Vec::new())?;
        self.receipt(operation, outputs)
    }

    fn window_input(
        &mut self,
        facts: Vec<RuntimeInputFact>,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        if !self.window_input {
            // The page or a harness holds input now.
            let result = ProductHostInputResult::with_progress(
                0,
                0,
                0,
                None,
                None,
                self.next_input_sequence(),
                self.readout(),
            );
            return Ok(ProductHostRuntimeReceipt::new(result, Vec::new()));
        }
        let binding = input_binding(&self.lifecycle);
        let context = self.input_lane.context().clone();
        let first = self.next_input_sequence().get();
        let events = facts
            .into_iter()
            .zip(first..)
            .map(|(fact, sequence)| {
                RuntimeInputEvent::Physical(RuntimeInputIngress::new(
                    binding,
                    sequence,
                    context.clone(),
                    fact,
                ))
            })
            .collect();
        self.admit_input(ProductHostInputBatch::new(events))
    }

    fn execute_debug(
        &mut self,
        command: &str,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError> {
        self.execute_debug_command(command)
    }

    fn describe_debug(
        &mut self,
    ) -> Result<
        ProductHostRuntimeReceipt<product_host_contracts::ProductHostDebugCatalog>,
        ProductHostRuntimeError,
    > {
        let result = call_describe_debug(
            self.api.describe_debug,
            self.api.release_debug_result,
            self.handle,
        )
        .map_err(|error| self.runtime_error(error))?;
        let catalog = product_host_contracts::ProductHostDebugCatalog::decode_json(
            result.message().as_bytes(),
        )
        .map_err(|error| {
            self.runtime_error(CsharpProductRuntimeError::new(
                error.code(),
                error.detail().to_owned(),
            ))
        })?;
        let catalog = catalog
            .with_renderer_diagnostics()
            .with_content_source()
            .with_player_options()
            .with_debris()
            .with_ui_page()
            .with_scene_readouts();
        let catalog = if self.outputs.draws() {
            catalog.with_runtime_renderer_inspection()
        } else {
            catalog
        };
        Ok(ProductHostRuntimeReceipt::new(catalog, Vec::new()))
    }

    fn presentation_interval(&self) -> Option<std::time::Duration> {
        let presented = self.presentation_cadence.interval();
        (presented < self.realtime_schedule_interval()
            && self.lifecycle.state() == RuntimeState::Running
            && self.playtest_time == playtest::TimeMode::Realtime
            && self.services.tweens_playing())
        .then_some(presented)
    }

    fn present_realtime(
        &mut self,
        observed_time_ns: CanonicalU64,
    ) -> Result<
        Option<ProductHostRuntimeReceipt<ProductHostOperationResult>>,
        ProductHostRuntimeError,
    > {
        let observed = observed_time_ns.get();
        let (Some(last), Some(owed_steps)) = (
            self.tween_observed_ns,
            self.lifecycle
                .owed_steps_at(HostMonotonicTime::from_nanoseconds(observed)),
        ) else {
            return Ok(None);
        };
        if self.playtest_time != playtest::TimeMode::Realtime || !self.services.tweens_playing() {
            return Ok(None);
        }
        self.presented_observation_ns = Some(observed);
        let since = observed.saturating_sub(last);
        let shown = since.saturating_sub(self.tween_presented_ns);
        self.tween_presented_ns = since.max(self.tween_presented_ns);
        self.tween_host_ns = self.tween_host_ns.saturating_add(shown);
        let tween_time = csharp_engine_services::TweenTime {
            owed_world_seconds: Some(
                owed_steps / f64::from(self.lifecycle.configuration().fixed_step_hz()),
            ),
            host_seconds: std::mem::take(&mut self.tween_host_ns) as f64 / 1e9,
        };
        let outputs = match self.play_tweens(tween_time) {
            Ok(outputs) => outputs,
            Err(error) => {
                return self
                    .resync_operation(ProductHostOperationKind::AdvanceRealtime, error)
                    .map(Some);
            }
        };
        match self.receipt(ProductHostOperationKind::AdvanceRealtime, outputs) {
            Ok(receipt) => Ok(Some(receipt)),
            Err(error) => self
                .resync_operation_runtime_error(ProductHostOperationKind::AdvanceRealtime, error)
                .map(Some),
        }
    }

    fn advance_realtime(
        &mut self,
        observed_time_ns: CanonicalU64,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        // An expired claim's release is this observation's whole output; the
        // next observation simulates.
        let released = self.expire_input_claim(observed_time_ns.get())?;
        if !released.is_empty() {
            return self.receipt(ProductHostOperationKind::AdvanceRealtime, released);
        }
        // Held inspection time admits nothing, but reloaded content still
        // reaches the product: one update with no step, like an inspection
        // step's owed nothing.
        if self.playtest_time != playtest::TimeMode::Realtime {
            let outputs = if self.content_changes.is_empty() {
                Vec::new()
            } else {
                match self.update_without_step(None) {
                    Ok(outputs) => outputs,
                    Err(error) => {
                        return self
                            .resync_operation(ProductHostOperationKind::AdvanceRealtime, error);
                    }
                }
            };
            return self.receipt(ProductHostOperationKind::AdvanceRealtime, outputs);
        }
        let admission = self
            .lifecycle
            .advance_realtime(HostMonotonicTime::from_nanoseconds(observed_time_ns.get()))
            .map_err(|error| self.lifecycle_runtime_error(error))?;
        // A bounded advance counts down (and ends in a hold) here.
        self.settle_gameplay_time();
        // Presentations since the last observation already showed part of
        // the elapsed time.
        let presented = std::mem::take(&mut self.tween_presented_ns);
        (self.host_elapsed_ns, self.tween_host_ns) = match admission.elapsed_nanoseconds() {
            Some(elapsed) => (
                self.host_elapsed_ns.saturating_add(elapsed),
                self.tween_host_ns
                    .saturating_add(elapsed.saturating_sub(presented)),
            ),
            None => (0, 0),
        };
        self.tween_observed_ns = Some(observed_time_ns.get());
        self.presented_observation_ns = Some(observed_time_ns.get());
        let outputs = match admission.simulation() {
            // The lifecycle owns admission and its readout counters. Runtime
            // Input snapshots once with the last admitted phase token; the
            // product receives one update per accepted host observation while
            // retaining the host observation as its realtime timing value.
            Some(simulation) => match self.update_admitted(
                Some(observed_time_ns.get()),
                simulation,
                admission.dropped_steps(),
            ) {
                Ok(outputs) => outputs,
                Err(error) => {
                    return self.resync_operation(ProductHostOperationKind::AdvanceRealtime, error);
                }
            },
            // A product that selected gameplay time updates at every
            // observation, so it can look, present and choose while held,
            // and reloaded content reaches any product without waiting for
            // a step.
            None if self.lifecycle.gameplay_time().selected()
                || !self.content_changes.is_empty() =>
            {
                match self.update_without_step(Some(observed_time_ns.get())) {
                    Ok(outputs) => outputs,
                    Err(error) => {
                        return self
                            .resync_operation(ProductHostOperationKind::AdvanceRealtime, error);
                    }
                }
            }
            // Otherwise the Engine still plays its tweens there, so they move
            // at the presentation cadence, not only at steps.
            None => match self.present_tweens(observed_time_ns.get()) {
                Ok(outputs) => outputs,
                Err(error) => {
                    return self.resync_operation(ProductHostOperationKind::AdvanceRealtime, error);
                }
            },
        };
        match self.receipt(ProductHostOperationKind::AdvanceRealtime, outputs) {
            Ok(receipt) => Ok(receipt),
            Err(error) => self
                .resync_operation_runtime_error(ProductHostOperationKind::AdvanceRealtime, error),
        }
    }
}

impl<O: RuntimeOutputs> Drop for CsharpProductRuntime<O> {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        if !self.shutdown_called {
            // Implicit shutdown is an ordinary lifecycle action. Drop cannot
            // return a rejection, so report it on the process stream.
            if let Err(error) = self.action(
                self.api.shutdown,
                ProductHostOperationKind::Shutdown,
                |lifecycle| lifecycle.shutdown(),
            ) {
                eprintln!("CsharpProductRuntime implicit shutdown rejected: {error}");
            } else {
                self.input_lane.dispose();
                self.pending_inputs.clear();
                self.shutdown_called = true;
            }
        }
        // Shutdown silences the host's output, but a one-shot has no terminal
        // feedback after that silence. Clear the Engine-side realization
        // owner before Product Dispose gets its ordinary call so a product
        // can release its final clip references during disposal.
        self.services.reset_audio_realization_owner();
        // Product Dispose may release Engine resources, which it does inside
        // an ordinary call like any other.
        self.begin_recorded_call("destroy");
        self.services.begin_call(ui_binding(&self.lifecycle));
        // SAFETY: destroy runs exactly once before the `Library` field drops.
        unsafe { (self.api.destroy)(self.handle) };
        let _ = self.services.finish_call();
        runtime_replay::end_call();
        self.handle = ptr::null_mut();
        // A NativeAOT shared library may retain runtime worker infrastructure
        // beyond its exported destroy function. Process-lifetime mapping keeps
        // Drop safe while preserving the required product destroy ordering.
        if matches!(self.api.host, LoadedProductHost::Kept(_)) {
            let host = std::mem::replace(
                &mut self.api.host,
                LoadedProductHost::Released(Box::new(())),
            );
            std::mem::forget(host);
        }
    }
}

fn dev_readout(readout: RuntimeLifecycleReadout) -> ProductHostRuntimeReadout {
    let state = match readout.state() {
        RuntimeState::Created => ProductHostRuntimeState::Created,
        RuntimeState::Running => ProductHostRuntimeState::Running,
        RuntimeState::Paused => ProductHostRuntimeState::Paused,
        RuntimeState::Faulted => ProductHostRuntimeState::Faulted,
        RuntimeState::Shutdown => ProductHostRuntimeState::Shutdown,
    };
    let mut projected = ProductHostRuntimeReadout::new(dev_binding(readout), state)
        .with_counters(
            readout.admitted_simulation_steps(),
            readout.dropped_realtime_steps().min(u128::from(u64::MAX)) as u64,
            readout.clock_regressions(),
        )
        .with_clock(
            readout.scaled_remainder(),
            readout
                .last_observed_time()
                .map(|value| value.nanoseconds()),
        );
    if let Some(fault) = readout.fault() {
        projected = projected.with_fault(match fault {
            runtime_lifecycle::RuntimeFault::OwnerReported => {
                ProductHostRuntimeFault::OwnerReported
            }
        });
    }
    projected
}

fn native_lifecycle_state(state: RuntimeState) -> NativeProductLifecycleState {
    match state {
        RuntimeState::Created => NativeProductLifecycleState::Created,
        RuntimeState::Running => NativeProductLifecycleState::Running,
        RuntimeState::Paused => NativeProductLifecycleState::Paused,
        RuntimeState::Faulted => NativeProductLifecycleState::Faulted,
        RuntimeState::Shutdown => NativeProductLifecycleState::Shutdown,
    }
}
