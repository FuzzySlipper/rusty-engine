use std::{collections::BTreeSet, ffi::c_void, sync::Arc};

use crate::operation_diagnostics::serve;
use csharp_engine_abi::{
    NativeByteResult, NativeDiagnosticsApi, NativeDiagnosticsDisposition,
    NativeDiagnosticsPublishRequest, NativeDiagnosticsSeverity, NativeOperationErrorReceipt,
};
use runtime_diagnostics::{
    RuntimeDiagnosticDisposition, RuntimeDiagnosticEvent, RuntimeDiagnosticSeverity,
    RuntimeDiagnosticsSink,
};

use crate::CsharpEngineServicesError;

pub(crate) struct RuntimeDiagnosticsBridge {
    sink: RuntimeDiagnosticsSink,
    renderer_json: Option<Arc<[u8]>>,
    borrowed: crate::operation_diagnostics::BorrowedResult,
}

/// Product-owned cosmetic admission can legitimately meet an Engine bound.
/// Keep the corresponding real diagnostic useful without allowing a retrying
/// product loop to flood the same bounded sink.
pub(crate) fn publish_recoverable_once(
    sink: &RuntimeDiagnosticsSink,
    reported_codes: &mut BTreeSet<&'static str>,
    source: &'static str,
    code: &'static str,
    message: &'static str,
) {
    if !reported_codes.insert(code) {
        return;
    }
    let event = RuntimeDiagnosticEvent::new(
        RuntimeDiagnosticSeverity::Warning,
        RuntimeDiagnosticDisposition::RejectedRecoverable,
        source,
        code,
        message,
    );
    // Recoverable product feedback must not become a callback fault merely
    // because diagnostics persistence has become unavailable.
    let _ = sink.publish(event);
}

/// What admission perceived about trusted content and goes on past: a body
/// that disagrees with its kind, a rig that does not match. Runtime content
/// is trusted, so it is reported, not refused; a wrong body fails where it
/// is decoded.
pub(crate) struct AdmissionWarning {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

/// Publishes one admission warning to the runtime diagnostics, which the
/// session log and playtest warning capture read. Every service that warns
/// of what it admits goes through here.
pub(crate) fn warn_on_admission(
    diagnostics: Option<&RuntimeDiagnosticsSink>,
    code: &'static str,
    message: String,
) {
    if let Some(sink) = diagnostics {
        // A warning must not fail the admission it describes.
        let _ = sink.publish(RuntimeDiagnosticEvent::new(
            RuntimeDiagnosticSeverity::Warning,
            RuntimeDiagnosticDisposition::Accepted,
            "content",
            code,
            message,
        ));
    }
}

/// What a service perceived about a trusted product request and went on
/// past: a value outside the range it documents, which it uses as given or
/// clamps as it would anyway. Each code is warned once for the session,
/// since a product sends the same request every update and a warning is a
/// flushed write.
#[derive(Default)]
pub(crate) struct RequestWarnings {
    sink: Option<RuntimeDiagnosticsSink>,
    warned: BTreeSet<&'static str>,
    /// What `warn_for` and `warn_for_part` warned of, by code, the handle it
    /// was about and which part of it (0 for the whole).
    warned_for: BTreeSet<(&'static str, u64, u32)>,
}

impl RequestWarnings {
    pub(crate) fn bind(&mut self, sink: RuntimeDiagnosticsSink) {
        self.sink = Some(sink);
    }

    pub(crate) fn warn(&mut self, code: &'static str, message: impl FnOnce() -> String) {
        if self.warned.insert(code) {
            warn_on_admission(self.sink.as_ref(), code, message());
        }
    }

    /// Warns of `code` about one handle, once for the session per handle.
    pub(crate) fn warn_for(
        &mut self,
        code: &'static str,
        handle: u64,
        message: impl FnOnce() -> String,
    ) {
        self.warn_for_part(code, handle, 0, message);
    }

    /// Warns of `code` about one numbered part of a handle, once for the
    /// session per handle and part.
    pub(crate) fn warn_for_part(
        &mut self,
        code: &'static str,
        handle: u64,
        part: u32,
        message: impl FnOnce() -> String,
    ) {
        if self.warned_for.insert((code, handle, part)) {
            warn_on_admission(self.sink.as_ref(), code, message());
        }
    }
}

impl RuntimeDiagnosticsBridge {
    pub(crate) fn new(sink: RuntimeDiagnosticsSink) -> Self {
        Self {
            renderer_json: None,
            borrowed: Default::default(),
            sink,
        }
    }

    fn publish(
        &self,
        request: &NativeDiagnosticsPublishRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let source = unsafe {
            crate::composition::borrowed_utf8(
                request.source.bytes,
                request.source.len,
                "diagnostics source",
            )
        }?;
        let code = unsafe {
            crate::composition::borrowed_utf8(
                request.code.bytes,
                request.code.len,
                "diagnostics code",
            )
        }?;
        let message = unsafe {
            crate::composition::borrowed_utf8(
                request.message.bytes,
                request.message.len,
                "diagnostics message",
            )
        }?;
        let severity = match request.severity {
            NativeDiagnosticsSeverity::Debug => RuntimeDiagnosticSeverity::Debug,
            NativeDiagnosticsSeverity::Info => RuntimeDiagnosticSeverity::Info,
            NativeDiagnosticsSeverity::Warning => RuntimeDiagnosticSeverity::Warning,
            NativeDiagnosticsSeverity::Error => RuntimeDiagnosticSeverity::Error,
        };
        let disposition = match request.disposition {
            NativeDiagnosticsDisposition::Accepted => RuntimeDiagnosticDisposition::Accepted,
            NativeDiagnosticsDisposition::RejectedRecoverable => {
                RuntimeDiagnosticDisposition::RejectedRecoverable
            }
            NativeDiagnosticsDisposition::Degraded => RuntimeDiagnosticDisposition::Degraded,
            NativeDiagnosticsDisposition::ResyncRequired => {
                RuntimeDiagnosticDisposition::ResyncRequired
            }
            NativeDiagnosticsDisposition::Terminal => RuntimeDiagnosticDisposition::Terminal,
        };
        let event = RuntimeDiagnosticEvent::new(severity, disposition, source, code, message);
        let correlation = unsafe {
            crate::composition::borrowed_utf8(
                request.correlation.bytes,
                request.correlation.len,
                "diagnostics correlation",
            )
        }?;
        let event = if correlation.is_empty() {
            event
        } else {
            event.with_correlation(correlation)
        };
        self.sink.publish(event).map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_DIAGNOSTICS_PUBLISH", error.to_string())
        })
    }
}

