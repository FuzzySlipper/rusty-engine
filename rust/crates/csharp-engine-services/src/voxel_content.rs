//! Retained typed voxel artifacts behind the generated NativeAOT table.
//!
//! The bridge delegates validation and bounded runtime admission to the
//! existing voxel artifact owners. An explicit asset-to-Spatial operation
//! feeds a retained asset into the canonical scene; presentation and material
//! resource realization remain separate Engine-owned services.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use crate::operation_diagnostics::{clear_receipt, refuse};
use csharp_engine_abi::*;
use render_model::{RenderFrameDiff, RenderMaterialDescriptor, RenderMetadata, Transform};
use render_projection::{VoxelObjectProjectionInstance, VoxelObjectRenderProjector};
use voxel_annotation::{
    decode_annotation_layer, query_annotation_layer, VoxelAnnotationBounds,
    VoxelAnnotationEditCommand, VoxelAnnotationEditService, VoxelAnnotationEditTransaction,
    VoxelAnnotationKind, VoxelAnnotationLayer, VoxelAnnotationQuery, VoxelAnnotationQueryMode,
    VoxelAnnotationRegionReadout,
};
use voxel_asset::{decode_voxel_asset, represented_voxel_count, VoxelAsset, VoxelFrame};
use voxel_object_runtime::{
    admit_voxel_object_json, AdmittedVoxelObject, VoxelObjectLoopMode, VoxelObjectPlaybackPosture,
    VoxelObjectPlaybackRate, VoxelObjectPlaybackReadout, VoxelObjectPlaybackStatus,
    VoxelObjectPlayer,
};

use crate::{
    appearance::RuntimeAppearanceBridge,
    composition::{borrowed_slice, borrowed_utf8, ABI_OK},
    content::{RetainedContent, RuntimeContentBridge},
    magica_vox::{
        admit_magica_vox, MagicaVoxelAdmissionOptions, MagicaVoxelError, MagicaVoxelPaletteRow,
    },
    spatial::{RuntimeSpatialBridge, VoxelAssetSpatialPublishFacts},
    CsharpEngineServicesError,
};

#[derive(Debug, Clone, Copy)]
struct ObjectFrameSelection {
    runtime_frame: u32,
    clip_index: u32,
    clip_frame_index: u32,
    is_default: bool,
}

#[derive(Debug)]
struct RetainedVoxelObject {
    object: Arc<AdmittedVoxelObject>,
    selected: ObjectFrameSelection,
    selection_revision: u64,
    magica_palette: Option<RetainedMagicaVoxelPalette>,
}

#[derive(Debug, Clone)]
struct RetainedMagicaVoxelPalette {
    rows: Vec<MagicaVoxelPaletteRow>,
    source_hash: NativeVoxelContentHash,
    source_byte_count: u64,
}

#[derive(Debug)]
struct MagicaVoxelPaletteBacking {
    _rows: Vec<NativeMagicaVoxelPaletteRow>,
}

/// The player owns an Arc to the admitted object. Destroying the object's
/// product handle only removes direct object access; it cannot invalidate a
/// still-retained player.
#[derive(Debug)]
struct RetainedVoxelObjectPlayer {
    object: Arc<AdmittedVoxelObject>,
    player: VoxelObjectPlayer,
}

#[derive(Debug)]
struct RetainedVoxelObjectPresentation {
    object: Arc<AdmittedVoxelObject>,
    runtime_frame: u32,
    transform: Transform,
    visible: bool,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
}

#[derive(Debug, Default)]
struct VoxelObjectPresentationState {
    projector: VoxelObjectRenderProjector,
    presentations: BTreeMap<u64, RetainedVoxelObjectPresentation>,
    next_presentation: u64,
}

#[derive(Debug)]
pub(crate) struct RuntimeVoxelContentCall {
    state: VoxelObjectPresentationState,
    pub(crate) frames: Vec<RenderFrameDiff>,
}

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
    objects: BTreeMap<u64, RetainedVoxelObject>,
    players: BTreeMap<u64, RetainedVoxelObjectPlayer>,
    annotations: BTreeMap<u64, RetainedVoxelAnnotation>,
    /// Backing of the latest borrowed voxel-content result.
    borrowed: crate::operation_diagnostics::BorrowedResult,
    next_asset: u64,
    next_object: u64,
    next_player: u64,
    next_annotation: u64,
    presentation: VoxelObjectPresentationState,
    staged_presentation: Option<RuntimeVoxelContentCall>,
    appearance: Option<*mut RuntimeAppearanceBridge>,
    spatial: Option<*mut RuntimeSpatialBridge>,
    content: Option<*const RuntimeContentBridge>,
}

