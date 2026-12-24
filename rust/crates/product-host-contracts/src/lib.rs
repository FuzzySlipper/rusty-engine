//! What a product's runtime and its host say to each other, on every host.
//!
//! The runtime trait and the operations a host asks of it, their receipts and
//! publications, the input, time and debug vocabulary, the runtime's log, and
//! what one observation of a host's clock does ([`observe_and_publish`]). The
//! desktop's HTTP server (`product-host`) and the browser's host
//! (`web/host`) both drive a runtime through these; neither is needed to
//! build the other.

#![forbid(unsafe_code)]

use std::sync::Arc;

mod engine_debug;
mod error;
mod log;
mod model;
mod presentation;
mod publication;
mod scheduler;
mod session;

pub use engine_debug::{
    ProductHostAmbientOcclusionPath, ProductHostAmbientOcclusionStatistics, ProductHostCameraPose,
    ProductHostComputeLimits, ProductHostDecalStatistics, ProductHostDistanceFieldStatistics,
    ProductHostDrawingMode, ProductHostDrawnFrame, ProductHostGarmentStatistics,
    ProductHostGpuCullingStatistics, ProductHostGpuPass, ProductHostGpuStatistics,
    ProductHostGroundMarksStatistics, ProductHostImpostorStatistics,
    ProductHostIndirectLightStatistics, ProductHostLightClusterStatistics,
    ProductHostOcclusionStatistics, ProductHostOceanStatistics, ProductHostPartsRigGridStatistics,
    ProductHostPowderSmokeStatistics, ProductHostPresentedFrame, ProductHostRenderOutput,
    ProductHostRendererInspection, ProductHostRendererSettings, ProductHostRendererStatistics,
    ProductHostRendererStatus, ProductHostRendererWidget, ProductHostScatterSelectionStatistics,
    ProductHostScatterStatistics, ProductHostShadowMapCopies, ProductHostShadowReader,
    ProductHostShadowStatistics, ProductHostSnowStatistics, ProductHostStreamMedians,
    ProductHostStreamStatistics, ProductHostTerrainPageStatistics,
    ProductHostTerrainShadowStatistics, ProductHostTimeAnswer, ProductHostTimeMode,
    ProductHostTimedStep, ProductHostUiRepaints, ProductHostUpscaleStatistics,
    ProductHostVoxelVolumeStatistics, ProductHostWeatherMapStatistics,
    ProductHostWetnessStatistics, ProductHostWindowMedians, ProductHostWindowStatistics,
};
pub use error::{ProductHostError, ProductHostRuntimeError};
pub use log::{
    ProductHostLog, ProductHostLogBatch, ProductHostLogConfig, ProductHostLogDisposition,
    ProductHostLogEvent, ProductHostLogSeverity, ProductHostLogSnapshot, ProductHostLogWriterState,
};
pub use model::{
    is_desktop_debug_command, runtime_fault_disposition, CanonicalU64,
    ProductHostBrowserAttachment, ProductHostBrowserAttachmentBaseline,
    ProductHostBrowserConnectionState, ProductHostBrowserDiagnosticsReport,
    ProductHostBrowserDiagnosticsResult, ProductHostBrowserHostState,
    ProductHostBrowserPageDiagnostic, ProductHostBrowserPageDiagnosticKind,
    ProductHostBrowserTerminalDiagnostic, ProductHostControlOperation, ProductHostDebugCatalog,
    ProductHostDebugCommandDescriptor, ProductHostDebugCommandParameterDescriptor,
    ProductHostDebugResult, ProductHostFaultDisposition, ProductHostInputBatch,
    ProductHostInputResult, ProductHostLifecycleOperation, ProductHostOperationKind,
    ProductHostOperationResult, ProductHostQueuedInput, ProductHostRuntime,
    ProductHostRuntimeBinding, ProductHostRuntimeFault, ProductHostRuntimeOutput,
    ProductHostRuntimeOutputWire, ProductHostRuntimeReadout, ProductHostRuntimeReceipt,
    ProductHostRuntimeScheduleState, ProductHostRuntimeState, ProductHostTelemetrySnapshot,
    ProductHostUpdateAttribution, ProductHostUpdateAttributionSnapshot,
};
pub use presentation::{
    ProductHostPresentation, ProductHostPresentationLayout, ProductHostPresentationReport,
    ProductHostViewportAnchorReport,
};
pub use publication::{RuntimePublication, RuntimeReceipt};
pub use scheduler::{
    execute_debug_after_input, execute_debug_with_input_and_publish, input_page_outputs,
    observe_and_publish, operation_page_outputs, ProductHostDebugAfterInput,
    ProductHostObservation,
};
pub use session::{runtime_poisoned, ProductHostOperationOwner, RuntimeSession};

/// The content type and bytes of the image or font the runtime granted its
/// product UI under an ID, if any.
pub type ProductHostUiFiles = Arc<dyn Fn(u64) -> Option<(&'static str, Arc<[u8]>)> + Send + Sync>;
