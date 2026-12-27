//! Vegetation fields (#10016): the product samples tiles of ground when the
//! Engine asks and decides what grows on them; the Engine keeps the tiles
//! about a focus, places each layer's copies on worker threads, takes the
//! finished placements in as a later call finishes, chooses within its
//! budgets and draws them as retained scatter patches. The mechanism is
//! `render_projection::VegetationFields`.

use std::{collections::BTreeMap, ffi::c_void};

use csharp_engine_abi::*;
use render_model::{RenderDiff, RenderFrameDiff, RenderLayer, ShadowCasting};
use render_projection::{
    VegetationCollider, VegetationColliderStamp, VegetationError, VegetationFields,
    VegetationLayer, VegetationLayout, VegetationReadout, VegetationRecord, VegetationTileContent,
};
use svc_mesh::heightfield::TileSamples;

use crate::{
    appearance::RuntimeAppearanceBridge,
    composition::borrowed_slice,
    operation_diagnostics::{serve, BorrowedResult},
    spatial::{RuntimeSpatialBridge, SpatialCollisionSource},
    CsharpEngineServicesError,
};

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_VEGETATION", message)
}

/// What the tiles centre on: a camera (by handle), or a point of the field.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Focus {
    Camera(u64),
    Point([f64; 3]),
}

#[derive(Debug, Clone)]
struct RetainedField {
    /// The spatial session whose world it grows in (0: the scene's space).
    session: u64,
    /// Where its (0, 0, 0) stands from the world's origin, and the layer
    /// units a field unit spans.
    origin: [f64; 3],
    scale: f64,
    layer: RenderLayer,
    focus: Focus,
    layers: BTreeMap<u32, RetainedLayer>,
}

#[derive(Debug, Clone)]
struct RetainedLayer {
    /// The layer as `SetLayer` gave it, with no levels or thinning.
    base: VegetationLayer,
    /// Its farther levels, casters and thinning (`SetLayerDetail`).
    lods: Vec<render_model::ScatterLod>,
    lod_band: f32,
    lod_size_band: f32,
    casters: Vec<render_model::ScatterCaster>,
    thinning: render_model::ScatterThinning,
    /// The appearance it grows, held while it grows, and its levels' and
    /// casters'.
    appearance: u64,
    lod_appearances: Vec<u64>,
}

impl RetainedLayer {
    fn layer(&self) -> VegetationLayer {
        VegetationLayer {
            lods: self.lods.clone(),
            lod_band: self.lod_band,
            lod_size_band: self.lod_size_band,
            casters: self.casters.clone(),
            thinning: self.thinning.clone(),
            ..self.base.clone()
        }
    }

    fn held(&self) -> impl Iterator<Item = u64> + '_ {
        std::iter::once(self.appearance).chain(self.lod_appearances.iter().copied())
    }
}

impl RetainedField {
    /// Where the field's (0, 0, 0) stands in its layer now.
    fn placement(&self, spatial: &SpatialCollisionSource) -> [f64; 3] {
        if self.session == 0 {
            return self.origin;
        }
        let origin = spatial
            .world_origin(NativeSpatialSessionHandle {
                value: self.session,
            })
            .unwrap_or(core_space::WorldOrigin::ZERO);
        let cell = origin.cell();
        std::array::from_fn(|axis| self.origin[axis] - cell[axis] as f64)
    }

    /// Whether its copies may stand as colliders: it grows in the scene over
    /// a spatial session.
    fn collides(&self) -> bool {
        self.session != 0 && self.layer == RenderLayer::Scene
    }

    /// A layer point in field units.
    fn field_point(&self, placement: [f64; 3], point: [f64; 3]) -> [f64; 3] {
        std::array::from_fn(|axis| (point[axis] - placement[axis]) / self.scale)
    }
}

#[derive(Debug, Default)]
struct VegetationState {
    fields: BTreeMap<u64, RetainedField>,
    tiles: VegetationFields,
    next: u64,
    /// The fields whose copies stand as colliders, their sessions, so a
    /// field gone takes its colliders with it, and what was handed over.
    colliding: BTreeMap<u64, (u64, VegetationColliderStamp)>,
}