impl RuntimeVoxelContentBridge {
    pub(crate) fn new() -> Self {
        Self {
            assets: BTreeMap::new(),
            objects: BTreeMap::new(),
            players: BTreeMap::new(),
            annotations: BTreeMap::new(),
            borrowed: Default::default(),
            next_asset: 1,
            next_object: 1,
            next_player: 1,
            next_annotation: 1,
            presentation: VoxelObjectPresentationState {
                projector: VoxelObjectRenderProjector::new(),
                presentations: BTreeMap::new(),
                next_presentation: 1,
            },
            staged_presentation: None,
            appearance: None,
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

    fn insert_object(&mut self, object: AdmittedVoxelObject) -> NativeVoxelObjectHandle {
        self.insert_object_with_magica_palette(object, None)
    }

    fn insert_object_with_magica_palette(
        &mut self,
        object: AdmittedVoxelObject,
        magica_palette: Option<RetainedMagicaVoxelPalette>,
    ) -> NativeVoxelObjectHandle {
        let value = self.next_object;
        self.next_object = value + 1;
        self.objects.insert(
            value,
            RetainedVoxelObject {
                object: Arc::new(object),
                selected: ObjectFrameSelection {
                    runtime_frame: 0,
                    clip_index: u32::MAX,
                    clip_frame_index: 0,
                    is_default: true,
                },
                selection_revision: 0,
                magica_palette,
            },
        );
        NativeVoxelObjectHandle { value }
    }

    fn read_magica_palette(
        &mut self,
        object_handle: NativeVoxelObjectHandle,
    ) -> Result<
        (NativeMagicaVoxelPaletteResult, MagicaVoxelPaletteBacking),
        CsharpEngineServicesError,
    > {
        let palette = self
            .object(object_handle)?
            .magica_palette
            .as_ref()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_CONTENT_MAGICA",
                    "voxel object was not admitted from a MagicaVoxel source",
                )
            })?;
        let rows = palette
            .rows
            .iter()
            .map(|row| NativeMagicaVoxelPaletteRow {
                material_slot: u32::from(row.material_slot),
                source_color_index: u32::from(row.source_color_index),
                red: row.rgba[0],
                green: row.rgba[1],
                blue: row.rgba[2],
                alpha: row.rgba[3],
            })
            .collect::<Vec<_>>();
        let result = NativeMagicaVoxelPaletteResult {
            palette: rows.as_ptr(),
            palette_len: rows.len(),
            source_hash: palette.source_hash,
            source_byte_count: palette.source_byte_count,
        };
        Ok((result, MagicaVoxelPaletteBacking { _rows: rows }))
    }

    fn insert_player(&mut self, object: Arc<AdmittedVoxelObject>) -> NativeVoxelObjectPlayerHandle {
        let value = self.next_player;
        self.next_player = value + 1;
        self.players.insert(
            value,
            RetainedVoxelObjectPlayer {
                object,
                player: VoxelObjectPlayer::new(),
            },
        );
        NativeVoxelObjectPlayerHandle { value }
    }

    fn create_player(
        &mut self,
        object_handle: NativeVoxelObjectHandle,
    ) -> Result<NativeVoxelObjectPlayerHandle, CsharpEngineServicesError> {
        let object = Arc::clone(&self.object(object_handle)?.object);
        Ok(self.insert_player(object))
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

    fn select_default(
        &mut self,
        handle: NativeVoxelObjectHandle,
    ) -> Result<NativeVoxelObjectFrameReadout, CsharpEngineServicesError> {
        let retained = self.object_mut(handle)?;
        retained.selected = ObjectFrameSelection {
            runtime_frame: 0,
            clip_index: u32::MAX,
            clip_frame_index: 0,
            is_default: true,
        };
        retained.selection_revision += 1;
        native_frame_readout(&retained.object, retained.selected)
    }

    fn select_clip_frame(
        &mut self,
        handle: NativeVoxelObjectHandle,
        clip_id: &str,
        frame_index: u32,
    ) -> Result<NativeVoxelObjectFrameReadout, CsharpEngineServicesError> {
        let retained = self.object_mut(handle)?;
        let clip_index = retained
            .object
            .clips()
            .iter()
            .position(|clip| clip.id == clip_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_CONTENT_CLIP",
                    "voxel object clip is not admitted",
                )
            })?;
        let clip = &retained.object.clips()[clip_index];
        let runtime_frame = *clip
            .frame_indices
            .get(frame_index as usize)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_CONTENT_FRAME",
                    "voxel object clip frame is not admitted",
                )
            })?;
        retained.selected = ObjectFrameSelection {
            runtime_frame,
            clip_index: clip_index as u32,
            clip_frame_index: frame_index,
            is_default: false,
        };
        retained.selection_revision += 1;
        native_frame_readout(&retained.object, retained.selected)
    }

    fn object(
        &self,
        handle: NativeVoxelObjectHandle,
    ) -> Result<&RetainedVoxelObject, CsharpEngineServicesError> {
        self.objects.get(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_CONTENT_OBJECT",
                "voxel object handle is not admitted",
            )
        })
    }

    fn object_mut(
        &mut self,
        handle: NativeVoxelObjectHandle,
    ) -> Result<&mut RetainedVoxelObject, CsharpEngineServicesError> {
        self.objects.get_mut(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_CONTENT_OBJECT",
                "voxel object handle is not admitted",
            )
        })
    }

    fn player(
        &self,
        handle: NativeVoxelObjectPlayerHandle,
    ) -> Result<&RetainedVoxelObjectPlayer, CsharpEngineServicesError> {
        self.players.get(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_CONTENT_PLAYER",
                "voxel object player handle is not retained",
            )
        })
    }

    fn player_mut(
        &mut self,
        handle: NativeVoxelObjectPlayerHandle,
    ) -> Result<&mut RetainedVoxelObjectPlayer, CsharpEngineServicesError> {
        self.players.get_mut(&handle.value).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_CONTENT_PLAYER",
                "voxel object player handle is not retained",
            )
        })
    }

    pub(crate) fn bind_appearance(&mut self, appearance: &mut RuntimeAppearanceBridge) {
        // This raw pointer is only used synchronously by a generated callback
        // while `EngineServiceSet` retains both bridges. It is refreshed every
        // time the Engine table is assembled rather than stored by C#.
        self.appearance = Some(appearance as *mut RuntimeAppearanceBridge);
    }

    pub(crate) fn begin_call(&mut self) {
        // The call owns the state until it finishes; nothing is copied.
        self.staged_presentation = Some(RuntimeVoxelContentCall {
            state: std::mem::take(&mut self.presentation),
            frames: Vec::new(),
        });
    }

    pub(crate) fn take_staged_call(
        &mut self,
    ) -> Result<RuntimeVoxelContentCall, CsharpEngineServicesError> {
        self.staged_presentation.take().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_CALL",
                "voxel presentation was read outside a product call",
            )
        })
    }

    pub(crate) fn commit_call(&mut self, call: RuntimeVoxelContentCall) {
        self.presentation = call.state;
    }

    fn staged_presentation_mut(
        &mut self,
    ) -> Result<&mut RuntimeVoxelContentCall, CsharpEngineServicesError> {
        self.staged_presentation.as_mut().ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_CALL",
                "voxel presentation was called outside a product call",
            )
        })
    }

    fn appearance_mut(
        &mut self,
    ) -> Result<&mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
        let appearance = self.appearance.ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_APPEARANCE",
                "voxel presentation has no Engine appearance owner",
            )
        })?;
        // SAFETY: `bind_appearance` receives the sibling bridge retained by
        // `EngineServiceSet`; callbacks are synchronous and never retain it.
        Ok(unsafe { &mut *appearance })
    }

    fn project_object(
        &mut self,
        request: NativeProjectVoxelObjectRequest,
    ) -> Result<NativeVoxelObjectPresentationHandle, CsharpEngineServicesError> {
        let object = Arc::clone(&self.object(request.object)?.object);
        let transform = crate::appearance::product_transform(
            request.transform,
            "CSHARP_VOXEL_PRESENTATION_TRANSFORM",
        )?;
        let materials =
            self.presentation_materials(&object, request.materials, request.materials_len)?;
        let next = self.staged_presentation_mut()?.state.next_presentation;
        self.replace_presentation(
            next,
            Some(RetainedVoxelObjectPresentation {
                object,
                runtime_frame: request.runtime_frame,
                transform,
                visible: request.visible,
                materials,
            }),
        )?;
        self.staged_presentation_mut()?.state.next_presentation = next + 1;
        Ok(NativeVoxelObjectPresentationHandle { value: next })
    }

    fn update_object_presentation(
        &mut self,
        request: NativeUpdateVoxelObjectPresentationRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let object = Arc::clone(&self.retained_presentation(request.presentation)?.object);
        let transform = crate::appearance::product_transform(
            request.transform,
            "CSHARP_VOXEL_PRESENTATION_TRANSFORM",
        )?;
        let materials =
            self.presentation_materials(&object, request.materials, request.materials_len)?;
        self.replace_presentation(
            request.presentation.value,
            Some(RetainedVoxelObjectPresentation {
                object,
                runtime_frame: request.runtime_frame,
                transform,
                visible: request.visible,
                materials,
            }),
        )
    }

    fn destroy_object_presentation(
        &mut self,
        handle: NativeVoxelObjectPresentationHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        self.retained_presentation(handle)?;
        self.replace_presentation(handle.value, None)
    }

    /// Puts one presentation entry in place (or removes it) and projects
    /// only that change. The entry is retained once the projection accepts
    /// it, so a refused operation leaves the call's state and published
    /// frames as they were.
    fn replace_presentation(
        &mut self,
        handle: u64,
        entry: Option<RetainedVoxelObjectPresentation>,
    ) -> Result<(), CsharpEngineServicesError> {
        let staged = self.staged_presentation_mut()?;
        let state = &mut staged.state;
        let frame = match &entry {
            Some(entry) => {
                check_material_descriptors(
                    &state.projector,
                    state.presentations.get(&handle),
                    entry,
                )?;
                state
                    .projector
                    .put_instance(&projection_instance(handle, entry), &entry.materials)
                    .map(|projection| projection.frame)
            }
            None => state
                .projector
                .remove_instance(&presentation_instance_id(handle)),
        }
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_VOXEL_PRESENTATION", format!("{error:?}"))
        })?;
        match entry {
            Some(entry) => state.presentations.insert(handle, entry),
            None => state.presentations.remove(&handle),
        };
        staged.frames.push(frame);
        Ok(())
    }

    fn retained_presentation(
        &self,
        handle: NativeVoxelObjectPresentationHandle,
    ) -> Result<&RetainedVoxelObjectPresentation, CsharpEngineServicesError> {
        self.staged_presentation
            .as_ref()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_PRESENTATION_CALL",
                    "voxel presentation was called outside a product call",
                )
            })?
            .state
            .presentations
            .get(&handle.value)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_VOXEL_PRESENTATION_HANDLE",
                    "voxel presentation handle is not retained",
                )
            })
    }

    fn presentation_materials(
        &mut self,
        object: &AdmittedVoxelObject,
        pointer: *const NativeVoxelObjectMaterialBinding,
        len: usize,
    ) -> Result<BTreeMap<String, RenderMaterialDescriptor>, CsharpEngineServicesError> {
        // SAFETY: generated C# pins this bounded typed array for the direct
        // callback. Every descriptor below is copied before return.
        let bindings = unsafe { borrowed_slice(pointer, len, "voxel-object material bindings")? };
        // One binding per slot; a repeated slot takes its last binding and a
        // slot the palette does not use is not resolved.
        let by_slot = bindings
            .iter()
            .map(|binding| {
                u16::try_from(binding.material_slot)
                    .map(|slot| (slot, binding.material))
                    .map_err(|_| {
                        CsharpEngineServicesError::new(
                            "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                            "voxel presentation material slot exceeded the admitted object slot range",
                        )
                    })
            })
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let appearance = self.appearance_mut()?;
        object
            .source()
            .material_palette
            .iter()
            .map(|palette| {
                let material = *by_slot.get(&palette.material_slot).ok_or_else(|| {
                    CsharpEngineServicesError::new(
                        "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                        format!(
                            "voxel presentation has no material binding for palette slot {}",
                            palette.material_slot
                        ),
                    )
                })?;
                let mut descriptor = appearance.voxel_material_descriptor(material)?;
                descriptor.id = palette.material_asset_id.clone();
                Ok((descriptor.id.clone(), descriptor))
            })
            .collect()
    }
}

fn presentation_instance_id(handle: u64) -> String {
    format!("csharp-voxel-presentation-{handle}")
}

