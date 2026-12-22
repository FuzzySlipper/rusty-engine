//! Typed retained voxel artifacts for trusted NativeAOT products.
//!
//! This family admits one complete voxel asset from a borrowed byte body or
//! a content reference and retains it behind an opaque disposable handle. An
//! admitted asset can be explicitly published into a fresh canonical Spatial
//! session through the named asset-to-scene operation.

use crate::{
    NativeByteSlice, NativeContentReferenceHandle, NativeSpatialSessionHandle, NativeUtf8Slice,
};
use std::ffi::c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelAssetHandle {
    pub value: u64,
}

/// A fixed SHA-256 fact. The words are big-endian groups from the canonical
/// hexadecimal digest; no borrowed identity text escapes the direct call.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelContentHash {
    pub word0: u64,
    pub word1: u64,
    pub word2: u64,
    pub word3: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAdmitVoxelAssetRequest {
    /// A complete bounded voxel-asset artifact borrowed for this call only.
    pub bytes: NativeByteSlice,
}

/// Loads an already-admitted immutable content reference without copying its
/// bytes through the managed boundary.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLoadVoxelAssetFromContentRequest {
    pub content: NativeContentReferenceHandle,
}

/// Stable facts for one retained voxel asset. Its opaque identity stays at the
/// owning `NativeVoxelAssetHandle` call boundary; no identity text is borrowed.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelAssetReadout {
    pub schema_version: u32,
    pub represented_voxel_count: u64,
    pub material_palette_count: u32,
    pub material_mapping_count: u32,
    pub voxel_data_hash: NativeVoxelContentHash,
    pub content_hash: NativeVoxelContentHash,
}

/// A fresh Spatial session may be initialized directly from one retained
/// asset. The Engine resolves the retained owner and constructs the canonical
/// collision/navigation scene; C# supplies no voxel mirror or mesh payload.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePublishVoxelAssetToSpatialRequest {
    pub asset: NativeVoxelAssetHandle,
    pub session: NativeSpatialSessionHandle,
}

/// One copied semantic palette row from the admitted asset. The UTF-8 slices
/// borrow the publish result; generated C# copies them before it returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAssetSpatialPaletteRow {
    pub material_slot: u32,
    pub material_asset_id: NativeUtf8Slice,
    pub display_name: NativeUtf8Slice,
}

/// Facts for one atomic asset-to-Spatial publication plus its borrowed
/// semantic palette. No retained owner handle or renderer resource crosses the
/// boundary in this result.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAssetSpatialPublishResult {
    pub palette: *const NativeVoxelAssetSpatialPaletteRow,
    pub palette_len: usize,
    pub revision_before: u64,
    pub revision_after: u64,
    pub voxel_size: f64,
    pub chunk_size: u32,
    pub solid_voxel_count: u64,
    pub resident_chunk_count: u64,
    pub projection_version: u64,
    pub collision_revision: u64,
    pub mesh_revision: u64,
    pub voxel_data_hash: NativeVoxelContentHash,
    pub content_hash: NativeVoxelContentHash,
}

pub type NativeAdmitVoxelAsset = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAdmitVoxelAssetRequest,
    *mut NativeVoxelAssetHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeLoadVoxelAssetFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeLoadVoxelAssetFromContentRequest,
    *mut NativeVoxelAssetHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyVoxelAsset = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelAssetHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadVoxelAsset = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelAssetHandle,
    *mut NativeVoxelAssetReadout,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativePublishVoxelAssetToSpatial = unsafe extern "C" fn(
    *mut c_void,
    *const NativePublishVoxelAssetToSpatialRequest,
    *mut NativeVoxelAssetSpatialPublishResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
/// Direct typed voxel-artifact services. This is intentionally separate from
/// `NativeVoxelApi`, whose owner is the canonical mutable Spatial scene.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelContentApi {
    pub context: *mut c_void,
    pub admit_asset: NativeAdmitVoxelAsset,
    pub load_asset_from_content: NativeLoadVoxelAssetFromContent,
    pub destroy_asset: NativeDestroyVoxelAsset,
    pub read_asset: NativeReadVoxelAsset,
    pub publish_asset_to_spatial: NativePublishVoxelAssetToSpatial,
}