pub(crate) struct RuntimeVegetationBridge {
    spatial: SpatialCollisionSource,
    state: VegetationState,
    /// What the call draws, applied after its Graphics work.
    pub(crate) frames: Vec<RenderFrameDiff>,
    /// Removals of patches made before this call, applied ahead of the
    /// call's Graphics work: the appearance a removed layer held may be
    /// disposed in the same call.
    pub(crate) early: Vec<RenderDiff>,
    appearance: Option<*mut RuntimeAppearanceBridge>,
    borrowed: BorrowedResult,
    warnings: crate::diagnostics::RequestWarnings,
}

impl RuntimeVegetationBridge {
    pub(crate) fn new(spatial: SpatialCollisionSource) -> Self {
        Self {
            spatial,
            state: VegetationState {
                next: 1,
                ..VegetationState::default()
            },
            frames: Vec::new(),
            early: Vec::new(),
            appearance: None,
            borrowed: Default::default(),
            warnings: Default::default(),
        }
    }

    pub(crate) fn bind_diagnostics_sink(
        &mut self,
        sink: runtime_diagnostics::RuntimeDiagnosticsSink,
    ) {
        self.warnings.bind(sink);
    }

    pub(crate) fn bind_appearance(&mut self, appearance: &mut RuntimeAppearanceBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.appearance = Some(appearance as *mut RuntimeAppearanceBridge);
    }

    pub(crate) fn begin_call(&mut self) {
        self.frames.clear();
        self.early.clear();
    }

    fn appearance_mut(
        &mut self,
    ) -> Result<&mut RuntimeAppearanceBridge, CsharpEngineServicesError> {
        let appearance = self
            .appearance
            .ok_or_else(|| refused("vegetation has no Engine appearance owner"))?;
        // SAFETY: bind_appearance points at the sibling owner retained by
        // EngineServiceSet; callbacks do not retain it beyond this call.
        Ok(unsafe { &mut *appearance })
    }

    fn retained(
        &mut self,
        handle: NativeVegetationFieldHandle,
    ) -> Result<(&mut RetainedField, &mut VegetationFields), CsharpEngineServicesError> {
        let state = &mut self.state;
        let field = state
            .fields
            .get_mut(&handle.value)
            .ok_or_else(|| refused("the vegetation field does not live"))?;
        Ok((field, &mut state.tiles))
    }

    fn readout(
        &mut self,
        handle: NativeVegetationFieldHandle,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let (retained, tiles) = self.retained(handle)?;
        let colliders = if retained.collides() {
            tiles
                .colliders(handle.value, None)
                .map_or(0, |(_, wanted)| {
                    wanted
                        .iter()
                        .map(|(_, colliders)| colliders.copies.len() as u64)
                        .sum()
                })
        } else {
            0
        };
        Ok(native_readout(
            tiles.readout(handle.value).unwrap_or_default(),
            colliders,
        ))
    }