fn projection_instance(
    handle: u64,
    presentation: &RetainedVoxelObjectPresentation,
) -> VoxelObjectProjectionInstance<'_> {
    VoxelObjectProjectionInstance {
        instance_id: presentation_instance_id(handle),
        object: presentation.object.as_ref(),
        frame: presentation.runtime_frame,
        transform: presentation.transform,
        visible: presentation.visible,
        material_overrides: Vec::new(),
        metadata: RenderMetadata {
            source_entity: None,
            source_scene_node: None,
            tags: vec!["csharp-voxel-object".to_owned()],
            label: Some(format!("Voxel object presentation {handle}")),
        },
    }
}

/// One material identity keeps one descriptor across presentations: a
/// material this presentation names that another retained presentation
/// uses must resolve to the descriptor already published for it.
fn check_material_descriptors(
    projector: &VoxelObjectRenderProjector,
    previous: Option<&RetainedVoxelObjectPresentation>,
    entry: &RetainedVoxelObjectPresentation,
) -> Result<(), CsharpEngineServicesError> {
    for (id, descriptor) in &entry.materials {
        let Some((published, users)) = projector.used_material(id) else {
            continue;
        };
        let own = usize::from(previous.is_some_and(|previous| previous.materials.contains_key(id)));
        if users > own && published != descriptor {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                "one retained voxel material identity resolved to conflicting descriptors",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn api(
    bridge: &mut RuntimeVoxelContentBridge,
    appearance: &mut RuntimeAppearanceBridge,
) -> NativeVoxelContentApi {
    bridge.bind_appearance(appearance);
    api_impl(bridge)
}

pub(crate) fn api_with_spatial(
    bridge: &mut RuntimeVoxelContentBridge,
    appearance: &mut RuntimeAppearanceBridge,
    spatial: &mut RuntimeSpatialBridge,
) -> NativeVoxelContentApi {
    bridge.bind_appearance(appearance);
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
        admit_object,
        load_object_from_content,
        admit_magica_voxel_object,
        load_magica_voxel_from_content,
        read_magica_voxel_palette,
        destroy_object,
        read_object,
        select_default_object_frame,
        select_object_clip_frame,
        read_selected_object_frame,
        create_object_player,
        destroy_object_player,
        play_object_player,
        scrub_object_player,
        pause_object_player,
        resume_object_player,
        stop_object_player,
        read_object_player,
        sample_object_player,
        project_object,
        update_object_presentation,
        destroy_object_presentation,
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
    let asset = match decode_voxel_asset(body) {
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
    let asset = match decode_voxel_asset(body) {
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

unsafe extern "C" fn admit_object(
    context: *mut c_void,
    request: *const NativeAdmitVoxelObjectRequest,
    output: *mut NativeVoxelObjectHandle,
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
    let object = match admit_voxel_object_json(body, Default::default()) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let handle = bridge.insert_object(object);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn load_object_from_content(
    context: *mut c_void,
    request: *const NativeLoadVoxelObjectFromContentRequest,
    output: *mut NativeVoxelObjectHandle,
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
    let object = match admit_voxel_object_json(body, Default::default()) {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let handle = bridge.insert_object(object);
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn admit_magica_voxel_object(
    context: *mut c_void,
    request: *const NativeAdmitMagicaVoxelObjectRequest,
    output: *mut NativeVoxelObjectHandle,
) -> i32 {
    if context.is_null() || request.is_null() || output.is_null() {
        return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32;
    }
    let request = unsafe { &*request };
    let bytes = match unsafe { borrowed_bytes(request.bytes) } {
        Ok(value) => value,
        Err(_) => return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32,
    };
    let asset_id = match unsafe {
        borrowed_utf8(
            request.asset_id.bytes,
            request.asset_id.len,
            "magicaVoxel.assetId",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(_) => return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32,
    };
    let source_path = match unsafe {
        borrowed_utf8(
            request.source_path.bytes,
            request.source_path.len,
            "magicaVoxel.sourcePath",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(_) => return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32,
    };
    let options = MagicaVoxelAdmissionOptions {
        cell_size: request.cell_size,
        pivot_policy: request.pivot_policy,
        explicit_pivot: [request.pivot_x, request.pivot_y, request.pivot_z],
        orientation: request.orientation,
        max_source_bytes: request.max_source_bytes,
        max_dimension: request.max_dimension,
        max_voxel_count: request.max_voxel_count,
        max_chunk_count: request.max_chunk_count,
        max_material_slots: request.max_material_slots,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let handle = match admit_magica_bytes(bridge, bytes, asset_id, source_path, options) {
        Ok(value) => value,
        Err(status) => return status,
    };
    unsafe { *output = handle };
    ABI_OK
}

unsafe extern "C" fn load_magica_voxel_from_content(
    context: *mut c_void,
    request: *const NativeLoadMagicaVoxelFromContentRequest,
    output: *mut NativeVoxelObjectHandle,
) -> i32 {
    if context.is_null() || request.is_null() || output.is_null() {
        return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32;
    }
    let request = unsafe { &*request };
    let asset_id = match unsafe {
        borrowed_utf8(
            request.asset_id.bytes,
            request.asset_id.len,
            "magicaVoxel.assetId",
        )
    } {
        Ok(value) => value.to_owned(),
        Err(_) => return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32,
    };
    let options = MagicaVoxelAdmissionOptions {
        cell_size: request.cell_size,
        pivot_policy: request.pivot_policy,
        explicit_pivot: [request.pivot_x, request.pivot_y, request.pivot_z],
        orientation: request.orientation,
        max_source_bytes: request.max_source_bytes,
        max_dimension: request.max_dimension,
        max_voxel_count: request.max_voxel_count,
        max_chunk_count: request.max_chunk_count,
        max_material_slots: request.max_material_slots,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let Some(content) = bridge.retained_content(request.content) else {
        return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32;
    };
    let handle = match admit_magica_bytes(bridge, &content.bytes, asset_id, content.path, options) {
        Ok(value) => value,
        Err(status) => return status,
    };
    unsafe { *output = handle };
    ABI_OK
}

fn admit_magica_bytes(
    bridge: &mut RuntimeVoxelContentBridge,
    bytes: &[u8],
    asset_id: String,
    source_path: String,
    options: MagicaVoxelAdmissionOptions,
) -> Result<NativeVoxelObjectHandle, i32> {
    let admission =
        admit_magica_vox(bytes, asset_id, source_path, options).map_err(magica_status)?;
    let source_hash = hash(&admission.source_hash);
    let palette = RetainedMagicaVoxelPalette {
        rows: admission.palette,
        source_hash,
        source_byte_count: admission.source_byte_count,
    };
    // The parse produced a canonical object; what admission can still refuse
    // are its runtime work limits.
    let object = voxel_object_runtime::admit_voxel_object(admission.object, Default::default())
        .map_err(|_| NativeMagicaVoxelAdmissionStatus::VoxelLimit as i32)?;
    Ok(bridge.insert_object_with_magica_palette(object, Some(palette)))
}

unsafe extern "C" fn read_magica_voxel_palette(
    context: *mut c_void,
    object: NativeVoxelObjectHandle,
    output: *mut NativeMagicaVoxelPaletteResult,
) -> i32 {
    if context.is_null() || output.is_null() {
        return NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.read_magica_palette(object) {
        Ok((result, backing)) => {
            bridge.borrowed.hold(backing);
            unsafe { *output = result };
            ABI_OK
        }
        Err(error) if error.code() == "CSHARP_VOXEL_CONTENT_MAGICA" => {
            NativeMagicaVoxelAdmissionStatus::NotMagicaVoxelObject as i32
        }
        Err(_) => NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32,
    }
}

fn magica_status(error: MagicaVoxelError) -> i32 {
    (match error {
        MagicaVoxelError::InvalidOptions(_) => NativeMagicaVoxelAdmissionStatus::InvalidRequest,
        MagicaVoxelError::SourceLimit => NativeMagicaVoxelAdmissionStatus::SourceLimit,
        MagicaVoxelError::InvalidHeader => NativeMagicaVoxelAdmissionStatus::InvalidHeader,
        MagicaVoxelError::UnsupportedVersion(_) => {
            NativeMagicaVoxelAdmissionStatus::UnsupportedVersion
        }
        MagicaVoxelError::UnsupportedChunk(_) | MagicaVoxelError::UnsupportedScene => {
            NativeMagicaVoxelAdmissionStatus::UnsupportedFeature
        }
        MagicaVoxelError::DuplicateCell => NativeMagicaVoxelAdmissionStatus::DuplicateCell,
        MagicaVoxelError::DimensionLimit | MagicaVoxelError::VoxelLimit => {
            NativeMagicaVoxelAdmissionStatus::VoxelLimit
        }
        MagicaVoxelError::Canonical(_) => NativeMagicaVoxelAdmissionStatus::CanonicalObject,
        MagicaVoxelError::Truncated
        | MagicaVoxelError::InvalidChunk
        | MagicaVoxelError::DuplicateChunk(_)
        | MagicaVoxelError::MissingChunk(_)
        | MagicaVoxelError::InvalidSize
        | MagicaVoxelError::InvalidVoxelPayload
        | MagicaVoxelError::InvalidPalettePayload
        | MagicaVoxelError::InvalidColorIndex
        | MagicaVoxelError::InvalidScene => NativeMagicaVoxelAdmissionStatus::MalformedSource,
    }) as i32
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
    let layer = match decode_annotation_layer(body, Some(&asset)) {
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
    let layer = match decode_annotation_layer(body, Some(&asset)) {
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

unsafe extern "C" fn destroy_object(context: *mut c_void, handle: NativeVoxelObjectHandle) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge.objects.remove(&handle.value).is_some() {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn read_object(
    context: *mut c_void,
    handle: NativeVoxelObjectHandle,
    output: *mut NativeVoxelObjectReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.object(handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    match native_object_readout(retained) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn select_default_object_frame(
    context: *mut c_void,
    handle: NativeVoxelObjectHandle,
    output: *mut NativeVoxelObjectFrameReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.select_default(handle) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn select_object_clip_frame(
    context: *mut c_void,
    request: *const NativeSelectVoxelObjectClipFrameRequest,
    output: *mut NativeVoxelObjectFrameReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let clip =
        match unsafe { borrowed_utf8(request.clip.bytes, request.clip.len, "voxel object clip") } {
            Ok(value) => value,
            Err(refusal) => return refuse(&refusal, error),
        };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.select_clip_frame(request.object_handle, clip, request.frame_index) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_selected_object_frame(
    context: *mut c_void,
    handle: NativeVoxelObjectHandle,
    output: *mut NativeVoxelObjectFrameReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.object(handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    match native_frame_readout(&retained.object, retained.selected) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn create_object_player(
    context: *mut c_void,
    object_handle: NativeVoxelObjectHandle,
    output: *mut NativeVoxelObjectPlayerHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.create_player(object_handle) {
        Ok(handle) => {
            unsafe { *output = handle };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn destroy_object_player(
    context: *mut c_void,
    handle: NativeVoxelObjectPlayerHandle,
) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge.players.remove(&handle.value).is_some() {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn play_object_player(
    context: *mut c_void,
    request: *const NativePlayVoxelObjectPlayerRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let clip = match unsafe {
        borrowed_utf8(
            request.clip.bytes,
            request.clip.len,
            "voxel object player clip",
        )
    } {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let loop_mode = loop_mode(request.loop_mode);
    let rate = match VoxelObjectPlaybackRate::new(request.rate_numerator, request.rate_denominator)
    {
        Ok(value) => value,
        Err(_) => return 0,
    };
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.player_mut(request.player_handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    if retained
        .player
        .play(&retained.object, clip, loop_mode, rate, request.now_micros)
        .is_ok()
    {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn scrub_object_player(
    context: *mut c_void,
    request: *const NativeScrubVoxelObjectPlayerRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() {
        return 0;
    }
    let request = unsafe { &*request };
    let clip = match unsafe {
        borrowed_utf8(
            request.clip.bytes,
            request.clip.len,
            "voxel object player clip",
        )
    } {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    let loop_mode = loop_mode(request.loop_mode);
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.player_mut(request.player_handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    if retained
        .player
        .scrub(&retained.object, clip, request.clip_frame, loop_mode)
        .is_ok()
    {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn pause_object_player(
    context: *mut c_void,
    request: NativeVoxelObjectPlayerTimeRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.player_mut(request.player_handle) {
        Ok(retained) => {
            if retained.player.pause(request.now_micros).is_ok() {
                ABI_OK
            } else {
                0
            }
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn resume_object_player(
    context: *mut c_void,
    request: NativeVoxelObjectPlayerTimeRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.player_mut(request.player_handle) {
        Ok(retained) => {
            if retained.player.resume(request.now_micros).is_ok() {
                ABI_OK
            } else {
                0
            }
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn stop_object_player(
    context: *mut c_void,
    handle: NativeVoxelObjectPlayerHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.player_mut(handle) {
        Ok(retained) => {
            retained.player.stop();
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn read_object_player(
    context: *mut c_void,
    request: NativeVoxelObjectPlayerTimeRequest,
    output: *mut NativeVoxelObjectPlayerReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.player(request.player_handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    match retained.player.posture_at(request.now_micros) {
        Ok(posture) => {
            unsafe { *output = native_player_readout(&posture) };
            ABI_OK
        }
        Err(_) => 0,
    }
}

unsafe extern "C" fn sample_object_player(
    context: *mut c_void,
    request: NativeVoxelObjectPlayerTimeRequest,
    output: *mut NativeVoxelObjectPlayerSampleReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    let retained = match bridge.player(request.player_handle) {
        Ok(value) => value,
        Err(refusal) => return refuse(&refusal, error),
    };
    match retained
        .player
        .sample_at(&retained.object, request.now_micros)
    {
        Ok(sample) => {
            unsafe { *output = native_player_sample_readout(sample) };
            ABI_OK
        }
        Err(_) => 0,
    }
}

unsafe extern "C" fn project_object(
    context: *mut c_void,
    request: *const NativeProjectVoxelObjectRequest,
    output: *mut NativeVoxelObjectPresentationHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    clear_receipt(error);
    if context.is_null() || request.is_null() || output.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    match bridge.project_object(unsafe { *request }) {
        Ok(value) => {
            unsafe { *output = value };
            ABI_OK
        }
        Err(refusal) => refuse(&refusal, error),
    }
}

unsafe extern "C" fn update_object_presentation(
    context: *mut c_void,
    request: *const NativeUpdateVoxelObjectPresentationRequest,
) -> i32 {
    if context.is_null() || request.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge
        .update_object_presentation(unsafe { *request })
        .is_ok()
    {
        ABI_OK
    } else {
        0
    }
}

unsafe extern "C" fn destroy_object_presentation(
    context: *mut c_void,
    handle: NativeVoxelObjectPresentationHandle,
) -> i32 {
    if context.is_null() {
        return 0;
    }
    let bridge = unsafe { &mut *context.cast::<RuntimeVoxelContentBridge>() };
    if bridge.destroy_object_presentation(handle).is_ok() {
        ABI_OK
    } else {
        0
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

unsafe fn borrowed_bytes<'a>(value: NativeByteSlice) -> Result<&'a [u8], ()> {
    if value.len > 0 && value.bytes.is_null() {
        return Err(());
    }
    if value.len == 0 {
        Ok(&[])
    } else {
        Ok(unsafe { std::slice::from_raw_parts(value.bytes, value.len) })
    }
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

fn native_object_readout(
    retained: &RetainedVoxelObject,
) -> Result<NativeVoxelObjectReadout, CsharpEngineServicesError> {
    let source = retained.object.source();
    Ok(NativeVoxelObjectReadout {
        schema_version: source.schema_version,
        frame_count: retained.object.frames().len() as u32,
        clip_count: retained.object.clips().len() as u32,
        material_palette_count: source.material_palette.len() as u32,
        material_mapping_count: source.material_map.len() as u32,
        default_runtime_frame: 0,
        selected_runtime_frame: retained.selected.runtime_frame,
        selection_revision: retained.selection_revision,
        content_hash: hash(retained.object.content_hash()),
    })
}

fn native_frame_readout(
    object: &AdmittedVoxelObject,
    selected: ObjectFrameSelection,
) -> Result<NativeVoxelObjectFrameReadout, CsharpEngineServicesError> {
    let frame = object.frame(selected.runtime_frame).ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_VOXEL_CONTENT_FRAME",
            "selected voxel object frame is not admitted",
        )
    })?;
    Ok(NativeVoxelObjectFrameReadout {
        runtime_frame: selected.runtime_frame,
        clip_index: selected.clip_index,
        clip_frame_index: selected.clip_frame_index,
        is_default: selected.is_default,
        cell_count: frame.cells.len() as u64,
        anchor_count: frame.anchors.len() as u32,
        has_collision: frame.collision.is_some(),
        voxel_data_hash: hash(&frame.voxel_data_hash),
    })
}

fn loop_mode(value: NativeVoxelObjectLoopMode) -> VoxelObjectLoopMode {
    match value {
        NativeVoxelObjectLoopMode::Once => VoxelObjectLoopMode::Once,
        NativeVoxelObjectLoopMode::Repeat => VoxelObjectLoopMode::Repeat,
        NativeVoxelObjectLoopMode::PingPong => VoxelObjectLoopMode::PingPong,
    }
}

fn native_loop_mode(value: VoxelObjectLoopMode) -> NativeVoxelObjectLoopMode {
    match value {
        VoxelObjectLoopMode::Once => NativeVoxelObjectLoopMode::Once,
        VoxelObjectLoopMode::Repeat => NativeVoxelObjectLoopMode::Repeat,
        VoxelObjectLoopMode::PingPong => NativeVoxelObjectLoopMode::PingPong,
    }
}

fn native_status(value: VoxelObjectPlaybackStatus) -> NativeVoxelObjectPlaybackStatus {
    match value {
        VoxelObjectPlaybackStatus::Stopped => NativeVoxelObjectPlaybackStatus::Stopped,
        VoxelObjectPlaybackStatus::Playing => NativeVoxelObjectPlaybackStatus::Playing,
        VoxelObjectPlaybackStatus::Paused => NativeVoxelObjectPlaybackStatus::Paused,
    }
}

fn native_player_readout(posture: &VoxelObjectPlaybackPosture) -> NativeVoxelObjectPlayerReadout {
    NativeVoxelObjectPlayerReadout {
        status: native_status(posture.status),
        loop_mode: native_loop_mode(posture.loop_mode),
        rate_numerator: posture.rate.numerator,
        rate_denominator: posture.rate.denominator,
        elapsed_micros: posture.elapsed_micros,
    }
}

fn native_player_sample_readout(
    sample: VoxelObjectPlaybackReadout<'_>,
) -> NativeVoxelObjectPlayerSampleReadout {
    NativeVoxelObjectPlayerSampleReadout {
        status: native_status(sample.status),
        loop_mode: native_loop_mode(sample.loop_mode),
        rate_numerator: sample.rate.numerator,
        rate_denominator: sample.rate.denominator,
        elapsed_micros: sample.elapsed_micros,
        runtime_frame: sample.frame,
        has_clip_frame: sample.clip_frame.is_some(),
        clip_frame: sample.clip_frame.unwrap_or(0),
        ended: sample.ended,
    }
}

/// Splits a digest the voxel codecs or MagicaVoxel admission computed
/// (`sha256:` and 64 lowercase hex digits) into its words.
fn hash(value: &str) -> NativeVoxelContentHash {
    let hex = value.strip_prefix("sha256:").unwrap_or(value);
    debug_assert!(
        hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "voxel digest {value} is not Engine-computed SHA-256"
    );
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
    use crate::{appearance::RuntimeAppearanceBridge, spatial::RuntimeSpatialBridge};

    use render_projection::RuntimeAppearanceCatalog;
    use std::collections::BTreeMap;
    use voxel_annotation::{
        encode_annotation_layer, finalize_annotation_draft, VoxelAnnotationLayerDraft,
        VoxelAnnotationRegion, VoxelAnnotationSelection, VoxelAnnotationSparseRun,
    };
    use voxel_asset::{
        encode_voxel_asset, encode_voxel_object, with_computed_content_hash,
        with_computed_voxel_object_hashes, VoxelAssetBounds, VoxelAssetGrid,
        VoxelAssetMaterialBinding, VoxelAssetMaterialMapping, VoxelAssetProvenance,
        VoxelAssetProvenanceKind, VoxelCoordinateSystem, VoxelFrame, VoxelObjectAnimationFrame,
        VoxelObjectAsset, VoxelObjectClip, VoxelObjectGrid, VoxelObjectProvenance,
        VoxelObjectProvenanceKind, VoxelRepresentation, VoxelRepresentationKind, VoxelSparseRun,
        VOXEL_ASSET_SCHEMA_VERSION, VOXEL_OBJECT_SCHEMA_VERSION,
    };

    #[test]
    fn content_admissions_retain_asset_object_and_annotation_after_reference_release() {
        let asset_value = annotation_asset();
        let asset_body = encode_voxel_asset(&asset_value)
            .expect("canonical asset")
            .into_bytes();
        let object_body = encode_voxel_object(&object())
            .expect("canonical object")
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
            "bundle/object.json".to_owned(),
            crate::ContentBytes::from(object_body),
        );
        catalog.insert(
            "bundle/annotation.json".to_owned(),
            crate::ContentBytes::from(annotation_body),
        );
        let mut content = RuntimeContentBridge::new(catalog);
        let content_api = crate::content::api(&mut content);
        let asset_reference = open_content_reference(content_api, "bundle/asset.json");
        let object_reference = open_content_reference(content_api, "bundle/object.json");
        let annotation_reference = open_content_reference(content_api, "bundle/annotation.json");

        let mut bridge = RuntimeVoxelContentBridge::new();
        bridge.bind_content(&content);
        let mut appearance =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let api = super::api(&mut bridge, &mut appearance);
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
        let mut object_handle = NativeVoxelObjectHandle::default();
        assert_eq!(
            unsafe {
                (api.load_object_from_content)(
                    api.context,
                    &NativeLoadVoxelObjectFromContentRequest {
                        content: object_reference,
                    },
                    &mut object_handle,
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
        for reference in [asset_reference, object_reference, annotation_reference] {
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
        let mut object_readout = NativeVoxelObjectReadout::default();
        assert_eq!(
            unsafe {
                (api.read_object)(
                    api.context,
                    object_handle,
                    &mut object_readout,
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
    fn admits_owned_typed_artifacts_selects_a_local_frame_and_leaves_spatial_unchanged() {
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
        let mut appearance =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let api = super::api(&mut bridge, &mut appearance);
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

        let mut object_body = encode_voxel_object(&object())
            .expect("canonical object")
            .into_bytes();
        let object_request = NativeAdmitVoxelObjectRequest {
            bytes: NativeByteSlice {
                bytes: object_body.as_ptr(),
                len: object_body.len(),
            },
        };
        let mut object_handle = NativeVoxelObjectHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_object)(
                    api.context,
                    &object_request,
                    &mut object_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        object_body.fill(0);
        let mut object_readout = NativeVoxelObjectReadout::default();
        assert_eq!(
            unsafe {
                (api.read_object)(
                    api.context,
                    object_handle,
                    &mut object_readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(object_readout.frame_count, 2);
        assert_eq!(object_readout.clip_count, 1);

        let clip = b"walk";
        let selection_request = NativeSelectVoxelObjectClipFrameRequest {
            object_handle,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            frame_index: 0,
        };
        let mut selected = NativeVoxelObjectFrameReadout::default();
        assert_eq!(
            unsafe {
                (api.select_object_clip_frame)(
                    api.context,
                    &selection_request,
                    &mut selected,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(!selected.is_default);
        assert_eq!(selected.clip_index, 0);
        assert_eq!(selected.cell_count, 1);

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
        assert_eq!(
            unsafe { (api.destroy_object)(api.context, object_handle) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.read_object)(
                    api.context,
                    object_handle,
                    &mut object_readout,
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
        let mut appearance =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let api = super::api_with_spatial(&mut bridge, &mut appearance, &mut spatial);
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
    fn retains_explicit_time_object_players_after_object_release_and_rejects_bad_times() {
        let mut bridge = RuntimeVoxelContentBridge::new();
        let mut appearance =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let api = super::api(&mut bridge, &mut appearance);
        let object_body = encode_voxel_object(&object())
            .expect("canonical object")
            .into_bytes();
        let request = NativeAdmitVoxelObjectRequest {
            bytes: NativeByteSlice {
                bytes: object_body.as_ptr(),
                len: object_body.len(),
            },
        };
        let mut object_handle = NativeVoxelObjectHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_object)(
                    api.context,
                    &request,
                    &mut object_handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );

        let mut player = NativeVoxelObjectPlayerHandle::default();
        let mut overflow_player = NativeVoxelObjectPlayerHandle::default();
        assert_eq!(
            unsafe {
                (api.create_object_player)(
                    api.context,
                    object_handle,
                    &mut player,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.create_object_player)(
                    api.context,
                    object_handle,
                    &mut overflow_player,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.destroy_object)(api.context, object_handle) },
            ABI_OK
        );
        let mut object_readout = NativeVoxelObjectReadout::default();
        assert_eq!(
            unsafe {
                (api.read_object)(
                    api.context,
                    object_handle,
                    &mut object_readout,
                    std::ptr::null_mut(),
                )
            },
            0
        );

        let clip = b"walk";
        let play = NativePlayVoxelObjectPlayerRequest {
            player_handle: player,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeVoxelObjectLoopMode::Once,
            rate_numerator: 1,
            rate_denominator: 1,
            now_micros: 10,
        };
        assert_eq!(
            unsafe { (api.play_object_player)(api.context, &play, std::ptr::null_mut()) },
            ABI_OK
        );

        let mut sample = NativeVoxelObjectPlayerSampleReadout::default();
        assert_eq!(
            unsafe {
                (api.sample_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 10,
                    },
                    &mut sample,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(sample.status, NativeVoxelObjectPlaybackStatus::Playing);
        assert_eq!(sample.runtime_frame, 1);
        assert!(sample.has_clip_frame);
        assert_eq!(sample.clip_frame, 0);
        assert!(!sample.ended);

        assert_eq!(
            unsafe {
                (api.sample_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 9,
                    },
                    &mut sample,
                    std::ptr::null_mut(),
                )
            },
            0,
            "backward explicit time must fail deterministically"
        );
        assert_eq!(
            unsafe {
                (api.pause_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 50,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut readout = NativeVoxelObjectPlayerReadout::default();
        assert_eq!(
            unsafe {
                (api.read_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 500,
                    },
                    &mut readout,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(readout.status, NativeVoxelObjectPlaybackStatus::Paused);
        assert_eq!(readout.elapsed_micros, 40);
        assert_eq!(
            unsafe {
                (api.resume_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 100,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.sample_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 83_393,
                    },
                    &mut sample,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert!(sample.ended);

        let scrub = NativeScrubVoxelObjectPlayerRequest {
            player_handle: player,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            clip_frame: 0,
            loop_mode: NativeVoxelObjectLoopMode::Repeat,
        };
        assert_eq!(
            unsafe { (api.scrub_object_player)(api.context, &scrub, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.stop_object_player)(api.context, player, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.sample_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: player,
                        now_micros: 0,
                    },
                    &mut sample,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(sample.status, NativeVoxelObjectPlaybackStatus::Stopped);
        assert_eq!(sample.runtime_frame, 0);
        assert!(!sample.has_clip_frame);

        let overflow_play = NativePlayVoxelObjectPlayerRequest {
            player_handle: overflow_player,
            clip: NativeUtf8Slice {
                bytes: clip.as_ptr(),
                len: clip.len(),
            },
            loop_mode: NativeVoxelObjectLoopMode::Once,
            rate_numerator: 2,
            rate_denominator: 1,
            now_micros: 0,
        };
        assert_eq!(
            unsafe { (api.play_object_player)(api.context, &overflow_play, std::ptr::null_mut()) },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.pause_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: overflow_player,
                        now_micros: u64::MAX,
                    },
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        assert_eq!(
            unsafe {
                (api.sample_object_player)(
                    api.context,
                    NativeVoxelObjectPlayerTimeRequest {
                        player_handle: overflow_player,
                        now_micros: u64::MAX,
                    },
                    &mut sample,
                    std::ptr::null_mut(),
                )
            },
            0,
            "rate scaling overflow must fail deterministically"
        );
        assert_eq!(
            unsafe { (api.destroy_object_player)(api.context, player) },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.destroy_object_player)(api.context, overflow_player) },
            ABI_OK
        );
        assert_eq!(
            unsafe { (api.stop_object_player)(api.context, player, std::ptr::null_mut()) },
            0
        );
    }

    #[test]
    fn retains_target_bound_annotations_queries_bounded_results_and_keeps_metadata_edits_atomic() {
        let mut bridge = RuntimeVoxelContentBridge::new();
        let mut appearance =
            RuntimeAppearanceBridge::new(RuntimeAppearanceCatalog::default(), BTreeMap::new());
        let api = super::api(&mut bridge, &mut appearance);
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

    #[test]
    fn magica_palette_read_reports_its_rejections_by_status() {
        use crate::magica_vox::tests::{fixture, options};
        let mut bridge = RuntimeVoxelContentBridge::new();
        let context = std::ptr::from_mut(&mut bridge).cast();
        let source = fixture(&[[0, 0, 0, 1], [1, 0, 0, 2]]);
        let magica = admit_magica_bytes(
            &mut bridge,
            &source,
            "voxel-object/palette".to_owned(),
            "palette.vox".to_owned(),
            options(),
        )
        .unwrap();
        let mut palette = unsafe { std::mem::zeroed::<NativeMagicaVoxelPaletteResult>() };
        assert_eq!(
            unsafe { read_magica_voxel_palette(context, magica, &mut palette) },
            ABI_OK
        );
        assert_eq!(palette.palette_len, 2);
        assert_ne!(palette.source_hash, NativeVoxelContentHash::default());

        let plain = voxel_object_runtime::admit_voxel_object(object(), Default::default()).unwrap();
        let plain = bridge.insert_object_with_magica_palette(plain, None);
        assert_eq!(
            unsafe { read_magica_voxel_palette(context, plain, &mut palette) },
            NativeMagicaVoxelAdmissionStatus::NotMagicaVoxelObject as i32
        );
        assert_eq!(
            unsafe {
                read_magica_voxel_palette(
                    context,
                    NativeVoxelObjectHandle { value: 999 },
                    &mut palette,
                )
            },
            NativeMagicaVoxelAdmissionStatus::InvalidRequest as i32
        );
    }

    /// A source the MagicaVoxel parse accepts can still exceed the object's
    /// runtime work limits; admission reports that as a voxel limit.
    #[test]
    fn magica_source_over_the_runtime_mesh_limits_reports_voxel_limit() {
        use crate::magica_vox::tests::{options, sized_fixture};
        // A 3D checkerboard hides no face: its 340,736 cubes emit more than
        // the 2,000,000 unique mesh faces an object may have.
        const EDGE: u8 = 88;
        let voxels = (0..EDGE)
            .flat_map(|x| (0..EDGE).flat_map(move |y| (0..EDGE).map(move |z| [x, y, z, 1])))
            .filter(|[x, y, z, _]| (u32::from(*x) + u32::from(*y) + u32::from(*z)) % 2 == 0)
            .collect::<Vec<_>>();
        let source = sized_fixture(u32::from(EDGE), &voxels);
        let mut bridge = RuntimeVoxelContentBridge::new();
        let status = admit_magica_bytes(
            &mut bridge,
            &source,
            "voxel-object/checkerboard".to_owned(),
            "checkerboard.vox".to_owned(),
            options(),
        )
        .expect_err("the checkerboard exceeds the runtime face limit");
        assert_eq!(status, NativeMagicaVoxelAdmissionStatus::VoxelLimit as i32);
        assert!(bridge.objects.is_empty());
    }

    /// Each palette slot takes the last binding naming it; a binding for a
    /// slot the palette does not use is not resolved, and a palette slot
    /// without a binding is refused.
    #[test]
    fn object_presentation_resolves_each_palette_slot_from_its_last_binding() {
        let mut bridge = Box::new(RuntimeVoxelContentBridge::new());
        let mut appearance = Box::new(RuntimeAppearanceBridge::new(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        ));
        let api = super::api(&mut bridge, &mut appearance);
        let object_handle = admit_presentation_object(api, &object());
        appearance.begin_call();
        let first = presentation_material(&mut appearance, 0.25);
        let last = presentation_material(&mut appearance, 0.75);
        let bindings = [(1, first), (9, first), (1, last)].map(|(material_slot, material)| {
            NativeVoxelObjectMaterialBinding {
                material_slot,
                material,
            }
        });
        bridge.begin_call();
        let presentation = bridge
            .project_object(NativeProjectVoxelObjectRequest {
                object: object_handle,
                runtime_frame: 0,
                transform: identity_transform(),
                visible: true,
                materials: bindings.as_ptr(),
                materials_len: bindings.len(),
            })
            .expect("presentation");
        let defined: Vec<_> = bridge
            .staged_presentation
            .as_ref()
            .unwrap()
            .frames
            .iter()
            .flat_map(|frame| &frame.ops)
            .filter_map(|operation| match operation {
                render_model::RenderDiff::DefineMaterial { material } => Some(material),
                _ => None,
            })
            .collect();
        assert_eq!(defined.len(), 1);
        assert_eq!(defined[0].id, "material/bridge-test");
        assert_eq!(defined[0].color[0], 0.75);

        let unbound = [NativeVoxelObjectMaterialBinding {
            material_slot: 9,
            material: last,
        }];
        let refused = bridge
            .update_object_presentation(NativeUpdateVoxelObjectPresentationRequest {
                presentation,
                runtime_frame: 0,
                transform: identity_transform(),
                visible: true,
                materials: unbound.as_ptr(),
                materials_len: unbound.len(),
            })
            .unwrap_err();
        assert_eq!(refused.code(), "CSHARP_VOXEL_PRESENTATION_MATERIALS");
    }

    /// Product calls keep what they did, so each refused presentation
    /// operation must leave the call's presentations, handle counter,
    /// projector and published frames as they were. The next successful
    /// operation then publishes only its own change.
    #[test]
    fn refused_object_presentation_operations_leave_state_and_frames_unchanged() {
        let mut bridge = Box::new(RuntimeVoxelContentBridge::new());
        let mut appearance = Box::new(RuntimeAppearanceBridge::new(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        ));
        let api = super::api(&mut bridge, &mut appearance);
        let object_handle = admit_presentation_object(api, &object());
        // Same asset id, other content: one render resource cannot hold both.
        let mut other = object();
        other.provenance.source_path = "other.voxel-object.json".to_owned();
        let other_handle = admit_presentation_object(
            api,
            &with_computed_voxel_object_hashes(other).expect("valid object"),
        );
        appearance.begin_call();
        let retained_material = presentation_material(&mut appearance, 0.25);
        let conflicting_material = presentation_material(&mut appearance, 0.75);
        let bind = |material| {
            [NativeVoxelObjectMaterialBinding {
                material_slot: 1,
                material,
            }]
        };
        let retained = bind(retained_material);
        let conflicting = bind(conflicting_material);
        let unknown_material = bind(NativeMaterialHandle { value: 9_999 });
        let out_of_range_slot = [NativeVoxelObjectMaterialBinding {
            material_slot: u32::from(u16::MAX) + 1,
            material: retained_material,
        }];
        let mut non_finite = identity_transform();
        non_finite.translation.x = f32::NAN;
        let create =
            |object, runtime_frame, transform, materials: &[_]| NativeProjectVoxelObjectRequest {
                object,
                runtime_frame,
                transform,
                visible: true,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
            };
        let update = |presentation, runtime_frame, transform, materials: &[_]| {
            NativeUpdateVoxelObjectPresentationRequest {
                presentation,
                runtime_frame,
                transform,
                visible: true,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
            }
        };

        bridge.begin_call();
        let first = bridge
            .project_object(create(object_handle, 0, identity_transform(), &retained))
            .expect("first presentation");
        let second = bridge
            .project_object(create(object_handle, 1, identity_transform(), &retained))
            .expect("second presentation");
        let before = presentation_readout(&bridge);

        let refusals = [
            (
                "create: unknown object",
                "CSHARP_VOXEL_CONTENT_OBJECT",
                bridge.project_object(create(
                    NativeVoxelObjectHandle { value: 9_999 },
                    0,
                    identity_transform(),
                    &retained,
                )),
            ),
            (
                "create: non-finite transform",
                "CSHARP_VOXEL_PRESENTATION_TRANSFORM",
                bridge.project_object(create(object_handle, 0, non_finite, &retained)),
            ),
            (
                "create: palette slot without a binding",
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                bridge.project_object(create(object_handle, 0, identity_transform(), &[])),
            ),
            (
                "create: slot outside the slot range",
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                bridge.project_object(create(
                    object_handle,
                    0,
                    identity_transform(),
                    &out_of_range_slot,
                )),
            ),
            (
                "create: unknown material",
                "CSHARP_VOXEL_PRESENTATION_MATERIAL",
                bridge.project_object(create(
                    object_handle,
                    0,
                    identity_transform(),
                    &unknown_material,
                )),
            ),
            (
                "create: frame the object does not admit (projector)",
                "CSHARP_VOXEL_PRESENTATION",
                bridge.project_object(create(object_handle, 9, identity_transform(), &retained)),
            ),
            (
                "create: conflicting resource content (projector)",
                "CSHARP_VOXEL_PRESENTATION",
                bridge.project_object(create(other_handle, 0, identity_transform(), &retained)),
            ),
            (
                "create: conflicting material descriptor",
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                bridge.project_object(create(object_handle, 0, identity_transform(), &conflicting)),
            ),
        ]
        .into_iter()
        .map(|(kind, code, result)| (kind, code, result.map(|_| ())))
        .chain([
            (
                "update: unknown presentation",
                "CSHARP_VOXEL_PRESENTATION_HANDLE",
                bridge.update_object_presentation(update(
                    NativeVoxelObjectPresentationHandle { value: 9_999 },
                    0,
                    identity_transform(),
                    &retained,
                )),
            ),
            (
                "update: non-finite transform",
                "CSHARP_VOXEL_PRESENTATION_TRANSFORM",
                bridge.update_object_presentation(update(first, 0, non_finite, &retained)),
            ),
            (
                "update: palette slot without a binding",
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                bridge.update_object_presentation(update(first, 0, identity_transform(), &[])),
            ),
            (
                "update: frame the object does not admit (projector)",
                "CSHARP_VOXEL_PRESENTATION",
                bridge.update_object_presentation(update(
                    first,
                    9,
                    identity_transform(),
                    &retained,
                )),
            ),
            (
                "update: conflicting material descriptor",
                "CSHARP_VOXEL_PRESENTATION_MATERIALS",
                bridge.update_object_presentation(update(
                    first,
                    1,
                    identity_transform(),
                    &conflicting,
                )),
            ),
            (
                "destroy: unknown presentation",
                "CSHARP_VOXEL_PRESENTATION_HANDLE",
                bridge.destroy_object_presentation(NativeVoxelObjectPresentationHandle {
                    value: 9_999,
                }),
            ),
        ])
        .collect::<Vec<_>>();
        for (kind, code, result) in &refusals {
            let refusal = result.as_ref().expect_err(kind);
            assert_eq!(refusal.code(), *code, "{kind}: {refusal:?}");
        }
        assert_eq!(presentation_readout(&bridge), before);

        let mut reference = VoxelObjectRenderProjector::new();
        full_reprojection(
            &mut reference,
            &bridge
                .staged_presentation
                .as_ref()
                .unwrap()
                .state
                .presentations,
        );
        let mut hidden = update(second, 1, identity_transform(), &retained);
        hidden.visible = false;
        bridge.update_object_presentation(hidden).expect("update");
        let call = bridge.take_staged_call().expect("open call");
        let projector = &call.state.projector;
        let published = call.frames.last().expect("published update");
        assert_eq!(
            published.ops,
            vec![render_model::RenderDiff::Update {
                handle: projector
                    .handle(&presentation_instance_id(second.value))
                    .expect("second handle"),
                transform: None,
                material: None,
                visible: Some(false),
                metadata: None,
            }]
        );
        assert_eq!(
            *published,
            full_reprojection(&mut reference, &call.state.presentations)
        );
    }

    /// Each presentation operation projects only the presentation it
    /// changes, and publishes exactly what projecting every retained
    /// presentation again would: shared and released resources, materials
    /// that are redefined, dropped and defined again, and handles.
    #[test]
    fn presentation_operations_publish_what_a_full_reprojection_would() {
        let mut bridge = Box::new(RuntimeVoxelContentBridge::new());
        let mut appearance = Box::new(RuntimeAppearanceBridge::new(
            RuntimeAppearanceCatalog::default(),
            BTreeMap::new(),
        ));
        let api = super::api(&mut bridge, &mut appearance);
        let runner = admit_presentation_object(api, &object());
        let mut other = object();
        other.asset_id = "voxel-object/bridge-other".to_owned();
        other.material_palette[0].material_asset_id = "material/bridge-other".to_owned();
        let other = admit_presentation_object(
            api,
            &with_computed_voxel_object_hashes(other).expect("valid object"),
        );
        appearance.begin_call();
        let dull = [NativeVoxelObjectMaterialBinding {
            material_slot: 1,
            material: presentation_material(&mut appearance, 0.25),
        }];
        let bright = [NativeVoxelObjectMaterialBinding {
            material_slot: 1,
            material: presentation_material(&mut appearance, 0.75),
        }];
        let create = |object, runtime_frame, materials: &[NativeVoxelObjectMaterialBinding]| {
            NativeProjectVoxelObjectRequest {
                object,
                runtime_frame,
                transform: identity_transform(),
                visible: true,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
            }
        };
        let update = |presentation,
                      runtime_frame,
                      offset: f32,
                      visible,
                      materials: &[NativeVoxelObjectMaterialBinding]| {
            let mut transform = identity_transform();
            transform.translation.x = offset;
            NativeUpdateVoxelObjectPresentationRequest {
                presentation,
                runtime_frame,
                transform,
                visible,
                materials: materials.as_ptr(),
                materials_len: materials.len(),
            }
        };

        bridge.begin_call();
        let mut reference = VoxelObjectRenderProjector::new();
        let mut published = 0;
        let mut expect_published = |bridge: &RuntimeVoxelContentBridge, step: &str| {
            let call = bridge.staged_presentation.as_ref().expect("open call");
            published += 1;
            assert_eq!(call.frames.len(), published, "{step}");
            let expected = full_reprojection(&mut reference, &call.state.presentations);
            assert_eq!(call.frames.last(), Some(&expected), "{step}");
            assert!(!expected.ops.is_empty(), "{step} publishes its change");
        };

        let first = bridge.project_object(create(runner, 0, &dull)).unwrap();
        expect_published(&bridge, "first runner");
        let second = bridge.project_object(create(runner, 1, &dull)).unwrap();
        expect_published(&bridge, "second runner shares the resource");
        let third = bridge.project_object(create(other, 0, &bright)).unwrap();
        expect_published(&bridge, "other object");
        bridge
            .update_object_presentation(update(first, 1, 2.0, true, &dull))
            .unwrap();
        expect_published(&bridge, "frame and transform");
        bridge
            .update_object_presentation(update(second, 1, 0.0, false, &dull))
            .unwrap();
        expect_published(&bridge, "hidden");
        bridge
            .update_object_presentation(update(first, 1, 2.0, true, &bright))
            .expect_err("a shared material keeps its descriptor");
        bridge.destroy_object_presentation(second).unwrap();
        expect_published(&bridge, "destroy one of two runners");
        bridge
            .update_object_presentation(update(first, 0, 2.0, true, &bright))
            .unwrap();
        expect_published(&bridge, "redefine a material only it uses");
        bridge.destroy_object_presentation(third).unwrap();
        expect_published(&bridge, "release the other resource and its material");
        bridge
            .project_object(create(other, 9, &bright))
            .expect_err("frame the object does not admit");
        let fourth = bridge.project_object(create(other, 0, &dull)).unwrap();
        expect_published(&bridge, "define the released resource and material again");
        let mut more = Vec::new();
        for index in 0..9 {
            more.push(
                bridge
                    .project_object(create(runner, index % 2, &bright))
                    .unwrap(),
            );
            expect_published(&bridge, "more runners");
        }
        bridge.destroy_object_presentation(first).unwrap();
        expect_published(&bridge, "destroy a runner others share");
        for (index, presentation) in more.iter().enumerate() {
            bridge
                .update_object_presentation(update(
                    *presentation,
                    1,
                    index as f32,
                    index % 3 != 0,
                    &bright,
                ))
                .unwrap();
            expect_published(&bridge, "update more runners");
        }
        for presentation in more.into_iter().chain([fourth]) {
            bridge.destroy_object_presentation(presentation).unwrap();
            expect_published(&bridge, "destroy everything");
        }
        let call = bridge.take_staged_call().expect("open call");
        assert!(call.state.presentations.is_empty());
        assert!(call
            .state
            .projector
            .used_material("material/bridge-test")
            .is_none());
    }

    /// Projects every retained presentation at once, as each operation
    /// did before it projected only its own change.
    fn full_reprojection(
        projector: &mut VoxelObjectRenderProjector,
        presentations: &BTreeMap<u64, RetainedVoxelObjectPresentation>,
    ) -> RenderFrameDiff {
        let instances = presentations
            .iter()
            .map(|(handle, presentation)| projection_instance(*handle, presentation))
            .collect::<Vec<_>>();
        let materials = presentations
            .values()
            .flat_map(|presentation| presentation.materials.clone())
            .collect::<BTreeMap<_, _>>();
        projector
            .project(&instances, &materials)
            .expect("full reprojection")
            .frame
    }

    /// The call's presentations, handle counter, projector handles and
    /// material uses, and published frames.
    #[allow(clippy::type_complexity)]
    fn presentation_readout(
        bridge: &RuntimeVoxelContentBridge,
    ) -> (
        Vec<(
            u64,
            String,
            u32,
            Transform,
            bool,
            BTreeMap<String, RenderMaterialDescriptor>,
            Option<render_model::RenderHandle>,
            Vec<Option<(RenderMaterialDescriptor, usize)>>,
        )>,
        u64,
        Vec<RenderFrameDiff>,
    ) {
        let call = bridge.staged_presentation.as_ref().expect("open call");
        (
            call.state
                .presentations
                .iter()
                .map(|(handle, presentation)| {
                    (
                        *handle,
                        presentation.object.content_hash().to_owned(),
                        presentation.runtime_frame,
                        presentation.transform,
                        presentation.visible,
                        presentation.materials.clone(),
                        call.state
                            .projector
                            .handle(&presentation_instance_id(*handle)),
                        presentation
                            .materials
                            .keys()
                            .map(|id| {
                                call.state
                                    .projector
                                    .used_material(id)
                                    .map(|(descriptor, users)| (descriptor.clone(), users))
                            })
                            .collect(),
                    )
                })
                .collect(),
            call.state.next_presentation,
            call.frames.clone(),
        )
    }

    fn admit_presentation_object(
        api: NativeVoxelContentApi,
        object: &VoxelObjectAsset,
    ) -> NativeVoxelObjectHandle {
        let body = encode_voxel_object(object)
            .expect("canonical object")
            .into_bytes();
        let mut handle = NativeVoxelObjectHandle::default();
        assert_eq!(
            unsafe {
                (api.admit_object)(
                    api.context,
                    &NativeAdmitVoxelObjectRequest {
                        bytes: NativeByteSlice {
                            bytes: body.as_ptr(),
                            len: body.len(),
                        },
                    },
                    &mut handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        handle
    }

    fn presentation_material(
        appearance: &mut RuntimeAppearanceBridge,
        red: f32,
    ) -> NativeMaterialHandle {
        let white = NativeColor {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let mut handle = NativeMaterialHandle::default();
        let request = NativeMaterialRequest {
            texture_scale: NativeVec2::default(),
            texture_offset: NativeVec2::default(),
            stochastic_tiling: 0.0,
            shader: Default::default(),
            triplanar_sharpness: 0.0,
            color: NativeColor { r: red, ..white },
            texture: NativeRenderResourceReference::default(),
            roughness: 1.0,
            metalness: 0.0,
            normal_map: NativeRenderResourceReference::default(),
            normal_scale: 1.0,
            texture_tint: white,
            emission_color: NativeVec3::default(),
            emission_intensity: 0.0,
            double_sided: false,
            alpha_mode: NativeMaterialAlphaMode::Opaque,
            alpha_cutoff: 0.5,
            emission_map: Default::default(),
            occlusion_map: Default::default(),
            orm_map: Default::default(),
            occlusion_strength: 0.0,
            unlit: false,
            flat_shading: false,
            keep_dry: false,
            sinks_under_snow: false,
            billboard: Default::default(),
            wind_bend: 0.0,
            wind_flutter: 0.0,
            water: Default::default(),
            translucent_shadow: false,
            screen_reflection: 0.0,
        };
        assert_eq!(
            unsafe {
                crate::appearance::create_material(
                    (appearance as *mut RuntimeAppearanceBridge).cast(),
                    request,
                    &mut handle,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        handle
    }

    fn identity_transform() -> NativeTransform {
        NativeTransform {
            translation: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            scale: NativeVec3 {
                x: 1.0,
                y: 1.0,
                z: 1.0,
            },
        }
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

    fn object() -> VoxelObjectAsset {
        with_computed_voxel_object_hashes(VoxelObjectAsset {
            schema_version: VOXEL_OBJECT_SCHEMA_VERSION,
            asset_id: "voxel-object/bridge-test".to_owned(),
            grid: VoxelObjectGrid {
                coordinate_system: VoxelCoordinateSystem::RightHandedYUp,
                cell_size: 1.0,
                chunk_size: 8,
                pivot: [0.0, 0.0, 0.0],
            },
            bounds: VoxelAssetBounds {
                min: [0, 0, 0],
                max: [1, 0, 0],
            },
            default_frame: frame([0, 0, 0]),
            clips: vec![VoxelObjectClip {
                id: "walk".to_owned(),
                name: None,
                frames_per_second: 12.0,
                frames: vec![VoxelObjectAnimationFrame {
                    duration_seconds: None,
                    anchors: vec![],
                    collision: None,
                    frame: frame([1, 0, 0]),
                }],
            }],
            default_clip: Some("walk".to_owned()),
            material_palette: palette(),
            material_map: mapping(),
            provenance: VoxelObjectProvenance {
                kind: VoxelObjectProvenanceKind::Authored,
                source_path: "bridge-test.voxel-object.json".to_owned(),
                source_sha256: digest('a'),
                source_byte_count: 1,
                converter: "bridge-test".to_owned(),
                settings_sha256: digest('b'),
                license_path: None,
                source_clips: vec![],
            },
            content_hash: String::new(),
        })
        .expect("valid object")
    }

    fn frame(start: [i64; 3]) -> VoxelFrame {
        VoxelFrame {
            bounds: VoxelAssetBounds {
                min: start,
                max: start,
            },
            representation: representation(start),
            voxel_data_hash: String::new(),
        }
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
