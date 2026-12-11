//! Retained voxel assets behind the generated NativeAOT table.
//!
//! An asset is decoded as trusted content and retained behind a handle. An
//! explicit asset-to-Spatial operation feeds it into the canonical scene;
//! presentation and material resource realization remain separate
//! Engine-owned services.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use crate::operation_diagnostics::{clear_receipt, refuse};
use csharp_engine_abi::*;
use voxel_asset::{decode_trusted_voxel_asset, represented_voxel_count, VoxelAsset, VoxelFrame};

use crate::{
    composition::ABI_OK,
    content::{RetainedContent, RuntimeContentBridge},
    spatial::{RuntimeSpatialBridge, VoxelAssetSpatialPublishFacts},
    CsharpEngineServicesError,
};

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
    /// Backing of the latest borrowed voxel-content result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
    next_asset: u64,
    spatial: Option<*mut RuntimeSpatialBridge>,
    content: Option<*const RuntimeContentBridge>,
}

impl RuntimeVoxelContentBridge {
    pub(crate) fn new() -> Self {
        Self {
            assets: BTreeMap::new(),
            borrowed: Default::default(),
            next_asset: 1,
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

fn native_utf8(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spatial::RuntimeSpatialBridge;

    use std::collections::BTreeMap;
    use voxel_asset::{
        encode_voxel_asset, with_computed_content_hash, VoxelAssetBounds, VoxelAssetGrid,
        VoxelAssetMaterialBinding, VoxelAssetMaterialMapping, VoxelAssetProvenance,
        VoxelAssetProvenanceKind, VoxelCoordinateSystem, VoxelRepresentation,
        VoxelRepresentationKind, VoxelSparseRun, VOXEL_ASSET_SCHEMA_VERSION,
    };

    #[test]
    fn a_content_admitted_asset_outlives_its_reference() {
        let asset_body = encode_voxel_asset(&asset())
            .expect("canonical asset")
            .into_bytes();
        let mut catalog = BTreeMap::new();
        catalog.insert(
            "bundle/asset.json".to_owned(),
            crate::ContentBytes::from(asset_body),
        );
        let mut content = RuntimeContentBridge::new(catalog);
        let content_api = crate::content::api(&mut content);
        let asset_reference = open_content_reference(content_api, "bundle/asset.json");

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
        assert_eq!(
            unsafe { (content_api.destroy_reference)(content_api.context, asset_reference) },
            ABI_OK
        );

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
        assert_eq!(
            unsafe { (api.destroy_asset)(api.context, asset_handle) },
            ABI_OK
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