    fn create(
        &mut self,
        request: NativeVegetationFieldCreateRequest,
    ) -> Result<NativeVegetationFieldHandle, CsharpEngineServicesError> {
        let session = request.session.session;
        if session.value != 0 && self.spatial.world_origin(session).is_none() {
            return Err(refused(
                "the vegetation field names a spatial session that does not live",
            ));
        }
        let layer = match request.layer {
            NativeRenderLayer::Scene => RenderLayer::Scene,
            NativeRenderLayer::Backdrop => RenderLayer::Backdrop,
            _ => {
                return Err(refused(
                    "a vegetation field draws in the Scene or the Backdrop layer",
                ))
            }
        };
        let origin = [request.origin.x, request.origin.y, request.origin.z].map(f64::from);
        if !origin.iter().all(|value| value.is_finite()) {
            return Err(refused("the vegetation field's origin must be finite"));
        }
        let scale = f64::from(request.scale);
        let focus = focus_of(request.focus)?;
        let value = self.state.next;
        let perceived = self
            .state
            .tiles
            .create(
                value,
                VegetationLayout {
                    tile_size: request.tile_size,
                    tile_cells: request.tile_cells,
                    layer,
                    scale,
                },
                request.placements_per_call,
            )
            .map_err(|_| {
                refused(
                    "a vegetation field's tile is finite and above 0, with 1 to 256 cells a side, and its scale finite",
                )
            })?;
        self.state.next += 1;
        self.state.fields.insert(
            value,
            RetainedField {
                session: session.value,
                origin,
                scale,
                layer,
                focus,
                layers: BTreeMap::new(),
            },
        );
        if perceived.is_some() {
            let tile_size = request.tile_size;
            self.warnings.warn("CSHARP_VEGETATION", || {
                format!(
                    "a vegetation field's scale {scale} is not above 0, or its tile size \
                     {tile_size} is past the largest f32: it draws as given"
                )
            });
        }
        Ok(NativeVegetationFieldHandle { value })
    }

    fn destroy(
        &mut self,
        handle: NativeVegetationFieldHandle,
    ) -> Result<(), CsharpEngineServicesError> {
        let Some(retained) = self.state.fields.remove(&handle.value) else {
            return Ok(());
        };
        let removals = self.state.tiles.destroy(handle.value);
        self.early.extend(removals);
        let appearance = self.appearance_mut()?;
        for held in retained.layers.values().flat_map(RetainedLayer::held) {
            appearance.hold_for_scatter(held, false)?;
        }
        Ok(())
    }

    fn set_focus(
        &mut self,
        request: NativeVegetationFocusRequest,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let focus = focus_of(request.focus)?;
        self.retained(request.field)?.0.focus = focus;
        self.readout(request.field)
    }

    fn set_visible(
        &mut self,
        request: NativeVegetationVisibilityRequest,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        // The root shows or hides as the call settles.
        self.retained(request.field)?
            .1
            .set_visible(request.field.value, request.visible)
            .map_err(vegetation_refusal)?;
        self.readout(request.field)
    }

    /// A mesh appearance's static mesh, and the overrides that draw every
    /// slot with `material` (defined as `id`), or with the mesh's own
    /// bindings for a default material; the operations defining it.
    fn projected(
        &mut self,
        appearance: NativeAppearanceHandle,
        material: NativeOptionalMaterial,
        id: String,
    ) -> Result<
        (String, Vec<render_model::MeshMaterialSlot>, Vec<RenderDiff>),
        CsharpEngineServicesError,
    > {
        let bridge = self.appearance_mut()?;
        let (mesh, slots, bound) = bridge.scatter_mesh(appearance)?;
        if material.material.value == 0 {
            return Ok((mesh, bound, Vec::new()));
        }
        let (material, textures, shader) = bridge.voxel_material_projection(material.material)?;
        let material = material.copied_as(id);
        let overrides = slots
            .into_iter()
            .map(|slot| render_model::MeshMaterialSlot {
                slot,
                material: material.id.clone(),
            })
            .collect();
        let operations = textures
            .into_iter()
            .map(|texture| RenderDiff::DefineTexture { texture })
            .chain(shader.map(|shader| RenderDiff::DefineShader { shader }))
            .chain(std::iter::once(RenderDiff::DefineMaterial { material }))
            .collect();
        Ok((mesh, overrides, operations))
    }

