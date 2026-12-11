//! Retained typed voxel artifacts behind the generated NativeAOT table.
//!
//! The bridge delegates validation and bounded runtime admission to the
//! existing voxel artifact owners. An explicit asset-to-Spatial operation
//! feeds a retained asset into the canonical scene; presentation and material
//! resource realization remain separate Engine-owned services.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use crate::operation_diagnostics::{clear_receipt, refuse};
use csharp_engine_abi::*;
use voxel_annotation::{
    decode_trusted_annotation_layer, query_annotation_layer, VoxelAnnotationBounds,
    VoxelAnnotationEditCommand, VoxelAnnotationEditService, VoxelAnnotationEditTransaction,
    VoxelAnnotationKind, VoxelAnnotationLayer, VoxelAnnotationQuery, VoxelAnnotationQueryMode,
    VoxelAnnotationRegionReadout,
};
use voxel_asset::{decode_trusted_voxel_asset, represented_voxel_count, VoxelAsset, VoxelFrame};

use crate::{
    composition::{borrowed_utf8, ABI_OK},
    content::{RetainedContent, RuntimeContentBridge},
    spatial::{RuntimeSpatialBridge, VoxelAssetSpatialPublishFacts},
    CsharpEngineServicesError,
};

#[derive(Debug)]
struct RetainedVoxelAnnotation {
    /// Retaining this Arc makes the annotation's admitted target independent of
    /// the product's direct asset-handle lifetime.
    _asset: Arc<VoxelAsset>,
    layer: VoxelAnnotationLayer,
    revision: u64,
}

#[derive(Debug)]
struct RetainedVoxelAnnotationRegion {
    region_id: String,
    label: String,
    kind: NativeVoxelAnnotationKind,
    parent_region_id: Option<String>,
    bounds: NativeVoxelAnnotationBounds,
    assigned_cell_count: u64,
}

#[derive(Debug)]
struct VoxelAnnotationRegionBacking {
    _regions: Vec<RetainedVoxelAnnotationRegion>,
    _readout: Vec<NativeVoxelAnnotationRegionReadout>,
}

#[derive(Debug)]
struct VoxelAnnotationEditBacking {
    _ids: Vec<String>,
    _readout: Vec<NativeVoxelAnnotationAffectedId>,
}

#[derive(Debug)]
struct RetainedVoxelAssetSpatialPaletteRow {
    material_asset_id: String,
    display_name: String,
}

#[derive(Debug)]
struct VoxelAssetSpatialPublishBacking {
    _palette: Vec<RetainedVoxelAssetSpatialPaletteRow>,
    _readout: Vec<NativeVoxelAssetSpatialPaletteRow>,
}

pub(crate) struct RuntimeVoxelContentBridge {
    assets: BTreeMap<u64, Arc<VoxelAsset>>,
    annotations: BTreeMap<u64, RetainedVoxelAnnotation>,
    /// Backing of the latest borrowed voxel-content result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
    next_asset: u64,
    next_annotation: u64,
    spatial: Option<*mut RuntimeSpatialBridge>,
    content: Option<*const RuntimeContentBridge>,
}

impl RuntimeVoxelContentBridge {
    pub(crate) fn new() -> Self {
        Self {
            assets: BTreeMap::new(),
            annotations: BTreeMap::new(),
            borrowed: Default::default(),
            next_asset: 1,
            next_annotation: 1,
            spatial: None,
            content: None,
        }
    }

    pub(crate) fn bind_spatial(&mut self, spatial: &mut RuntimeSpatialBridge) {
        self.spatial = Some(spatial as *mut RuntimeSpatialBridge);
    }

    /// Content references stay owned by the sibling Engine Content service;
    /// this bridge only clones immutable retained entries during admission.
    pub(crate) fn bind_content(&mut self, content: &RuntimeContentBridge) {
        self.content = Some(content as *const RuntimeContentBridge);
    }

    fn retained_content(&self, reference: NativeContentReferenceHandle) -> Option<RetainedContent> {
        // SAFETY: EngineServiceSet owns the boxed content bridge for the
        // voxel bridge's lifetime and serializes generated service calls.
        let content = unsafe { self.content?.as_ref()? };
        content.retained_content(reference)
    }

    fn insert_asset(&mut self, asset: VoxelAsset) -> NativeVoxelAssetHandle {
        let value = self.next_asset;
        self.next_asset = value + 1;
        self.assets.insert(value, Arc::new(asset));
        NativeVoxelAssetHandle { value }
    }

