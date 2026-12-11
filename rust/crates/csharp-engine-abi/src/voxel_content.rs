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

/// Opaque retained annotation layer. It owns an admitted annotation layer and
/// retains its admitted voxel-asset target independently of the asset's direct
/// product handle.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelAnnotationHandle {
    pub value: u64,
}

/// Bounds use explicit scalar coordinates so they stay a fixed generated C#
/// value rather than an ABI-specific fixed-array projection.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelAnnotationBounds {
    pub min_x: i64,
    pub min_y: i64,
    pub min_z: i64,
    pub max_x: i64,
    pub max_y: i64,
    pub max_z: i64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelAnnotationKind {
    #[default]
    Selection = 0,
    Room = 1,
    Portal = 2,
    SpawnArea = 3,
    Cover = 4,
    Hazard = 5,
    NavigationHint = 6,
    Custom = 7,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelAnnotationQueryMode {
    #[default]
    Cell = 0,
    Bounds = 1,
    Region = 2,
    LayerSummary = 3,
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

/// A complete bounded annotation artifact. Its target is an already admitted
/// asset, not a scene or renderer resource. The bridge validates the exact
/// asset identity, voxel-data hash, and bounds before retaining the layer.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeAdmitVoxelAnnotationRequest {
    pub asset: NativeVoxelAssetHandle,
    pub bytes: NativeByteSlice,
}

/// Loads one annotation layer from an immutable Engine content reference.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeLoadVoxelAnnotationFromContentRequest {
    pub asset: NativeVoxelAssetHandle,
    pub content: NativeContentReferenceHandle,
}

/// One typed bounded annotation query. Only fields selected by `mode` are
/// read; `has_expected_layer_hash` controls whether stale-hash rejection is
/// requested.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationQueryRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub mode: NativeVoxelAnnotationQueryMode,
    pub coordinate_x: i64,
    pub coordinate_y: i64,
    pub coordinate_z: i64,
    pub bounds: NativeVoxelAnnotationBounds,
    pub region_id: NativeUtf8Slice,
    pub has_expected_layer_hash: bool,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub max_results: u32,
}

/// One bounded metadata item. UTF-8 slices point into the region result and
/// are copied by generated C# before it returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationRegionReadout {
    pub region_id: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
    pub kind: NativeVoxelAnnotationKind,
    pub has_parent_region_id: bool,
    pub parent_region_id: NativeUtf8Slice,
    pub bounds: NativeVoxelAnnotationBounds,
    pub assigned_cell_count: u64,
}

/// Engine-owned bounded collection plus fixed query facts. The outer facts are
/// deliberately copied into the generated receipt, not inferred from the
/// returned collection length.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationRegionResult {
    pub regions: *const NativeVoxelAnnotationRegionReadout,
    pub regions_len: usize,
    pub total_layer_regions: u32,
    pub truncated: bool,
    pub revision: u64,
    pub layer_hash: NativeVoxelContentHash,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSetVoxelAnnotationLabelRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub region_id: NativeUtf8Slice,
    pub label: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSetVoxelAnnotationKindRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub region_id: NativeUtf8Slice,
    pub kind: NativeVoxelAnnotationKind,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSetVoxelAnnotationParentRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub region_id: NativeUtf8Slice,
    pub has_parent_region_id: bool,
    pub parent_region_id: NativeUtf8Slice,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSetVoxelAnnotationBoundsRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub region_id: NativeUtf8Slice,
    pub bounds: NativeVoxelAnnotationBounds,
}

/// One replacement tag borrowed only for a single named annotation edit.
/// The bridge copies the UTF-8 text before the callback returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationTag {
    pub value: NativeUtf8Slice,
}

/// Atomically replace one region's tags at an expected owner hash. `tags` is
/// a synchronous borrowed array with no retained product pointers.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSetVoxelAnnotationTagsRequest {
    pub annotation: NativeVoxelAnnotationHandle,
    pub expected_layer_hash: NativeVoxelContentHash,
    pub region_id: NativeUtf8Slice,
    pub tags: *const NativeVoxelAnnotationTag,
    pub tags_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationAffectedId {
    pub region_id: NativeUtf8Slice,
}

/// A successful atomic owner edit, borrowed until the next call on this
/// service. Generated C# copies the associated IDs and every fixed fact.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelAnnotationEditResult {
    pub affected_ids: *const NativeVoxelAnnotationAffectedId,
    pub affected_ids_len: usize,
    pub layer_hash_before: NativeVoxelContentHash,
    pub layer_hash_after: NativeVoxelContentHash,
    pub membership_hash_before: NativeVoxelContentHash,
    pub membership_hash_after: NativeVoxelContentHash,
    pub revision: u64,
    pub command_count: u32,
    pub region_count: u32,
    pub assigned_cell_count: u64,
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
    pub authority_hash: u64,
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
pub type NativeDestroyVoxelAsset = unsafe extern "C" fn(*mut c_void, NativeVoxelAssetHandle) -> i32;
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
pub type NativeAdmitVoxelAnnotation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeAdmitVoxelAnnotationRequest,
    *mut NativeVoxelAnnotationHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeLoadVoxelAnnotationFromContent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeLoadVoxelAnnotationFromContentRequest,
    *mut NativeVoxelAnnotationHandle,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeDestroyVoxelAnnotation =
    unsafe extern "C" fn(*mut c_void, NativeVoxelAnnotationHandle) -> i32;
pub type NativeQueryVoxelAnnotation = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelAnnotationQueryRequest,
    *mut NativeVoxelAnnotationRegionResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVoxelAnnotationLabel = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetVoxelAnnotationLabelRequest,
    *mut NativeVoxelAnnotationEditResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVoxelAnnotationKind = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetVoxelAnnotationKindRequest,
    *mut NativeVoxelAnnotationEditResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVoxelAnnotationParent = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetVoxelAnnotationParentRequest,
    *mut NativeVoxelAnnotationEditResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVoxelAnnotationBounds = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetVoxelAnnotationBoundsRequest,
    *mut NativeVoxelAnnotationEditResult,
    *mut crate::NativeOperationErrorReceipt,
) -> i32;
pub type NativeSetVoxelAnnotationTags = unsafe extern "C" fn(
    *mut c_void,
    *const NativeSetVoxelAnnotationTagsRequest,
    *mut NativeVoxelAnnotationEditResult,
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
    pub admit_annotation: NativeAdmitVoxelAnnotation,
    pub load_annotation_from_content: NativeLoadVoxelAnnotationFromContent,
    pub destroy_annotation: NativeDestroyVoxelAnnotation,
    pub query_annotation: NativeQueryVoxelAnnotation,
    pub set_annotation_label: NativeSetVoxelAnnotationLabel,
    pub set_annotation_kind: NativeSetVoxelAnnotationKind,
    pub set_annotation_parent: NativeSetVoxelAnnotationParent,
    pub set_annotation_bounds: NativeSetVoxelAnnotationBounds,
    pub set_annotation_tags: NativeSetVoxelAnnotationTags,
}