    /// Give a layer to the field's tiles, its definitions to the call's
    /// frames, and keep it; the appearances it no longer holds are released.
    fn keep_layer(
        &mut self,
        field: NativeVegetationFieldHandle,
        key: u32,
        retained_layer: RetainedLayer,
        operations: Vec<RenderDiff>,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let layer = retained_layer.layer();
        let perceived = layer
            .validate()
            .map_err(|error| refused(format!("the vegetation layer is invalid: {error:?}")))?;
        let appearance = self.appearance_mut()?;
        for held in retained_layer.held() {
            appearance.hold_for_scatter(held, true)?;
        }
        if !operations.is_empty() {
            self.frames.push(RenderFrameDiff::from_ops(operations));
        }
        let bounded = self
            .state
            .tiles
            .set_layer(field.value, key, layer)
            .map_err(vegetation_refusal)?;
        let replaced = self
            .state
            .fields
            .get_mut(&field.value)
            .expect("the field was checked")
            .layers
            .insert(key, retained_layer);
        if let Some(replaced) = replaced {
            let appearance = self.appearance_mut()?;
            for held in replaced.held() {
                appearance.hold_for_scatter(held, false)?;
            }
        }
        let readout = self.readout(field)?;
        let found: Vec<_> = perceived.into_iter().chain(bounded).collect();
        if !found.is_empty() {
            self.warnings.warn("CSHARP_VEGETATION", || {
                format!("the vegetation layer is taken as given: {found:?}")
            });
        }
        Ok(readout)
    }

