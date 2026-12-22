//! How a service call is answered. `serve` is the one wrapper between a
//! service table's function and its bridge. A bridge keeps the backing of its
//! latest result, and this thread its latest refusal; the pointers they gave
//! out stay valid until the next result or refusal replaces them. Generated
//! callers copy them before returning to product code, so nothing is destroyed
//! explicitly.
use crate::{composition::ABI_OK, CsharpEngineServicesError};
use csharp_engine_abi::*;
use std::{any::Any, ffi::c_void};

/// Owner of the latest borrowed `Native*Result` a bridge returned.
#[derive(Default)]
pub(crate) struct BorrowedResult(Option<Box<dyn Any>>);

impl BorrowedResult {
    /// Keeps `backing` alive until the next `hold` on this bridge. Moving a
    /// backing does not move the heap buffers its result points into.
    pub(crate) fn hold<T: 'static>(&mut self, backing: T) {
        self.0 = Some(Box::new(backing));
    }
}

/// Why an operation was refused: one diagnostic or several.
#[derive(Default)]
pub(crate) struct Refusal(Vec<RefusalDiagnostic>);

pub(crate) struct RefusalDiagnostic {
    pub code: String,
    pub message: String,
    /// What the diagnostic is about; empty for the operation itself.
    pub source: String,
}

impl FromIterator<RefusalDiagnostic> for Refusal {
    fn from_iter<T: IntoIterator<Item = RefusalDiagnostic>>(diagnostics: T) -> Self {
        Self(diagnostics.into_iter().collect())
    }
}

impl From<CsharpEngineServicesError> for Refusal {
    fn from(error: CsharpEngineServicesError) -> Self {
        Self(vec![RefusalDiagnostic {
            code: error.code().to_owned(),
            message: error.detail().to_owned(),
            source: String::new(),
        }])
    }
}

thread_local! {
    /// The latest refusal on this thread, and the rows its receipt points at.
    static REFUSED: std::cell::RefCell<(Refusal, Vec<NativeEngineDiagnostic>)> =
        std::cell::RefCell::default();
}

/// Reports `refusal` through `receipt` and returns the refused ABI status. The
/// diagnostics stay valid until the next refusal on this thread; the generated
/// caller copies them before making another Engine call.
fn refuse(refusal: Refusal, receipt: *mut NativeOperationErrorReceipt) -> i32 {
    let borrowed = |value: &str| NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    };
    let rows = refusal
        .0
        .iter()
        .map(|diagnostic| NativeEngineDiagnostic {
            code: borrowed(&diagnostic.code),
            message: borrowed(&diagnostic.message),
            source: borrowed(&diagnostic.source),
        })
        .collect::<Vec<_>>();
    if !receipt.is_null() {
        // SAFETY: `serve`'s caller passes a writable receipt.
        unsafe {
            *receipt = NativeOperationErrorReceipt {
                diagnostics: rows.as_ptr(),
                diagnostics_len: rows.len(),
            };
        }
    }
    // Moving the refusal and its rows leaves the heap buffers in place.
    REFUSED.set((refusal, rows));
    0
}

/// Answers one call through a service table: runs `operation` on the bridge
/// the table's `context` points at, writes its value to `output` and reports
/// its refusal through `receipt`. A call without an output passes `&mut ()`.
///
/// # Safety
/// `context` is a live `Bridge` no one else borrows, and `output` is writable.
/// `receipt` is writable, or null where a refusal's reason is not wanted. The
/// generated caller passes its own table's context and the addresses of its
/// locals, so a pointer a wrapper receives is never null.
pub(crate) unsafe fn serve<Bridge, Output, Error: Into<Refusal>>(
    context: *mut c_void,
    output: *mut Output,
    receipt: *mut NativeOperationErrorReceipt,
    operation: impl FnOnce(&mut Bridge) -> Result<Output, Error>,
) -> i32 {
    match operation(&mut *context.cast::<Bridge>()) {
        Ok(value) => {
            *output = value;
            ABI_OK
        }
        Err(error) => refuse(error.into(), receipt),
    }
}

#[cfg(test)]
pub(crate) const fn empty_receipt() -> NativeOperationErrorReceipt {
    NativeOperationErrorReceipt {
        diagnostics: std::ptr::null(),
        diagnostics_len: 0,
    }
}

/// Copies the diagnostic codes a receipt borrows, as the generated caller does.
#[cfg(test)]
pub(crate) fn receipt_codes(receipt: &NativeOperationErrorReceipt) -> Vec<String> {
    if receipt.diagnostics_len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(receipt.diagnostics, receipt.diagnostics_len) }
        .iter()
        .map(|value| {
            let bytes = unsafe { std::slice::from_raw_parts(value.code.bytes, value.code.len) };
            String::from_utf8(bytes.to_vec()).expect("diagnostic code is UTF-8")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_answers_or_says_why_until_the_next_refusal() {
        let mut bridge = 2_u32;
        let context = (&mut bridge as *mut u32).cast();
        let mut output = 0;
        let mut receipt = empty_receipt();
        let mut call = |receipt: &mut _, answer: Result<u32, &'static str>| unsafe {
            serve(context, &mut output, receipt, |bridge: &mut u32| {
                *bridge += 1;
                answer
                    .map(|value| value * *bridge)
                    .map_err(|code| CsharpEngineServicesError::new(code, "why"))
            })
        };
        assert_eq!(call(&mut receipt, Ok(5)), ABI_OK);
        assert_eq!(receipt.diagnostics_len, 0);
        assert_eq!(call(&mut receipt, Err("FIRST")), 0);
        assert_eq!(receipt_codes(&receipt), ["FIRST"]);
        assert_eq!(call(&mut receipt, Err("SECOND")), 0);
        assert_eq!(receipt_codes(&receipt), ["SECOND"]);
        // A caller that wants no reason passes none.
        let unwanted = unsafe {
            serve(context, &mut (), std::ptr::null_mut(), |_: &mut u32| {
                Err(CsharpEngineServicesError::new("THIRD", "why"))
            })
        };
        assert_eq!(unwanted, 0);
        assert_eq!((output, bridge), (15, 5));
    }
}
