#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVec2 {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct NativeVec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeQuat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeTransform {
    pub translation: NativeVec3,
    pub rotation: NativeQuat,
    pub scale: NativeVec3,
}

/// Borrowed bytes valid only for the direct service call accepting them.
/// Rust copies these bytes before retaining or committing them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeByteSlice {
    pub bytes: *const u8,
    pub len: usize,
}

/// Borrowed Engine-owned bytes, valid until the next call on the returning
/// service. Generated C# copies them before returning; neither the pointer nor
/// its bytes reach public managed values.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeByteResult {
    pub bytes: *const u8,
    pub len: usize,
}

/// One diagnostic from a refused Engine operation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeEngineDiagnostic {
    pub code: crate::NativeUtf8Slice,
    pub message: crate::NativeUtf8Slice,
    /// Optional owner correlation. Empty when the service has no useful source.
    pub source: crate::NativeUtf8Slice,
}

/// The trailing out receipt of a refused operation. `diagnostics` points into
/// one receipt the calling thread keeps for every service, and stays valid
/// until the next refusal of any service on that thread: copy it before
/// another service call, as the generated caller does before throwing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeOperationErrorReceipt {
    pub diagnostics: *const NativeEngineDiagnostic,
    pub diagnostics_len: usize,
}

/// Product-owned writable storage borrowed only for the direct service call.
/// Existing persistence consumers use this legacy immediate-copy request; new
/// Engine-owned byte output uses [`NativeByteResult`] instead.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeWritableByteSlice {
    pub bytes: *mut u8,
    pub len: usize,
}