    fn set_layer(
        &mut self,
        request: NativeVegetationLayerRequest,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let existing = self
            .retained(request.field)?
            .0
            .layers
            .get(&request.layer)
            .cloned();
        let (mesh, material_overrides, operations) = self.projected(
            request.appearance,
            request.material,
            layer_material_id(request.field.value, request.layer, None),
        )?;
        let base = VegetationLayer {
            mesh,
            material_overrides,
            shadow_casting: if request.casts_shadows {
                ShadowCasting::Cast
            } else {
                ShadowCasting::None
            },
            density: request.density,
            grounds: request.grounds,
            slope_limit_degrees: request.slope_limit_degrees,
            align: request.align,
            scale: [request.scale_min, request.scale_max],
            tints: [
                [request.tint_low.x, request.tint_low.y, request.tint_low.z],
                [
                    request.tint_high.x,
                    request.tint_high.y,
                    request.tint_high.z,
                ],
            ],
            // As a voxel scene scatter keyed the same draws its spots.
            seed: (u64::from(request.seed) << 32) | u64::from(request.layer),
            reach: request.reach,
            fade: request.fade,
            near: request.near,
            near_fade: request.near_fade,
            maximum_instances: request.maximum_instances,
            lods: Vec::new(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
            collider: (request.collider_radius != 0.0).then_some(VegetationCollider {
                radius: request.collider_radius,
                height: request.collider_height,
                reach: request.collider_reach,
            }),
        };
        // Setting a layer again keeps its levels and thinning.
        let retained_layer = match existing {
            Some(existing) => RetainedLayer {
                base,
                appearance: request.appearance.value,
                ..existing
            },
            None => RetainedLayer {
                base,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
                appearance: request.appearance.value,
                lod_appearances: Vec::new(),
            },
        };
        self.keep_layer(request.field, request.layer, retained_layer, operations)
    }

    fn set_layer_detail(
        &mut self,
        request: &NativeVegetationLayerDetailRequest,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        // SAFETY: generated C# pins these bounded typed arrays for the
        // direct callback; they are copied before returning.
        let levels =
            unsafe { borrowed_slice(request.lods, request.lods_len, "vegetation levels")? };
        let casting =
            unsafe { borrowed_slice(request.casters, request.casters_len, "vegetation casters")? };
        let points = unsafe {
            borrowed_slice(
                request.thinning,
                request.thinning_len,
                "vegetation thinning",
            )?
        };
        let Some(existing) = self
            .retained(request.field)?
            .0
            .layers
            .get(&request.layer)
            .cloned()
        else {
            return Err(refused("set the vegetation layer before its detail"));
        };
        let mut operations = Vec::new();
        let mut lods = Vec::with_capacity(levels.len());
        for (index, level) in levels.iter().enumerate() {
            let (asset, material_overrides, defined) = self.projected(
                level.appearance,
                level.material,
                layer_material_id(request.field.value, request.layer, Some(index)),
            )?;
            operations.extend(defined);
            lods.push(render_model::ScatterLod {
                asset,
                material_overrides,
                start: level.start,
                size: level.size,
                impostor: baked_as(&level.cards),
            });
        }
        let mut casters = Vec::with_capacity(casting.len());
        for (index, caster) in casting.iter().enumerate() {
            let (asset, material_overrides, defined) = self.projected(
                caster.appearance,
                caster.material,
                layer_material_id(
                    request.field.value,
                    request.layer,
                    Some(levels.len() + index),
                ),
            )?;
            operations.extend(defined);
            casters.push(render_model::ScatterCaster {
                asset,
                material_overrides,
                texels: caster.texels,
                impostor: baked_as(&caster.cards),
            });
        }
        let retained_layer = RetainedLayer {
            lods,
            lod_band: request.lod_band,
            lod_size_band: request.lod_size_band,
            casters,
            thinning: render_model::ScatterThinning {
                points: points
                    .iter()
                    .map(|point| [point.distance, point.share])
                    .collect(),
                max_scale: request.max_scale,
            },
            lod_appearances: (levels.iter().map(|level| level.appearance.value))
                .chain(casting.iter().map(|caster| caster.appearance.value))
                .collect(),
            ..existing
        };
        self.keep_layer(request.field, request.layer, retained_layer, operations)
    }

    fn remove_layer(
        &mut self,
        request: NativeVegetationLayerRemoval,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let (retained, tiles) = self.retained(request.field)?;
        let removed = retained.layers.remove(&request.layer);
        let removals = tiles
            .remove_layer(request.field.value, request.layer)
            .map_err(vegetation_refusal)?;
        self.early.extend(removals);
        if let Some(removed) = removed {
            let appearance = self.appearance_mut()?;
            for held in removed.held() {
                appearance.hold_for_scatter(held, false)?;
            }
        }
        self.readout(request.field)
    }

    fn read_requests(
        &mut self,
        request: NativeVegetationRequestsRequest,
    ) -> Result<NativeVegetationRequestsResult, CsharpEngineServicesError> {
        let (_, tiles) = self.retained(request.field)?;
        let layout = tiles
            .layout(request.field.value)
            .expect("a live field has tiles");
        let requests: Vec<NativeVegetationTileRequest> = tiles
            .requests(request.field.value, request.max_requests as usize)
            .into_iter()
            .map(|waiting| NativeVegetationTileRequest {
                tile_cells: layout.tile_cells,
                x: waiting.x,
                z: waiting.z,
                revision: waiting.revision,
                origin_x: waiting.origin[0],
                origin_z: waiting.origin[1],
                cell_size: layout.tile_size / f64::from(layout.tile_cells),
            })
            .collect();
        let result = NativeVegetationRequestsResult {
            requests: requests.as_ptr(),
            requests_len: requests.len(),
        };
        self.borrowed.hold(requests);
        Ok(result)
    }

    fn commit_tile(
        &mut self,
        request: &NativeVegetationTileCommit,
    ) -> Result<NativeVegetationCommitReceipt, CsharpEngineServicesError> {
        // SAFETY: generated C# pins these bounded typed arrays for the
        // direct callback; they are copied before returning.
        let heights =
            unsafe { borrowed_slice(request.heights, request.heights_len, "vegetation heights")? };
        let grounds =
            unsafe { borrowed_slice(request.grounds, request.grounds_len, "vegetation grounds")? };
        let cover =
            unsafe { borrowed_slice(request.cover, request.cover_len, "vegetation cover")? };
        let records =
            unsafe { borrowed_slice(request.records, request.records_len, "vegetation records")? };
        let content = VegetationTileContent {
            samples: TileSamples {
                heights: heights.to_vec(),
                materials: (!grounds.is_empty()).then(|| grounds.to_vec()),
                ..TileSamples::default()
            },
            cover: (!cover.is_empty()).then(|| cover.to_vec()),
            records: records
                .iter()
                .map(|record| VegetationRecord {
                    layer: record.layer,
                    position: [record.position.x, record.position.y, record.position.z],
                    yaw: record.yaw,
                    scale: record.scale,
                })
                .collect(),
        };
        let (_, tiles) = self.retained(request.field)?;
        let (accepted, perceived) = tiles
            .commit(
                request.field.value,
                (request.x, request.z),
                request.revision,
                content,
            )
            .map_err(vegetation_refusal)?;
        if perceived.is_some() {
            self.warnings.warn("CSHARP_VEGETATION", || {
                "a vegetation record's scale is not above 0: its copy draws as given".to_owned()
            });
        }
        Ok(NativeVegetationCommitReceipt { accepted })
    }

    fn invalidate(
        &mut self,
        request: NativeVegetationInvalidateRequest,
    ) -> Result<NativeVegetationReadout, CsharpEngineServicesError> {
        let bounds = [request.min_x, request.min_z, request.max_x, request.max_z];
        if !bounds.iter().all(|value| value.is_finite())
            || request.min_x > request.max_x
            || request.min_z > request.max_z
        {
            return Err(refused(
                "an invalidated rectangle must be finite, its minimum at most its maximum",
            ));
        }
        let (_, tiles) = self.retained(request.field)?;
        tiles
            .invalidate(
                request.field.value,
                [request.min_x, request.min_z],
                [request.max_x, request.max_z],
            )
            .map_err(vegetation_refusal)?;
        self.readout(request.field)
    }

    fn remove_copies(
        &mut self,
        request: NativeVegetationCopiesRequest,
    ) -> Result<NativeVegetationCopiesResult, CsharpEngineServicesError> {
        let (_, tiles) = self.retained(request.field)?;
        let copies: Vec<NativeVegetationCopy> = tiles
            .remove_copies(
                request.field.value,
                request.layer,
                [request.x, request.z],
                request.radius,
            )
            .map_err(vegetation_refusal)?
            .into_iter()
            .map(|copy| {
                let [x, y, z] = copy.position;
                let [qx, qy, qz, qw] = copy.rotation;
                let [r, g, b] = copy.tint;
                NativeVegetationCopy {
                    x,
                    y,
                    z,
                    rotation: NativeQuat {
                        x: qx,
                        y: qy,
                        z: qz,
                        w: qw,
                    },
                    scale: copy.scale,
                    tint: NativeVec3 { x: r, y: g, z: b },
                }
            })
            .collect();
        let result = NativeVegetationCopiesResult {
            copies: copies.as_ptr(),
            copies_len: copies.len(),
        };
        self.borrowed.hold(copies);
        Ok(result)
    }

    fn restore_copies(
        &mut self,
        request: NativeVegetationCopiesRequest,
    ) -> Result<NativeVegetationRestoreReceipt, CsharpEngineServicesError> {
        let (_, tiles) = self.retained(request.field)?;
        let restored = tiles
            .restore_copies(
                request.field.value,
                request.layer,
                [request.x, request.z],
                request.radius,
            )
            .map_err(vegetation_refusal)?;
        Ok(NativeVegetationRestoreReceipt { restored })
    }

    /// Wait for the placements on workers, for a call to take them in;
    /// whether any field had placements waiting.
    #[cfg(test)]
    pub(crate) fn wait_for_placement(&mut self) -> bool {
        let state = &mut self.state;
        let waiting = state.fields.keys().any(|field| {
            state
                .tiles
                .readout(*field)
                .is_some_and(|readout| readout.deferred > 0)
        });
        state.tiles.wait_for_placement();
        waiting
    }

    /// As a call finishes: resolve every field's place (a rebase moves its
    /// root) and focus (`camera` gives a camera's position in the scene, or
    /// with `true` where it stands in the backdrop),
    /// then take in finished placements, start new ones, choose and
    /// project.
    pub(crate) fn settle(
        &mut self,
        camera: impl Fn(u64, bool) -> Option<[f64; 3]>,
    ) -> Result<(), CsharpEngineServicesError> {
        let state = &mut self.state;
        let mut operations = Vec::new();
        for (handle, retained) in &state.fields {
            let placement = retained.placement(&self.spatial);
            let focus = match retained.focus {
                Focus::Camera(camera_handle) => {
                    camera(camera_handle, retained.layer == RenderLayer::Backdrop)
                        .map(|eye| retained.field_point(placement, eye))
                }
                Focus::Point(point) => Some(point),
            };
            operations.extend(
                state
                    .tiles
                    .settle(*handle, placement, focus)
                    .map_err(vegetation_refusal)?,
            );
        }
        if !operations.is_empty() {
            self.frames.push(RenderFrameDiff::from_ops(operations));
        }
        Ok(())
    }

    /// After [`Self::settle`]: each field's copies wanted as colliders stand
    /// in its session, and those of fields gone or hidden leave it.
    pub(crate) fn settle_colliders(&mut self, spatial: &mut RuntimeSpatialBridge) {
        let state = &mut self.state;
        for (handle, retained) in &state.fields {
            if !retained.collides() {
                continue;
            }
            let known = state.colliding.get(handle).map(|(_, stamp)| stamp);
            // Nothing changed since they were handed over.
            let Some((stamp, wanted)) = state.tiles.colliders(*handle, known) else {
                continue;
            };
            if wanted.is_empty() && known.is_none() {
                continue;
            }
            let session = NativeSpatialSessionHandle {
                value: retained.session,
            };
            // A session gone took its collision with it.
            let Ok(standing) = spatial.session_mut(session) else {
                state.colliding.remove(handle);
                continue;
            };
            standing.set_vegetation_colliders(*handle, retained.origin, retained.scale, &wanted);
            if wanted.is_empty() {
                state.colliding.remove(handle);
            } else {
                state.colliding.insert(*handle, (retained.session, stamp));
            }
        }
        let gone: Vec<(u64, u64)> = state
            .colliding
            .iter()
            .filter(|(handle, _)| !state.fields.contains_key(handle))
            .map(|(handle, (session, _))| (*handle, *session))
            .collect();
        for (handle, session) in gone {
            state.colliding.remove(&handle);
            if let Ok(standing) = spatial.session_mut(NativeSpatialSessionHandle { value: session })
            {
                standing.set_vegetation_colliders(handle, [0.0; 3], 1.0, &[]);
            }
        }
    }
}

/// How a level's or a caster's cards are baked; none when it draws its mesh.
fn baked_as(cards: &NativeVegetationCards) -> Option<render_model::ScatterImpostor> {
    (cards.views > 0).then(|| render_model::ScatterImpostor {
        views: cards.views.min(u32::from(u16::MAX)) as u16,
        texels: cards.texels.min(u32::from(u16::MAX)) as u16,
        lowest_elevation: cards.lowest_elevation,
        blend: cards.blend,
        depth: cards.depth,
    })
}

/// The material a layer (or its level `lod`) draws every slot with.
fn layer_material_id(field: u64, layer: u32, lod: Option<usize>) -> String {
    match lod {
        None => format!("material/vegetation-{field}-{layer}"),
        Some(lod) => format!("material/vegetation-{field}-{layer}-lod{lod}"),
    }
}

fn focus_of(focus: NativeVegetationFocus) -> Result<Focus, CsharpEngineServicesError> {
    if focus.camera.camera.value != 0 {
        return Ok(Focus::Camera(focus.camera.camera.value));
    }
    if !(focus.x.is_finite() && focus.y.is_finite() && focus.z.is_finite()) {
        return Err(refused("a vegetation field's focus must be finite"));
    }
    Ok(Focus::Point([focus.x, focus.y, focus.z]))
}

fn native_readout(readout: VegetationReadout, colliders: u64) -> NativeVegetationReadout {
    NativeVegetationReadout {
        visible: readout.visible,
        tiles: readout.tiles,
        pending_tiles: readout.pending_tiles,
        patches: readout.patches,
        instances: readout.instances,
        over_budget: readout.over_budget,
        deferred: readout.deferred,
        placed: readout.placed,
        placed_instances: readout.placed_instances,
        placement_microseconds: readout.placement_microseconds,
        selection_microseconds: readout.selection_microseconds,
        publication_microseconds: readout.publication_microseconds,
        invalidated_tiles: readout.invalidated_tiles,
        replaced_patches: readout.replaced_patches,
        sample_bytes: readout.sample_bytes,
        settles_skipped: readout.settles_skipped,
        settles_reselected: readout.settles_reselected,
        colliders,
    }
}

fn vegetation_refusal(error: VegetationError) -> CsharpEngineServicesError {
    refused(match error {
        VegetationError::Layout => {
            "a vegetation tile is finite and above 0 metres, with 1 to 256 cells a side, and its \
             scale finite"
                .to_owned()
        }
        VegetationError::Field => "the vegetation field does not live".to_owned(),
        VegetationError::SampleCount { expected, actual } => format!(
            "a tile has {expected} heights (tile cells + 3, squared) or grounds and cover \
             (tile cells + 1, squared), not {actual}"
        ),
        VegetationError::Value => "heights are finite or NaN, and records finite".to_owned(),
    })
}

pub(crate) fn api(
    bridge: &mut RuntimeVegetationBridge,
    appearance: &mut RuntimeAppearanceBridge,
) -> NativeVegetationApi {
    bridge.bind_appearance(appearance);
    NativeVegetationApi {
        context: (bridge as *mut RuntimeVegetationBridge).cast(),
        create,
        destroy,
        set_focus,
        set_visible,
        set_layer,
        set_layer_detail,
        remove_layer,
        read_requests,
        commit_tile,
        invalidate,
        remove_copies,
        restore_copies,
        read,
    }
}

unsafe extern "C" fn create(
    context: *mut c_void,
    request: NativeVegetationFieldCreateRequest,
    result: *mut NativeVegetationFieldHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.create(request),
    )
}