    /// Internal retained-owner resolution for the later annotation bridge.
    /// This intentionally has no ABI callback: annotations remain a separate
    /// capability and cannot turn an asset handle into scene mutation.
    pub(crate) fn resolve_asset(
        &self,
        handle: NativeVoxelAssetHandle,
    ) -> Result<&VoxelAsset, CsharpEngineServicesError> {
        self.assets
            .get(&handle.value)
            .map(Arc::as_ref)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_CONTENT_ASSET",
                    "voxel asset handle is not admitted",
                )
            })
    }

    fn asset_arc(
        &self,
        handle: NativeVoxelAssetHandle,
    ) -> Result<Arc<VoxelAsset>, CsharpEngineServicesError> {
        self.assets.get(&handle.value).cloned().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_CONTENT_ASSET",
                "voxel asset handle is not admitted",
            )
        })
    }

    fn prepare_asset_spatial_publish(
        &self,
        asset: &VoxelAsset,
        facts: VoxelAssetSpatialPublishFacts,
        voxel_data_hash: NativeVoxelContentHash,
        content_hash: NativeVoxelContentHash,
    ) -> (
        NativeVoxelAssetSpatialPublishResult,
        VoxelAssetSpatialPublishBacking,
    ) {
        let palette = asset
            .material_palette
            .iter()
            .map(|binding| RetainedVoxelAssetSpatialPaletteRow {
                material_asset_id: binding.material_asset_id.clone(),
                display_name: binding.display_name.clone().unwrap_or_default(),
            })
            .collect::<Vec<_>>();
        let readout = palette
            .iter()
            .zip(&asset.material_palette)
            .map(|(row, binding)| NativeVoxelAssetSpatialPaletteRow {
                material_slot: u32::from(binding.material_slot),
                material_asset_id: native_utf8(&row.material_asset_id),
                display_name: native_utf8(&row.display_name),
            })
            .collect::<Vec<_>>();
        let result = NativeVoxelAssetSpatialPublishResult {
            palette: readout.as_ptr(),
            palette_len: readout.len(),
            revision_before: facts.revision_before,
            revision_after: facts.revision_after,
            voxel_size: facts.voxel_size,
            chunk_size: facts.chunk_size,
            solid_voxel_count: facts.solid_voxel_count,
            resident_chunk_count: facts.resident_chunk_count,
            authority_hash: facts.authority_hash,
            projection_version: facts.projection_version,
            collision_revision: facts.collision_revision,
            mesh_revision: facts.mesh_revision,
            voxel_data_hash,
            content_hash,
        };
        (
            result,
            VoxelAssetSpatialPublishBacking {
                _palette: palette,
                _readout: readout,
            },
        )
    }

    fn insert_annotation(
        &mut self,
        asset: Arc<VoxelAsset>,
        layer: VoxelAnnotationLayer,
    ) -> NativeVoxelAnnotationHandle {
        let value = self.next_annotation;
        self.next_annotation = value + 1;
        self.annotations.insert(
            value,
            RetainedVoxelAnnotation {
                _asset: asset,
                layer,
                revision: 0,
            },
        );
        NativeVoxelAnnotationHandle { value }
    }

    fn annotation(
        &self,
        handle: NativeVoxelAnnotationHandle,
    ) -> Result<&RetainedVoxelAnnotation, CsharpEngineServicesError> {
        self.annotations.get(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_ANNOTATION",
                "voxel annotation handle is not admitted",
            )
        })
    }

    fn annotation_mut(
        &mut self,
        handle: NativeVoxelAnnotationHandle,
    ) -> Result<&mut RetainedVoxelAnnotation, CsharpEngineServicesError> {
        self.annotations.get_mut(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_ANNOTATION",
                "voxel annotation handle is not admitted",
            )
        })
    }

    fn hold_region_result(
        &mut self,
        regions: Vec<VoxelAnnotationRegionReadout>,
        total_layer_regions: usize,
        truncated: bool,
        revision: u64,
        layer_hash: NativeVoxelContentHash,
    ) -> Result<NativeVoxelAnnotationRegionResult, CsharpEngineServicesError> {
        let retained: Vec<_> = regions
            .into_iter()
            .map(|region| RetainedVoxelAnnotationRegion {
                region_id: region.region_id,
                label: region.label,
                kind: native_annotation_kind(region.kind),
                parent_region_id: region.parent_region_id,
                bounds: native_annotation_bounds(region.bounds),
                assigned_cell_count: region.assigned_cell_count,
            })
            .collect();
        let readout = retained
            .iter()
            .map(|region| NativeVoxelAnnotationRegionReadout {
                region_id: native_utf8(&region.region_id),
                label: native_utf8(&region.label),
                kind: region.kind,
                has_parent_region_id: region.parent_region_id.is_some(),
                parent_region_id: region
                    .parent_region_id
                    .as_deref()
                    .map(native_utf8)
                    .unwrap_or(NativeUtf8Slice {
                        bytes: std::ptr::null(),
                        len: 0,
                    }),
                bounds: region.bounds,
                assigned_cell_count: region.assigned_cell_count,
            })
            .collect::<Vec<_>>();
        let result = NativeVoxelAnnotationRegionResult {
            regions: readout.as_ptr(),
            regions_len: readout.len(),
            total_layer_regions: total_layer_regions as u32,
            truncated,
            revision,
            layer_hash,
        };
        self.borrowed.hold(VoxelAnnotationRegionBacking {
            _regions: retained,
            _readout: readout,
        });
        Ok(result)
    }

    fn prepare_edit_result(
        receipt: voxel_annotation::VoxelAnnotationEditReceipt,
        revision: u64,
    ) -> Result<
        (NativeVoxelAnnotationEditResult, VoxelAnnotationEditBacking),
        CsharpEngineServicesError,
    > {
        let ids = receipt.affected_region_ids;
        let readout = ids
            .iter()
            .map(|region_id| NativeVoxelAnnotationAffectedId {
                region_id: native_utf8(region_id),
            })
            .collect::<Vec<_>>();
        let result = NativeVoxelAnnotationEditResult {
            affected_ids: readout.as_ptr(),
            affected_ids_len: readout.len(),
            layer_hash_before: hash(&receipt.layer_hash_before),
            layer_hash_after: hash(&receipt.layer_hash_after),
            membership_hash_before: hash(&receipt.membership_hash_before),
            membership_hash_after: hash(&receipt.membership_hash_after),
            revision,
            command_count: receipt.command_count as u32,
            region_count: receipt.region_count as u32,
            assigned_cell_count: receipt.assigned_cell_count,
        };
        Ok((
            result,
            VoxelAnnotationEditBacking {
                _ids: ids,
                _readout: readout,
            },
        ))
    }

    fn apply_annotation_edit(
        &mut self,
        handle: NativeVoxelAnnotationHandle,
        expected_layer_hash: String,
        command: VoxelAnnotationEditCommand,
    ) -> Result<NativeVoxelAnnotationEditResult, CsharpEngineServicesError> {
        let annotation = self.annotation_mut(handle)?;
        let next_revision = annotation.revision + 1;
        let receipt = VoxelAnnotationEditService::apply(
            &mut annotation.layer,
            VoxelAnnotationEditTransaction {
                expected_layer_hash,
                commands: vec![command],
            },
        )
        .map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_ANNOTATION_EDIT",
                "voxel annotation metadata edit was rejected",
            )
        })?;
        annotation.revision = next_revision;
        let (result, retained_backing) = Self::prepare_edit_result(receipt, next_revision)?;
        self.borrowed.hold(retained_backing);
        Ok(result)
    }
}

#[cfg(test)]
pub(crate) fn api(bridge: &mut RuntimeVoxelContentBridge) -> NativeVoxelContentApi {
    api_impl(bridge)
}

pub(crate) fn api_with_spatial(
    bridge: &mut RuntimeVoxelContentBridge,
    spatial: &mut RuntimeSpatialBridge,
) -> NativeVoxelContentApi {
    bridge.bind_spatial(spatial);
    api_impl(bridge)
}

fn api_impl(bridge: &mut RuntimeVoxelContentBridge) -> NativeVoxelContentApi {
    NativeVoxelContentApi {
        context: (bridge as *mut RuntimeVoxelContentBridge).cast(),
        admit_asset,
        load_asset_from_content,
        destroy_asset,
        read_asset,
        publish_asset_to_spatial,
        admit_annotation,
        load_annotation_from_content,
        destroy_annotation,
        query_annotation,
        set_annotation_label,
        set_annotation_kind,
        set_annotation_parent,
        set_annotation_bounds,
        set_annotation_tags,
    }
}

