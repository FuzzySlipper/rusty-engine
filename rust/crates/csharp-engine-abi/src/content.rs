//! Retained references to immutable product content already admitted by Engine.
//!
//! This family deliberately exposes neither filesystem access nor a product
//! loader. A reference names one entry in the host-admitted immutable catalog;
//! its path and SHA-256 identity can be persisted by product code and resolved
//! exactly in a later runtime.

use crate::{NativeByteResult, NativeByteSlice, NativeUtf8Slice};
use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeContentReferenceHandle {
    pub value: u64,
}

/// SHA-256 digest represented as the four big-endian u64 words of its
/// canonical hexadecimal form. It is a fixed C ABI value, not borrowed text.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeContentSha256 {
    pub word0: u64,
    pub word1: u64,
    pub word2: u64,
    pub word3: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentOpenRequest {
    /// Exact normalized path from the host-admitted product content catalog.
    pub path: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentResolveRequest {
    /// Product-persistable content identity. Both fields must match one
    /// admitted immutable catalog entry exactly.
    pub path: NativeUtf8Slice,
    pub sha256: NativeContentSha256,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentReadBytesRequest {
    pub reference: NativeContentReferenceHandle,
    pub offset: u64,
    /// Bounded by the Content service. Zero reads an empty range.
    pub max_bytes: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentReferenceInfo {
    pub path: NativeUtf8Slice,
    /// False for bytes the product supplied (`admit_reference`): nothing
    /// stated a digest for them, and `sha256` is zero.
    pub has_sha256: bool,
    pub sha256: NativeContentSha256,
    pub byte_length: u64,
}

/// A loose content file the Engine re-admitted (`rusty dev` live content):
/// its content-root-relative path and new length. Opening it reads the new
/// bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentChange {
    pub path: NativeUtf8Slice,
    pub byte_length: u64,
}

/// Exact immutable reference identity, borrowed until the next Content call
/// and copied by generated bindings before they return.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentReferenceInfoResult {
    pub references: *const NativeContentReferenceInfo,
    pub references_len: usize,
}

pub type NativeOpenContentReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentOpenRequest,
    *mut NativeContentReferenceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeResolveContentReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentResolveRequest,
    *mut NativeContentReferenceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyContentReference = unsafe extern "C" fn(
    *mut c_void,
    NativeContentReferenceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadContentReferenceInfo = unsafe extern "C" fn(
    *mut c_void,
    NativeContentReferenceHandle,
    *mut NativeContentReferenceInfoResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadContentBytes = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentReadBytesRequest,
    *mut NativeByteResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

/// An independently admitted collection. File references retain their bytes
/// independently of this handle; closing it does not invalidate consumers.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeContentBundleHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentBundleInfo {
    pub id: NativeUtf8Slice,
    pub file_count: u64,
    pub byte_length: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentBundleInfoResult {
    pub bundles: *const NativeContentBundleInfo,
    pub bundles_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentBundleOpenRequest {
    pub id: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentBundleReferenceRequest {
    pub bundle: NativeContentBundleHandle,
    pub path: NativeUtf8Slice,
}

/// Opens a content container the product located (packed with `rusty
/// pack-content`, or any container) read-only as a bundle. Opening checks its
/// header and inventory; each file's bytes are read once, when first used.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentContainerOpenRequest {
    /// A filesystem path, absolute or relative to the process directory.
    pub path: NativeUtf8Slice,
}

/// Packs every file under `directory`, at its directory-relative path, into
/// one content container at `output`: what `rusty pack-content` writes, with
/// the same identity as the files. With `compress`, files zstd shrinks enough
/// are stored compressed. The file appears at `output` by rename once
/// complete; `output` must lie outside `directory`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentContainerPackRequest {
    /// A filesystem path, absolute or relative to the process directory.
    pub directory: NativeUtf8Slice,
    /// A filesystem path, absolute or relative to the process directory.
    pub output: NativeUtf8Slice,
    pub compress: bool,
}

pub type NativeListContentBundles = unsafe extern "C" fn(
    *mut c_void,
    *mut NativeContentBundleInfoResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenContentBundle = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentBundleOpenRequest,
    *mut NativeContentBundleHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenContentContainer = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentContainerOpenRequest,
    *mut NativeContentBundleHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativePackContentContainer = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentContainerPackRequest,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
/// The bundle's identity: SHA-256 over each file's bundle-relative path and
/// SHA-256 in path order, from the inventory alone. A container entry whose
/// recorded SHA-256 is not hex refuses with `PRODUCT_CONTAINER_CORRUPT`.
pub type NativeReadContentBundleIdentity = unsafe extern "C" fn(
    *mut c_void,
    NativeContentBundleHandle,
    *mut NativeContentSha256,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyContentBundle = unsafe extern "C" fn(
    *mut c_void,
    NativeContentBundleHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadContentBundleFiles = unsafe extern "C" fn(
    *mut c_void,
    NativeContentBundleHandle,
    *mut NativeContentReferenceInfoResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeOpenContentBundleReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentBundleReferenceRequest,
    *mut NativeContentReferenceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;

/// One caller-supplied immutable dependency, named relative to the admission
/// root. Borrowed bytes are copied during the call; Engine never opens a file.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentSourceFile {
    pub path: NativeUtf8Slice,
    pub bytes: NativeByteSlice,
}

/// Admit a transient source and its private dependency context. The path is a
/// logical identity (and format hint), not a filesystem path. This does not
/// replace startup catalog entries or make the source persistently resolvable.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeContentAdmissionRequest {
    pub path: NativeUtf8Slice,
    pub bytes: NativeByteSlice,
    pub dependencies: *const NativeContentSourceFile,
    pub dependencies_len: usize,
}

pub type NativeAdmitContentReference = unsafe extern "C" fn(
    *mut c_void,
    *const NativeContentAdmissionRequest,
    *mut NativeContentReferenceHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
