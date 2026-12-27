use crate::publication::RuntimePublication;
pub use runtime_diagnostics::CanonicalU64;
use runtime_diagnostics::{RuntimeDiagnosticRuntimeBinding, RuntimeUpdateAttribution};
use runtime_input::{RuntimeInputBinding, RuntimeInputEvent, RuntimeInputFact};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProductHostError, ProductHostRuntimeError};

/// Exact runtime generation binding used by browser input, operations, and outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostRuntimeBinding {
    pub instance_id: CanonicalU64,
    pub generation: CanonicalU64,
    pub control_revision: CanonicalU64,
}

impl From<ProductHostRuntimeBinding> for RuntimeDiagnosticRuntimeBinding {
    fn from(value: ProductHostRuntimeBinding) -> Self {
        Self {
            instance_id: value.instance_id,
            generation: value.generation,
            control_revision: value.control_revision,
        }
    }
}

impl From<RuntimeDiagnosticRuntimeBinding> for ProductHostRuntimeBinding {
    fn from(value: RuntimeDiagnosticRuntimeBinding) -> Self {
        Self {
            instance_id: value.instance_id,
            generation: value.generation,
            control_revision: value.control_revision,
        }
    }
}

/// Closed lifecycle vocabulary with dedicated HTTP routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProductHostLifecycleOperation {
    Start,
    Pause,
    /// A pause while the game's menu is open. The readout says so, and a page
    /// that finds the game so shows the menu.
    PauseForMenu,
    Resume,
    Restart,
    Shutdown,
    ReportFault,
}

/// Closed host control vocabulary. These operations change only which current
/// controller binding may submit later input; product simulation meaning stays
/// with the downstream product.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProductHostControlOperation {
    Replace,
    Release,
}

impl ProductHostControlOperation {
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Replace => "replace",
            Self::Release => "release",
        }
    }

    pub const fn operation_kind(self) -> ProductHostOperationKind {
        match self {
            Self::Replace => ProductHostOperationKind::ReplaceControl,
            Self::Release => ProductHostOperationKind::ReleaseControl,
        }
    }
}

impl ProductHostLifecycleOperation {
    pub const fn as_wire(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pause => "pause",
            Self::PauseForMenu => "pause-for-menu",
            Self::Resume => "resume",
            Self::Restart => "restart",
            Self::Shutdown => "shutdown",
            Self::ReportFault => "report-fault",
        }
    }

    pub const fn operation_kind(self) -> ProductHostOperationKind {
        match self {
            Self::Start => ProductHostOperationKind::Start,
            Self::Pause | Self::PauseForMenu => ProductHostOperationKind::Pause,
            Self::Resume => ProductHostOperationKind::Resume,
            Self::Restart => ProductHostOperationKind::Restart,
            Self::Shutdown => ProductHostOperationKind::Shutdown,
            Self::ReportFault => ProductHostOperationKind::ReportFault,
        }
    }
}

/// Closed operation identities returned by direct runtime calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostOperationKind {
    Connect,
    Start,
    Pause,
    Resume,
    Restart,
    Shutdown,
    ReportFault,
    ReplaceControl,
    ReleaseControl,
    ClaimControl,
    Input,
    AdvanceRealtime,
    ExecuteDebug,
}

/// Closed recovery posture for one host operation result. The code identifies
/// the precise failure while this value tells a host what it may safely do
/// next without interpreting the diagnostic text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostFaultDisposition {
    Accepted,
    RejectedRecoverable,
    Degraded,
    ResyncRequired,
    Terminal,
}

impl ProductHostFaultDisposition {
    pub const fn is_accepted(self) -> bool {
        matches!(self, Self::Accepted)
    }
}

const ACCEPTED_FAULT_CODE: &str = "PRODUCT_HOST_ACCEPTED";

pub fn runtime_fault_disposition(error: &ProductHostRuntimeError) -> ProductHostFaultDisposition {
    error.disposition()
}

fn runtime_fault_fields(
    error: ProductHostRuntimeError,
) -> (String, ProductHostFaultDisposition, String) {
    (
        error.code().to_owned(),
        error.disposition(),
        error.diagnostic().to_owned(),
    )
}

/// The browser host's typed observation report: a health report, not a
/// browser console or generic diagnostic transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostBrowserDiagnosticsReport {
    pub host_state: ProductHostBrowserHostState,
    pub transport_state: ProductHostBrowserConnectionState,
    pub output_state: ProductHostBrowserConnectionState,
    #[ts(optional)]
    pub first_terminal: Option<ProductHostBrowserTerminalDiagnostic>,
    #[ts(optional)]
    pub recoverable_event: Option<ProductHostBrowserTerminalDiagnostic>,
    pub page_events: Vec<ProductHostBrowserPageDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub attachment: Option<ProductHostBrowserAttachment>,
}

/// A browser connection identity and, after a fresh successful attachment, its
/// retained runtime boundary. This is deliberately limited to the one browser
/// attachment that may correlate a previously lost HTTP response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostBrowserAttachment {
    pub id: String,
    #[ts(optional)]
    pub replaces: Option<String>,
    #[ts(optional)]
    pub baseline: Option<ProductHostBrowserAttachmentBaseline>,
}

