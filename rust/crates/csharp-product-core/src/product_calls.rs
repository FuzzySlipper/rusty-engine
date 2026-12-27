use super::*;

pub(crate) const ABI_OK: i32 = 1;

/// `WorkKind.GaveUp` of the SDK, with the kind of work it did not get.
const GAVE_UP: u32 = 5;

/// `NativeProductCreateArgs::take_in_work` of a recorded or replayed session.
pub(crate) unsafe extern "C" fn take_in_work(kind: u32, finished: u64) -> u64 {
    let door = |kind| match kind {
        1 => "job",
        2 => "sampled tile",
        3 => "sampled vegetation",
        6 => "made voxel chunks",
        _ => "processors",
    };
    if kind == GAVE_UP {
        runtime_replay::gave_up(door(finished));
        return 0;
    }
    runtime_replay::take_in(door(u64::from(kind)), finished)
}

pub(crate) fn call_create(
    api: &LoadedProductApi,
    args: &NativeProductCreateArgs,
    handle: &mut *mut c_void,
) -> Result<(), CsharpProductRuntimeError> {
    let mut native_error = NativeProductCallError::default();
    // SAFETY: fixed ABI pointers are valid for the duration of this call.
    let status = unsafe { (api.create)(args, handle, &mut native_error) };
    // A successful create's diagnostic, if any, is released unread.
    let diagnostic_result = if status == ABI_OK {
        Ok(None)
    } else {
        copy_product_call_error(native_error)
    };
    // SAFETY: the generated product owns every buffer in the result and the
    // matching release is required for every invocation, including a failed
    // create with no product handle.
    unsafe { (api.release_call_error)(ptr::null_mut(), &native_error) };
    if let Some(diagnostic) = diagnostic_result? {
        return Err(diagnostic);
    }
    checked_status(status, "create")
}

/// A generated C# callback can return before Rust's staged Engine services are
/// taken. Prefer the concrete service failure captured by those bridges, then
/// fall back to the product callback diagnostic when the callback failed for a
/// reason unrelated to an Engine service call. Taking the staged value here
/// is only an inspection/rollback step; callers still discard the transaction.
pub(crate) fn call_action(
    api: &LoadedProductApi,
    action: NativeProductAction,
    handle: *mut c_void,
    operation: ProductHostOperationKind,
) -> Result<(), CsharpProductRuntimeError> {
    // SAFETY: `handle` is retained by the runtime.
    let status = unsafe { action(handle) };
    if status == ABI_OK {
        return Ok(());
    }
    let fallback = checked_status(status, operation_name(operation))
        .expect_err("non-success action status has a fallback error");
    Err(read_product_call_error(api, handle).unwrap_or(fallback))
}

pub(crate) fn call_update(
    api: &LoadedProductApi,
    handle: *mut c_void,
    args: NativeProductUpdateArgs,
) -> Result<NativeProductUpdateResult, CsharpProductRuntimeError> {
    let mut result = NativeProductUpdateResult::None;
    // SAFETY: event label pointers borrow local strings that remain alive for
    // the call; the C# product is required to copy anything it retains.
    let status = unsafe { (api.update)(handle, &args, &mut result) };
    if status != ABI_OK {
        let fallback = checked_status(status, "update")
            .expect_err("non-success update status has a fallback error");
        return Err(read_product_call_error(api, handle).unwrap_or(fallback));
    }
    Ok(result)
}

fn read_product_call_error(
    api: &LoadedProductApi,
    handle: *mut c_void,
) -> Option<CsharpProductRuntimeError> {
    let (read, release) = (api.read_call_error, api.release_call_error);
    let mut native_error = NativeProductCallError::default();
    // SAFETY: the product handle remains live for this immediate read and the
    // generated callback writes only the supplied result storage.
    let status = unsafe { read(handle, &mut native_error) };
    let copied = if status == ABI_OK {
        copy_product_call_error(native_error)
    } else {
        Err(CsharpProductRuntimeError::new(
            "CSHARP_PRODUCT_CALL",
            format!("product callback error readout returned status {status}"),
        ))
    };
    // SAFETY: the product owns each result buffer and its matching release is
    // required even when the readout or its UTF-8 conversion failed.
    unsafe { release(handle, &native_error) };
    copied.ok().flatten()
}