impl RuntimeDiagnosticsBridge {
    pub(crate) fn ingest_renderer(
        &mut self,
        snapshot: &serde_json::Value,
    ) -> Result<(), serde_json::Error> {
        self.renderer_json = Some(Arc::from(serde_json::to_vec(snapshot)?));
        Ok(())
    }

    pub(crate) fn renderer_json(&self) -> Option<&str> {
        self.renderer_json
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
    }
}

pub(crate) fn api(bridge: &mut RuntimeDiagnosticsBridge) -> NativeDiagnosticsApi {
    NativeDiagnosticsApi {
        context: (bridge as *mut RuntimeDiagnosticsBridge).cast(),
        read_renderer,
        publish,
    }
}

unsafe extern "C" fn publish(
    context: *mut c_void,
    request: *const NativeDiagnosticsPublishRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeDiagnosticsBridge| bridge.publish(&*request),
    )
}

unsafe extern "C" fn read_renderer(
    context: *mut c_void,
    readout: *mut NativeByteResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeDiagnosticsBridge| {
            let live = bridge.renderer_json().map(str::to_owned);
            let snapshot = if runtime_replay::is_held() {
                runtime_replay::value("renderer statistics", live)
                    .map(|snapshot| Arc::from(snapshot.into_bytes()))
            } else {
                bridge.renderer_json.clone()
            };
            let snapshot: Arc<[u8]> = snapshot.ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_DIAGNOSTICS_RENDERER",
                    "the renderer has reported no diagnostics yet",
                )
            })?;
            let result = NativeByteResult {
                bytes: snapshot.as_ptr(),
                len: snapshot.len(),
            };
            bridge.borrowed.hold(snapshot);
            Ok::<_, CsharpEngineServicesError>(result)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::ABI_OK;

    #[test]
    fn renderer_snapshot_is_borrowed_until_the_next_call() {
        let mut bridge =
            RuntimeDiagnosticsBridge::new(RuntimeDiagnosticsSink::new(Default::default()).unwrap());
        bridge
            .ingest_renderer(&serde_json::json!({"schemaVersion": 1, "renderer": "accelerated"}))
            .unwrap();
        let api = api(&mut bridge);
        let mut result = NativeByteResult {
            bytes: std::ptr::null(),
            len: 0,
        };
        assert_eq!(
            unsafe { (api.read_renderer)(api.context, &mut result, std::ptr::null_mut()) },
            ABI_OK
        );
        let bytes = unsafe { std::slice::from_raw_parts(result.bytes, result.len) };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["renderer"],
            "accelerated"
        );
    }

    #[test]
    fn publish_copies_the_whole_csharp_diagnostic_into_the_engine_sink() {
        let sink = RuntimeDiagnosticsSink::new(Default::default()).unwrap();
        let mut bridge = RuntimeDiagnosticsBridge::new(sink.clone());
        let api = api(&mut bridge);
        let source = b"product";
        let code = b"PRODUCT_NOTICE";
        // A managed stack trace: many kilobytes over many lines.
        let stack = "System.InvalidOperationException: broken\n".to_owned()
            + &"   at Product.Deep.Frame() in Game.cs:line 42\n".repeat(200);
        let message = stack.as_bytes();
        let correlation = b"update 7";
        let request = NativeDiagnosticsPublishRequest {
            severity: NativeDiagnosticsSeverity::Warning,
            disposition: NativeDiagnosticsDisposition::Degraded,
            source: csharp_engine_abi::NativeUtf8Slice {
                bytes: source.as_ptr(),
                len: source.len(),
            },
            code: csharp_engine_abi::NativeUtf8Slice {
                bytes: code.as_ptr(),
                len: code.len(),
            },
            message: csharp_engine_abi::NativeUtf8Slice {
                bytes: message.as_ptr(),
                len: message.len(),
            },
            correlation: csharp_engine_abi::NativeUtf8Slice {
                bytes: correlation.as_ptr(),
                len: correlation.len(),
            },
        };
        assert_eq!(
            unsafe { (api.publish)(api.context, &request, std::ptr::null_mut()) },
            ABI_OK
        );
        let snapshot = sink.snapshot();
        assert_eq!(snapshot.warning_count, 1);
        assert_eq!(snapshot.events[0].code(), "PRODUCT_NOTICE");
        assert_eq!(snapshot.events[0].message(), stack);
        assert_eq!(snapshot.events[0].correlation(), Some("update 7"));

        let invalid = NativeDiagnosticsPublishRequest {
            message: csharp_engine_abi::NativeUtf8Slice {
                bytes: b"\xff".as_ptr(),
                len: 1,
            },
            ..request
        };
        assert_eq!(
            unsafe { (api.publish)(api.context, &invalid, std::ptr::null_mut()) },
            0
        );
        assert_eq!(sink.snapshot().events.len(), 1);
    }
}