unsafe extern "C" fn admit_asset(
    context: *mut c_void,
    request: *const NativeAdmitVoxelAssetRequest,
    output: *mut NativeVoxelAssetHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let body = match unsafe { borrowed_json(request.bytes) } {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let asset = match decode_trusted_voxel_asset(body) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let handle = bridge.insert_asset(asset);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn load_asset_from_content(
    context: *mut c_void,
    request: *const NativeLoadVoxelAssetFromContentRequest,
    output: *mut NativeVoxelAssetHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let Some(content) = bridge.retained_content(request.content) else {
        return 0;
    };
    let body = match std::str::from_utf8(&content.bytes) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let asset = match decode_trusted_voxel_asset(body) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let handle = bridge.insert_asset(asset);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn destroy_asset(context: *mut c_void, handle: NativeVoxelAssetHandle) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge.assets.remove(&handle.value).is_some() {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn read_asset(
    context: *mut c_void,
    handle: NativeVoxelAssetHandle,
    output: *mut NativeVoxelAssetReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let asset = match bridge.resolve_asset(handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    match native_asset_readout(asset) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn publish_asset_to_spatial(
    context: *mut c_void,
    request: *const NativePublishVoxelAssetToSpatialRequest,
    output: *mut NativeVoxelAssetSpatialPublishResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let asset = match bridge.asset_arc(request.asset) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let voxel_data_hash = hash(&asset.voxel_data_hash);
    let content_hash = hash(&asset.content_hash);
    let spatial = match bridge.spatial {
        Some(value) if !value.is_null() => unsafe { &mut *value },
        _ => return 0,
    };
    let facts = match spatial.publish_voxel_asset(request.session, &asset) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let (result, backing) =
        bridge.prepare_asset_spatial_publish(&asset, facts, voxel_data_hash, content_hash);
    bridge.borrowed.hold(backing);
    unsafe { *output = result };
    ABI_OK
}

unsafe extern "C" fn admit_annotation(
    context: *mut c_void,
    request: *const NativeAdmitVoxelAnnotationRequest,
    output: *mut NativeVoxelAnnotationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let body = match unsafe { borrowed_json(request.bytes) } {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let asset = match bridge.asset_arc(request.asset) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let layer = match decode_trusted_annotation_layer(body, &asset) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let handle = bridge.insert_annotation(asset, layer);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn load_annotation_from_content(
    context: *mut c_void,
    request: *const NativeLoadVoxelAnnotationFromContentRequest,
    output: *mut NativeVoxelAnnotationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let Some(content) = bridge.retained_content(request.content) else {
        return 0;
    };
    let body = match std::str::from_utf8(&content.bytes) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let asset = match bridge.asset_arc(request.asset) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let layer = match decode_trusted_annotation_layer(body, &asset) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let handle = bridge.insert_annotation(asset, layer);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn destroy_annotation(
    context: *mut c_void,
    handle: NativeVoxelAnnotationHandle,
) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge.annotations.remove(&handle.value).is_some() {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn query_annotation(
    context: *mut c_void,
    request: *const NativeVoxelAnnotationQueryRequest,
    output: *mut NativeVoxelAnnotationRegionResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected_layer_hash = if request.has_expected_layer_hash {
        Some(hash_string(request.expected_layer_hash))
    } else {
        None
    };
    let mode = match annotation_query_mode(request) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let (readout, revision) = {
        let annotation = match bridge.annotation(request.annotation) {
            Ok(value) => value,
            Err(refusal) => return refuse(&refusal, error),
        };
        let readout = match query_annotation_layer(
            &annotation.layer,
            &VoxelAnnotationQuery {
                expected_layer_hash,
                mode,
                max_results: request.max_results as usize,
            },
        ) {
            Ok(value) => value,
            Err(_) => return 0,
        };
        (readout, annotation.revision)
    };
    let layer_hash = hash(&readout.layer_hash);
    match bridge.hold_region_result(
        readout.matched_regions,
        readout.total_layer_regions,
        readout.truncated,
        revision,
        layer_hash,
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn set_annotation_label(
    context: *mut c_void,
    request: *const NativeSetVoxelAnnotationLabelRequest,
    output: *mut NativeVoxelAnnotationEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected = hash_string(request.expected_layer_hash);
    let region_id = match unsafe {
        borrowed_utf8(
            request.region_id.bytes,
            request.region_id.len,
            "annotation region id",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let label = match unsafe {
        borrowed_utf8(request.label.bytes, request.label.len, "annotation label")
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.apply_annotation_edit(
        request.annotation,
        expected,
        VoxelAnnotationEditCommand::SetLabel { region_id, label },
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn set_annotation_kind(
    context: *mut c_void,
    request: *const NativeSetVoxelAnnotationKindRequest,
    output: *mut NativeVoxelAnnotationEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected = hash_string(request.expected_layer_hash);
    let region_id = match unsafe {
        borrowed_utf8(
            request.region_id.bytes,
            request.region_id.len,
            "annotation region id",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let kind = match annotation_kind(request.kind) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.apply_annotation_edit(
        request.annotation,
        expected,
        VoxelAnnotationEditCommand::SetKind {
            region_id,
            annotation_kind: kind,
        },
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn set_annotation_parent(
    context: *mut c_void,
    request: *const NativeSetVoxelAnnotationParentRequest,
    output: *mut NativeVoxelAnnotationEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected = hash_string(request.expected_layer_hash);
    let region_id = match unsafe {
        borrowed_utf8(
            request.region_id.bytes,
            request.region_id.len,
            "annotation region id",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let parent_region_id = if request.has_parent_region_id {
        match unsafe {
            borrowed_utf8(
                request.parent_region_id.bytes,
                request.parent_region_id.len,
                "annotation parent region id",
            )
        } {
            Ok(value) => Some(value.to_owned()),
            Err(refusal) => return refuse(&refusal, error),
        }
    } else {
        None
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.apply_annotation_edit(
        request.annotation,
        expected,
        VoxelAnnotationEditCommand::SetParent {
            region_id,
            parent_region_id,
        },
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn set_annotation_bounds(
    context: *mut c_void,
    request: *const NativeSetVoxelAnnotationBoundsRequest,
    output: *mut NativeVoxelAnnotationEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected = hash_string(request.expected_layer_hash);
    let region_id = match unsafe {
        borrowed_utf8(
            request.region_id.bytes,
            request.region_id.len,
            "annotation region id",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.apply_annotation_edit(
        request.annotation,
        expected,
        VoxelAnnotationEditCommand::SetBounds {
            region_id,
            bounds: annotation_bounds(request.bounds),
        },
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn set_annotation_tags(
    context: *mut c_void,
    request: *const NativeSetVoxelAnnotationTagsRequest,
    output: *mut NativeVoxelAnnotationEditResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let expected = hash_string(request.expected_layer_hash);
    let region_id = match unsafe {
        borrowed_utf8(
            request.region_id.bytes,
            request.region_id.len,
            "annotation region id",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(refusal) => return refuse(&refusal, error),
    };
    let tags = match unsafe { borrowed_annotation_tags(request.tags, request.tags_len) } {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.apply_annotation_edit(
        request.annotation,
        expected,
        VoxelAnnotationEditCommand::SetTags { region_id, tags },
    ) {
        Ok(result) => {
            unsafe { *output = result };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe fn borrowed_json<'a>(value: NativeByteSlice) -> Result<&'a str, ()> {
    if value.len > 0 && value.bytes.is_null() {
        return Err(());
    }
    let bytes = if value.len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(value.bytes, value.len) }
    };
    std::str::from_utf8(bytes).map_err(|_| ())
}

/// Copies a synchronous tag input before an edit can reach the retained
/// annotation owner, which enforces the tag quota. No product pointer is
/// preserved after return.
unsafe fn borrowed_annotation_tags(
    tags: *const NativeVoxelAnnotationTag,
    tags_len: usize,
) -> Result<Vec<String>, ()> {
    if tags_len == 0 {
        return Ok(Vec::new());
    }
    if tags.is_null() {
        return Err(());
    }
    unsafe { std::slice::from_raw_parts(tags, tags_len) }
        .iter()
        .map(|tag| {
            unsafe { borrowed_utf8(tag.value.bytes, tag.value.len, "annotation tag") }
                .map(str::to_owned)
                .map_err(|_| ())
        })
        .collect()
}

fn native_utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

fn native_annotation_bounds(value: VoxelAnnotationBounds) -> NativeVoxelAnnotationBounds {
    NativeVoxelAnnotationBounds {
        min_x: value.min[0],
        min_y: value.min[1],
        min_z: value.min[2],
        max_x: value.max[0],
        max_y: value.max[1],
        max_z: value.max[2],
    }
}

fn annotation_bounds(value: NativeVoxelAnnotationBounds) -> VoxelAnnotationBounds {
    VoxelAnnotationBounds {
        min: [value.min_x, value.min_y, value.min_z],
        max: [value.max_x, value.max_y, value.max_z],
    }
}

fn native_annotation_kind(value: VoxelAnnotationKind) -> NativeVoxelAnnotationKind {
    match value {
        VoxelAnnotationKind::Selection => NativeVoxelAnnotationKind::Selection,
        VoxelAnnotationKind::Room => NativeVoxelAnnotationKind::Room,
        VoxelAnnotationKind::Portal => NativeVoxelAnnotationKind::Portal,
        VoxelAnnotationKind::SpawnArea => NativeVoxelAnnotationKind::SpawnArea,
        VoxelAnnotationKind::Cover => NativeVoxelAnnotationKind::Cover,
        VoxelAnnotationKind::Hazard => NativeVoxelAnnotationKind::Hazard,
        VoxelAnnotationKind::NavigationHint => NativeVoxelAnnotationKind::NavigationHint,
        VoxelAnnotationKind::Custom => NativeVoxelAnnotationKind::Custom,
    }
}

fn annotation_kind(
    value: NativeVoxelAnnotationKind,
) -> Result<VoxelAnnotationKind, CsharpEngineServicesError> {
    Ok(match value {
        NativeVoxelAnnotationKind::Selection => VoxelAnnotationKind::Selection,
        NativeVoxelAnnotationKind::Room => VoxelAnnotationKind::Room,
        NativeVoxelAnnotationKind::Portal => VoxelAnnotationKind::Portal,
        NativeVoxelAnnotationKind::SpawnArea => VoxelAnnotationKind::SpawnArea,
        NativeVoxelAnnotationKind::Cover => VoxelAnnotationKind::Cover,
        NativeVoxelAnnotationKind::Hazard => VoxelAnnotationKind::Hazard,
        NativeVoxelAnnotationKind::NavigationHint => VoxelAnnotationKind::NavigationHint,
        NativeVoxelAnnotationKind::Custom => VoxelAnnotationKind::Custom,
    })
}

fn annotation_query_mode(
    request: &NativeVoxelAnnotationQueryRequest,
) -> Result<VoxelAnnotationQueryMode, CsharpEngineServicesError> {
    Ok(match request.mode {
        NativeVoxelAnnotationQueryMode::Cell => VoxelAnnotationQueryMode::Cell {
            coordinate: [
                request.coordinate_x,
                request.coordinate_y,
                request.coordinate_z,
            ],
        },
        NativeVoxelAnnotationQueryMode::Bounds => VoxelAnnotationQueryMode::Bounds {
            bounds: annotation_bounds(request.bounds),
        },
        NativeVoxelAnnotationQueryMode::Region => VoxelAnnotationQueryMode::Region {
            region_id: unsafe {
                borrowed_utf8(
                    request.region_id.bytes,
                    request.region_id.len,
                    "annotation region id",
                )
            }
            .map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_ANNOTATION_QUERY",
                    "annotation region id was not valid UTF-8",
                )
            })?
            .to_owned(),
        },
        NativeVoxelAnnotationQueryMode::LayerSummary => VoxelAnnotationQueryMode::LayerSummary,
    })
}

fn native_asset_readout(
    asset: &VoxelAsset,
) -> Result<NativeVoxelAssetReadout, CsharpEngineServicesError> {
    Ok(NativeVoxelAssetReadout {
        schema_version: asset.schema_version,
        represented_voxel_count: represented_voxel_count(&VoxelFrame::from(asset)) as u64,
        material_palette_count: asset.material_palette.len() as u32,
        material_mapping_count: asset.material_map.len() as u32,
        voxel_data_hash: hash(&asset.voxel_data_hash),
        content_hash: hash(&asset.content_hash),
    })
}

/// Splits a digest the voxel codecs computed
/// (`sha256:` and 64 lowercase hex digits) into its words.
fn hash(value: &str) -> NativeVoxelContentHash {
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    let word = |offset: usize| {
        hex.get(offset..offset + 16)
            .and_then(|digits| u64::from_str_radix(digits, 16).ok())
            .unwrap_or_default()
    };
    NativeVoxelContentHash {
        word0: word(0),
        word1: word(16),
        word2: word(32),
        word3: word(48),
    }
}

fn hash_string(value: NativeVoxelContentHash) -> String {
    format!(
        "sha256:{:016x}{:016x}{:016x}{:016x}",
        value.word0, value.word1, value.word2, value.word3
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial::RuntimeSpatialBridge;

    use std::collections::BTreeMap;
    use voxel_annotation::{
        encode_annotation_layer, finalize_annotation_draft, VoxelAnnotationLayerDraft,
        VoxelAnnotationRegion, VoxelAnnotationSelection, VoxelAnnotationSparseRun,
    };
    use voxel_asset::{
        encode_voxel_asset, with_computed_content_hash, VoxelAssetBounds, VoxelAssetGrid,
        VoxelAssetMaterialBinding, VoxelAssetMaterialMapping, VoxelAssetProvenance,
        VoxelAssetProvenanceKind, VoxelCoordinateSystem, VoxelRepresentation,
        VoxelRepresentationKind, VoxelSparseRun, VOXEL_ASSET_SCHEMA_VERSION,
    };

    #[test]
    fn content_admissions_retain_asset_and_annotation_after_reference_release() {
        let asset_value = annotation_asset();
        let asset_body = encode_voxel_asset(&asset_value)
            .expect("canonical asset")
            .into_bytes();
        let annotation_body = encode_annotation_layer(&annotation(&asset_value))
            .expect("canonical annotation")
            .into_bytes();
        let mut catalog = BTreeMap::new();
        catalog.insert(
            "bundle/asset.json".to_owned(),
            crate::ContentBytes::from(asset_body),
        );
        catalog.insert(
            "bundle/annotation.json".to_owned(),
            crate::ContentBytes::from(annotation_body),
        );
        let mut content = RuntimeContentBridge::new(catalog);
        let content_api = crate::content::api(&mut content);
        let asset_reference = open_content_reference(content_api, "bundle/asset.json");
        let annotation_reference = open_content_reference(content_api, "bundle/annotation.json");

        let mut bridge = RuntimeVoxelContentBridge::new();
        bridge.bind_content(&content);
        let api = super::api(&mut bridge);
        let mut asset_handle = NativeVoxelAssetHandle::default();
        assert_eq!(
            unsafe {
                (api.load_asset_from_content)(
                    api.context,
                    &NativeLoadVoxelAssetFromContentRequest {
                        content: asset_reference,
                    },
                    &mut asset_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut annotation_handle = NativeVoxelAnnotationHandle::default();
        assert_eq!(
            unsafe {
                (api.load_annotation_from_content)(
                    api.context,
                    &NativeLoadVoxelAnnotationFromContentRequest {
                        asset: asset_handle,
                        content: annotation_reference,
                    },
                    &mut annotation_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        for reference in [asset_reference, annotation_reference] {
            assert_eq!(
                unsafe { (content_api.destroy_reference)(content_api.context, reference) },
                ABI_OK
            );
        }

        let mut asset_readout = NativeVoxelAssetReadout::default();
        assert_eq!(
            unsafe {
                (api.read_asset)(
                    api.context,
                    asset_handle,
                    &mut asset_readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.destroy_asset)(api.context, asset_handle) },
            ABI_OK
        );
        assert!(
            bridge.annotation(annotation_handle).is_ok(),
            "the annotation independently retains its admitted target"
        );
    }

    fn open_content_reference(api: NativeContentApi, path: &str) -> NativeContentReferenceHandle {
        let mut reference = NativeContentReferenceHandle::default();
        assert_eq!(
            unsafe {
                (api.open_reference)(
                    api.context,
                    &NativeContentOpenRequest {
                        path: NativeUtf8Slice {
                            bytes: path.as_ptr(),
                            len: path.len(),
                        },
                    },
                    &mut reference,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        reference
    }

    #[test]
    fn admits_an_owned_asset_and_leaves_spatial_unchanged() {
        let mut spatial = RuntimeSpatialBridge::new();
        let spatial_api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let voxel_api = crate::voxel::api(&mut spatial);
        let mut before = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest { session },
                    &mut before,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut bridge = RuntimeVoxelContentBridge::new();
        let api = super::api(&mut bridge);
        let mut asset_body = encode_voxel_asset(&asset())
            .expect("canonical asset")
            .into_bytes();
        let asset_request = NativeAdmitVoxelAssetRequest {
            bytes: NativeByteSlice {
                bytes: asset_body.as_ptr(),
                len: asset_body.len(),
            },
        };
        let mut asset_handle = NativeVoxelAssetHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_asset)(
                    api.context,
                    &asset_request,
                    &mut asset_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        asset_body.fill(0);
        let mut asset_readout = NativeVoxelAssetReadout::default();
        assert_eq!(
            unsafe {
                (api.read_asset)(
                    api.context,
                    asset_handle,
                    &mut asset_readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(asset_readout.represented_voxel_count, 1);
        assert_ne!(
            asset_readout.content_hash,
            NativeVoxelContentHash::default()
        );

        let invalid = b"not a voxel artifact";
        let invalid_request = NativeAdmitVoxelAssetRequest {
            bytes: NativeByteSlice {
                bytes: invalid.as_ptr(),
                len: invalid.len(),
            },
        };
        let mut invalid_handle = NativeVoxelAssetHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_asset)(
                    api.context,
                    &invalid_request,
                    &mut invalid_handle,
                    std::ptr::null_mut(),
                )
            },
            0
        );

        let mut after = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest { session },
                    &mut after,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(after.source_revision, before.source_revision);
        assert_eq!(after.solid_voxel_count, before.solid_voxel_count);
        assert_eq!(after.authority_hash, before.authority_hash);

        assert_eq!(
            unsafe { (api.destroy_asset)(api.context, asset_handle) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.read_asset)(
                    api.context,
                    asset_handle,
                    &mut asset_readout,
                    std::ptr::null_mut(),
                )
            },
            0
        );
    }

    #[test]
    fn publishes_admitted_asset_into_fresh_spatial_session_with_borrowed_palette() {
        let mut spatial = RuntimeSpatialBridge::new();
        let spatial_api = crate::spatial::api(&mut spatial);
        let mut session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut bridge = RuntimeVoxelContentBridge::new();
        let api = super::api_with_spatial(&mut bridge, &mut spatial);
        let body = encode_voxel_asset(&asset())
            .expect("canonical asset")
            .into_bytes();
        let mut asset_handle = NativeVoxelAssetHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_asset)(
                    api.context,
                    &NativeAdmitVoxelAssetRequest {
                        bytes: NativeByteSlice {
                            bytes: body.as_ptr(),
                            len: body.len(),
                        },
                    },
                    &mut asset_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut result = unsafe { std::mem::zeroed::<NativeVoxelAssetSpatialPublishResult>() };
        assert_eq!(
            unsafe {
                (api.publish_asset_to_spatial)(
                    api.context,
                    &NativePublishVoxelAssetToSpatialRequest {
                        asset: asset_handle,
                        session,
                    },
                    &mut result,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(result.revision_before, 0);
        assert_eq!(result.revision_after, 0);
        assert_eq!(result.solid_voxel_count, 1);
        assert_eq!(result.resident_chunk_count, 1);
        assert_ne!(result.authority_hash, 0);
        assert_eq!(result.palette_len, 1);
        let palette_row = unsafe { &*result.palette };
        assert_eq!(palette_row.material_slot, 1);
        assert_eq!(
            unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    palette_row.material_asset_id.bytes,
                    palette_row.material_asset_id.len,
                ))
            }
            .expect("borrowed material id"),
            "material/bridge-test"
        );

        let voxel_api = crate::voxel::api(&mut spatial);
        let mut scene = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest { session },
                    &mut scene,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(scene.solid_voxel_count, result.solid_voxel_count);
        assert_eq!(scene.resident_chunk_count, result.resident_chunk_count);
        assert_eq!(scene.authority_hash, result.authority_hash);
        assert_eq!(scene.mesh_revision, result.mesh_revision);

        let before_rejected = scene;
        let mut rejected = unsafe { std::mem::zeroed::<NativeVoxelAssetSpatialPublishResult>() };
        assert_eq!(
            unsafe {
                (api.publish_asset_to_spatial)(
                    api.context,
                    &NativePublishVoxelAssetToSpatialRequest {
                        asset: asset_handle,
                        session,
                    },
                    &mut rejected,
                    std::ptr::null_mut(),
                )
            },
            0,
            "a nonempty session cannot be initialized a second time"
        );
        let mut after_rejected = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest { session },
                    &mut after_rejected,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(after_rejected, before_rejected);

        let mut navigation_used_session = NativeSpatialSessionHandle::default();
        assert_eq!(
            unsafe {
                (spatial_api.create_session)(
                    spatial_api.context,
                    NativeSpatialSessionConfig {
                        collision_voxel_size: 1.0,
                        collision_chunk_size: 8,
                        voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
                    },
                    &mut navigation_used_session,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let walkable = [NativePlanarNavCell::default()];
        let mut navigation_receipt = NativeNavigationReplaceReceipt::default();
        assert_eq!(
            unsafe {
                (spatial_api.replace_navigation)(
                    spatial_api.context,
                    &NativeNavigationReplaceRequest {
                        session: navigation_used_session,
                        config: NativePlanarNavConfig {
                            grid_id: 1,
                            cell_size: 1.0,
                            chunk_size: 8,
                            max_step_cells: 1,
                        },
                        cells: walkable.as_ptr(),
                        cells_len: walkable.len(),
                    },
                    &mut navigation_receipt,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (spatial_api.clear_navigation)(
                    spatial_api.context,
                    NativeNavigationClearRequest {
                        session: navigation_used_session,
                        grid_id: 0,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut navigation_scene_before = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest {
                        session: navigation_used_session,
                    },
                    &mut navigation_scene_before,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut navigation_rejected =
            unsafe { std::mem::zeroed::<NativeVoxelAssetSpatialPublishResult>() };
        assert_eq!(
            unsafe {
                (api.publish_asset_to_spatial)(
                    api.context,
                    &NativePublishVoxelAssetToSpatialRequest {
                        asset: asset_handle,
                        session: navigation_used_session,
                    },
                    &mut navigation_rejected,
                    std::ptr::null_mut(),
                )
            },
            0,
            "a session with prior navigation lifecycle use is not fresh"
        );
        let mut navigation_scene_after = NativeVoxelSceneReadout::default();
        assert_eq!(
            unsafe {
                (voxel_api.read_scene)(
                    voxel_api.context,
                    NativeVoxelSceneReadRequest {
                        session: navigation_used_session,
                    },
                    &mut navigation_scene_after,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(navigation_scene_after, navigation_scene_before);
    }

    #[test]
    fn retains_target_bound_annotations_queries_bounded_results_and_keeps_metadata_edits_atomic() {
        let mut bridge = RuntimeVoxelContentBridge::new();
        let api = super::api(&mut bridge);
        let asset = annotation_asset();
        let asset_body = encode_voxel_asset(&asset)
            .expect("canonical asset")
            .into_bytes();
        let mut asset_handle = NativeVoxelAssetHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_asset)(
                    api.context,
                    &NativeAdmitVoxelAssetRequest {
                        bytes: NativeByteSlice {
                            bytes: asset_body.as_ptr(),
                            len: asset_body.len(),
                        },
                    },
                    &mut asset_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let annotation = annotation(&asset);
        let annotation_body = encode_annotation_layer(&annotation)
            .expect("canonical annotation")
            .into_bytes();
        let mut annotation_handle = NativeVoxelAnnotationHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_annotation)(
                    api.context,
                    &NativeAdmitVoxelAnnotationRequest {
                        asset: asset_handle,
                        bytes: NativeByteSlice {
                            bytes: annotation_body.as_ptr(),
                            len: annotation_body.len(),
                        },
                    },
                    &mut annotation_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.destroy_asset)(api.context, asset_handle) },
            ABI_OK,
            "annotation retains its admitted target after the direct asset release"
        );

        let initial_hash = hash(&annotation.content_hashes.canonical_layer);
        let region_a = b"region/bridge-a";
        let bounds = NativeVoxelAnnotationBounds {
            min_x: 0,
            min_y: 0,
            min_z: 0,
            max_x: 0,
            max_y: 0,
            max_z: 0,
        };
        for mode in [
            NativeVoxelAnnotationQueryMode::Cell,
            NativeVoxelAnnotationQueryMode::Bounds,
            NativeVoxelAnnotationQueryMode::Region,
            NativeVoxelAnnotationQueryMode::LayerSummary,
        ] {
            let mut result = unsafe { std::mem::zeroed::<NativeVoxelAnnotationRegionResult>() };
            let max_results = if mode == NativeVoxelAnnotationQueryMode::LayerSummary {
                1
            } else {
                8
            };
            assert_eq!(
                unsafe {
                    (api.query_annotation)(
                        api.context,
                        &NativeVoxelAnnotationQueryRequest {
                            annotation: annotation_handle,
                            mode,
                            coordinate_x: 0,
                            coordinate_y: 0,
                            coordinate_z: 0,
                            bounds,
                            region_id: NativeUtf8Slice {
                                bytes: region_a.as_ptr(),
                                len: region_a.len(),
                            },
                            has_expected_layer_hash: true,
                            expected_layer_hash: initial_hash,
                            max_results,
                        },
                        &mut result,
                        std::ptr::null_mut(),
                    )
                },
                ABI_OK
            );
            assert_eq!(result.total_layer_regions, 2);
            assert_eq!(result.revision, 0);
            assert_eq!(result.layer_hash, initial_hash);
            assert_eq!(
                result.truncated,
                mode == NativeVoxelAnnotationQueryMode::LayerSummary
            );
            assert!(!result.regions.is_null());
            assert!(result.regions_len >= 1);
            assert_eq!(
                unsafe {
                    std::str::from_utf8(std::slice::from_raw_parts(
                        (*result.regions).region_id.bytes,
                        (*result.regions).region_id.len,
                    ))
                }
                .expect("borrowed region id"),
                "region/bridge-a"
            );
        }

        let label = b"renamed";
        let mut label_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_label)(
                    api.context,
                    &NativeSetVoxelAnnotationLabelRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: initial_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        label: NativeUtf8Slice {
                            bytes: label.as_ptr(),
                            len: label.len(),
                        },
                    },
                    &mut label_edit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(label_edit.revision, 1);
        let label_hash = label_edit.layer_hash_after;
        assert_eq!(label_edit.affected_ids_len, 1);
        assert_eq!(
            unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    (*label_edit.affected_ids).region_id.bytes,
                    (*label_edit.affected_ids).region_id.len,
                ))
            }
            .expect("borrowed affected id"),
            "region/bridge-a"
        );

        let mut stale_kind = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_kind)(
                    api.context,
                    &NativeSetVoxelAnnotationKindRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: initial_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        kind: NativeVoxelAnnotationKind::Room,
                    },
                    &mut stale_kind,
                    std::ptr::null_mut(),
                )
            },
            0,
            "stale edits fail before the owner commits"
        );

        let mut kind_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_kind)(
                    api.context,
                    &NativeSetVoxelAnnotationKindRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: label_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        kind: NativeVoxelAnnotationKind::Room,
                    },
                    &mut kind_edit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(kind_edit.revision, 2);
        let kind_hash = kind_edit.layer_hash_after;

        let region_b = b"region/bridge-b";
        let mut parent_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_parent)(
                    api.context,
                    &NativeSetVoxelAnnotationParentRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: kind_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_b.as_ptr(),
                            len: region_b.len(),
                        },
                        has_parent_region_id: true,
                        parent_region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                    },
                    &mut parent_edit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(parent_edit.revision, 3);
        let parent_hash = parent_edit.layer_hash_after;

        let mut bounds_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_bounds)(
                    api.context,
                    &NativeSetVoxelAnnotationBoundsRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: parent_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        bounds: NativeVoxelAnnotationBounds { max_x: 1, ..bounds },
                    },
                    &mut bounds_edit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(bounds_edit.revision, 4);
        let bounds_hash = bounds_edit.layer_hash_after;

        let mut tag_one = "café".as_bytes().to_vec();
        let mut tag_two = b"combat".to_vec();
        let tags = [
            NativeVoxelAnnotationTag {
                value: NativeUtf8Slice {
                    bytes: tag_one.as_ptr(),
                    len: tag_one.len(),
                },
            },
            NativeVoxelAnnotationTag {
                value: NativeUtf8Slice {
                    bytes: tag_two.as_ptr(),
                    len: tag_two.len(),
                },
            },
        ];
        let mut tags_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_tags)(
                    api.context,
                    &NativeSetVoxelAnnotationTagsRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: bounds_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        tags: tags.as_ptr(),
                        tags_len: tags.len(),
                    },
                    &mut tags_edit,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(tags_edit.revision, 5);
        tag_one.fill(b'x');
        tag_two.fill(b'y');
        let copied_tags = &bridge
            .annotation(annotation_handle)
            .expect("retained annotation")
            .layer
            .regions
            .iter()
            .find(|region| region.region_id == "region/bridge-a")
            .expect("retained region")
            .tags;
        assert_eq!(
            copied_tags,
            &["café", "combat"],
            "tag input is copied before the callback returns"
        );

        let stale_tags = [NativeVoxelAnnotationTag {
            value: NativeUtf8Slice {
                bytes: b"stale".as_ptr(),
                len: b"stale".len(),
            },
        }];
        let mut stale_tags_edit = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_tags)(
                    api.context,
                    &NativeSetVoxelAnnotationTagsRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: bounds_hash,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        tags: stale_tags.as_ptr(),
                        tags_len: stale_tags.len(),
                    },
                    &mut stale_tags_edit,
                    std::ptr::null_mut(),
                )
            },
            0,
            "a stale expected hash does not commit tag replacement"
        );
        assert_eq!(
            bridge
                .annotation(annotation_handle)
                .expect("retained annotation")
                .layer
                .regions
                .iter()
                .find(|region| region.region_id == "region/bridge-a")
                .expect("retained region")
                .tags,
            vec!["café", "combat"]
        );

        let retained_before = bridge
            .annotation(annotation_handle)
            .expect("retained annotation")
            .layer
            .clone();
        let mut refused = unsafe { std::mem::zeroed::<NativeVoxelAnnotationEditResult>() };
        assert_eq!(
            unsafe {
                (api.set_annotation_bounds)(
                    api.context,
                    &NativeSetVoxelAnnotationBoundsRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: tags_edit.layer_hash_after,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        bounds: NativeVoxelAnnotationBounds { max_x: 5, ..bounds },
                    },
                    &mut refused,
                    std::ptr::null_mut(),
                )
            },
            0,
            "bounds outside the target are refused by the owner"
        );
        let empty_tag: Vec<_> = ["kept", " "]
            .iter()
            .map(|tag| NativeVoxelAnnotationTag {
                value: NativeUtf8Slice {
                    bytes: tag.as_ptr(),
                    len: tag.len(),
                },
            })
            .collect();
        assert_eq!(
            unsafe {
                (api.set_annotation_tags)(
                    api.context,
                    &NativeSetVoxelAnnotationTagsRequest {
                        annotation: annotation_handle,
                        expected_layer_hash: tags_edit.layer_hash_after,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        tags: empty_tag.as_ptr(),
                        tags_len: empty_tag.len(),
                    },
                    &mut refused,
                    std::ptr::null_mut(),
                )
            },
            0,
            "the owner refuses an empty tag"
        );
        let retained = bridge
            .annotation(annotation_handle)
            .expect("retained annotation");
        assert_eq!(
            retained.layer, retained_before,
            "refused edits change nothing"
        );
        assert_eq!(retained.revision, 5);

        let mut stale_query = unsafe { std::mem::zeroed::<NativeVoxelAnnotationRegionResult>() };
        assert_eq!(
            unsafe {
                (api.query_annotation)(
                    api.context,
                    &NativeVoxelAnnotationQueryRequest {
                        annotation: annotation_handle,
                        mode: NativeVoxelAnnotationQueryMode::LayerSummary,
                        coordinate_x: 0,
                        coordinate_y: 0,
                        coordinate_z: 0,
                        bounds,
                        region_id: NativeUtf8Slice {
                            bytes: std::ptr::null(),
                            len: 0,
                        },
                        has_expected_layer_hash: true,
                        expected_layer_hash: initial_hash,
                        max_results: 8,
                    },
                    &mut stale_query,
                    std::ptr::null_mut(),
                )
            },
            0,
            "a query at the loaded identity is stale after edits"
        );

        let mut after = unsafe { std::mem::zeroed::<NativeVoxelAnnotationRegionResult>() };
        assert_eq!(
            unsafe {
                (api.query_annotation)(
                    api.context,
                    &NativeVoxelAnnotationQueryRequest {
                        annotation: annotation_handle,
                        mode: NativeVoxelAnnotationQueryMode::Region,
                        coordinate_x: 0,
                        coordinate_y: 0,
                        coordinate_z: 0,
                        bounds,
                        region_id: NativeUtf8Slice {
                            bytes: region_a.as_ptr(),
                            len: region_a.len(),
                        },
                        has_expected_layer_hash: true,
                        expected_layer_hash: tags_edit.layer_hash_after,
                        max_results: u32::MAX,
                    },
                    &mut after,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(after.revision, 5);
        assert_eq!(after.layer_hash, tags_edit.layer_hash_after);
        assert_eq!(after.regions_len, 1);
        assert_eq!(
            unsafe { (*after.regions).kind },
            NativeVoxelAnnotationKind::Room
        );
        assert_eq!(
            unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(
                    (*after.regions).label.bytes,
                    (*after.regions).label.len,
                ))
            }
            .expect("borrowed label"),
            "renamed",
            "stale failure did not partially apply kind"
        );
        assert_eq!(unsafe { (*after.regions).bounds.max_x }, 1);

        assert_eq!(
            unsafe { (api.destroy_annotation)(api.context, annotation_handle) },
            ABI_OK
        );
    }

    fn asset() -> VoxelAsset {
        with_computed_content_hash(VoxelAsset {
            schema_version: VOXEL_ASSET_SCHEMA_VERSION,
            asset_id: "voxel-volume/bridge-test".to_owned(),
            grid: VoxelAssetGrid {
                coordinate_system: VoxelCoordinateSystem::RightHandedYUp,
                cell_size: 1.0,
                chunk_size: 8,
                origin: [0, 0, 0],
            },
            bounds: VoxelAssetBounds {
                min: [0, 0, 0],
                max: [0, 0, 0],
            },
            representation: representation([0, 0, 0]),
            material_palette: palette(),
            material_map: mapping(),
            provenance: asset_provenance(),
            voxel_data_hash: String::new(),
            content_hash: String::new(),
        })
        .expect("valid asset")
    }

    fn annotation_asset() -> VoxelAsset {
        let mut value = asset();
        value.bounds.max[0] = 1;
        value.representation.sparse_runs.push(VoxelSparseRun {
            start: [1, 0, 0],
            length: 1,
            material_slot: 1,
        });
        with_computed_content_hash(value).expect("valid annotation target asset")
    }

    fn annotation(asset: &VoxelAsset) -> VoxelAnnotationLayer {
        finalize_annotation_draft(
            VoxelAnnotationLayerDraft {
                layer_id: "voxel-annotation/bridge-test".to_owned(),
                target_voxel_asset_id: asset.asset_id.clone(),
                target_voxel_data_hash: asset.voxel_data_hash.clone(),
                target_bounds: VoxelAnnotationBounds {
                    min: asset.bounds.min,
                    max: asset.bounds.max,
                },
                regions: vec![
                    VoxelAnnotationRegion {
                        region_id: "region/bridge-a".to_owned(),
                        label: "original".to_owned(),
                        kind: VoxelAnnotationKind::Selection,
                        tags: vec![],
                        parent_region_id: None,
                        bounds: VoxelAnnotationBounds {
                            min: [0, 0, 0],
                            max: [0, 0, 0],
                        },
                        selection: VoxelAnnotationSelection {
                            sparse_runs: vec![VoxelAnnotationSparseRun {
                                start: [0, 0, 0],
                                length: 1,
                            }],
                        },
                    },
                    VoxelAnnotationRegion {
                        region_id: "region/bridge-b".to_owned(),
                        label: "second".to_owned(),
                        kind: VoxelAnnotationKind::Selection,
                        tags: vec![],
                        parent_region_id: None,
                        bounds: VoxelAnnotationBounds {
                            min: [1, 0, 0],
                            max: [1, 0, 0],
                        },
                        selection: VoxelAnnotationSelection {
                            sparse_runs: vec![VoxelAnnotationSparseRun {
                                start: [1, 0, 0],
                                length: 1,
                            }],
                        },
                    },
                ],
                provenance: vec![],
            },
            asset,
        )
        .expect("valid annotation")
    }

    fn representation(start: [i64; 3]) -> VoxelRepresentation {
        VoxelRepresentation {
            kind: VoxelRepresentationKind::SparseRuns,
            sparse_runs: vec![VoxelSparseRun {
                start,
                length: 1,
                material_slot: 1,
            }],
        }
    }

    fn palette() -> Vec<VoxelAssetMaterialBinding> {
        vec![VoxelAssetMaterialBinding {
            material_slot: 1,
            material_asset_id: "material/bridge-test".to_owned(),
            display_name: None,
        }]
    }

    fn mapping() -> Vec<VoxelAssetMaterialMapping> {
        vec![VoxelAssetMaterialMapping {
            source_material_slot: 0,
            source_material_name: None,
            voxel_material_slot: 1,
        }]
    }

    fn asset_provenance() -> VoxelAssetProvenance {
        VoxelAssetProvenance {
            kind: VoxelAssetProvenanceKind::Authored,
            source_path: "bridge-test.voxel.json".to_owned(),
            source_sha256: digest('a'),
            source_byte_count: 1,
            converter: "bridge-test".to_owned(),
            settings_sha256: digest('b'),
            license_path: None,
        }
    }

    fn digest(character: char) -> String {
        format!("sha256:{}", character.to_string().repeat(64))
    }
}