fn native_product_call_error_is_empty(error: NativeProductCallError) -> bool {
    error.status == 0
        && error.service.len == 0
        && error.operation.len == 0
        && error.message.len == 0
}

fn copy_product_call_error(
    native: NativeProductCallError,
) -> Result<Option<CsharpProductRuntimeError>, CsharpProductRuntimeError> {
    if native_product_call_error_is_empty(native) {
        return Ok(None);
    }
    let service = copy_product_error_text(native.service, "service")?;
    let operation = copy_product_error_text(native.operation, "operation")?;
    let message = copy_product_error_text(native.message, "message")?;
    let context = match (service.is_empty(), operation.is_empty()) {
        (false, false) => format!("{service}.{operation} returned status {}", native.status),
        (false, true) => format!("{service} returned status {}", native.status),
        (true, false) => format!("{operation} returned status {}", native.status),
        (true, true) => format!("product callback returned status {}", native.status),
    };
    let detail = if message.is_empty() {
        context
    } else {
        format!("{context}: {message}")
    };
    Ok(Some(CsharpProductRuntimeError::new(
        "CSHARP_PRODUCT_CALL",
        detail,
    )))
}

fn copy_product_error_text(
    value: NativeUtf8Slice,
    field: &str,
) -> Result<String, CsharpProductRuntimeError> {
    if value.len != 0 && value.bytes.is_null() {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_PRODUCT_DIAGNOSTIC_POINTER",
            format!("product callback {field} has length without bytes"),
        ));
    }
    // SAFETY: the product release callback keeps the returned bytes alive until
    // after this copy. A damaged encoding must not discard the product's error.
    let bytes = if value.len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(value.bytes, value.len) }
    };
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

pub(crate) fn call_debug(
    execute: NativeProductExecuteDebug,
    release: NativeProductReleaseDebugResult,
    handle: *mut c_void,
    command: &str,
) -> Result<ProductHostDebugResult, CsharpProductRuntimeError> {
    let input = native_utf8(command);
    let mut native = NativeProductDebugResult::default();
    // SAFETY: `input` borrows `command` for this immediate call; `native` is
    // writable for the exact callback. The generated product must not retain
    // either borrowed input pointer.
    let status = unsafe { execute(handle, &input, &mut native) };
    // The callback owns any initialized result fields even when it reports an
    // ABI failure. Release unconditionally before converting the status so a
    // failed callback cannot strand a managed allocation.
    let copied = if status == ABI_OK {
        copy_debug_result(native)
    } else {
        match checked_status(status, "execute_debug") {
            Err(error) => Err(error),
            Ok(()) => unreachable!("only non-success debug callback statuses reach this branch"),
        }
    };
    // SAFETY: this exact generated release callback owns the returned result
    // allocation. It is called once for every callback invocation, including
    // zero/default results and non-success statuses.
    unsafe { release(handle, &native) };
    copied
}

pub(crate) fn call_describe_debug(
    describe: NativeProductDescribeDebug,
    release: NativeProductReleaseDebugResult,
    handle: *mut c_void,
) -> Result<ProductHostDebugResult, CsharpProductRuntimeError> {
    let mut native = NativeProductDebugResult::default();
    // SAFETY: `native` is writable for this exact callback. Returned product
    // memory is copied before the matching release below.
    let status = unsafe { describe(handle, &mut native) };
    let copied = if status == ABI_OK {
        copy_debug_result(native)
    } else {
        match checked_status(status, "describe_debug") {
            Err(error) => Err(error),
            Ok(()) => {
                unreachable!("only non-success descriptor callback statuses reach this branch")
            }
        }
    };
    // SAFETY: the same generated result-release function owns descriptor
    // result allocations, including a result initialized before ABI failure.
    unsafe { release(handle, &native) };
    let result = copied?;
    if !result.succeeded() {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_DEBUG_DESCRIBE",
            "generated debug descriptor callback reported semantic failure",
        ));
    }
    Ok(result)
}