/// The fixed runtime facts that prove a browser attachment has a fresh output
/// baseline. It is not a general browser state snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostBrowserAttachmentBaseline {
    pub runtime: ProductHostRuntimeBinding,
    pub next_input_sequence: CanonicalU64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostBrowserHostState {
    Loading,
    Ready,
    Degraded,
    Failed,
    Disposed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostBrowserConnectionState {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostBrowserTerminalDiagnostic {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostBrowserPageDiagnostic {
    pub kind: ProductHostBrowserPageDiagnosticKind,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostBrowserPageDiagnosticKind {
    Error,
    UnhandledRejection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostBrowserDiagnosticsResult {
    pub accepted: bool,
    pub reported: u32,
}

/// Bounded host-owned product-lane telemetry returned alongside the existing
/// diagnostics batch. These are observations only; renderer statistics are
/// answered by `engine.renderer` and are not folded into this product-lane
/// snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostTelemetrySnapshot {
    pub in_flight_operation: Option<ProductHostOperationKind>,
    pub in_flight_age_ms: Option<CanonicalU64>,
    pub last_product_admission_latency_ms: Option<CanonicalU64>,
    pub last_input_admission_latency_ms: Option<CanonicalU64>,
    pub queued_input_batches: usize,
    pub queued_input_events: usize,
    pub input_batch_capacity: usize,
    pub oldest_input_age_ms: Option<CanonicalU64>,
    pub input_overflow_pending: bool,
    /// Progress rate in millihertz, retaining useful values below one update
    /// per second without introducing floating point into the wire snapshot.
    pub runtime_progress_rate_millihertz: Option<CanonicalU64>,
    pub runtime_progress_age_ms: Option<CanonicalU64>,
    pub runtime_progress_unavailable_reason: Option<String>,
    pub connections: usize,
    pub subscribers: usize,
    pub output_queue_items: usize,
    pub output_queue_capacity: usize,
    pub output_binding_active: bool,
    /// Bounded attribution for completed C# update callbacks. Service totals
    /// are nested within the callback duration, not additional frame time.
    pub update_attribution: Option<ProductHostUpdateAttributionSnapshot>,
}

/// One complete C# update callback observation. Durations are integer
/// microseconds so the diagnostics wire remains canonical and float-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostUpdateAttribution {
    pub runtime: Option<ProductHostRuntimeBinding>,
    pub simulation_step: CanonicalU64,
    pub admitted_step_count: CanonicalU64,
    pub post_callback_duration_us: CanonicalU64,
    pub callback_duration_us: CanonicalU64,
    pub character_step_calls: CanonicalU64,
    pub character_step_duration_us: CanonicalU64,
    /// Controller casts reported by character-step receipts; this is not a
    /// low-level narrow-phase counter.
    pub character_step_cast_count: CanonicalU64,
    /// Projection entries admitted by conservative character-query bounds,
    /// plus active obstacles that have no cached projection bound.
    pub character_step_candidate_count: CanonicalU64,
    /// Actual Parry character cast/contact calls, nested within the logical
    /// controller cast count and candidate count.
    pub character_step_narrow_phase_count: CanonicalU64,
    pub voxel_residency_calls: CanonicalU64,
    pub voxel_residency_duration_us: CanonicalU64,
    pub voxel_scene_presentation_calls: CanonicalU64,
    pub voxel_scene_presentation_duration_us: CanonicalU64,
}

impl Default for ProductHostUpdateAttribution {
    fn default() -> Self {
        Self {
            runtime: None,
            simulation_step: CanonicalU64::new(0),
            admitted_step_count: CanonicalU64::new(0),
            post_callback_duration_us: CanonicalU64::new(0),
            callback_duration_us: CanonicalU64::new(0),
            character_step_calls: CanonicalU64::new(0),
            character_step_duration_us: CanonicalU64::new(0),
            character_step_cast_count: CanonicalU64::new(0),
            character_step_candidate_count: CanonicalU64::new(0),
            character_step_narrow_phase_count: CanonicalU64::new(0),
            voxel_residency_calls: CanonicalU64::new(0),
            voxel_residency_duration_us: CanonicalU64::new(0),
            voxel_scene_presentation_calls: CanonicalU64::new(0),
            voxel_scene_presentation_duration_us: CanonicalU64::new(0),
        }
    }
}

impl From<RuntimeUpdateAttribution> for ProductHostUpdateAttribution {
    fn from(value: RuntimeUpdateAttribution) -> Self {
        Self {
            runtime: None,
            simulation_step: CanonicalU64::new(0),
            admitted_step_count: CanonicalU64::new(0),
            post_callback_duration_us: CanonicalU64::new(value.post_callback_duration_us),
            callback_duration_us: CanonicalU64::new(value.callback_duration_us),
            character_step_calls: CanonicalU64::new(value.character_step_calls),
            character_step_duration_us: CanonicalU64::new(value.character_step_duration_us),
            character_step_cast_count: CanonicalU64::new(value.character_step_cast_count),
            character_step_candidate_count: CanonicalU64::new(value.character_step_candidate_count),
            character_step_narrow_phase_count: CanonicalU64::new(
                value.character_step_narrow_phase_count,
            ),
            voxel_residency_calls: CanonicalU64::new(value.voxel_residency_calls),
            voxel_residency_duration_us: CanonicalU64::new(value.voxel_residency_duration_us),
            voxel_scene_presentation_calls: CanonicalU64::new(value.voxel_scene_presentation_calls),
            voxel_scene_presentation_duration_us: CanonicalU64::new(
                value.voxel_scene_presentation_duration_us,
            ),
        }
    }
}

/// Host-owned rolling distribution and long-lived slowest complete update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostUpdateAttributionSnapshot {
    pub sample_count: CanonicalU64,
    pub callback_duration_us_p50: CanonicalU64,
    pub callback_duration_us_p95: CanonicalU64,
    pub callback_duration_us_max: CanonicalU64,
    pub latest: ProductHostUpdateAttribution,
    /// Slowest complete callback retained in the current rolling window.
    pub rolling_slowest: ProductHostUpdateAttribution,
    pub rolling_slowest_age_ms: CanonicalU64,
    /// Slowest complete callback observed for this host lifetime.
    pub slowest: ProductHostUpdateAttribution,
    pub slowest_age_ms: CanonicalU64,
    /// The window's updates that took longest with what followed each
    /// callback counted in, slowest first. A tool joins them to what the
    /// product timed by their steps.
    pub slowest_updates: Vec<ProductHostUpdateAttribution>,
}

/// Minimal local readout passed through from the generated runtime owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostRuntimeReadout {
    runtime: ProductHostRuntimeBinding,
    state: ProductHostRuntimeState,
    /// The game is paused because its menu is open, in whichever page.
    paused_for_menu: bool,
    admitted_simulation_steps: CanonicalU64,
    dropped_realtime_steps: CanonicalU64,
    clock_regressions: CanonicalU64,
    scaled_remainder: u32,
    last_observed_time_ns: Option<CanonicalU64>,
    fault: Option<ProductHostRuntimeFault>,
}

impl ProductHostRuntimeReadout {
    pub fn new(runtime: ProductHostRuntimeBinding, state: ProductHostRuntimeState) -> Self {
        Self {
            runtime,
            state,
            paused_for_menu: false,
            admitted_simulation_steps: CanonicalU64::new(0),
            dropped_realtime_steps: CanonicalU64::new(0),
            clock_regressions: CanonicalU64::new(0),
            scaled_remainder: 0,
            last_observed_time_ns: None,
            fault: None,
        }
    }

    pub fn with_counters(
        mut self,
        admitted_simulation_steps: u64,
        dropped_realtime_steps: u64,
        clock_regressions: u64,
    ) -> Self {
        self.admitted_simulation_steps = CanonicalU64::new(admitted_simulation_steps);
        self.dropped_realtime_steps = CanonicalU64::new(dropped_realtime_steps);
        self.clock_regressions = CanonicalU64::new(clock_regressions);
        self
    }

    pub fn with_clock(mut self, scaled_remainder: u32, last_observed_time_ns: Option<u64>) -> Self {
        self.scaled_remainder = scaled_remainder;
        self.last_observed_time_ns = last_observed_time_ns.map(CanonicalU64::new);
        self
    }

    pub fn with_paused_for_menu(mut self, paused_for_menu: bool) -> Self {
        self.paused_for_menu = paused_for_menu;
        self
    }

    pub fn with_fault(mut self, fault: ProductHostRuntimeFault) -> Self {
        self.fault = Some(fault);
        self
    }

    pub const fn runtime(&self) -> ProductHostRuntimeBinding {
        self.runtime
    }

    /// Whether a browser holding `previous` needs this readout: identity,
    /// state and fault. Per-tick counters and clock samples stay with
    /// live debug (`engine.time`).
    pub fn changes_browser_view(&self, previous: &Self) -> bool {
        self.runtime != previous.runtime
            || self.state != previous.state
            || self.fault != previous.fault
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostRuntimeState {
    Created,
    Running,
    Paused,
    Faulted,
    Shutdown,
}

/// Host scheduling posture reported by one runtime owner. The host uses this
/// small state seam to decide when its monotonic realtime loop may run; it
/// does not infer product lifecycle from browser cadence or duplicate the
/// lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProductHostRuntimeScheduleState {
    Created,
    Running,
    /// Running, with playtest time held: only debug commands advance it, and
    /// queued input waits for the command that steps it.
    Held,
    Paused,
    Faulted,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
pub enum ProductHostRuntimeFault {
    OwnerReported,
}

/// Direct operation result supplied by the generated runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostOperationResult {
    accepted: bool,
    code: String,
    disposition: ProductHostFaultDisposition,
    operation: ProductHostOperationKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    binding: Option<ProductHostRuntimeBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    next_input_sequence: Option<CanonicalU64>,
    /// Last lifecycle simulation step admitted before this operation result.
    /// It is present on a resync receipt when admission has already advanced
    /// but the downstream callback/update could not be completed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    admitted_through: Option<CanonicalU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    readout: Option<ProductHostRuntimeReadout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    diagnostic: Option<String>,
}

/// One bounded result returned by a product-owned generated debug catalog.
/// A failed command is a completed product operation, not a host/ABI failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostDebugResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    readout: Option<ProductHostRuntimeReadout>,
    succeeded: bool,
    message: String,
}

/// Read-only product-generated descriptor data for live-debug completion and
/// help. It is never a dispatch schema: command invocation remains the single
/// explicit `execute_debug` operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostDebugCatalog {
    available: bool,
    commands: Vec<ProductHostDebugCommandDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostDebugCommandDescriptor {
    name: String,
    description: String,
    parameters: Vec<ProductHostDebugCommandParameterDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductHostDebugCommandParameterDescriptor {
    name: String,
    #[serde(rename = "type")]
    type_name: String,
}

/// An Engine debug command's name, description and parameter names (each a
/// string).
type EngineDebugCommand = (&'static str, &'static str, &'static [&'static str]);

/// The inspection of a runtime that renders the world in its own process.
const RUNTIME_RENDERER_COMMANDS: &[EngineDebugCommand] = &[
    (
        "engine.renderer.camera",
        "Read the observer camera, set it with `x y z yawDegrees pitchDegrees`, or clear it with `none`; a change draws a frame and names it",
        &[],
    ),
    (
        "engine.renderer.drawing",
        "Read the drawing mode or select `continuous` or `on-demand`",
        &[],
    ),
    (
        "engine.renderer.frame",
        "Draw one frame now, even on demand, and name its frame sequence and step: engine.renderer.frame [settled]; settled first waits for the shaders, textures and meshes still being prepared, so that nothing is missing",
        &[],
    ),
    (
        "engine.renderer.memory",
        "Read what the graphics device's memory holds: bytes allocated and reserved, bytes and count by label (largest first), and each block the driver gave (most unused bytes first)",
        &[],
    ),
    (
        "engine.inspect.view",
        "Engine cameras beside the player view: engine.inspect.view [list] | create ID [anchor NAME] | close ID | select ID | camera ID X Y Z YAW PITCH [FOV] | orbit ID DYAW DPITCH | pan ID DX DY | zoom ID FACTOR | frame ID front|back|left|right|side|top|underside|close HANDLE|camera|target NAME | capture ID PATH [WIDTH HEIGHT] [overlays] | compare ID FRAMING HANDLE|camera|target NAME REFERENCE.png [PATH] [onion] [overlays]: frames, captures at the reference's size and writes capture, reference and an optional onion-skin blend side by side",
        &[],
    ),
    (
        "engine.inspect.target",
        "List the product's inspection targets (its InspectionTargetsDebugModule's inspect.targets) and publish their markers as the overlay set inspect.targets",
        &[],
    ),
    (
        "engine.inspect.landmarks",
        "Read the overlay sets' landmark pairs as drawn: engine.inspect.landmarks [SET]; each pair's distance, angle, tolerances, whether it is within them, and where its from landmark is along its to landmark's frame",
        &[],
    ),
    (
        "engine.inspect.overlay",
        "Read or change what inspection draws: engine.inspect.overlay [list] | show|hide [sets [in VIEW] | set NAME [in VIEW] | debug-layer | camera | motion | joints HANDLE | bounds HANDLE | ik HANDLE | collision [RADIUS] | collision at X Y Z [RADIUS]]; bare show shows every set and the Debug layer, bare hide hides everything; motion shows the primary frame's motion vectors in place of its picture; in VIEW shows a set only in that inspection view (or player); collision draws the Spatial sessions' colliders within RADIUS metres (12 by default) of the observer, the primary camera or X Y Z",
        &[],
    ),
    (
        "engine.inspect.collision",
        "List the colliders collision wires draw: engine.inspect.collision [RADIUS | X Y Z RADIUS], around the wires' place or the camera by default; each collider's kind, source (content artifact, static-mesh instance, entity, dynamics body, voxel chunk), bounds, lines drawn and parts left out",
        &[],
    ),
];
/// What a desktop host writes of the committed scene to files.
const SCENE_FILE_COMMANDS: &[EngineDebugCommand] = &[
    (
        "engine.renderer.snapshot",
        "Write the committed scene and its renderer resources to a file: engine.renderer.snapshot <path> (relative to the host's working directory); rusty-scene-render draws it offline",
        &[],
    ),
    (
        "engine.renderer.gallery",
        "Draw this view once per renderer feature it leaves off, as a labelled sheet with costs: engine.renderer.gallery <directory> [width height] (relative to the host's working directory); runs beside the game",
        &[],
    ),
];
/// The desktop window's UI page (`window_page.rs`).
const UI_PAGE_COMMANDS: &[EngineDebugCommand] = &[
    (
        "engine.ui.eval",
        "Evaluate JavaScript (the rest of the line) in the desktop window's UI page under either UI engine; answers its JSON value, awaited when a promise, or what it threw",
        &["expression"],
    ),
    (
        "engine.ui.dom",
        "Read the desktop window's UI page: the document's HTML, or the first element matching a CSS selector (the rest of the line)",
        &["selector"],
    ),
];

/// Whether only a desktop host answers the debug command `name`: its
/// outputs (`csharp-product-runtime`) and its window's page do, and a
/// browser page's runtime says so.
pub fn is_desktop_debug_command(name: &str) -> bool {
    [
        RUNTIME_RENDERER_COMMANDS,
        SCENE_FILE_COMMANDS,
        UI_PAGE_COMMANDS,
    ]
    .iter()
    .any(|commands| commands.iter().any(|command| command.0 == name))
}

impl ProductHostDebugCatalog {
    pub const fn unavailable() -> Self {
        Self {
            available: false,
            commands: Vec::new(),
        }
    }

    /// Adds each command the catalog does not name yet.
    fn with_commands(mut self, commands: &[EngineDebugCommand]) -> Self {
        for (name, description, parameters) in commands {
            if self.commands.iter().any(|command| command.name == *name) {
                continue;
            }
            self.commands.push(ProductHostDebugCommandDescriptor {
                name: (*name).to_owned(),
                description: (*description).to_owned(),
                parameters: parameters
                    .iter()
                    .map(|name| ProductHostDebugCommandParameterDescriptor {
                        name: (*name).to_owned(),
                        type_name: "string".to_owned(),
                    })
                    .collect(),
            });
        }
        self
    }

    /// Adds the inspection commands of a runtime that renders the world in
    /// its own process (the streaming browser mode).
    pub fn with_runtime_renderer_inspection(self) -> Self {
        self.with_commands(RUNTIME_RENDERER_COMMANDS)
    }

    /// Adds the readings of the committed scene (`engine.scene.*`).
    pub fn with_scene_readouts(mut self) -> Self {
        self.available = true;
        self.with_commands(&[
            (
                "engine.scene.objects",
                "List committed scene objects depth first: engine.scene.objects [ROOT|*] [DEPTH] [--layer L] [--page N]; each with parent, layer, local and world transform, resource, visibility and bounds, 100 per page",
                &["arguments"],
            ),
            (
                "engine.scene.object",
                "Read one committed scene object in full: engine.scene.object <handle>; its description, material, joint attachment, pose controls and the revision that last changed it",
                &["handle"],
            ),
            (
                "engine.scene.composition",
                "Read the cameras, targets, views and presentations the product committed",
                &[],
            ),
            (
                "engine.scene.resources",
                "List the committed scene's resource descriptors and the admitted resource bodies with their sizes",
                &[],
            ),
        ])
    }

    /// Adds the developer content source commands. Outside `rusty dev` they
    /// refuse with `CONTENT_SOURCE_UNAVAILABLE`.
    pub fn with_content_source(self) -> Self {
        self.with_commands(&[
            (
                "engine.content.source.read",
                "Read a source content file under rusty dev: its text and SHA-256",
                &["path"],
            ),
            (
                "engine.content.source.edit",
                "Apply a JSON array of RFC 6902 replace, add and remove operations to a source JSON file still at the SHA-256 read, keeping every other byte; writes the source and staged copy",
                &["path", "sha256", "edits"],
            ),
        ])
    }

    /// Adds the player's options, as the options menu reads and changes them.
    pub fn with_player_options(self) -> Self {
        self.with_commands(&[
            (
                "engine.options",
                "Read the player's options and actions as the options menu shows them: each with its range or choices, its value, the game's own value and whether the player chose it",
                &[],
            ),
            (
                "engine.options.change",
                "Change the player's options as the options menu does, by a JSON object such as {\"choose\": {\"id\": \"fieldOfView\", \"value\": 90}}, {\"forget\": \"fieldOfView\"} or {\"bind\": {\"action\": \"jump\", \"slot\": 0, \"control\": \"key-j\", \"clash\": \"take\"}}; answers what engine.options does",
                &["change"],
            ),
        ])
    }

    /// Adds how much debris there is in the game as a whole.
    pub fn with_debris(self) -> Self {
        self.with_commands(&[(
            "engine.debris",
            "Read how much debris there is in the game as a whole, or set it: how many cubes for each that an edit asks for, such as 0.5, and how many are there at once at the most; and how many are there now",
            &["share", "most"],
        )])
    }

    /// Adds the desktop window's UI page commands. A runtime that streams
    /// its frames refuses them: its page runs in the viewer's browser.
    pub fn with_ui_page(self) -> Self {
        self.with_commands(UI_PAGE_COMMANDS)
    }

    pub fn with_renderer_diagnostics(mut self) -> Self {
        self.available = true;
        self.with_commands(&[
            (
                "engine.time",
                "Read simulation time mode and current forward step",
                &[],
            ),
            (
                "engine.time.mode",
                "Select realtime, manual or action-driven time; never rewind",
                &[],
            ),
            (
                "engine.time.advance",
                "Advance held simulation by a bounded duration in milliseconds",
                &[],
            ),
            (
                "engine.renderer",
                "Show the renderer's adapter, output, recent stream frame costs, and skipped operations",
                &[],
            ),
            (
                "engine.renderer.presentation",
                "Read the last drawn frame's sequence, step, cameras and viewport; GET frames/capture draws a tool capture that carries its own step",
                &[],
            ),
            (
                "engine.renderer.show",
                "Show every mounted Engine renderer metrics widget",
                &[],
            ),
            (
                "engine.renderer.hide",
                "Hide every mounted Engine renderer metrics widget",
                &[],
            ),
            (
                "engine.renderer.toggle",
                "Toggle every mounted Engine renderer metrics widget",
                &[],
            ),
            (
                "engine.renderer.status",
                "Show renderer metrics widget visibility and the latest compact summary",
                &[],
            ),
        ])
        .with_commands(SCENE_FILE_COMMANDS)
    }

    pub fn decode_json(bytes: &[u8]) -> Result<Self, ProductHostError> {
        serde_json::from_slice(bytes).map_err(|error| {
            ProductHostError::new(
                "PRODUCT_HOST_DEBUG_CATALOG_DECODE",
                format!("generated debug catalog descriptor payload is invalid: {error}"),
            )
        })
    }
}

impl ProductHostDebugResult {
    pub fn with_readout(mut self, readout: ProductHostRuntimeReadout) -> Self {
        self.readout = Some(readout);
        self
    }
    pub fn readout(&self) -> Option<&ProductHostRuntimeReadout> {
        self.readout.as_ref()
    }
    pub fn new(succeeded: bool, message: String) -> Self {
        Self {
            succeeded,
            message,
            readout: None,
        }
    }

    pub const fn succeeded(&self) -> bool {
        self.succeeded
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl ProductHostOperationResult {
    pub const fn is_accepted(&self) -> bool {
        self.accepted
    }

    pub const fn disposition(&self) -> ProductHostFaultDisposition {
        self.disposition
    }

    pub const fn admitted_through(&self) -> Option<CanonicalU64> {
        self.admitted_through
    }

    pub const fn binding(&self) -> Option<ProductHostRuntimeBinding> {
        self.binding
    }

    pub const fn next_input_sequence(&self) -> Option<CanonicalU64> {
        self.next_input_sequence
    }

    pub fn readout(&self) -> Option<&ProductHostRuntimeReadout> {
        self.readout.as_ref()
    }

    /// The binding is the readout's runtime: both name the one lifecycle
    /// state the receipt reports.
    pub fn accepted(
        operation: ProductHostOperationKind,
        next_input_sequence: CanonicalU64,
        readout: ProductHostRuntimeReadout,
    ) -> Self {
        Self {
            accepted: true,
            code: ACCEPTED_FAULT_CODE.to_owned(),
            disposition: ProductHostFaultDisposition::Accepted,
            operation,
            binding: Some(readout.runtime()),
            next_input_sequence: Some(next_input_sequence),
            admitted_through: None,
            readout: Some(readout),
            diagnostic: None,
        }
    }

    pub fn rejected(operation: ProductHostOperationKind, diagnostic: impl Into<String>) -> Self {
        let diagnostic = diagnostic.into();
        Self {
            accepted: false,
            code: "PRODUCT_HOST_OPERATION_REJECTED".to_owned(),
            disposition: ProductHostFaultDisposition::RejectedRecoverable,
            operation,
            binding: None,
            next_input_sequence: None,
            admitted_through: None,
            readout: None,
            diagnostic: Some(diagnostic),
        }
    }

    pub fn rejected_runtime(
        operation: ProductHostOperationKind,
        error: ProductHostRuntimeError,
    ) -> Self {
        let (code, disposition, diagnostic) = runtime_fault_fields(error);
        Self {
            accepted: false,
            code,
            disposition,
            operation,
            binding: None,
            next_input_sequence: None,
            admitted_through: None,
            readout: None,
            diagnostic: Some(diagnostic),
        }
    }

    /// Reports a lifecycle admission which already advanced Rust-owned
    /// counters but could not safely claim completion of the downstream
    /// callback. The current binding/readout and admitted frontier let the
    /// host resynchronize without replaying the operation.
    pub fn resync_required(
        operation: ProductHostOperationKind,
        next_input_sequence: CanonicalU64,
        readout: ProductHostRuntimeReadout,
        admitted_through: Option<CanonicalU64>,
        code: impl Into<String>,
        diagnostic: impl Into<String>,
    ) -> Self {
        Self {
            accepted: false,
            code: code.into(),
            disposition: ProductHostFaultDisposition::ResyncRequired,
            operation,
            binding: Some(readout.runtime()),
            next_input_sequence: Some(next_input_sequence),
            admitted_through,
            readout: Some(readout),
            diagnostic: Some(diagnostic.into()),
        }
    }
}

/// Typed input batch passed from the product host to the runtime input owner.
#[derive(Debug, Clone)]
pub struct ProductHostInputBatch {
    events: Vec<RuntimeInputEvent>,
}

/// One entry of the host's input mailbox, in arrival order: a page's batch,
/// or what the desktop window hands over while it holds gameplay input.
#[derive(Debug, Clone)]
pub enum ProductHostQueuedInput {
    Page(ProductHostInputBatch),
    /// The window takes gameplay input from the page (`routed`) or gives it
    /// back, reading the controller itself or leaving it to the page
    /// ([`ProductHostRuntime::route_window_input`]).
    WindowRoute {
        routed: bool,
        controller: bool,
    },
    /// Facts the window observed while it holds gameplay input, in order
    /// ([`ProductHostRuntime::window_input`]).
    WindowFacts(Vec<RuntimeInputFact>),
}

impl ProductHostQueuedInput {
    /// How many input events the entry carries, for mailbox telemetry.
    pub fn events(&self) -> usize {
        match self {
            Self::Page(batch) => batch.events().len(),
            Self::WindowRoute { .. } => 0,
            Self::WindowFacts(facts) => facts.len(),
        }
    }
}

impl ProductHostInputBatch {
    pub fn new(events: Vec<RuntimeInputEvent>) -> Self {
        Self { events }
    }

    pub fn events(&self) -> &[RuntimeInputEvent] {
        &self.events
    }

    /// Converts the wire envelopes a host deserialized with its request.
    /// runtime-input owns event semantics; the request body bound caps the
    /// event count.
    pub fn from_wire(
        events: Vec<runtime_input::RuntimeInputWireEvent>,
    ) -> Result<Self, ProductHostError> {
        runtime_input::runtime_input_wire_events(events)
            .map(Self::new)
            .map_err(input_decode_error)
    }

    /// Strictly decodes an ordered runtime-input wire array for in-process
    /// callers that hold it as JSON.
    pub fn decode_json(bytes: &[u8]) -> Result<Self, ProductHostError> {
        runtime_input::decode_runtime_input_wire_events_json(bytes)
            .map(Self::new)
            .map_err(input_decode_error)
    }
}

fn input_decode_error(_: runtime_input::RuntimeInputError) -> ProductHostError {
    ProductHostError::new(
        "PRODUCT_HOST_INPUT_DECODE",
        "input batch is not a strict runtime-input wire batch",
    )
}

/// Typed input result supplied by the generated runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProductHostInputResult {
    accepted: bool,
    code: String,
    disposition: ProductHostFaultDisposition,
    /// Number of submitted events in this batch. Kept as `count` for
    /// compatibility with existing host adapters. A strict-decode rejection
    /// preserves the host-bounded submitted count even when it is above the
    /// smaller admitted-wire-event limit.
    count: usize,
    /// Number of events admitted into the input lane. A safe stale/duplicate
    /// drop makes this less than `count` while retaining the current cursor.
    accepted_count: usize,
    dropped_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    accepted_through: Option<CanonicalU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    consumed_through: Option<CanonicalU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    next_input_sequence: Option<CanonicalU64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    binding: Option<ProductHostRuntimeBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    readout: Option<ProductHostRuntimeReadout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    diagnostic: Option<String>,
}

impl ProductHostInputResult {
    pub const fn is_accepted(&self) -> bool {
        self.accepted
    }

    pub const fn disposition(&self) -> ProductHostFaultDisposition {
        self.disposition
    }

    pub fn accepted(count: usize, readout: ProductHostRuntimeReadout) -> Self {
        Self {
            accepted: true,
            code: ACCEPTED_FAULT_CODE.to_owned(),
            disposition: ProductHostFaultDisposition::Accepted,
            count,
            accepted_count: count,
            dropped_count: 0,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: Some(readout.runtime()),
            readout: Some(readout),
            diagnostic: None,
        }
    }

    /// Acknowledges that the host mailbox accepted the submitted batch. This
    /// deliberately does not claim that RuntimeInputLane or C# has consumed
    /// it; the later scheduled update remains the semantic admission point.
    pub fn queued(count: usize) -> Self {
        Self {
            accepted: true,
            code: "PRODUCT_HOST_INPUT_QUEUED".to_owned(),
            disposition: ProductHostFaultDisposition::Accepted,
            count,
            accepted_count: count,
            dropped_count: 0,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: None,
        }
    }

    /// Reports a bounded mailbox refusal without pretending that the runtime
    /// consumed the batch. Overflow clears the queued prefix and fences the
    /// runtime on the next host observation, so retrying against the old
    /// binding would be incoherent; the transport must request a fresh
    /// baseline instead.
    pub fn mailbox_full(count: usize) -> Self {
        Self {
            accepted: false,
            code: "PRODUCT_HOST_INPUT_MAILBOX_FULL".to_owned(),
            disposition: ProductHostFaultDisposition::ResyncRequired,
            count,
            accepted_count: 0,
            dropped_count: count,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: Some("Rust-host input mailbox overflow cleared queued input; obtain a fresh runtime baseline before retrying".to_owned()),
        }
    }

    /// Reports that the browser submitted a structurally invalid wire batch
    /// and the runtime replaced its input control fence before continuing.
    /// The rejected batch is deliberately not replayable: the replacement
    /// binding and its sequence-zero clear arrive through the accompanying
    /// runtime output receipt. `count` is diagnostic-only here: the host
    /// already bounded the JSON request, while the admitted-wire-event bound
    /// does not apply to a batch rejected before admission.
    pub fn wire_decode_resynchronized(count: usize) -> Self {
        Self {
            accepted: false,
            code: "PRODUCT_HOST_INPUT_DECODE".to_owned(),
            disposition: ProductHostFaultDisposition::ResyncRequired,
            count,
            accepted_count: 0,
            dropped_count: count,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: Some("input batch was not a strict runtime-input wire batch; the runtime input binding was resynchronized".to_owned()),
        }
    }

    /// Reports that the runtime input lane refused a decoded batch (an
    /// undeclared direct intent, say) and the runtime replaced its input
    /// control fence. Nothing from the batch reached the product; the
    /// replacement binding and its sequence-zero clear arrive through the
    /// accompanying runtime output receipt.
    pub fn lane_resynchronized(
        code: impl Into<String>,
        count: usize,
        diagnostic: impl Into<String>,
    ) -> Self {
        Self {
            accepted: false,
            code: code.into(),
            disposition: ProductHostFaultDisposition::ResyncRequired,
            count,
            accepted_count: 0,
            dropped_count: count,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: Some(diagnostic.into()),
        }
    }

    pub fn rejected(diagnostic: impl Into<String>) -> Self {
        Self {
            accepted: false,
            code: "PRODUCT_HOST_INPUT_REJECTED".to_owned(),
            disposition: ProductHostFaultDisposition::RejectedRecoverable,
            count: 0,
            accepted_count: 0,
            dropped_count: 0,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: Some(diagnostic.into()),
        }
    }

    pub fn rejected_runtime(error: ProductHostRuntimeError) -> Self {
        let (code, disposition, diagnostic) = runtime_fault_fields(error);
        Self {
            accepted: false,
            code,
            disposition,
            count: 0,
            accepted_count: 0,
            dropped_count: 0,
            accepted_through: None,
            consumed_through: None,
            next_input_sequence: None,
            binding: None,
            readout: None,
            diagnostic: Some(diagnostic),
        }
    }

    /// Constructs the input receipt for a completed or safely degraded batch.
    /// `accepted` is true only when every submitted event was admitted. A
    /// stale/duplicate drop is recoverable, names the current cursor, and is
    /// never an invitation to replay the original batch.
    pub fn with_progress(
        count: usize,
        accepted_count: usize,
        dropped_count: usize,
        accepted_through: Option<CanonicalU64>,
        consumed_through: Option<CanonicalU64>,
        next_input_sequence: CanonicalU64,
        readout: ProductHostRuntimeReadout,
    ) -> Self {
        let complete = dropped_count == 0;
        Self {
            accepted: complete,
            code: if complete {
                ACCEPTED_FAULT_CODE.to_owned()
            } else {
                "CSHARP_INPUT_STALE_DROPPED".to_owned()
            },
            disposition: if complete {
                ProductHostFaultDisposition::Accepted
            } else {
                ProductHostFaultDisposition::RejectedRecoverable
            },
            count,
            accepted_count,
            dropped_count,
            accepted_through,
            consumed_through,
            next_input_sequence: Some(next_input_sequence),
            binding: Some(readout.runtime()),
            readout: Some(readout),
            diagnostic: if complete {
                None
            } else {
                Some(format!(
                    "dropped {dropped_count} stale or duplicate input event(s); synchronize the input cursor and do not replay them"
                ))
            },
        }
    }
}

/// One Rust-authoritative output pushed to the browser shell. The world is
/// rendered in the runtime, so the shell receives only its binding, the
/// product UI projection, readouts and input results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProductHostRuntimeOutput {
    wire: ProductHostRuntimeOutputWire,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[ts(rename = "ProductHostRuntimeOutput")]
pub enum ProductHostRuntimeOutputWire {
    Binding {
        runtime: ProductHostRuntimeBinding,
        #[serde(rename = "nextInputSequence")]
        next_input_sequence: CanonicalU64,
        /// The harness holding input, when one has claimed it: the page shows
        /// it and sends no input until a binding without a claim arrives.
        #[serde(
            rename = "inputClaim",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        input_claim: Option<String>,
        /// The desktop window delivers gameplay input under this binding: the
        /// page sends none until a binding without it arrives.
        #[serde(
            rename = "windowInput",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        #[ts(optional)]
        window_input: Option<bool>,
    },
    /// Ends the outputs that together make one binding's complete baseline.
    /// The host consumes it; the browser sees the `rusty-output-baseline`
    /// event instead.
    #[ts(skip)]
    CompleteBaseline {
        runtime: ProductHostRuntimeBinding,
    },
    UiProjection {
        #[ts(as = "runtime_ui::RuntimeUiProjectionWire")]
        envelope: runtime_ui::RuntimeUiProjectionEnvelope,
    },
    RuntimeReadout {
        readout: ProductHostRuntimeReadout,
    },
    /// One input batch admitted by the runtime at a scheduled update
    /// boundary. The result carries the authoritative input cursor and
    /// recovery disposition that cannot be returned by the earlier queued
    /// HTTP acknowledgement.
    RuntimeInputResult {
        result: ProductHostInputResult,
    },
}

impl ProductHostRuntimeOutput {
    /// Decodes one output through the same JSON representation used by the
    /// browser shell.
    pub fn decode_json(bytes: &[u8]) -> Result<Self, ProductHostError> {
        serde_json::from_slice(bytes).map_err(|_| {
            ProductHostError::new(
                "PRODUCT_HOST_OUTPUT_DECODE",
                "output is not a valid runtime output",
            )
        })
    }

    /// The browser shell's share of one Engine publication. Graphics,
    /// presentation and animation cue publications stay in the runtime,
    /// whose renderer applies them.
    fn from_publication(publication: RuntimePublication) -> Option<Self> {
        let wire = match publication {
            RuntimePublication::Binding {
                runtime,
                next_input_sequence,
                input_claim,
                window_input,
            } => ProductHostRuntimeOutputWire::Binding {
                runtime: host_runtime_binding(runtime),
                next_input_sequence: CanonicalU64::new(next_input_sequence),
                input_claim,
                window_input: window_input.then_some(true),
            },
            RuntimePublication::CompleteBaseline { runtime, .. } => {
                ProductHostRuntimeOutputWire::CompleteBaseline {
                    runtime: host_runtime_binding(runtime),
                }
            }
            RuntimePublication::UiProjection(envelope) => {
                ProductHostRuntimeOutputWire::UiProjection { envelope }
            }
            RuntimePublication::Frame(_)
            | RuntimePublication::ViewComposition(_)
            | RuntimePublication::Presentation(_) => return None,
        };
        Some(Self { wire })
    }

    pub fn binding(runtime: ProductHostRuntimeBinding, next_input_sequence: CanonicalU64) -> Self {
        Self {
            wire: ProductHostRuntimeOutputWire::Binding {
                runtime,
                next_input_sequence,
                input_claim: None,
                window_input: None,
            },
        }
    }

    pub fn ui_projection(envelope: &runtime_ui::RuntimeUiProjectionEnvelope) -> Self {
        Self {
            wire: ProductHostRuntimeOutputWire::UiProjection {
                envelope: envelope.clone(),
            },
        }
    }

    pub fn runtime_readout(readout: ProductHostRuntimeReadout) -> Self {
        Self {
            wire: ProductHostRuntimeOutputWire::RuntimeReadout { readout },
        }
    }

    /// Publishes one scheduled input admission result through the ordered
    /// runtime output stream. The HTTP input route only acknowledges mailbox
    /// admission; this is the later runtime-owned receipt.
    pub fn runtime_input_result(result: ProductHostInputResult) -> Self {
        Self {
            wire: ProductHostRuntimeOutputWire::RuntimeInputResult { result },
        }
    }

    /// Marks the end of one complete current-binding projection. The host
    /// buffers its preceding binding-tagged facts and exposes them together;
    /// later facts for that binding are incremental.
    pub fn complete_baseline(runtime: ProductHostRuntimeBinding) -> Self {
        Self {
            wire: ProductHostRuntimeOutputWire::CompleteBaseline { runtime },
        }
    }

    pub const fn binding_marker(&self) -> Option<ProductHostRuntimeBinding> {
        match &self.wire {
            ProductHostRuntimeOutputWire::Binding { runtime, .. } => Some(*runtime),
            _ => None,
        }
    }

    pub const fn complete_baseline_marker(&self) -> Option<ProductHostRuntimeBinding> {
        match &self.wire {
            ProductHostRuntimeOutputWire::CompleteBaseline { runtime } => Some(*runtime),
            _ => None,
        }
    }
}

fn host_runtime_binding(binding: RuntimeInputBinding) -> ProductHostRuntimeBinding {
    ProductHostRuntimeBinding {
        instance_id: CanonicalU64::new(binding.instance_id().value()),
        generation: CanonicalU64::new(binding.generation().value()),
        control_revision: CanonicalU64::new(binding.control_revision().value()),
    }
}

/// One direct runtime receipt. The explicit owned output batch avoids a
/// separate server-side output mutation/callback path.
#[derive(Debug, Clone)]
pub struct ProductHostRuntimeReceipt<T> {
    receipt: crate::publication::RuntimeReceipt<T>,
}

impl<T> ProductHostRuntimeReceipt<T> {
    pub fn new(result: T, outputs: Vec<RuntimePublication>) -> Self {
        Self {
            receipt: crate::publication::RuntimeReceipt::new(result, outputs),
        }
    }

    pub fn result(&self) -> &T {
        self.receipt.result()
    }

    pub fn into_parts(self) -> (T, Vec<RuntimePublication>) {
        self.receipt.into_parts()
    }
}

/// A receipt's publications as the browser shell's outputs. Binding and
/// baseline pairing is checked once, where the host forms SSE batches.
pub(crate) fn wire_outputs(publications: Vec<RuntimePublication>) -> Vec<ProductHostRuntimeOutput> {
    publications
        .into_iter()
        .filter_map(ProductHostRuntimeOutput::from_publication)
        .collect()
}

/// Concrete runtime owner implemented by the native product.
///
/// The server serializes calls with one mutex. Implementors own lifecycle,
/// input, schedule, mutation, and projection authority. They return
/// exact output receipts, so this trait has no subscription/callback method.
pub trait ProductHostRuntime: Send + 'static {
    /// Re-reads the runtime's staged content after a development content edit
    /// without restarting the product. A runtime without reloadable content
    /// has nothing to do.
    fn reload_content(&mut self) -> Result<(), ProductHostRuntimeError> {
        Ok(())
    }

    /// Re-admits the named staged loose content files (content-root-relative)
    /// after a development edit, and tells the product on its next update. A
    /// runtime without reloadable content has nothing to do.
    fn reload_content_files(&mut self, _paths: &[String]) -> Result<(), ProductHostRuntimeError> {
        Ok(())
    }

    /// Takes the one completed update-callback attribution sample, if this
    /// runtime exposes it. The host copies it after the callback, outside its
    /// diagnostics read path; older runtimes remain source-compatible.
    fn take_update_attribution(&mut self) -> Option<ProductHostUpdateAttribution> {
        None
    }

    /// What an observation of the host's clock does with the runtime now.
    fn realtime_schedule_state(&self) -> ProductHostRuntimeScheduleState;

    /// What the runtime's outputs ask of it, whether or not time passes: a
    /// renderer whose graphics device was lost needs the scene again. Called
    /// before each look at the schedule.
    fn serve_outputs(&mut self) {}

    /// Returns the admitted realtime observation interval. A standard host
    /// must derive cadence from the runtime's own fixed-step configuration;
    /// it must not duplicate a product-specific hertz constant.
    fn realtime_schedule_interval(&self) -> std::time::Duration;

    /// How often the host should present between realtime observations, when
    /// the runtime has Engine-owned motion to show faster than its fixed
    /// steps (tweens on a faster display); `None` when there is none.
    fn presentation_interval(&self) -> Option<std::time::Duration> {
        None
    }

    /// Shows Engine-owned motion at `observed_time_ns` between realtime
    /// observations. It admits no step, delivers no input and never calls
    /// the product; the next observation accounts the time it showed.
    fn present_realtime(
        &mut self,
        _observed_time_ns: CanonicalU64,
    ) -> Result<
        Option<ProductHostRuntimeReceipt<ProductHostOperationResult>>,
        ProductHostRuntimeError,
    > {
        Ok(None)
    }

    /// Establishes one browser connection to the current runtime generation.
    /// A concrete runtime may start from `Created` or publish a fresh baseline
    /// for an already-active generation, but must not reset active product
    /// state merely because another browser attached.
    fn connect(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.lifecycle(ProductHostLifecycleOperation::Start)
    }

    fn lifecycle(
        &mut self,
        operation: ProductHostLifecycleOperation,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>;

    /// The standard host supplies the caller's observed control binding when
    /// it has one. Legacy runtime owners retain their existing lifecycle
    /// implementation; binding-aware owners can reject stale control actions
    /// without teaching the host any product/session policy.
    fn lifecycle_with_binding(
        &mut self,
        operation: ProductHostLifecycleOperation,
        _binding: Option<ProductHostRuntimeBinding>,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        self.lifecycle(operation)
    }

    /// Binding-aware runtimes use this narrow path for controller replacement
    /// and release. The default keeps older runtime owners source-compatible.
    fn control(
        &mut self,
        operation: ProductHostControlOperation,
        _binding: ProductHostRuntimeBinding,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_CONTROL_UNSUPPORTED",
            format!(
                "{} control is not supported by this runtime",
                operation.as_wire()
            ),
        ))
    }

    /// A harness claims input under a fresh binding, labelled `label`, until
    /// `control/release` or until `lease` passes without its input. The
    /// published binding carries the claim, so an attached page sends no
    /// input and shows who holds it.
    fn claim_control(
        &mut self,
        _binding: ProductHostRuntimeBinding,
        _label: String,
        _lease: std::time::Duration,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_CONTROL_UNSUPPORTED",
            "claim control is not supported by this runtime",
        ))
    }

    fn input(
        &mut self,
        batch: ProductHostInputBatch,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError>;

    /// The desktop window takes gameplay input from the page (`routed`) or
    /// gives it back, at a control fence: the published binding says which
    /// of them delivers it, so the page sends none while the window does. A
    /// window that reads no `controller` leaves the controller to the page.
    /// A harness's claim refuses the window.
    fn route_window_input(
        &mut self,
        _routed: bool,
        _controller: bool,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_WINDOW_INPUT_UNSUPPORTED",
            "this runtime takes no input from the desktop window",
        ))
    }

    /// Facts the desktop window observed while it holds gameplay input. The
    /// runtime stamps them with its binding and next sequence; once the
    /// window no longer holds input they are dropped.
    fn window_input(
        &mut self,
        _facts: Vec<RuntimeInputFact>,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostInputResult>, ProductHostRuntimeError> {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_WINDOW_INPUT_UNSUPPORTED",
            "this runtime takes no input from the desktop window",
        ))
    }

    /// Clears a host-mailbox overflow at the runtime binding fence. A
    /// binding-aware runtime can advance its control revision and publish a
    /// fresh baseline; older runtime implementations remain source-compatible
    /// and simply report that this recovery lane is unavailable.
    fn recover_input_overflow(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>
    {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_INPUT_RESYNC_UNSUPPORTED",
            "runtime does not expose host input-overflow recovery",
        ))
    }

    /// Executes one bounded product-owned generated debug command between
    /// normal runtime operations. A semantic command failure remains a typed
    /// result; ABI/callback failures are runtime errors.
    fn execute_debug(
        &mut self,
        _command: &str,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostDebugResult>, ProductHostRuntimeError> {
        Err(ProductHostRuntimeError::new_not_applied(
            "PRODUCT_HOST_DEBUG_UNSUPPORTED",
            "live debug commands are not supported by this runtime",
        ))
    }

    /// Returns generated product catalog descriptor data when this product
    /// exports it. Older products remain loadable and report unavailable.
    fn describe_debug(
        &mut self,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostDebugCatalog>, ProductHostRuntimeError> {
        Ok(ProductHostRuntimeReceipt::new(
            ProductHostDebugCatalog::unavailable(),
            Vec::new(),
        ))
    }

    fn advance_realtime(
        &mut self,
        observed_time_ns: CanonicalU64,
    ) -> Result<ProductHostRuntimeReceipt<ProductHostOperationResult>, ProductHostRuntimeError>;
}

#[cfg(test)]
mod tests {
    use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
    use serde_json::Value;

    use super::*;

    fn ui_value(value: Value) -> ProductHostRuntimeOutput {
        let binding = runtime_ui::RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(1),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(1),
        );
        ProductHostRuntimeOutput::ui_projection(&runtime_ui::RuntimeUiProjectionEnvelope::new(
            binding, 1, 1, "test", "test", value,
        ))
    }

    #[test]
    fn browser_attachment_report_uses_typed_baseline_facts() {
        let report: ProductHostBrowserDiagnosticsReport = serde_json::from_str(
            r#"{
                "hostState":"ready",
                "transportState":"open",
                "outputState":"open",
                "pageEvents":[],
                "attachment":{
                    "id":"attachment-2",
                    "replaces":"attachment-1",
                    "baseline":{
                        "runtime":{"instanceId":"7","generation":"3","controlRevision":"12"},
                        "nextInputSequence":"14"
                    }
                }
            }"#,
        )
        .unwrap();

        let encoded = serde_json::to_value(&report).unwrap();
        assert_eq!(encoded["attachment"]["id"], "attachment-2");
        assert_eq!(encoded["attachment"]["baseline"]["nextInputSequence"], "14");
    }

    #[test]
    fn runtime_faults_carry_their_source_disposition() {
        let result = |error| {
            serde_json::to_value(ProductHostOperationResult::rejected_runtime(
                ProductHostOperationKind::Start,
                error,
            ))
            .unwrap()
        };
        let ordinary = result(ProductHostRuntimeError::new_not_applied(
            "CSHARP_NEW_SOURCE_REJECTION",
            "source rejected this operation before admission",
        ));
        assert_eq!(ordinary["code"], "CSHARP_NEW_SOURCE_REJECTION");
        assert_eq!(ordinary["disposition"], "rejected-recoverable");
        assert!(ordinary.get("recovery").is_none());

        let unknown = result(ProductHostRuntimeError::new(
            "CSHARP_NEW_FAILURE",
            "unmapped runtime failure",
        ));
        assert_eq!(unknown["code"], "CSHARP_NEW_FAILURE");
        assert_eq!(unknown["disposition"], "terminal");
    }

    #[test]
    fn wire_decode_resync_receipt_preserves_rejected_counts() {
        for count in [0, 1, 2_000] {
            let result = ProductHostInputResult::wire_decode_resynchronized(count);
            assert!(!result.accepted);
            assert_eq!(result.code, "PRODUCT_HOST_INPUT_DECODE");
            assert_eq!(
                result.disposition,
                ProductHostFaultDisposition::ResyncRequired
            );
            assert_eq!(result.count, count);
            assert_eq!(result.accepted_count, 0);
            assert_eq!(result.dropped_count, count);
        }
    }

    #[test]
    fn runtime_output_wire_round_trips_without_a_wrapper() {
        let output = ui_value(serde_json::json!({
            "sequence": "7",
            "changed": true,
        }));
        let encoded = serde_json::to_vec(&output).unwrap();

        assert_eq!(
            serde_json::from_slice::<Value>(&encoded).unwrap()["kind"],
            "ui-projection"
        );
        assert_eq!(
            ProductHostRuntimeOutput::decode_json(&encoded).unwrap(),
            output
        );
    }

    #[test]
    fn only_the_shells_publications_reach_the_wire() {
        use crate::publication::RuntimePublication;
        use render_model::RenderFrameDiff;
        use runtime_input::RuntimeInputBinding;
        use runtime_ui::{RuntimeUiProjectionEnvelope, RuntimeUiRuntimeBinding};

        let binding = RuntimeInputBinding::new(
            RuntimeInstanceId::new(7),
            RuntimeGeneration::new(3),
            RuntimeControlRevision::new(5),
        );
        let baseline = ProductHostRuntimeOutput::from_publication(
            RuntimePublication::complete_baseline(binding),
        )
        .expect("a baseline end reaches the shell");
        assert_eq!(
            serde_json::to_value(baseline).unwrap(),
            serde_json::json!({
                "kind": "complete-baseline",
                "runtime": { "instanceId": "7", "generation": "3", "controlRevision": "5" },
            }),
        );

        let frame = RenderFrameDiff::from_ops(vec![render_model::RenderDiff::Destroy {
            handle: render_model::RenderHandle::new(17),
        }]);
        assert!(
            ProductHostRuntimeOutput::from_publication(RuntimePublication::Frame(frame)).is_none()
        );
        let envelope = RuntimeUiProjectionEnvelope::new(
            RuntimeUiRuntimeBinding::new(
                RuntimeInstanceId::new(7),
                RuntimeGeneration::new(3),
                RuntimeControlRevision::new(5),
            ),
            1,
            2,
            "hud",
            "fixture",
            serde_json::json!({ "visible": true }),
        );
        let canonical: Value = serde_json::from_slice(&envelope.encode_json().unwrap()).unwrap();
        let ui_wire =
            ProductHostRuntimeOutput::from_publication(RuntimePublication::UiProjection(envelope))
                .unwrap();
        let encoded = serde_json::to_vec(&ui_wire).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&encoded).unwrap()["envelope"],
            canonical
        );
        assert_eq!(
            ProductHostRuntimeOutput::decode_json(&encoded).unwrap(),
            ui_wire
        );
    }

    #[test]
    fn readouts_change_the_browser_view_only_on_lifecycle_facts() {
        let binding = ProductHostRuntimeBinding {
            instance_id: CanonicalU64::new(7),
            generation: CanonicalU64::new(1),
            control_revision: CanonicalU64::new(1),
        };
        let running = |steps: u64| {
            ProductHostRuntimeReadout::new(binding, ProductHostRuntimeState::Running)
                .with_counters(steps, 0, 0)
                .with_clock(3, Some(steps * 16_666_667))
        };
        assert!(!running(2).changes_browser_view(&running(1)));
        let paused = ProductHostRuntimeReadout {
            state: ProductHostRuntimeState::Paused,
            ..running(2)
        };
        assert!(paused.changes_browser_view(&running(1)));
        let rebound = ProductHostRuntimeReadout {
            runtime: ProductHostRuntimeBinding {
                control_revision: CanonicalU64::new(2),
                ..binding
            },
            ..running(2)
        };
        assert!(rebound.changes_browser_view(&running(1)));
    }
}