unsafe extern "C" fn destroy(
    context: *mut c_void,
    field: NativeVegetationFieldHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.destroy(field),
    )
}

unsafe extern "C" fn set_focus(
    context: *mut c_void,
    request: NativeVegetationFocusRequest,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.set_focus(request),
    )
}

unsafe extern "C" fn set_visible(
    context: *mut c_void,
    request: NativeVegetationVisibilityRequest,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.set_visible(request),
    )
}

unsafe extern "C" fn set_layer(
    context: *mut c_void,
    request: NativeVegetationLayerRequest,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.set_layer(request),
    )
}

unsafe extern "C" fn set_layer_detail(
    context: *mut c_void,
    request: *const NativeVegetationLayerDetailRequest,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.set_layer_detail(&*request),
    )
}

unsafe extern "C" fn remove_layer(
    context: *mut c_void,
    request: NativeVegetationLayerRemoval,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.remove_layer(request),
    )
}

unsafe extern "C" fn read_requests(
    context: *mut c_void,
    request: NativeVegetationRequestsRequest,
    result: *mut NativeVegetationRequestsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.read_requests(request),
    )
}

unsafe extern "C" fn commit_tile(
    context: *mut c_void,
    request: *const NativeVegetationTileCommit,
    receipt: *mut NativeVegetationCommitReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.commit_tile(&*request),
    )
}

unsafe extern "C" fn invalidate(
    context: *mut c_void,
    request: NativeVegetationInvalidateRequest,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.invalidate(request),
    )
}

unsafe extern "C" fn remove_copies(
    context: *mut c_void,
    request: NativeVegetationCopiesRequest,
    result: *mut NativeVegetationCopiesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.remove_copies(request),
    )
}

unsafe extern "C" fn restore_copies(
    context: *mut c_void,
    request: NativeVegetationCopiesRequest,
    receipt: *mut NativeVegetationRestoreReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.restore_copies(request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    field: NativeVegetationFieldHandle,
    readout: *mut NativeVegetationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeVegetationBridge| bridge.readout(field),
    )
}

#[cfg(test)]
#[path = "vegetation_tests.rs"]
mod tests;