pub(crate) fn copy_debug_result(
    native: NativeProductDebugResult,
) -> Result<ProductHostDebugResult, CsharpProductRuntimeError> {
    let succeeded = native.succeeded != 0;
    if native.message.len != 0 && native.message.bytes.is_null() {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_DEBUG_RESULT_POINTER",
            "generated debug callback returned a null message with nonzero length",
        ));
    }
    // SAFETY: the generated callback guarantees this product-owned allocation
    // remains live until its matching release callback below. The length is
    // bounded before the slice is formed.
    let bytes = if native.message.len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(native.message.bytes, native.message.len) }
    };
    let message = std::str::from_utf8(bytes).map_err(|error| {
        CsharpProductRuntimeError::new(
            "CSHARP_DEBUG_RESULT_UTF8",
            format!("generated debug callback returned invalid UTF-8: {error}"),
        )
    })?;
    Ok(ProductHostDebugResult::new(succeeded, message.to_owned()))
}

pub(crate) fn call_paused_intents(
    api: &LoadedProductApi,
    handle: *mut c_void,
    events: &[NativeInputEvent],
) -> Result<(), CsharpProductRuntimeError> {
    // SAFETY: each event borrows owned storage that outlives this call; the
    // C# product copies anything it retains.
    let status = unsafe { (api.paused_intents)(handle, events.as_ptr(), events.len()) };
    if let Err(fallback) = checked_status(status, "paused_intents") {
        return Err(read_product_call_error(api, handle).unwrap_or(fallback));
    }
    Ok(())
}

pub(crate) fn observe_product_runtime(
    api: &LoadedProductApi,
    handle: *mut c_void,
    readout: RuntimeLifecycleReadout,
) {
    let facts = NativeProductRuntimeFacts {
        lifecycle_state: native_lifecycle_state(readout.state()),
        instance_id: readout.instance_id().value(),
        generation: readout.generation().value(),
        control_revision: readout.control_revision().value(),
    };
    // SAFETY: the generated observer borrows `facts` for this call only and
    // copies it into managed state. The product handle stays live until Drop.
    unsafe { (api.observe_runtime)(handle, &facts) };
}

fn native_utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_bytes().as_ptr(),
        len: value.len(),
    }
}

pub(crate) fn checked_status(
    status: i32,
    operation: &str,
) -> Result<(), CsharpProductRuntimeError> {
    if status != ABI_OK {
        return Err(CsharpProductRuntimeError::new(
            "CSHARP_PRODUCT_CALL",
            format!("C# product {operation} returned status {status}"),
        ));
    }
    Ok(())
}

/// One bounded line for a faulted product call: the operation, the error
/// code and the first line of its detail. A product exception's first line is
/// the SDK's summary of its type, message and first product frame.
pub(crate) fn fault_line(operation: &str, failure: &CsharpProductRuntimeError) -> String {
    const MAXIMUM_DETAIL_CHARS: usize = 800;
    let first = failure.detail().lines().next().unwrap_or_default();
    let mut detail: String = first.chars().take(MAXIMUM_DETAIL_CHARS).collect();
    if detail.len() < first.len() {
        detail.push_str("...");
    }
    format!(
        "rusty: product {operation} faulted: {}: {detail}",
        failure.code()
    )
}

pub(crate) fn operation_name(operation: ProductHostOperationKind) -> &'static str {
    match operation {
        ProductHostOperationKind::Connect => "attach",
        ProductHostOperationKind::Start => "start",
        ProductHostOperationKind::Pause => "pause",
        ProductHostOperationKind::Resume => "resume",
        ProductHostOperationKind::Restart => "restart",
        ProductHostOperationKind::Shutdown => "shutdown",
        _ => "operation",
    }
}
